use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use crate::ast::*;
use crate::c_header::parse_c_header_protos;
use crate::diagnostic::Diagnostic;
use crate::span::Span;
use crate::types::{resolve_type_expr_with_generics, BuildMode, SandboxMode, Type};

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub type_params: Vec<String>,
    pub type_bounds: Vec<(String, Vec<String>)>,
    pub params: Vec<(String, Type, bool, bool, bool)>, // (name, ty, is_mut, is_move, has_default)
    pub ret: Type,
    pub is_pure: bool,
    pub is_async: bool,
    pub is_extern_c: bool,
    pub c_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImplMethodEntry {
    pub c_fn_name: String,
    pub target_ty: Type,
    pub sig: FnSig,
    pub decl: FnDecl,
}

#[derive(Debug, Clone)]
pub struct MonoSpec {
    pub mangled: String,
    pub ret_type: Type,
    pub type_subst: HashMap<String, Type>,
}

#[derive(Debug, Clone)]
pub struct CheckOutput {
    pub expr_types: HashMap<(usize, usize, usize), Type>,
    pub type_aliases: HashMap<String, Type>,
    pub generic_structs: HashMap<String, (Vec<String>, BTreeMap<String, Type>)>,
    pub struct_defaults: HashMap<String, HashMap<String, Expr>>,
    pub fn_sigs: HashMap<String, FnSig>,
    pub enums: HashMap<String, Type>,
    pub imported_std: HashSet<String>,
    pub c_headers: Vec<String>,
    /// Structural & generic monomorphization instances: (fn_name, concrete_param_types) -> MonoSpec
    pub mono_instances: HashMap<(String, Vec<Type>), MonoSpec>,
    /// Static `impl` / `trait` methods keyed by (target_ty.c_mangle(), method_name)
    pub impl_methods: HashMap<(String, String), ImplMethodEntry>,
    pub trait_impls: HashSet<(String, String)>,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct TypeChecker {
    mode: BuildMode,
    sandbox: SandboxMode,
    base_dir: PathBuf,
    type_aliases: HashMap<String, Type>,
    generic_structs: HashMap<String, (Vec<String>, BTreeMap<String, Type>)>,
    struct_defaults: HashMap<String, HashMap<String, Expr>>,
    struct_required_fields: HashMap<String, Vec<String>>,
    enums: HashMap<String, Type>,
    traits: HashMap<String, TraitDecl>,
    trait_impls: HashSet<(String, String)>,
    impl_methods: HashMap<(String, String), ImplMethodEntry>,
    fn_sigs: HashMap<String, FnSig>,
    scopes: Vec<HashMap<String, (Type, bool)>>, // (ty, is_mut)
    expr_types: HashMap<(usize, usize, usize), Type>,
    imported_std: HashSet<String>,
    c_headers: Vec<String>,
    mono_instances: HashMap<(String, Vec<Type>), MonoSpec>,
    current_ret_type: Option<Type>,
    current_type_bounds: HashMap<String, Vec<String>>,
    in_pure_fn: bool,
    in_async_fn: bool,
    pub diagnostics: Vec<Diagnostic>,
}

impl TypeChecker {
    pub fn new(mode: BuildMode, sandbox: SandboxMode) -> Self {
        Self::with_base_dir(mode, sandbox, PathBuf::from("."))
    }

    pub fn with_base_dir(mode: BuildMode, sandbox: SandboxMode, base_dir: PathBuf) -> Self {
        Self {
            mode,
            sandbox,
            base_dir,
            type_aliases: HashMap::new(),
            generic_structs: HashMap::new(),
            struct_defaults: HashMap::new(),
            struct_required_fields: HashMap::new(),
            enums: HashMap::new(),
            traits: HashMap::new(),
            trait_impls: HashSet::new(),
            impl_methods: HashMap::new(),
            fn_sigs: HashMap::new(),
            scopes: vec![HashMap::new()],
            expr_types: HashMap::new(),
            imported_std: HashSet::new(),
            c_headers: Vec::new(),
            mono_instances: HashMap::new(),
            current_ret_type: None,
            current_type_bounds: HashMap::new(),
            in_pure_fn: false,
            in_async_fn: false,
            diagnostics: Vec::new(),
        }
    }

    fn resolve_ty(&self, te: &TypeExpr) -> Result<Type, String> {
        resolve_type_expr_with_generics(te, &self.type_aliases, &self.generic_structs)
    }

    fn resolve_ty_with_params(&self, te: &TypeExpr, tparams: &[String]) -> Result<Type, String> {
        if tparams.is_empty() {
            return self.resolve_ty(te);
        }
        let mut ext = self.type_aliases.clone();
        for tp in tparams {
            ext.insert(tp.clone(), Type::TypeParam(tp.clone()));
        }
        resolve_type_expr_with_generics(te, &ext, &self.generic_structs)
    }

    fn key(sp: Span) -> (usize, usize, usize) {
        (sp.file_id, sp.start, sp.end)
    }

    fn record(&mut self, sp: Span, ty: Type) -> Type {
        self.expr_types.insert(Self::key(sp), ty.clone());
        ty
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define(&mut self, name: String, ty: Type, is_mut: bool) {
        if let Some(sc) = self.scopes.last_mut() {
            sc.insert(name, (ty, is_mut));
        }
    }

    fn lookup(&self, name: &str) -> Option<(Type, bool)> {
        for sc in self.scopes.iter().rev() {
            if let Some(v) = sc.get(name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn register_builtins(&mut self) {
        // Core print / assert / panic / math / std modules
        let builtins: Vec<(&str, Vec<(&str, Type)>, Type, bool)> = vec![
            ("print", vec![("val", Type::Unknown)], Type::Void, false),
            ("println", vec![("val", Type::Unknown)], Type::Void, false),
            ("eprintln", vec![("val", Type::Unknown)], Type::Void, false),
            ("assert", vec![("cond", Type::Bool)], Type::Void, true),
            (
                "assertEq",
                vec![("a", Type::Unknown), ("b", Type::Unknown)],
                Type::Void,
                true,
            ),
            ("panic", vec![("msg", Type::Str)], Type::Never, false),
            ("len", vec![("x", Type::Unknown)], Type::Int, true),
            ("toString", vec![("x", Type::Unknown)], Type::Str, true),
            ("parseInt", vec![("s", Type::Str)], Type::Result(Box::new(Type::Int), Box::new(Type::Str)), true),
            ("parseFloat", vec![("s", Type::Str)], Type::Result(Box::new(Type::Float), Box::new(Type::Str)), true),
            ("abs", vec![("x", Type::Int)], Type::Int, true),
            ("min", vec![("a", Type::Int), ("b", Type::Int)], Type::Int, true),
            ("max", vec![("a", Type::Int), ("b", Type::Int)], Type::Int, true),
            ("clamp", vec![("v", Type::Float), ("min", Type::Float), ("max", Type::Float)], Type::Float, true),
            ("sleepMs", vec![("ms", Type::Int)], Type::Void, false),
            ("nowMs", vec![], Type::Int, false),
            ("envGet", vec![("key", Type::Str)], Type::Option(Box::new(Type::Str)), false),
            ("args", vec![], Type::Array(Box::new(Type::Str)), false),
            ("channel", vec![], Type::Channel(Box::new(Type::Int)), false),
            ("mutex", vec![("val", Type::Unknown)], Type::Mutex(Box::new(Type::Unknown)), false),
        ];

        for (name, ps, ret, is_pure) in builtins {
            self.fn_sigs.insert(
                name.into(),
                FnSig {
                    name: name.into(),
                    type_params: Vec::new(),
                    type_bounds: Vec::new(),
                    params: ps
                        .into_iter()
                        .map(|(n, t)| (n.into(), t, false, false, false))
                        .collect(),
                    ret,
                    is_pure,
                    is_async: false,
                    is_extern_c: false,
                    c_name: None,
                },
            );
        }
    }

    pub fn check_program(mut self, prog: &Program) -> CheckOutput {
        self.register_builtins();

        // Pass 0: Imports & sandbox verification
        for item in &prog.items {
            if let Item::Import(imp) = item {
                match &imp.kind {
                    ImportKind::CHeader { header, .. } => {
                        if self.sandbox != SandboxMode::Full {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0701",
                                    format!("沙盒模式禁止引入原生 C 头文件 `{}`", header),
                                    imp.span,
                                )
                                .with_explanation("在 `--sandbox=pure` 或 `--sandbox=readonly` 沙盒模式下，禁止直接调用未受控的原生 C 外部代码。"),
                            );
                        }
                        // Zero-glue C header auto-import: automatically parse C function prototypes!
                        let hdr_path = self.base_dir.join(header.trim_matches(|c| c == '<' || c == '>'));
                        for proto in parse_c_header_protos(&hdr_path) {
                            let sig = FnSig {
                                name: proto.name.clone(),
                                type_params: Vec::new(),
                                type_bounds: Vec::new(),
                                params: proto
                                    .params
                                    .iter()
                                    .map(|(n, t)| (n.clone(), t.clone(), false, false, false))
                                    .collect(),
                                ret: proto.ret.clone(),
                                is_pure: false,
                                is_async: false,
                                is_extern_c: true,
                                c_name: Some(proto.name.clone()),
                            };
                            self.define(
                                proto.name.clone(),
                                Type::Fn {
                                    params: proto.params.into_iter().map(|(_, t)| t).collect(),
                                    ret: Box::new(proto.ret),
                                    is_async: false,
                                    is_pure: false,
                                },
                                false,
                            );
                            self.fn_sigs.insert(proto.name, sig);
                        }
                        self.c_headers.push(header.clone());
                    }
                    ImportKind::Named { names, source } => {
                        if source == "std" || source.starts_with("std:") {
                            for (nm, alias) in names {
                                let bound = alias.as_ref().unwrap_or(nm).clone();
                                self.imported_std.insert(nm.clone());
                                self.define(bound, Type::Unknown, false);
                                self.check_sandbox_module(nm, imp.span);
                            }
                        }
                    }
                    ImportKind::Default { alias, source } => {
                        if let Some(mod_name) = source.strip_prefix("std:") {
                            self.imported_std.insert(mod_name.into());
                            self.define(alias.clone(), Type::Unknown, false);
                            self.check_sandbox_module(mod_name, imp.span);
                        } else {
                            self.define(alias.clone(), Type::Unknown, false);
                        }
                    }
                }
            }
        }

        // Pass 1: Structs, Enums, Type Aliases (two iterations to resolve forward/composed aliases like `A & B`)
        for _ in 0..2 {
            for item in &prog.items {
                match item {
                    Item::Struct(s) => {
                        let mut fields = BTreeMap::new();
                        let mut defaults = HashMap::new();
                        let mut required = Vec::new();
                        for f in &s.fields {
                            let ft = self
                                .resolve_ty_with_params(&f.ty, &s.type_params)
                                .unwrap_or(Type::Unknown);
                            fields.insert(f.name.clone(), ft);
                            if let Some(def) = &f.default {
                                defaults.insert(f.name.clone(), def.clone());
                            } else {
                                required.push(f.name.clone());
                            }
                        }
                        if !s.type_params.is_empty() {
                            self.generic_structs
                                .insert(s.name.clone(), (s.type_params.clone(), fields.clone()));
                        }
                        self.struct_defaults.insert(s.name.clone(), defaults);
                        self.struct_required_fields.insert(s.name.clone(), required);
                        self.type_aliases.insert(s.name.clone(), Type::Object(fields));
                    }
                    Item::Enum(e) => {
                        let mut variants = Vec::new();
                        for v in &e.variants {
                            let mut vfields = Vec::new();
                            for (fnm, fty) in &v.fields {
                                let rt = self.resolve_ty(fty).unwrap_or(Type::Unknown);
                                vfields.push((fnm.clone(), rt));
                            }
                            variants.push((v.name.clone(), vfields));
                        }
                        let ety = Type::Enum {
                            name: e.name.clone(),
                            variants,
                        };
                        self.type_aliases.insert(e.name.clone(), ety.clone());
                        self.enums.insert(e.name.clone(), ety);
                    }
                    Item::TypeAlias(ta) => {
                        if let Ok(rt) = self.resolve_ty(&ta.ty) {
                            self.type_aliases.insert(ta.name.clone(), rt);
                        }
                    }
                    _ => {}
                }
            }
        }
        // Final strict validation pass on TypeAliases
        for item in &prog.items {
            if let Item::TypeAlias(ta) = item {
                if let Err(msg) = self.resolve_ty(&ta.ty) {
                    self.diagnostics
                        .push(Diagnostic::error("E0301", msg, ta.span));
                }
            }
        }

        // Pass 2: Function & Extern C Signatures
        for item in &prog.items {
            match item {
                Item::Function(f) => {
                    let mut params = Vec::new();
                    for p in &f.params {
                        let pt = match &p.ty {
                            Some(te) => match self.resolve_ty_with_params(te, &f.type_params) {
                                Ok(t) => t,
                                Err(e) => {
                                    self.diagnostics.push(Diagnostic::error("E0301", e, te.span()));
                                    Type::Unknown
                                }
                            },
                            None => Type::Unknown,
                        };
                        params.push((p.name.clone(), pt, p.is_mut, p.is_move, p.default.is_some()));
                    }
                    let ret = match &f.ret_type {
                        Some(te) => match self.resolve_ty_with_params(te, &f.type_params) {
                            Ok(t) => t,
                            Err(e) => {
                                self.diagnostics.push(Diagnostic::error("E0301", e, te.span()));
                                Type::Unknown
                            }
                        },
                        None => Type::Void,
                    };
                    let sig = FnSig {
                        name: f.name.clone(),
                        type_params: f.type_params.clone(),
                        type_bounds: f.type_bounds.clone(),
                        params,
                        ret: ret.clone(),
                        is_pure: f.is_pure,
                        is_async: f.is_async,
                        is_extern_c: false,
                        c_name: None,
                    };
                    let fn_ty = Type::Fn {
                        params: sig.params.iter().map(|p| p.1.clone()).collect(),
                        ret: Box::new(ret),
                        is_async: f.is_async,
                        is_pure: f.is_pure,
                    };
                    self.define(f.name.clone(), fn_ty, false);
                    self.fn_sigs.insert(f.name.clone(), sig);
                }
                Item::ExternCFn(ext) => {
                    if self.sandbox != SandboxMode::Full {
                        self.diagnostics.push(Diagnostic::error(
                            "E0701",
                            format!("沙盒模式禁止声明 `extern c fn {}`", ext.name),
                            ext.span,
                        ));
                    }
                    let mut params = Vec::new();
                    for p in &ext.params {
                        let pt = p
                            .ty
                            .as_ref()
                            .and_then(|te| self.resolve_ty(te).ok())
                            .unwrap_or(Type::Int);
                        params.push((p.name.clone(), pt, p.is_mut, p.is_move, false));
                    }
                    let ret = ext
                        .ret_type
                        .as_ref()
                        .and_then(|te| self.resolve_ty(te).ok())
                        .unwrap_or(Type::Void);
                    let sig = FnSig {
                        name: ext.name.clone(),
                        type_params: Vec::new(),
                        type_bounds: Vec::new(),
                        params,
                        ret: ret.clone(),
                        is_pure: false,
                        is_async: false,
                        is_extern_c: true,
                        c_name: Some(ext.c_name.clone()),
                    };
                    self.define(
                        ext.name.clone(),
                        Type::Fn {
                            params: sig.params.iter().map(|p| p.1.clone()).collect(),
                            ret: Box::new(ret),
                            is_async: false,
                            is_pure: false,
                        },
                        false,
                    );
                    self.fn_sigs.insert(ext.name.clone(), sig);
                }
                _ => {}
            }
        }

        // Pass 2.5: Register Traits & Impls (including default trait methods and completeness verification)
        for item in &prog.items {
            if let Item::Trait(tr) = item {
                self.traits.insert(tr.name.clone(), tr.clone());
            }
        }
        for item in &prog.items {
            if let Item::Impl(im) = item {
                let target_te = TypeExpr::Named {
                    name: im.target_type.clone(),
                    args: Vec::new(),
                    span: im.span,
                };
                let target_ty = match self.resolve_ty(&target_te) {
                    Ok(t) => t,
                    Err(e) => {
                        self.diagnostics.push(Diagnostic::error("E0301", e, im.span));
                        continue;
                    }
                };
                let target_key = target_ty.c_mangle();
                let mut implemented_names: HashSet<String> = HashSet::new();

                for m in &im.methods {
                    implemented_names.insert(m.name.clone());
                    let mut params = Vec::new();
                    for p in &m.params {
                        let pt = if p.name == "self" && p.ty.is_none() {
                            target_ty.clone()
                        } else {
                            p.ty.as_ref()
                                .and_then(|te| self.resolve_ty(te).ok())
                                .unwrap_or(Type::Unknown)
                        };
                        params.push((p.name.clone(), pt, p.is_mut, p.is_move, p.default.is_some()));
                    }
                    let ret = m
                        .ret_type
                        .as_ref()
                        .and_then(|te| self.resolve_ty(te).ok())
                        .unwrap_or(Type::Void);
                    let c_fn_name = format!("zk_impl_{}_{}", target_key, m.name);
                    let sig = FnSig {
                        name: m.name.clone(),
                        type_params: m.type_params.clone(),
                        type_bounds: m.type_bounds.clone(),
                        params,
                        ret,
                        is_pure: m.is_pure,
                        is_async: m.is_async,
                        is_extern_c: false,
                        c_name: Some(c_fn_name.clone()),
                    };
                    self.impl_methods.insert(
                        (target_key.clone(), m.name.clone()),
                        ImplMethodEntry {
                            c_fn_name,
                            target_ty: target_ty.clone(),
                            sig,
                            decl: m.clone(),
                        },
                    );
                }

                if let Some(tr_name) = &im.trait_name {
                    if let Some(tr) = self.traits.get(tr_name).cloned() {
                        self.trait_impls.insert((target_key.clone(), tr_name.clone()));
                        for tm in &tr.methods {
                            if !implemented_names.contains(&tm.name) {
                                if let Some(def_body) = &tm.default_body {
                                    // Synthesize default trait method onto target_type!
                                    let synth_decl = FnDecl {
                                        exported: false,
                                        attrs: Vec::new(),
                                        is_pure: tm.is_pure,
                                        is_async: false,
                                        is_comptime: false,
                                        name: tm.name.clone(),
                                        type_params: Vec::new(),
                                        type_bounds: Vec::new(),
                                        params: tm.params.clone(),
                                        ret_type: tm.ret_type.clone(),
                                        requires: Vec::new(),
                                        ensures: Vec::new(),
                                        body: def_body.clone(),
                                        span: tm.span,
                                    };
                                    let mut params = Vec::new();
                                    for p in &tm.params {
                                        let pt = if p.name == "self" && p.ty.is_none() {
                                            target_ty.clone()
                                        } else {
                                            p.ty.as_ref()
                                                .and_then(|te| self.resolve_ty(te).ok())
                                                .unwrap_or(Type::Unknown)
                                        };
                                        params.push((p.name.clone(), pt, p.is_mut, p.is_move, p.default.is_some()));
                                    }
                                    let ret = tm
                                        .ret_type
                                        .as_ref()
                                        .and_then(|te| self.resolve_ty(te).ok())
                                        .unwrap_or(Type::Void);
                                    let c_fn_name = format!("zk_impl_{}_{}", target_key, tm.name);
                                    let sig = FnSig {
                                        name: tm.name.clone(),
                                        type_params: Vec::new(),
                                        type_bounds: Vec::new(),
                                        params,
                                        ret,
                                        is_pure: tm.is_pure,
                                        is_async: false,
                                        is_extern_c: false,
                                        c_name: Some(c_fn_name.clone()),
                                    };
                                    self.impl_methods.insert(
                                        (target_key.clone(), tm.name.clone()),
                                        ImplMethodEntry {
                                            c_fn_name,
                                            target_ty: target_ty.clone(),
                                            sig,
                                            decl: synth_decl,
                                        },
                                    );
                                } else {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0313",
                                            format!(
                                                "`impl {} for {}` 缺少必须实现的方法 `{}`",
                                                tr_name, im.target_type, tm.name
                                            ),
                                            im.span,
                                        )
                                        .with_explanation(format!(
                                            "Trait `{}` 声明了未提供默认实现的方法 `{}`，所有实现该 Trait 的类型都必须给出具体实现。",
                                            tr_name, tm.name
                                        ))
                                        .with_suggestion(format!(
                                            "在 `impl {} for {}` 代码块中补全 `fn {}(self, ...)` 实现。",
                                            tr_name, im.target_type, tm.name
                                        )),
                                    );
                                }
                            }
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E0301",
                            format!("未定义的 Trait `{}`", tr_name),
                            im.span,
                        ));
                    }
                }
            }
        }

        // Pass 3: Top-level consts
        for item in &prog.items {
            if let Item::Const(c) = item {
                let expected = c.ty.as_ref().and_then(|te| self.resolve_ty(te).ok());
                let inferred = self.check_expr(&c.value, expected.as_ref());
                let final_ty = expected.unwrap_or(inferred);
                self.define(c.name.clone(), final_ty, c.is_mut);
            }
        }

        // Pass 4: Function bodies, Impl methods & Tests
        for item in &prog.items {
            match item {
                Item::Function(f) => self.check_fn(f),
                Item::Test(t) => {
                    self.push_scope();
                    self.current_ret_type = Some(Type::Void);
                    self.in_pure_fn = false;
                    self.in_async_fn = true;
                    self.check_block(&t.body, None);
                    self.pop_scope();
                }
                _ => {}
            }
        }
        let all_impls: Vec<ImplMethodEntry> = self.impl_methods.values().cloned().collect();
        for entry in all_impls {
            self.check_fn_with_sig(&entry.decl, &entry.sig);
        }

        CheckOutput {
            expr_types: self.expr_types,
            type_aliases: self.type_aliases,
            generic_structs: self.generic_structs,
            struct_defaults: self.struct_defaults,
            fn_sigs: self.fn_sigs,
            enums: self.enums,
            imported_std: self.imported_std,
            c_headers: self.c_headers,
            mono_instances: self.mono_instances,
            impl_methods: self.impl_methods,
            trait_impls: self.trait_impls,
            diagnostics: self.diagnostics,
        }
    }

    fn check_sandbox_module(&mut self, mod_name: &str, span: Span) {
        if self.sandbox == SandboxMode::Pure
            && matches!(mod_name, "fs" | "http" | "sqlite" | "js" | "process" | "net")
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0701",
                    format!("纯计算沙盒 `--sandbox=pure` 禁止导入外部 I/O 模块 `{}`", mod_name),
                    span,
                )
                .with_explanation("纯计算沙盒模式仅允许无副作用的纯算法、JSON/YAML/正则/加解密与数学计算。")
                .with_suggestion("若确需只读文件访问请使用 `--sandbox=readonly`，或去掉 `--sandbox` 选项。"),
            );
        }
    }

    fn check_fn(&mut self, f: &FnDecl) {
        let sig = self.fn_sigs.get(&f.name).cloned().unwrap();
        self.check_fn_with_sig(f, &sig);
    }

    fn check_fn_with_sig(&mut self, f: &FnDecl, sig: &FnSig) {
        self.push_scope();
        for (nm, ty, is_mut, _, _) in &sig.params {
            self.define(nm.clone(), ty.clone(), *is_mut);
        }
        let prev_ret = self.current_ret_type.replace(sig.ret.clone());
        let prev_pure = self.in_pure_fn;
        let prev_async = self.in_async_fn;
        let prev_bounds = std::mem::take(&mut self.current_type_bounds);
        for (tp, bs) in &sig.type_bounds {
            self.current_type_bounds.insert(tp.clone(), bs.clone());
        }
        self.in_pure_fn = f.is_pure;
        self.in_async_fn = f.is_async;

        // Check `requires` contracts
        for req in &f.requires {
            let rt = self.check_expr(req, Some(&Type::Bool));
            if !rt.is_assignable_to(&Type::Bool) {
                self.diagnostics.push(Diagnostic::error(
                    "E0302",
                    format!("前置契约 `requires` 必须返回 `bool`，实际为 `{}`", rt),
                    req.span,
                ));
            }
        }

        let body_ty = self.check_block(&f.body, Some(&sig.ret));
        if f.ret_type.is_some()
            && sig.ret != Type::Void
            && body_ty != Type::Never
            && body_ty != Type::Void
            && !body_ty.is_assignable_to(&sig.ret)
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0303",
                    format!(
                        "函数 `{}` 返回类型不匹配：声明返回 `{}`，实际表达式类型为 `{}`",
                        f.name, sig.ret, body_ty
                    ),
                    f.body.span,
                )
                .with_explanation("zk 是强类型语言，不会在函数返回时做隐式类型转换。"),
            );
        }

        // Check `ensures` contracts (bind `result` to return type)
        if !f.ensures.is_empty() {
            let result_inner = match &sig.ret {
                Type::Result(ok, _) => (**ok).clone(),
                other => other.clone(),
            };
            self.define("result".into(), result_inner, false);
            for ens in &f.ensures {
                let et = self.check_expr(ens, Some(&Type::Bool));
                if !et.is_assignable_to(&Type::Bool) {
                    self.diagnostics.push(Diagnostic::error(
                        "E0302",
                        format!("后置契约 `ensures` 必须返回 `bool`，实际为 `{}`", et),
                        ens.span,
                    ));
                }
            }
        }

        self.in_pure_fn = prev_pure;
        self.in_async_fn = prev_async;
        self.current_ret_type = prev_ret;
        self.current_type_bounds = prev_bounds;
        self.pop_scope();
    }

    fn check_block(&mut self, block: &Block, expected: Option<&Type>) -> Type {
        self.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        let ty = if let Some(tail) = &block.tail {
            self.check_expr(tail, expected)
        } else {
            Type::Void
        };
        self.pop_scope();
        ty
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::VarDecl {
                is_mut,
                pattern,
                ty,
                value,
                span,
                ..
            } => {
                let expected = ty.as_ref().and_then(|te| match self.resolve_ty(te) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        self.diagnostics.push(Diagnostic::error("E0301", e, te.span()));
                        None
                    }
                });
                let val_ty = self.check_expr(value, expected.as_ref());
                if let Some(exp) = &expected {
                    if !val_ty.is_assignable_to(exp) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0303",
                                format!("类型不匹配：无法将 `{}` 赋值给声明为 `{}` 的变量", val_ty, exp),
                                value.span,
                            )
                            .with_explanation("zk 采用强类型系统，请显式转换或调整类型声明。"),
                        );
                    }
                }
                let bind_ty = expected.unwrap_or_else(|| {
                    if *is_mut {
                        val_ty.widen()
                    } else {
                        val_ty.widen()
                    }
                });

                // Check unhandled Result in non-draft modes only on bare expression statements (below);
                // here the Result is stored in a variable so it's fine!
                match pattern {
                    BindingPattern::Ident(nm, _) => {
                        self.define(nm.clone(), bind_ty, *is_mut);
                    }
                    BindingPattern::Object(fields, _) => {
                        if let Type::Object(map) = &bind_ty {
                            for (f, alias) in fields {
                                let ft = map.get(f).cloned().unwrap_or_else(|| {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E0304",
                                        format!("对象解构失败：类型 `{}` 上不存在字段 `{}`", bind_ty, f),
                                        *span,
                                    ));
                                    Type::Unknown
                                });
                                self.define(alias.clone().unwrap_or_else(|| f.clone()), ft, *is_mut);
                            }
                        } else {
                            for (f, alias) in fields {
                                self.define(
                                    alias.clone().unwrap_or_else(|| f.clone()),
                                    Type::Unknown,
                                    *is_mut,
                                );
                            }
                        }
                    }
                    BindingPattern::Array(names, _) => {
                        let elem_ty = match &bind_ty {
                            Type::Array(inner) => (**inner).clone(),
                            _ => Type::Unknown,
                        };
                        for nm in names {
                            if nm != "_" {
                                self.define(nm.clone(), elem_ty.clone(), *is_mut);
                            }
                        }
                    }
                    BindingPattern::Tuple(names, _) => {
                        for (i, nm) in names.iter().enumerate() {
                            if nm != "_" {
                                let t = match &bind_ty {
                                    Type::Tuple(ts) => ts.get(i).cloned().unwrap_or(Type::Unknown),
                                    Type::Array(inner) => (**inner).clone(),
                                    _ => Type::Unknown,
                                };
                                self.define(nm.clone(), t, *is_mut);
                            }
                        }
                    }
                }
            }
            Stmt::Assign {
                target, op, value, span,
            } => {
                let lt = self.check_expr(target, None);
                let rt = self.check_expr(value, Some(&lt));
                if !matches!(op, AssignOp::NullCoalesceAssign) && !rt.is_assignable_to(&lt) {
                    self.diagnostics.push(Diagnostic::error(
                        "E0303",
                        format!("赋值类型不匹配：目标类型为 `{}`，右侧值为 `{}`", lt, rt),
                        *span,
                    ));
                }
            }
            Stmt::Expr(e) => {
                let ty = self.check_expr(e, None);
                // Enforce explicit error handling for Result unless `--draft` mode!
                if matches!(ty, Type::Result(_, _)) && self.mode != BuildMode::Draft {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0308",
                            format!("未处理的错误结果 `{}`", ty),
                            e.span,
                        )
                        .with_explanation("zk 要求显式处理所有可能失败的 `Result` 返回值，避免错误被静默吞掉。")
                        .with_suggestion("在表达式后加 `?` 向上传播错误，或使用 `catch` 提供兜底值。")
                        .with_suggestion("如果是快速写草稿原型，可加上 `--draft` 开关自动兜底。")
                        .with_fix("添加 `?` 传播错误", Span::new(e.span.file_id, e.span.end, e.span.end), "?"),
                    );
                }
            }
            Stmt::Return(Some(e), span) => {
                let expected = self.current_ret_type.clone();
                let rt = self.check_expr(e, expected.as_ref());
                if let Some(exp) = &expected {
                    if *exp != Type::Void && !rt.is_assignable_to(exp) {
                        self.diagnostics.push(Diagnostic::error(
                            "E0303",
                            format!("`return` 类型不匹配：函数声明返回 `{}`，此处返回 `{}`", exp, rt),
                            *span,
                        ));
                    }
                }
            }
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::While { cond, body, .. } => {
                let ct = self.check_expr(cond, Some(&Type::Bool));
                if !ct.is_assignable_to(&Type::Bool) {
                    self.diagnostics.push(Diagnostic::error(
                        "E0302",
                        format!("`while` 条件必须是 `bool`，实际为 `{}`", ct),
                        cond.span,
                    ));
                }
                self.check_block(body, None);
            }
            Stmt::Loop { body, .. } => {
                self.check_block(body, None);
            }
            Stmt::ForIn {
                var, iter, body, ..
            } => {
                let it = self.check_expr(iter, None);
                let elem_ty = match it {
                    Type::Array(inner) => *inner,
                    Type::Str => Type::Str,
                    _ => Type::Int,
                };
                self.push_scope();
                self.define(var.clone(), elem_ty, false);
                self.check_block(body, None);
                self.pop_scope();
            }
            Stmt::Defer { expr, .. } => {
                self.check_expr(expr, None);
            }
            Stmt::ComptimeBlock(_) => {}
        }
    }

    fn check_expr(&mut self, expr: &Expr, expected: Option<&Type>) -> Type {
        let sp = expr.span;
        let ty = match &expr.kind {
            ExprKind::Int(n) => {
                if let Some(Type::Float) = expected {
                    Type::Float
                } else if matches!(expected, Some(Type::Union(alts)) if alts.iter().any(|a| matches!(a, Type::LiteralInt(_)))) {
                    Type::LiteralInt(*n)
                } else {
                    Type::Int
                }
            }
            ExprKind::Float(_) => Type::Float,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Null => Type::Null,
            ExprKind::String(s) => {
                if matches!(expected, Some(Type::LiteralStr(_)))
                    || matches!(expected, Some(Type::Union(alts)) if alts.iter().any(|a| matches!(a, Type::LiteralStr(_))))
                {
                    Type::LiteralStr(s.clone())
                } else {
                    Type::Str
                }
            }
            ExprKind::Template(parts) => {
                for p in parts {
                    if let TemplateExprPart::Expr { expr: e, .. } = p {
                        self.check_expr(e, None);
                    }
                }
                Type::Str
            }
            ExprKind::TaggedTemplate { tag, parts } => {
                for p in parts {
                    if let TemplateExprPart::Expr { expr: e, .. } = p {
                        self.check_expr(e, None);
                    }
                }
                match tag.as_str() {
                    "sql" => Type::SqlQuery,
                    "re" => Type::Regex,
                    "json" => Type::JsonVal,
                    _ => Type::Str,
                }
            }
            ExprKind::Ident(nm) => {
                if nm == "None" {
                    if let Some(Type::Option(inner)) = expected {
                        return self.record(sp, Type::Option(inner.clone()));
                    }
                    return self.record(sp, Type::Null);
                }
                if let Some((t, _)) = self.lookup(nm) {
                    t
                } else if let Some(ety) = self.enums.get(nm) {
                    ety.clone()
                } else if matches!(
                    nm.as_str(),
                    "fs" | "path" | "json" | "yaml" | "regex" | "crypto" | "http" | "sqlite" | "math" | "time" | "js" | "sync" | "test" | "io" | "env"
                ) {
                    self.check_sandbox_module(nm, sp);
                    Type::Unknown
                } else {
                    self.diagnostics.push(
                        Diagnostic::error("E0305", format!("未定义的变量或函数 `{}`", nm), sp)
                            .with_explanation("在当前作用域及其外层作用域中均未找到该名称的定义。"),
                    );
                    Type::Unknown
                }
            }
            ExprKind::Placeholder => Type::Unknown,
            ExprKind::Unary { op, expr: inner } => {
                let it = self.check_expr(inner, expected);
                match op {
                    UnaryOp::Neg => {
                        if matches!(it, Type::Int | Type::Float | Type::Unknown) {
                            it
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E0306",
                                format!("一元负号 `-` 不能应用于类型 `{}`", it),
                                sp,
                            ));
                            Type::Int
                        }
                    }
                    UnaryOp::Not => {
                        if !it.is_assignable_to(&Type::Bool) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0306",
                                format!("逻辑非 `!` 需要 `bool`，实际为 `{}`", it),
                                sp,
                            ));
                        }
                        Type::Bool
                    }
                }
            }
            ExprKind::Binary { op, left, right } => {
                if *op == BinaryOp::ParPipe {
                    let lt = self.check_expr(left, None);
                    let elem_ty = match &lt {
                        Type::Array(inner) => (**inner).clone(),
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "E0306",
                                format!("并行管道 `||>` 左侧必须是数组，实际为 `{}`", lt),
                                left.span,
                            ));
                            Type::Unknown
                        }
                    };
                    if !elem_ty.is_sendable() {
                        self.diagnostics.push(Diagnostic::error(
                            "E0501",
                            format!("类型 `{}` 不满足多线程安全转移要求，禁止进入并行管道 `||>`", elem_ty),
                            left.span,
                        ));
                    }
                    let exp_fn = Type::Fn {
                        params: vec![elem_ty.clone()],
                        ret: Box::new(Type::Unknown),
                        is_async: false,
                        is_pure: true,
                    };
                    let rt = self.check_expr(right, Some(&exp_fn));
                    let out_elem = match rt {
                        Type::Fn { ret, .. } => *ret,
                        _ => elem_ty,
                    };
                    return self.record(sp, Type::Array(Box::new(out_elem)));
                }

                let lt = self.check_expr(left, None);
                let rt = self.check_expr(right, if matches!(lt, Type::Float) { Some(&Type::Float) } else { None });
                match op {
                    BinaryOp::Add => {
                        if lt == Type::Str && rt == Type::Str {
                            Type::Str
                        } else if lt == Type::Float || rt == Type::Float {
                            Type::Float
                        } else if lt == Type::Int && rt == Type::Int {
                            Type::Int
                        } else if lt == Type::Unknown || rt == Type::Unknown {
                            if lt == Type::Unknown { rt } else { lt }
                        } else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0306",
                                    format!("禁止隐式混合相加 `{}` + `{}`", lt, rt),
                                    sp,
                                )
                                .with_explanation("与 JS 不同，zk 禁止字符串与数字隐式拼接，以避免隐蔽 Bug。")
                                .with_suggestion("请使用模板字符串 `` `${a}${b}` `` 或显式调用 `toString(...)`。"),
                            );
                            Type::Unknown
                        }
                    }
                    BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                        if lt == Type::Float || rt == Type::Float {
                            Type::Float
                        } else {
                            Type::Int
                        }
                    }
                    BinaryOp::Eq | BinaryOp::Neq | BinaryOp::Lt | BinaryOp::Lte | BinaryOp::Gt | BinaryOp::Gte => {
                        Type::Bool
                    }
                    BinaryOp::And | BinaryOp::Or => Type::Bool,
                    BinaryOp::NullCoalesce => match lt {
                        Type::Option(inner) => *inner,
                        Type::Result(ok, _) => *ok,
                        _ => rt,
                    },
                    BinaryOp::Range | BinaryOp::RangeInc => Type::Array(Box::new(Type::Int)),
                    _ => Type::Unknown,
                }
            }
            ExprKind::IsType { expr: inner, target } => {
                self.check_expr(inner, None);
                if let Err(e) = self.resolve_ty(target) {
                    // Allow `x is Ok` / `x is Err` / `x is Some` / `x is None`
                    if !matches!(target, TypeExpr::Named { name, .. } if matches!(name.as_str(), "Ok" | "Err" | "Some" | "None")) {
                        self.diagnostics.push(Diagnostic::error("E0301", e, target.span()));
                    }
                }
                Type::Bool
            }
            ExprKind::Call { callee, type_args, args } => self.check_call(callee, type_args, args, expected, sp),
            ExprKind::MethodCall {
                receiver,
                method,
                type_args,
                args,
                optional,
            } => self.check_method_call(receiver, method, type_args, args, *optional, expected, sp),
            ExprKind::FieldAccess {
                object,
                field,
                optional,
            } => {
                let ot = self.check_expr(object, None);
                // Enum unit variant `Role.Admin`
                if let Type::Enum { variants, .. } = &ot {
                    if variants.iter().any(|(vn, _)| vn == field) {
                        return self.record(sp, ot);
                    }
                }
                let inner_ot = if *optional {
                    match ot {
                        Type::Option(i) => *i,
                        other => other,
                    }
                } else {
                    ot
                };
                let res = match &inner_ot {
                    Type::Object(fields) => {
                        if let Some(ft) = fields.get(field) {
                            ft.clone()
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E0304",
                                format!("类型 `{}` 不存在字段 `{}`", inner_ot, field),
                                sp,
                            ));
                            Type::Unknown
                        }
                    }
                    Type::Array(_) | Type::Str | Type::Map(_, _) if field == "len" || field == "length" => {
                        Type::Int
                    }
                    Type::Tuple(ts) => {
                        if let Ok(idx) = field.parse::<usize>() {
                            ts.get(idx).cloned().unwrap_or(Type::Unknown)
                        } else {
                            Type::Unknown
                        }
                    }
                    Type::HttpReq => match field.as_str() {
                        "method" | "path" | "body" | "query" => Type::Str,
                        _ => Type::Unknown,
                    },
                    Type::HttpResp => match field.as_str() {
                        "status" => Type::Int,
                        "body" | "content_type" => Type::Str,
                        _ => Type::Unknown,
                    },
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            "E0304",
                            format!("无法在类型 `{}` 上访问字段 `.{}`", other, field),
                            sp,
                        ));
                        Type::Unknown
                    }
                };
                if *optional {
                    Type::Option(Box::new(res))
                } else {
                    res
                }
            }
            ExprKind::Index { object, index } => {
                let ot = self.check_expr(object, None);
                let _it = self.check_expr(index, None);
                match ot {
                    Type::Array(inner) => *inner,
                    Type::Map(_, v) => *v,
                    Type::Str => Type::Str,
                    Type::JsonVal => Type::JsonVal,
                    _ => Type::Unknown,
                }
            }
            ExprKind::Slice {
                object, start, end, ..
            } => {
                let ot = self.check_expr(object, None);
                if let Some(s) = start {
                    self.check_expr(s, Some(&Type::Int));
                }
                if let Some(e) = end {
                    self.check_expr(e, Some(&Type::Int));
                }
                ot
            }
            ExprKind::Array(elems) => {
                let exp_elem = match expected {
                    Some(Type::Array(inner)) => Some((**inner).clone()),
                    _ => None,
                };
                let mut elem_ty: Option<Type> = exp_elem.clone();
                for el in elems {
                    match el {
                        ArrayElem::Single(e) => {
                            let t = self.check_expr(e, exp_elem.as_ref());
                            if elem_ty.is_none() {
                                elem_ty = Some(t.widen());
                            }
                        }
                        ArrayElem::Spread(e) => {
                            let t = self.check_expr(e, expected);
                            if let Type::Array(inner) = t {
                                if elem_ty.is_none() {
                                    elem_ty = Some(*inner);
                                }
                            }
                        }
                    }
                }
                Type::Array(Box::new(elem_ty.unwrap_or(Type::Unknown)))
            }
            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    Type::Void
                } else {
                    let ts: Vec<Type> = elems.iter().map(|e| self.check_expr(e, None)).collect();
                    Type::Tuple(ts)
                }
            }
            ExprKind::ListComp {
                elem,
                var,
                iter,
                cond,
            } => {
                let it = self.check_expr(iter, None);
                let item_ty = match it {
                    Type::Array(inner) => *inner,
                    _ => Type::Int,
                };
                self.push_scope();
                self.define(var.clone(), item_ty, false);
                if let Some(c) = cond {
                    self.check_expr(c, Some(&Type::Bool));
                }
                let et = self.check_expr(elem, None);
                self.pop_scope();
                Type::Array(Box::new(et))
            }
            ExprKind::Map(entries) => {
                let mut kt = Type::Str;
                let mut vt = Type::Unknown;
                for (k, v) in entries {
                    kt = self.check_expr(k, None).widen();
                    let cur_v = self.check_expr(v, None).widen();
                    if vt == Type::Unknown {
                        vt = cur_v;
                    }
                }
                Type::Map(Box::new(kt), Box::new(vt))
            }
            ExprKind::Object { type_name, fields } => {
                let expected_obj = type_name
                    .as_ref()
                    .and_then(|tn| self.type_aliases.get(tn).cloned())
                    .or_else(|| expected.cloned());
                let expected_fields = match &expected_obj {
                    Some(Type::Object(m)) => Some(m.clone()),
                    _ => None,
                };
                let mut map = BTreeMap::new();
                let mut has_spread = false;
                for f in fields {
                    match f {
                        ObjectFieldInit::Spread { expr: se, .. } => {
                            has_spread = true;
                            let st = self.check_expr(se, None);
                            if let Type::Object(sm) = st {
                                for (k, v) in sm {
                                    map.insert(k, v);
                                }
                            }
                        }
                        ObjectFieldInit::Field { name, value, .. } => {
                            let exp_f = expected_fields.as_ref().and_then(|m| m.get(name));
                            let vt = self.check_expr(value, exp_f);
                            let final_vt = exp_f
                                .filter(|ef| !ef.has_type_params() && vt.is_assignable_to(ef))
                                .cloned()
                                .unwrap_or_else(|| vt.widen());
                            map.insert(name.clone(), final_vt);
                        }
                    }
                }
                // Fill struct default fields & validate missing required fields for named struct literals!
                if let Some(tn) = type_name {
                    if let Some(defs) = self.struct_defaults.get(tn).cloned() {
                        for (dk, dv) in defs {
                            if !map.contains_key(&dk) {
                                let dty = self.check_expr(&dv, None).widen();
                                map.insert(dk, dty);
                            }
                        }
                    }
                    if !has_spread {
                        if let Some(req) = self.struct_required_fields.get(tn).cloned() {
                            let missing: Vec<String> = req
                                .into_iter()
                                .filter(|k| !map.contains_key(k))
                                .collect();
                            if !missing.is_empty() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0312",
                                        format!("构造结构体 `{}` 缺少必填字段：{}", tn, missing.join(", ")),
                                        sp,
                                    )
                                    .with_explanation("具名结构体所有未提供默认值的字段在构造时都必须显式初始化。")
                                    .with_suggestion(format!("补齐缺失字段 `{}`，或在 `struct {}` 定义中为其设置默认值。", missing.join(", "), tn)),
                                );
                            }
                        }
                    }
                }
                Type::Object(map)
            }
            ExprKind::WithUpdate { base, updates, .. } => {
                let bt = self.check_expr(base, expected);
                for u in updates {
                    // Deep nested field path validation!
                    let mut cur_ty = bt.clone();
                    let mut valid_path = true;
                    for seg in &u.path {
                        match cur_ty {
                            Type::Object(ref m) => {
                                if let Some(ft) = m.get(seg) {
                                    cur_ty = ft.clone();
                                } else {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0304",
                                            format!("`with` 不可变更新失败：路径 `{}` 中不存在字段 `{}`", u.path.join("."), seg),
                                            u.span,
                                        ),
                                    );
                                    valid_path = false;
                                    break;
                                }
                            }
                            Type::Unknown => {
                                cur_ty = Type::Unknown;
                                break;
                            }
                            ref other => {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0304",
                                    format!("`with` 路径无法在非对象类型 `{}` 上访问字段 `.{}`", other, seg),
                                    u.span,
                                ));
                                valid_path = false;
                                break;
                            }
                        }
                    }
                    let exp_field = if valid_path && cur_ty != Type::Unknown {
                        Some(&cur_ty)
                    } else {
                        None
                    };
                    let vt = self.check_expr(&u.value, exp_field);
                    if let Some(ef) = exp_field {
                        if !vt.is_assignable_to(ef) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0303",
                                format!(
                                    "`with` 更新字段 `{}` 类型不匹配：预期 `{}`，实际为 `{}`",
                                    u.path.join("."),
                                    ef,
                                    vt
                                ),
                                u.value.span,
                            ));
                        }
                    }
                }
                bt
            }
            ExprKind::Block(b) => self.check_block(b, expected),
            ExprKind::If {
                cond,
                let_binding,
                then_branch,
                else_branch,
            } => {
                if let Some(bind_name) = let_binding {
                    let ct = self.check_expr(cond, None);
                    let unwrapped = match ct {
                        Type::Option(inner) => *inner,
                        Type::Result(ok, _) => *ok,
                        other => other,
                    };
                    self.push_scope();
                    self.define(bind_name.clone(), unwrapped, false);
                    let tt = self.check_block(then_branch, expected);
                    self.pop_scope();
                    let et = else_branch
                        .as_ref()
                        .map(|eb| self.check_expr(eb, expected))
                        .unwrap_or(Type::Void);
                    if else_branch.is_some() {
                        if tt == et { tt } else { Type::make_union(vec![tt, et]) }
                    } else {
                        Type::Void
                    }
                } else {
                    let ct = self.check_expr(cond, Some(&Type::Bool));
                    if !ct.is_assignable_to(&Type::Bool) {
                        self.diagnostics.push(Diagnostic::error(
                            "E0302",
                            format!("`if` 条件必须为 `bool`，实际为 `{}`", ct),
                            cond.span,
                        ));
                    }

                    // Control-flow type narrowing for `if (x is TargetType)`!
                    let narrow = if let ExprKind::IsType { expr: inner, target } = &cond.kind {
                        if let ExprKind::Ident(var_name) = &inner.kind {
                            self.resolve_ty(target)
                                .ok()
                                .map(|tt| (var_name.clone(), tt))
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    self.push_scope();
                    if let Some((ref vn, ref target_ty)) = narrow {
                        if let Some((orig, is_mut)) = self.lookup(vn) {
                            let narrowed = orig.narrow_positive(target_ty);
                            self.define(vn.clone(), narrowed, is_mut);
                        }
                    }
                    let tt = self.check_block(then_branch, expected);
                    self.pop_scope();

                    // If then-branch always returns (`if (x is A) { return ... }`), narrow remainder in current scope!
                    let then_always_returns = block_always_returns(then_branch);
                    if then_always_returns {
                        if let Some((ref vn, ref target_ty)) = narrow {
                            if let Some((orig, is_mut)) = self.lookup(vn) {
                                let rem = orig.narrow_negative(target_ty);
                                self.define(vn.clone(), rem, is_mut);
                            }
                        }
                    }

                    if let Some(eb) = else_branch {
                        self.push_scope();
                        if let Some((ref vn, ref target_ty)) = narrow {
                            if let Some((orig, is_mut)) = self.lookup(vn) {
                                let rem = orig.narrow_negative(target_ty);
                                self.define(vn.clone(), rem, is_mut);
                            }
                        }
                        let et = self.check_expr(eb, expected);
                        self.pop_scope();
                        if tt == et {
                            tt
                        } else if tt == Type::Never {
                            et
                        } else if et == Type::Never {
                            tt
                        } else {
                            Type::make_union(vec![tt, et])
                        }
                    } else {
                        Type::Void
                    }
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                let st = self.check_expr(scrutinee, None);
                let mut result_ty: Option<Type> = None;
                let mut has_wildcard = false;
                let mut covered_variants: HashSet<String> = HashSet::new();
                let mut covered_literals: HashSet<String> = HashSet::new();

                for arm in arms {
                    self.push_scope();
                    self.bind_pattern(&arm.pattern, &st, &mut has_wildcard, &mut covered_variants, &mut covered_literals, arm.guard.is_some());
                    if let Some(g) = &arm.guard {
                        self.check_expr(g, Some(&Type::Bool));
                    }
                    let bt = self.check_expr(&arm.body, expected);
                    self.pop_scope();
                    if result_ty.is_none() {
                        result_ty = Some(bt);
                    }
                }

                // Exhaustiveness checking for Enums, Result, Option, LiteralStr unions!
                if !has_wildcard {
                    match &st {
                        Type::Enum { name, variants } => {
                            let missing: Vec<&str> = variants
                                .iter()
                                .map(|(vn, _)| vn.as_str())
                                .filter(|vn| !covered_variants.contains(*vn))
                                .collect();
                            if !missing.is_empty() {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0309",
                                        format!(
                                            "`match` 未穷尽枚举 `{}` 的所有分支，遗漏：{}",
                                            name,
                                            missing.join(", ")
                                        ),
                                        sp,
                                    )
                                    .with_explanation("zk 的 `match` 表达式要求覆盖所有可能值，防止运行时漏分支。")
                                    .with_suggestion("补齐遗漏的枚举变体，或在末尾添加 `_ => ...` 兜底分支。"),
                                );
                            }
                        }
                        Type::Result(_, _) => {
                            if !(covered_variants.contains("Ok") && covered_variants.contains("Err")) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0309",
                                    "`match` 必须同时覆盖 `Result` 的 `Ok` 和 `Err` 分支（或提供 `_` 兜底）",
                                    sp,
                                ));
                            }
                        }
                        Type::Union(alts)
                            if alts.iter().all(|a| matches!(a, Type::LiteralStr(_))) =>
                        {
                            let missing: Vec<String> = alts
                                .iter()
                                .filter_map(|a| match a {
                                    Type::LiteralStr(s) if !covered_literals.contains(s) => {
                                        Some(format!("\"{}\"", s))
                                    }
                                    _ => None,
                                })
                                .collect();
                            if !missing.is_empty() {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0309",
                                    format!(
                                        "`match` 未穷尽字面量联合类型的所有取值，遗漏：{}",
                                        missing.join(", ")
                                    ),
                                    sp,
                                ));
                            }
                        }
                        _ => {}
                    }
                }

                result_ty.unwrap_or(Type::Void)
            }
            ExprKind::Lambda {
                is_async,
                params,
                body,
            } => {
                let exp_params = match expected {
                    Some(Type::Fn { params: ep, .. }) => Some(ep.clone()),
                    _ => None,
                };
                let exp_ret = match expected {
                    Some(Type::Fn { ret, .. }) => Some((**ret).clone()),
                    _ => None,
                };
                self.push_scope();
                let mut ptypes = Vec::new();
                for (i, p) in params.iter().enumerate() {
                    let pt = p
                        .ty
                        .as_ref()
                        .and_then(|te| self.resolve_ty(te).ok())
                        .or_else(|| exp_params.as_ref().and_then(|v| v.get(i).cloned()))
                        .unwrap_or(Type::Int);
                    self.define(p.name.clone(), pt.clone(), p.is_mut);
                    ptypes.push(pt);
                }
                let prev_ret = std::mem::replace(&mut self.current_ret_type, exp_ret.clone());
                let rt = self.check_expr(body, exp_ret.as_ref());
                self.current_ret_type = prev_ret;
                self.pop_scope();
                Type::Fn {
                    params: ptypes,
                    ret: Box::new(rt),
                    is_async: *is_async,
                    is_pure: false,
                }
            }
            ExprKind::Try(inner) => {
                let it = self.check_expr(inner, None);
                match it {
                    Type::Result(ok, err) => {
                        if let Some(cur_ret) = &self.current_ret_type {
                            if !matches!(cur_ret, Type::Result(_, _)) && self.mode != BuildMode::Draft {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0307",
                                        format!("当前函数返回 `{}`，不能使用 `?` 传播错误 `{}`", cur_ret, err),
                                        sp,
                                    )
                                    .with_explanation("`?` 运算符只能在返回 `T ! E`（Result）的函数中使用。")
                                    .with_suggestion("将函数返回类型改为 `... ! string`，或改用 `catch` 就地处理错误。"),
                                );
                            }
                        }
                        *ok
                    }
                    Type::Option(inner) => *inner,
                    other => other,
                }
            }
            ExprKind::Catch {
                expr: inner,
                err_var,
                handler,
            } => {
                let it = self.check_expr(inner, None);
                let (ok_ty, err_ty) = match it {
                    Type::Result(ok, err) => (*ok, *err),
                    Type::Option(ok) => (*ok, Type::Str),
                    other => (other, Type::Str),
                };
                self.push_scope();
                if let Some(ev) = err_var {
                    self.define(ev.clone(), err_ty, false);
                }
                let _ht = self.check_expr(handler, Some(&ok_ty));
                self.pop_scope();
                ok_ty
            }
            ExprKind::OrReturn {
                expr: inner,
                return_expr,
            } => {
                let it = self.check_expr(inner, None);
                let exp_ret = self.current_ret_type.clone();
                self.check_expr(return_expr, exp_ret.as_ref());
                match it {
                    Type::Result(ok, _) | Type::Option(ok) => *ok,
                    other => other,
                }
            }
            ExprKind::Await(inner) => {
                // Support `await [taskA, taskB]` structured concurrency tuple/array!
                if let ExprKind::Array(elems) = &inner.kind {
                    let mut out_types = Vec::new();
                    for el in elems {
                        if let ArrayElem::Single(e) = el {
                            let et = self.check_expr(e, None);
                            let un = match et {
                                Type::Task(i) => *i,
                                other => other,
                            };
                            out_types.push(un);
                        }
                    }
                    return self.record(sp, Type::Tuple(out_types));
                }
                let it = self.check_expr(inner, expected);
                match it {
                    Type::Task(inner) => *inner,
                    other => other,
                }
            }
            ExprKind::Spawn(inner) => {
                let it = self.check_expr(inner, None);
                Type::Task(Box::new(it))
            }
            ExprKind::Move(inner) | ExprKind::Comptime(inner) | ExprKind::AutoClone(inner) => {
                self.check_expr(inner, expected)
            }
        };
        self.record(sp, ty)
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        type_args: &[TypeExpr],
        args: &[CallArg],
        expected: Option<&Type>,
        sp: Span,
    ) -> Type {
        // Special constructors: Ok(v), Err(e), Some(v)
        if let ExprKind::Ident(nm) = &callee.kind {
            if nm == "Ok" {
                let exp_ok = match expected {
                    Some(Type::Result(ok, _)) => Some((**ok).clone()),
                    _ => None,
                };
                let exp_err = match expected {
                    Some(Type::Result(_, err)) => (**err).clone(),
                    _ => match &self.current_ret_type {
                        Some(Type::Result(_, err)) => (**err).clone(),
                        _ => Type::Str,
                    },
                };
                let vt = args
                    .first()
                    .map(|a| self.check_expr(&a.value, exp_ok.as_ref()))
                    .unwrap_or(Type::Void);
                return Type::Result(Box::new(vt), Box::new(exp_err));
            }
            if nm == "Err" {
                let exp_ok = match expected {
                    Some(Type::Result(ok, _)) => (**ok).clone(),
                    _ => match &self.current_ret_type {
                        Some(Type::Result(ok, _)) => (**ok).clone(),
                        _ => Type::Unknown,
                    },
                };
                let et = args
                    .first()
                    .map(|a| self.check_expr(&a.value, None))
                    .unwrap_or(Type::Str);
                return Type::Result(Box::new(exp_ok), Box::new(et));
            }
            if nm == "Some" {
                let vt = args
                    .first()
                    .map(|a| self.check_expr(&a.value, None))
                    .unwrap_or(Type::Unknown);
                return Type::Option(Box::new(vt));
            }

            // Look up registered function signature
            if let Some(sig) = self.fn_sigs.get(nm).cloned() {
                if self.in_pure_fn && !sig.is_pure && !matches!(nm.as_str(), "Ok" | "Err" | "Some") {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0310",
                            format!("纯函数 `pure fn` 内禁止调用非纯函数 `{}`", nm),
                            sp,
                        )
                        .with_explanation("`pure fn` 保证无副作用，可在编译期与多线程并行管道中安全执行。"),
                    );
                }

                // Seed explicit generic type arguments if provided (`fnName<i64, string>(...)`)
                let mut type_subst: HashMap<String, Type> = HashMap::new();
                for (tp, arg_te) in sig.type_params.iter().zip(type_args.iter()) {
                    if let Ok(rt) = self.resolve_ty(arg_te) {
                        type_subst.insert(tp.clone(), rt);
                    }
                }

                let mut concrete_arg_types = Vec::new();
                let mut needs_mono = !sig.type_params.is_empty();
                for (i, arg) in args.iter().enumerate() {
                    let param_info = if let Some(anm) = &arg.name {
                        sig.params.iter().find(|p| &p.0 == anm)
                    } else {
                        sig.params.get(i)
                    };
                    let exp_pt = param_info.map(|p| p.1.substitute(&type_subst));
                    let at = self.check_expr(&arg.value, exp_pt.as_ref().filter(|t| !t.has_type_params()));
                    if let Some(raw_p) = param_info {
                        if raw_p.1.has_type_params() {
                            raw_p.1.unify_generic(&at, &mut type_subst);
                        }
                        let substituted_p = raw_p.1.substitute(&type_subst);
                        if !at.is_assignable_to(&substituted_p) {
                            self.diagnostics.push(Diagnostic::error(
                                "E0303",
                                format!(
                                    "调用 `{}` 的参数类型不匹配：预期 `{}`，实际传入 `{}`",
                                    nm, substituted_p, at
                                ),
                                arg.span,
                            ));
                        } else if matches!(substituted_p, Type::Object(_)) && at != substituted_p {
                            needs_mono = true;
                        }
                    }
                    concrete_arg_types.push(at.widen());
                }

                // Verify generic trait bounds (`fn show<T: Printable>(x: T)`)
                for (tp, req_traits) in &sig.type_bounds {
                    if let Some(concrete) = type_subst.get(tp) {
                        let ck = concrete.c_mangle();
                        for tr_name in req_traits {
                            if !self.trait_impls.contains(&(ck.clone(), tr_name.clone())) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0314",
                                        format!(
                                            "调用 `{}` 不满足泛型约束：类型 `{}` 未实现 Trait `{}`",
                                            nm, concrete, tr_name
                                        ),
                                        sp,
                                    )
                                    .with_explanation(format!(
                                        "泛型参数 `{}` 要求实现 Trait `{}`，但传入的具体类型 `{}` 尚未编写 `impl {} for ...`。",
                                        tp, tr_name, concrete, tr_name
                                    ))
                                    .with_suggestion(format!(
                                        "为该类型添加 `impl {} for ... {{ ... }}` 实现。",
                                        tr_name
                                    )),
                                );
                            }
                        }
                    }
                }

                let resolved_ret = sig.ret.substitute(&type_subst);
                if needs_mono && !sig.is_extern_c {
                    let key = (nm.clone(), concrete_arg_types.clone());
                    let next_idx = self.mono_instances.len();
                    self.mono_instances.entry(key).or_insert_with(|| MonoSpec {
                        mangled: format!("{}__m{}", nm, next_idx),
                        ret_type: resolved_ret.clone(),
                        type_subst: type_subst.clone(),
                    });
                }

                if nm == "mutex" {
                    let inner = concrete_arg_types.first().cloned().unwrap_or(Type::Int);
                    return Type::Mutex(Box::new(inner));
                }
                return resolved_ret;
            }
        }

        // Enum variant constructor `Role.Member(3)`
        if let ExprKind::FieldAccess { object, field, .. } = &callee.kind {
            if let ExprKind::Ident(ename) = &object.kind {
                if let Some(ref ety @ Type::Enum { ref variants, .. }) = self.enums.get(ename).cloned() {
                    if let Some((_, vfields)) = variants.iter().find(|(vn, _)| vn == field) {
                        for (i, arg) in args.iter().enumerate() {
                            let exp_t = vfields.get(i).map(|(_, t)| t);
                            self.check_expr(&arg.value, exp_t);
                        }
                        return ety.clone();
                    }
                }
            }
        }

        // Indirect call on a function variable / closure
        let ct = self.check_expr(callee, None);
        for a in args {
            self.check_expr(&a.value, None);
        }
        match ct {
            Type::Fn { ret, .. } => *ret,
            _ => Type::Unknown,
        }
    }

    fn check_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        type_args: &[TypeExpr],
        args: &[CallArg],
        optional: bool,
        expected: Option<&Type>,
        sp: Span,
    ) -> Type {
        // Stdlib module calls: `fs.read(...)`, `json.parse(...)`, `http.server(...)`, `sqlite.open(...)`, etc.
        if let ExprKind::Ident(mod_name) = &receiver.kind {
            if let Some(ret) = self.check_stdlib_call(mod_name, method, type_args, args, sp) {
                return ret;
            }
            // Enum variant constructor `Role.Member(3)` parsed as MethodCall!
            if let Some(ref ety @ Type::Enum { ref variants, .. }) = self.enums.get(mod_name).cloned() {
                if let Some((_, vfields)) = variants.iter().find(|(vn, _)| vn == method) {
                    for (i, a) in args.iter().enumerate() {
                        let exp = vfields.get(i).map(|(_, t)| t);
                        self.check_expr(&a.value, exp);
                    }
                    return ety.clone();
                }
            }
        }

        let rec_ty_raw = self.check_expr(receiver, None);
        let rec_ty = if optional {
            match rec_ty_raw {
                Type::Option(inner) => *inner,
                other => other,
            }
        } else {
            rec_ty_raw
        };

        let mut res = match (&rec_ty, method) {
            // Array functional pipeline methods (candidates for zero-cost Loop Fusion!)
            (Type::Array(elem), "filter") => {
                let pred_ty = Type::Fn {
                    params: vec![(**elem).clone()],
                    ret: Box::new(Type::Bool),
                    is_async: false,
                    is_pure: false,
                };
                for a in args {
                    self.check_expr(&a.value, Some(&pred_ty));
                }
                Type::Array(elem.clone())
            }
            (Type::Array(elem), "map") => {
                let fn_ty = Type::Fn {
                    params: vec![(**elem).clone()],
                    ret: Box::new(Type::Unknown),
                    is_async: false,
                    is_pure: false,
                };
                let out_elem = args
                    .first()
                    .map(|a| match self.check_expr(&a.value, Some(&fn_ty)) {
                        Type::Fn { ret, .. } => *ret,
                        _ => (**elem).clone(),
                    })
                    .unwrap_or_else(|| (**elem).clone());
                Type::Array(Box::new(out_elem))
            }
            (Type::Array(elem), "take" | "skip") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Int));
                }
                Type::Array(elem.clone())
            }
            (Type::Array(elem), "sum") => {
                if matches!(**elem, Type::Float) {
                    Type::Float
                } else {
                    Type::Int
                }
            }
            (Type::Array(elem), "reduce" | "fold") => {
                let init_ty = args
                    .first()
                    .map(|a| self.check_expr(&a.value, None))
                    .unwrap_or_else(|| (**elem).clone());
                if let Some(farg) = args.get(1) {
                    let fn_ty = Type::Fn {
                        params: vec![init_ty.clone(), (**elem).clone()],
                        ret: Box::new(init_ty.clone()),
                        is_async: false,
                        is_pure: false,
                    };
                    self.check_expr(&farg.value, Some(&fn_ty));
                }
                init_ty
            }
            (Type::Array(_), "join") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Str
            }
            (Type::Array(elem), "push") => {
                for a in args {
                    self.check_expr(&a.value, Some(elem));
                }
                Type::Void
            }
            (Type::Array(_), "contains") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Bool
            }
            (Type::Array(elem), "any" | "all") => {
                let pred_ty = Type::Fn {
                    params: vec![(**elem).clone()],
                    ret: Box::new(Type::Bool),
                    is_async: false,
                    is_pure: false,
                };
                for a in args {
                    self.check_expr(&a.value, Some(&pred_ty));
                }
                Type::Bool
            }
            (Type::Array(elem), "count") => {
                let pred_ty = Type::Fn {
                    params: vec![(**elem).clone()],
                    ret: Box::new(Type::Bool),
                    is_async: false,
                    is_pure: false,
                };
                for a in args {
                    self.check_expr(&a.value, Some(&pred_ty));
                }
                Type::Int
            }
            (Type::Array(elem), "find") => {
                let pred_ty = Type::Fn {
                    params: vec![(**elem).clone()],
                    ret: Box::new(Type::Bool),
                    is_async: false,
                    is_pure: false,
                };
                for a in args {
                    self.check_expr(&a.value, Some(&pred_ty));
                }
                Type::Option(elem.clone())
            }
            (Type::Array(elem), "flatMap") => {
                let fn_ty = Type::Fn {
                    params: vec![(**elem).clone()],
                    ret: Box::new(Type::Unknown),
                    is_async: false,
                    is_pure: false,
                };
                let out_elem = args
                    .first()
                    .map(|a| match self.check_expr(&a.value, Some(&fn_ty)) {
                        Type::Fn { ret, .. } => match *ret {
                            Type::Array(inner) => *inner,
                            other => other,
                        },
                        _ => (**elem).clone(),
                    })
                    .unwrap_or_else(|| (**elem).clone());
                Type::Array(Box::new(out_elem))
            }
            (Type::Array(elem), "zip") => {
                let other_elem = args
                    .first()
                    .map(|a| match self.check_expr(&a.value, None) {
                        Type::Array(inner) => *inner,
                        other => other,
                    })
                    .unwrap_or(Type::Unknown);
                Type::Array(Box::new(Type::Tuple(vec![(**elem).clone(), other_elem])))
            }
            (Type::Array(elem), "first" | "last") => Type::Option(elem.clone()),
            (Type::Array(elem), "reverse" | "sort" | "unique" | "collect" | "clone") => {
                Type::Array(elem.clone())
            }
            (Type::Array(_), "len") => Type::Int,

            // String methods
            (Type::Str, "toUpper" | "toLower" | "trim" | "replace" | "clone" | "urlDecode" | "htmlEscape") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Str
            }
            (Type::Str, "indexOf") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Int
            }
            (Type::Str, "split") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Array(Box::new(Type::Str))
            }
            (Type::Str, "contains" | "startsWith" | "endsWith") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Bool
            }
            (Type::Str, "parse") => {
                let target = type_args
                    .first()
                    .and_then(|t| self.resolve_ty(t).ok())
                    .unwrap_or(Type::Int);
                Type::Result(Box::new(target), Box::new(Type::Str))
            }
            (Type::Str, "len") => Type::Int,

            // Map methods
            (Type::Map(_, v), "get") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Option(v.clone())
            }
            (Type::Map(k, v), "set") => {
                if let Some(a0) = args.first() {
                    self.check_expr(&a0.value, Some(k));
                }
                if let Some(a1) = args.get(1) {
                    self.check_expr(&a1.value, Some(v));
                }
                Type::Void
            }
            (Type::Map(_, _), "has" | "contains" | "remove" | "delete") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Bool
            }
            (Type::Map(_, _), "keys") => Type::Array(Box::new(Type::Str)),
            (Type::Map(_, _), "len") => Type::Int,

            // Channel & Mutex
            (Type::Channel(inner), "send") => {
                for a in args {
                    self.check_expr(&a.value, Some(inner));
                }
                Type::Void
            }
            (Type::Channel(inner), "recv") => (**inner).clone(),
            (Type::Mutex(inner), "get") => (**inner).clone(),
            (Type::Mutex(inner), "set") => {
                for a in args {
                    self.check_expr(&a.value, Some(inner));
                }
                Type::Void
            }
            (Type::Mutex(inner), "update") => {
                let fn_ty = Type::Fn {
                    params: vec![(**inner).clone()],
                    ret: inner.clone(),
                    is_async: false,
                    is_pure: false,
                };
                for a in args {
                    self.check_expr(&a.value, Some(&fn_ty));
                }
                (**inner).clone()
            }

            // SQLite Db methods
            (Type::SqlDb, "exec") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Result(Box::new(Type::Int), Box::new(Type::Str))
            }
            (Type::SqlDb, "query" | "queryJson") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Result(Box::new(Type::Str), Box::new(Type::Str))
            }
            (Type::SqlDb, "queryOne") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Result(Box::new(Type::Str), Box::new(Type::Str))
            }
            (Type::SqlDb, "close") => Type::Void,

            // Regex methods
            (Type::Regex, "isMatch" | "test") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Bool
            }
            (Type::Regex, "find" | "replace" | "replaceAll") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Str
            }
            (Type::Regex, "findAll") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Array(Box::new(Type::Str))
            }

            // JSON methods
            (Type::JsonVal, "getStr" | "getRaw" | "stringify") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Str
            }
            (Type::JsonVal, "getInt") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Int
            }
            (Type::JsonVal, "getBool" | "has") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Bool
            }
            (Type::JsonVal, "getVal") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::JsonVal
            }
            (Type::JsonVal, "len") => Type::Int,
            (Type::JsonVal, "at") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Int));
                }
                Type::JsonVal
            }

            // HTTP Server, Request & Response methods
            (Type::HttpServer, "get" | "post" | "put" | "delete" | "patch" | "options" | "route") => {
                for a in args {
                    let h_ty = Type::Fn {
                        params: vec![Type::HttpReq],
                        ret: Box::new(Type::HttpResp),
                        is_async: false,
                        is_pure: false,
                    };
                    self.check_expr(&a.value, Some(&h_ty));
                }
                Type::Void
            }
            (Type::HttpServer, "ws") => {
                for a in args {
                    let ws_ty = Type::Fn {
                        params: vec![Type::Str],
                        ret: Box::new(Type::Str),
                        is_async: false,
                        is_pure: false,
                    };
                    self.check_expr(&a.value, Some(&ws_ty));
                }
                Type::Void
            }
            (Type::HttpServer, "wsBroadcast") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Int
            }
            (Type::HttpServer, "listen" | "serveOnce" | "startBackground" | "stop") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::Result(Box::new(Type::Void), Box::new(Type::Str))
            }
            (Type::HttpServer, "port") => Type::Int,
            (Type::HttpReq, "param" | "header" | "queryParam" | "cookie") => {
                for a in args {
                    self.check_expr(&a.value, Some(&Type::Str));
                }
                Type::Str
            }
            (Type::HttpResp, "withHeader" | "withCookie") => {
                for a in args {
                    self.check_expr(&a.value, None);
                }
                Type::HttpResp
            }

            // Option & Result ergonomic helper methods
            (Type::Option(_), "isSome" | "isNone") => Type::Bool,
            (Type::Option(inner), "unwrapOr") => {
                for a in args {
                    self.check_expr(&a.value, Some(inner));
                }
                (**inner).clone()
            }
            (Type::Result(_, _), "isOk" | "isErr") => Type::Bool,
            (Type::Result(ok, _), "unwrapOr") => {
                for a in args {
                    self.check_expr(&a.value, Some(ok));
                }
                (**ok).clone()
            }

            // Universal `.clone()` / `.toString()`
            (_, "clone") => rec_ty.clone(),
            (_, "toString") => Type::Str,

            // Static `impl` / `trait` methods, generic trait-bound methods, then UFCS fallback!
            _ => {
                let rec_key = rec_ty.c_mangle();
                if let Some(entry) = self.impl_methods.get(&(rec_key, method.to_string())).cloned() {
                    for (i, a) in args.iter().enumerate() {
                        let exp_pt = entry.sig.params.get(i + 1).map(|p| &p.1);
                        let at = self.check_expr(&a.value, exp_pt);
                        if let Some(ep) = exp_pt {
                            if !at.is_assignable_to(ep) {
                                self.diagnostics.push(Diagnostic::error(
                                    "E0303",
                                    format!("调用 `.{}()` 参数类型不匹配：预期 `{}`，实际 `{}`", method, ep, at),
                                    a.span,
                                ));
                            }
                        }
                    }
                    entry.sig.ret
                } else if let Type::TypeParam(ref tp) = rec_ty {
                    // Check if `tp` has a trait bound declaring `method`!
                    let mut found_ret = None;
                    if let Some(bounds) = self.current_type_bounds.get(tp).cloned() {
                        for bname in bounds {
                            if let Some(tr) = self.traits.get(&bname).cloned() {
                                if let Some(tm) = tr.methods.iter().find(|m| m.name == method) {
                                    for a in args {
                                        self.check_expr(&a.value, None);
                                    }
                                    found_ret = Some(
                                        tm.ret_type
                                            .as_ref()
                                            .and_then(|te| self.resolve_ty(te).ok())
                                            .unwrap_or(Type::Void),
                                    );
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(rt) = found_ret {
                        rt
                    } else {
                        for a in args {
                            self.check_expr(&a.value, None);
                        }
                        self.diagnostics.push(Diagnostic::error(
                            "E0304",
                            format!("泛型参数 `{}` 的 Trait 约束中未声明方法 `{}`", tp, method),
                            sp,
                        ));
                        Type::Unknown
                    }
                } else if let Some(sig) = self.fn_sigs.get(method).cloned() {
                    let mut type_subst = HashMap::new();
                    let mut all_arg_types = vec![rec_ty.clone().widen()];
                    if let Some(p0) = sig.params.first() {
                        if p0.1.has_type_params() {
                            p0.1.unify_generic(&rec_ty, &mut type_subst);
                        }
                    }
                    for (i, a) in args.iter().enumerate() {
                        let exp_pt = sig.params.get(i + 1).map(|p| p.1.substitute(&type_subst));
                        let at = self.check_expr(&a.value, exp_pt.as_ref().filter(|t| !t.has_type_params()));
                        if let Some(raw_p) = sig.params.get(i + 1) {
                            if raw_p.1.has_type_params() {
                                raw_p.1.unify_generic(&at, &mut type_subst);
                            }
                        }
                        all_arg_types.push(at.widen());
                    }
                        // Verify generic trait bounds on UFCS calls
                    for (tp, req_traits) in &sig.type_bounds {
                        if let Some(concrete) = type_subst.get(tp) {
                            let ck = concrete.c_mangle();
                            for tr_name in req_traits {
                                if !self.trait_impls.contains(&(ck.clone(), tr_name.clone())) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0314",
                                            format!(
                                                "调用 `{}` 不满足泛型约束：类型 `{}` 未实现 Trait `{}`",
                                                method, concrete, tr_name
                                            ),
                                            sp,
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    let resolved_ret = sig.ret.substitute(&type_subst);
                    let needs_mono = !sig.type_params.is_empty()
                        || sig.params.first().map(|p0| {
                            matches!(p0.1, Type::Object(_)) && rec_ty != p0.1 && rec_ty.is_assignable_to(&p0.1)
                        }).unwrap_or(false);
                    if needs_mono && !sig.is_extern_c {
                        let key = (method.to_string(), all_arg_types);
                        let idx = self.mono_instances.len();
                        self.mono_instances.entry(key).or_insert_with(|| MonoSpec {
                            mangled: format!("{}__m{}", method, idx),
                            ret_type: resolved_ret.clone(),
                            type_subst,
                        });
                    }
                    resolved_ret
                } else {
                    for a in args {
                        self.check_expr(&a.value, None);
                    }
                    if rec_ty != Type::Unknown {
                        self.diagnostics.push(Diagnostic::error(
                            "E0304",
                            format!("类型 `{}` 没有方法 `{}`（也未找到同名 UFCS 函数）", rec_ty, method),
                            sp,
                        ));
                    }
                    expected.cloned().unwrap_or(Type::Unknown)
                }
            }
        };

        if optional {
            res = Type::Option(Box::new(res));
        }
        res
    }

    fn check_stdlib_call(
        &mut self,
        mod_name: &str,
        method: &str,
        _type_args: &[TypeExpr],
        args: &[CallArg],
        sp: Span,
    ) -> Option<Type> {
        let is_std = matches!(
            mod_name,
            "fs" | "path" | "json" | "yaml" | "regex" | "crypto" | "http" | "sqlite" | "math" | "time" | "js" | "sync" | "test" | "io" | "env"
        );
        if !is_std {
            return None;
        }

        if self.in_pure_fn && matches!(mod_name, "fs" | "http" | "sqlite" | "js" | "io" | "time" | "env") {
            self.diagnostics.push(Diagnostic::error(
                "E0310",
                format!("纯函数 `pure fn` 内禁止执行 I/O 调用 `{}.{}`", mod_name, method),
                sp,
            ));
        }

        if self.sandbox == SandboxMode::ReadOnly
            && ((mod_name == "fs" && matches!(method, "write" | "remove" | "mkdir"))
                || (mod_name == "http" && matches!(method, "server" | "post"))
                || mod_name == "js")
        {
            self.diagnostics.push(Diagnostic::error(
                "E0702",
                format!("只读沙盒 `--sandbox=readonly` 禁止写入/外部执行操作 `{}.{}`", mod_name, method),
                sp,
            ));
        }

        for a in args {
            self.check_expr(&a.value, None);
        }

        let ty = match (mod_name, method) {
            ("fs", "read") => Type::Result(Box::new(Type::Str), Box::new(Type::Str)),
            ("fs", "write" | "remove" | "mkdir") => {
                Type::Result(Box::new(Type::Void), Box::new(Type::Str))
            }
            ("fs", "exists") => Type::Bool,
            ("fs", "listDir") => Type::Array(Box::new(Type::Str)),
            ("path", "join" | "basename" | "dirname" | "ext") => Type::Str,
            ("json", "parse") => Type::Result(Box::new(Type::JsonVal), Box::new(Type::Str)),
            ("json", "stringify" | "getStr" | "escape") => Type::Str,
            ("json", "getInt") => Type::Int,
            ("yaml", "parse" | "stringify" | "get") => Type::Str,
            ("regex", "compile") => Type::Result(Box::new(Type::Regex), Box::new(Type::Str)),
            ("regex", "isMatch") => Type::Bool,
            ("regex", "find" | "replace" | "replaceAll") => Type::Str,
            ("regex", "findAll") => Type::Array(Box::new(Type::Str)),
            ("crypto", "sha256" | "hmacSha256" | "base64Encode" | "base64Decode" | "hexEncode" | "randomHex" | "uuid") => {
                Type::Str
            }
            ("sqlite", "open") => Type::Result(Box::new(Type::SqlDb), Box::new(Type::Str)),
            ("http", "server") => Type::HttpServer,
            ("http", "json" | "text" | "html" | "response" | "redirect") => Type::HttpResp,
            ("http", "get" | "post" | "put" | "delete" | "patch" | "request") => {
                Type::Result(Box::new(Type::HttpResp), Box::new(Type::Str))
            }
            ("http", "wsEchoTest" | "h3FrameEncode" | "urlDecode" | "htmlEscape") => Type::Str,
            ("math", "sqrt" | "sin" | "cos" | "pow" | "floor" | "ceil") => Type::Float,
            ("time", "nowMs" | "nowUs") => Type::Int,
            ("time", "nowIso" | "formatIso") => Type::Str,
            ("time", "sleepMs") => Type::Void,
            ("js", "eval" | "call") => Type::Result(Box::new(Type::Str), Box::new(Type::Str)),
            ("sync", "channel") => Type::Channel(Box::new(Type::Int)),
            ("sync", "mutex") => Type::Mutex(Box::new(Type::Int)),
            ("env", "get") => Type::Option(Box::new(Type::Str)),
            ("test", "assert" | "assertEq") => Type::Void,
            _ => Type::Unknown,
        };
        Some(ty)
    }

    fn bind_pattern(
        &mut self,
        pat: &Pattern,
        scrutinee: &Type,
        has_wildcard: &mut bool,
        covered_variants: &mut HashSet<String>,
        covered_literals: &mut HashSet<String>,
        has_guard: bool,
    ) {
        match pat {
            Pattern::Wildcard(_) => {
                if !has_guard {
                    *has_wildcard = true;
                }
            }
            Pattern::Ident(nm, _) => {
                self.define(nm.clone(), scrutinee.clone(), false);
                if !has_guard {
                    *has_wildcard = true;
                }
            }
            Pattern::String(s, _) => {
                if !has_guard {
                    covered_literals.insert(s.clone());
                }
            }
            Pattern::Or(ps, _) => {
                for p in ps {
                    self.bind_pattern(p, scrutinee, has_wildcard, covered_variants, covered_literals, has_guard);
                }
            }
            Pattern::IsType(te, _) => {
                if let Ok(tt) = self.resolve_ty(te) {
                    if let Type::LiteralStr(s) = tt {
                        covered_literals.insert(s);
                    }
                }
            }
            Pattern::Variant {
                variant, bindings, ..
            } => {
                if !has_guard {
                    covered_variants.insert(variant.clone());
                }
                match (scrutinee, variant.as_str()) {
                    (Type::Result(ok, _), "Ok") => {
                        if let Some(b) = bindings.first() {
                            self.bind_pattern(b, ok, &mut false, &mut HashSet::new(), &mut HashSet::new(), false);
                        }
                    }
                    (Type::Result(_, err), "Err") => {
                        if let Some(b) = bindings.first() {
                            self.bind_pattern(b, err, &mut false, &mut HashSet::new(), &mut HashSet::new(), false);
                        }
                    }
                    (Type::Option(inner), "Some") => {
                        if let Some(b) = bindings.first() {
                            self.bind_pattern(b, inner, &mut false, &mut HashSet::new(), &mut HashSet::new(), false);
                        }
                    }
                    (Type::Enum { variants, .. }, vn) => {
                        if let Some((_, vfields)) = variants.iter().find(|(n, _)| n == vn) {
                            for (b, (_, ft)) in bindings.iter().zip(vfields.iter()) {
                                self.bind_pattern(b, ft, &mut false, &mut HashSet::new(), &mut HashSet::new(), false);
                            }
                        }
                    }
                    _ => {
                        for b in bindings {
                            self.bind_pattern(b, &Type::Unknown, &mut false, &mut HashSet::new(), &mut HashSet::new(), false);
                        }
                    }
                }
            }
            Pattern::Struct { fields, .. } => {
                for (fname, fpat) in fields {
                    let ft = match scrutinee {
                        Type::Object(m) => m.get(fname).cloned().unwrap_or(Type::Unknown),
                        _ => Type::Unknown,
                    };
                    self.bind_pattern(fpat, &ft, &mut false, &mut HashSet::new(), &mut HashSet::new(), false);
                }
            }
            _ => {}
        }
    }
}

fn block_always_returns(block: &Block) -> bool {
    block
        .stmts
        .iter()
        .any(|s| matches!(s, Stmt::Return(_, _)))
}
