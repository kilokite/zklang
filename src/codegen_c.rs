use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ast::*;
use crate::checker::CheckOutput;
use crate::span::{SourceMap, Span};
use crate::types::{BuildMode, Type};

const RT_CORE: &str = include_str!("../runtime/zk_runtime.h");
const RT_CONC: &str = include_str!("../runtime/zk_concurrency.h");
const RT_JSON: &str = include_str!("../runtime/zk_std_json_yaml.h");
const RT_REGEX: &str = include_str!("../runtime/zk_std_regex.h");
const RT_CRYPTO: &str = include_str!("../runtime/zk_std_crypto.h");
const RT_SQLITE: &str = include_str!("../runtime/zk_std_sqlite.h");
const RT_HTTP: &str = include_str!("../runtime/zk_std_http.h");

pub struct CCodegen<'a> {
    info: &'a CheckOutput,
    sm: &'a SourceMap,
    mode: BuildMode,
    test_mode: bool,
    bench_iters: Option<u64>,
    type_defs: String,
    blob_defs: String,
    emitted_types: HashSet<String>,
    helper_fns: String,
    fn_decls: String,
    fn_defs: String,
    tmp_counter: usize,
    /// Variable C-name -> Type in active function scopes
    scopes: Vec<HashMap<String, (String, Type)>>,
    /// Active defer stack per lexical block (each entry is a pre-rendered C statement)
    defer_stacks: Vec<Vec<String>>,
    /// Current function's return type (for `?`, `return`, `ensures`)
    cur_ret_ty: Type,
    /// Current function's `ensures` clauses
    cur_ensures: Vec<Expr>,
    /// All user FnDecls indexed by name (for structural monomorphization & default params)
    user_fns: HashMap<String, FnDecl>,
    /// Named C helper functions already emitted for closures/tasks/parallel workers
    lambda_counter: usize,
    /// Active generic type parameter substitution map during monomorphization
    type_subst: HashMap<String, Type>,
}

impl<'a> CCodegen<'a> {
    pub fn new(info: &'a CheckOutput, sm: &'a SourceMap, mode: BuildMode, test_mode: bool) -> Self {
        Self::with_bench(info, sm, mode, test_mode, None)
    }

    pub fn with_bench(
        info: &'a CheckOutput,
        sm: &'a SourceMap,
        mode: BuildMode,
        test_mode: bool,
        bench_iters: Option<u64>,
    ) -> Self {
        Self {
            info,
            sm,
            mode,
            test_mode,
            bench_iters,
            type_defs: String::new(),
            blob_defs: String::new(),
            emitted_types: HashSet::new(),
            helper_fns: String::new(),
            fn_decls: String::new(),
            fn_defs: String::new(),
            tmp_counter: 0,
            scopes: vec![HashMap::new()],
            defer_stacks: Vec::new(),
            cur_ret_ty: Type::Void,
            cur_ensures: Vec::new(),
            user_fns: HashMap::new(),
            lambda_counter: 0,
            type_subst: HashMap::new(),
        }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        let id = self.tmp_counter;
        self.tmp_counter += 1;
        format!("_zk_{}_{}", prefix, id)
    }

    /// Emits a `zk_str_lit(...)` expression safely for strings of ANY length.
    /// Strings > 2048 bytes are materialized as static byte arrays (`unsigned char[]`)
    /// so MSVC C2026 (16 KB string literal limit) is never triggered by `embed(...)`.
    fn emit_str_lit(&mut self, s: &str) -> String {
        let bytes = s.as_bytes();
        if bytes.len() <= 2048 {
            return format!("zk_str_lit({}, {}LL)", c_str_lit(s), bytes.len());
        }
        let bname = self.fresh("blob");
        let mut def = String::with_capacity(bytes.len() * 4 + 64);
        def.push_str(&format!("static const unsigned char {}[{}] = {{\n", bname, bytes.len() + 1));
        for (i, b) in bytes.iter().enumerate() {
            if i % 24 == 0 {
                def.push_str("  ");
            }
            def.push_str(&format!("{},", b));
            if i % 24 == 23 {
                def.push('\n');
            }
        }
        def.push_str("0\n};\n");
        self.blob_defs.push_str(&def);
        format!("zk_str_lit((const char*){}, {}LL)", bname, bytes.len())
    }

    fn zk_loc(&self, sp: Span) -> (String, usize) {
        if let Some(f) = self.sm.get(sp.file_id) {
            let (line, _) = f.line_col(sp.start);
            let short = f
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&f.name)
                .to_string();
            (short, line)
        } else {
            ("unknown.zk".into(), 0)
        }
    }

    fn expr_ty(&self, sp: Span) -> Type {
        let raw = self
            .info
            .expr_types
            .get(&(sp.file_id, sp.start, sp.end))
            .cloned()
            .unwrap_or(Type::Unknown);
        raw.substitute(&self.type_subst)
    }

    fn resolve_ty(&self, te: &TypeExpr) -> Result<Type, String> {
        crate::types::resolve_type_expr_with_generics(
            te,
            &self.info.type_aliases,
            &self.info.generic_structs,
        )
        .map(|t| t.substitute(&self.type_subst))
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn bind_var(&mut self, zk_name: &str, c_name: String, ty: Type) {
        if let Some(sc) = self.scopes.last_mut() {
            sc.insert(zk_name.to_string(), (c_name, ty));
        }
    }

    fn lookup_var(&self, zk_name: &str) -> Option<(String, Type)> {
        for sc in self.scopes.iter().rev() {
            if let Some(v) = sc.get(zk_name) {
                return Some(v.clone());
            }
        }
        None
    }

    fn all_visible_vars(&self) -> Vec<(String, String, Type)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for sc in self.scopes.iter().rev() {
            for (zk, (cn, ty)) in sc {
                if seen.insert(zk.clone()) && !matches!(ty, Type::Void | Type::Unknown) {
                    out.push((zk.clone(), cn.clone(), ty.clone()));
                }
            }
        }
        out
    }

    pub fn generate(mut self, prog: &Program) -> String {
        // Index all user functions
        for item in &prog.items {
            if let Item::Function(f) = item {
                self.user_fns.insert(f.name.clone(), f.clone());
            }
        }

        // Pre-seed builtin runtime types already defined in headers
        for pre in [
            "arr_i64",
            "arr_f64",
            "arr_bool",
            "arr_str",
            "opt_i64",
            "opt_f64",
            "opt_bool",
            "opt_str",
            "res_i64_str",
            "res_f64_str",
            "res_bool_str",
            "res_str_str",
            "res_void_str",
            "res_json_str",
            "res_regex_str",
            "res_sqldb_str",
            "res_httpresp_str",
            "map_str_i64",
            "map_str_str",
            "map_str_f64",
        ] {
            self.emitted_types.insert(pre.into());
        }

        // Emit top-level global consts
        let mut globals_decls = String::new();
        let mut globals_init = String::new();
        for item in &prog.items {
            if let Item::Const(c) = item {
                let ty = self.expr_ty(c.value.span);
                let ty = if ty == Type::Unknown { Type::Int } else { ty };
                let cty = self.c_type(&ty);
                let cname = format!("zk_g_{}", c.name);
                globals_decls.push_str(&format!("static {} {};\n", cty, cname));
                self.bind_var(&c.name, cname.clone(), ty.clone());
                let mut pre = String::new();
                let val_expr = self.emit_expr(&c.value, &mut pre, Some(&ty));
                globals_init.push_str(&pre);
                globals_init.push_str(&format!("  {} = {};\n", cname, val_expr));
            }
        }

        // Emit all non-generic normal functions
        for item in &prog.items {
            if let Item::Function(f) = item {
                if f.name != "main" && f.type_params.is_empty() {
                    let sig = self.info.fn_sigs.get(&f.name).cloned().unwrap();
                    let param_types: Vec<Type> = sig.params.iter().map(|p| p.1.clone()).collect();
                    self.emit_user_fn(f, &format!("zk_fn_{}", f.name), &param_types, &sig.ret);
                }
            }
        }

        // Emit all static `impl` / `trait` methods!
        let impl_entries: Vec<crate::checker::ImplMethodEntry> = self
            .info
            .impl_methods
            .values()
            .cloned()
            .collect();
        for entry in impl_entries {
            let param_types: Vec<Type> = entry.sig.params.iter().map(|p| p.1.clone()).collect();
            self.emit_user_fn(&entry.decl, &entry.c_fn_name, &param_types, &entry.sig.ret);
        }

        // Emit all structurally & generically monomorphized specializations!
        let monos: Vec<((String, Vec<Type>), crate::checker::MonoSpec)> = self
            .info
            .mono_instances
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for ((fn_name, concrete_pts), spec) in monos {
            if let Some(f) = self.user_fns.get(&fn_name).cloned() {
                let prev_subst = std::mem::replace(&mut self.type_subst, spec.type_subst.clone());
                self.emit_user_fn(&f, &format!("zk_fn_{}", spec.mangled), &concrete_pts, &spec.ret_type);
                self.type_subst = prev_subst;
            }
        }

        // Emit tests if in test_mode, else emit main()
        let mut entry_body = String::new();
        entry_body.push_str("  zk_runtime_init(argc, argv);\n");
        entry_body.push_str(&globals_init);

        if let Some(iters) = self.bench_iters {
            let mut bench_count = 0usize;
            entry_body.push_str("  printf(\"=== zk 原生微基准测试 (--release /O2) ===\\n\");\n");
            for item in &prog.items {
                if let Item::Function(f) = item {
                    if f.attrs.iter().any(|a| a.name == "bench") {
                        let bfn = format!("zk_fn_{}", f.name);
                        entry_body.push_str(&format!(
                            "  {{\n    for (int64_t _w = 0; _w < 10; _w++) {bfn}();\n    int64_t _t0 = zk_time_now_us();\n    for (int64_t _k = 0; _k < {iters}LL; _k++) {bfn}();\n    int64_t _dt = zk_time_now_us() - _t0;\n    if (_dt <= 0) _dt = 1;\n    double _ns = ((double)_dt * 1000.0) / (double){iters}LL;\n    double _ops = ((double){iters}LL * 1000000.0) / (double)_dt;\n    printf(\"  [基准] %-24s | %lld 次 | %.2f ms | %.1f ns/op | %.0f ops/s\\n\", {name}, (long long){iters}LL, (double)_dt / 1000.0, _ns, _ops);\n  }}\n",
                            bfn = bfn,
                            iters = iters,
                            name = c_str_lit(&f.name)
                        ));
                        bench_count += 1;
                    }
                }
            }
            entry_body.push_str(&format!(
                "  printf(\"完成 %d 项基准测试。\\n\", {});\n  return 0;\n",
                bench_count
            ));
        } else if self.test_mode {
            let mut test_count = 0usize;
            for item in &prog.items {
                if let Item::Test(t) = item {
                    let tfn = format!("zk_test_{}", test_count);
                    self.emit_test_fn(t, &tfn);
                    entry_body.push_str(&format!(
                        "  printf(\"[运行测试] %s ... \", {}); fflush(stdout);\n  {}();\n  printf(\"通过!\\n\");\n",
                        c_str_lit(&t.name),
                        tfn
                    ));
                    test_count += 1;
                } else if let Item::Function(f) = item {
                    if f.attrs.iter().any(|a| a.name == "test") {
                        let tfn = format!("zk_fn_{}", f.name);
                        entry_body.push_str(&format!(
                            "  printf(\"[运行测试] %s ... \", {}); fflush(stdout);\n  {}();\n  printf(\"通过!\\n\");\n",
                            c_str_lit(&f.name),
                            tfn
                        ));
                        test_count += 1;
                    }
                }
            }
            entry_body.push_str(&format!(
                "  printf(\"\\n全部 %d 项 zk 单元测试通过!\\n\", {});\n  return 0;\n",
                test_count
            ));
        } else if let Some(main_fn) = self.user_fns.get("main").cloned() {
            let sig = self.info.fn_sigs.get("main").cloned().unwrap();
            self.emit_user_fn(&main_fn, "zk_fn_main", &[], &sig.ret);
            if matches!(sig.ret, Type::Result(_, _)) {
                let cty = self.c_type(&sig.ret);
                entry_body.push_str(&format!("  {} _mr = zk_fn_main();\n", cty));
                entry_body.push_str("  if (!_mr.is_ok) { fprintf(stderr, \"[main 返回错误] %.*s\\n\", (int)_mr.err.len, _mr.err.ptr); return 1; }\n");
                entry_body.push_str("  return 0;\n");
            } else {
                entry_body.push_str("  zk_fn_main();\n  return 0;\n");
            }
        } else {
            entry_body.push_str("  return 0;\n");
        }

        // Assemble final self-contained C11 file
        let mut out = String::with_capacity(64 * 1024);
        out.push_str("/* Generated by zk compiler (C11 target — zero external runtime dependencies) */\n");
        // Strip internal `#include "zk_..."` lines when embedding headers directly
        out.push_str(&strip_local_includes(RT_CORE));
        out.push('\n');
        out.push_str(&strip_local_includes(RT_CONC));
        out.push('\n');
        out.push_str(&strip_local_includes(RT_JSON));
        out.push('\n');
        out.push_str(&strip_local_includes(RT_REGEX));
        out.push('\n');
        out.push_str(&strip_local_includes(RT_CRYPTO));
        out.push('\n');
        out.push_str(&strip_local_includes(RT_SQLITE));
        out.push('\n');
        out.push_str(&strip_local_includes(RT_HTTP));
        out.push('\n');

        // User `import c "..."` headers!
        for ch in &self.info.c_headers {
            if ch.starts_with('<') && ch.ends_with('>') {
                out.push_str(&format!("#include {}\n", ch));
            } else {
                out.push_str(&format!("#include \"{}\"\n", ch));
            }
        }

        out.push_str("\n/* ==================== Generated Types ==================== */\n");
        out.push_str(&self.type_defs);
        if !self.blob_defs.is_empty() {
            out.push_str("\n/* ==================== Embedded Static Blobs ==================== */\n");
            out.push_str(&self.blob_defs);
        }
        out.push_str("\n/* ==================== Global Constants ==================== */\n");
        out.push_str(&globals_decls);
        out.push_str("\n/* ==================== Function Forward Declarations ==================== */\n");
        out.push_str(&self.fn_decls);
        out.push_str("\n/* ==================== Closures & Multi-Core Thunks ==================== */\n");
        out.push_str(&self.helper_fns);
        out.push_str("\n/* ==================== User Functions ==================== */\n");
        out.push_str(&self.fn_defs);
        out.push_str("\nint main(int argc, char** argv) {\n");
        out.push_str(&entry_body);
        out.push_str("}\n");
        out
    }

    // ==================== Type Materialization ====================

    fn c_type(&mut self, ty: &Type) -> String {
        match ty {
            Type::Int | Type::LiteralInt(_) => "int64_t".into(),
            Type::Float => "double".into(),
            Type::Bool => "bool".into(),
            Type::Str | Type::LiteralStr(_) => "zk_str".into(),
            Type::Void | Type::Never => "void".into(),
            Type::Null => "int64_t".into(),
            Type::JsonVal => "zk_json".into(),
            Type::Regex => "zk_regex".into(),
            Type::SqlDb => "zk_sqldb".into(),
            Type::SqlQuery => "zk_sql_query".into(),
            Type::HttpServer => "zk_httpsrv".into(),
            Type::HttpReq => "zk_httpreq".into(),
            Type::HttpResp => "zk_httpresp".into(),
            Type::Task(_) => "zk_task*".into(),
            Type::Channel(_) => "zk_chan_i64".into(),
            Type::Mutex(_) => "zk_mtx_i64".into(),
            Type::TypeParam(_) | Type::Unknown => "int64_t".into(),
            Type::Array(inner) => {
                let inner_c = self.c_type(inner);
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if self.emitted_types.insert(key) {
                    self.type_defs
                        .push_str(&format!("ZK_DEFINE_ARRAY({}, {})\n", cname, inner_c));
                }
                cname
            }
            Type::Option(inner) => {
                let inner_c = self.c_type(inner);
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if self.emitted_types.insert(key) {
                    self.type_defs
                        .push_str(&format!("ZK_DEFINE_OPTION({}, {})\n", cname, inner_c));
                }
                cname
            }
            Type::Result(ok, err) => {
                let err_c = self.c_type(err);
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if matches!(**ok, Type::Void) {
                    if self.emitted_types.insert(key) {
                        self.type_defs
                            .push_str(&format!("ZK_DEFINE_VOID_RESULT({}, {})\n", cname, err_c));
                    }
                } else {
                    let ok_c = self.c_type(ok);
                    if self.emitted_types.insert(key) {
                        self.type_defs.push_str(&format!(
                            "ZK_DEFINE_RESULT({}, {}, {})\n",
                            cname, ok_c, err_c
                        ));
                    }
                }
                cname
            }
            Type::Map(k, v) => {
                let _kc = self.c_type(k);
                let vc = self.c_type(v);
                let opt_v = self.c_type(&Type::Option(v.clone()));
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if self.emitted_types.insert(key) {
                    self.type_defs.push_str(&format!(
                        "ZK_DEFINE_STR_MAP({}, {}, {})\n",
                        cname, vc, opt_v
                    ));
                }
                cname
            }
            Type::Object(fields) => {
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if !self.emitted_types.contains(&key) {
                    let mut field_decls = Vec::new();
                    let mut clone_stmts = Vec::new();
                    for (fnm, fty) in fields {
                        let fc = self.c_type(fty);
                        field_decls.push(format!("  {} {};\n", fc, fnm));
                        let c_expr = self.emit_clone(&format!("src.{}", fnm), fty);
                        clone_stmts.push(format!("  dst.{} = {};\n", fnm, c_expr));
                    }
                    if field_decls.is_empty() {
                        field_decls.push("  int _dummy;\n".into());
                    }
                    if self.emitted_types.insert(key) {
                        self.type_defs.push_str(&format!(
                            "typedef struct {} {{\n{}}} {};\nstatic inline {} {}_clone({} src) {{\n  {} dst = src;\n{}  return dst;\n}}\n",
                            cname,
                            field_decls.join(""),
                            cname,
                            cname,
                            cname,
                            cname,
                            cname,
                            clone_stmts.join("")
                        ));
                    }
                }
                cname
            }
            Type::Tuple(ts) => {
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if !self.emitted_types.contains(&key) {
                    let mut field_decls = Vec::new();
                    for (i, t) in ts.iter().enumerate() {
                        let fc = self.c_type(t);
                        field_decls.push(format!("  {} f{};\n", fc, i));
                    }
                    if field_decls.is_empty() {
                        field_decls.push("  int _dummy;\n".into());
                    }
                    if self.emitted_types.insert(key) {
                        self.type_defs.push_str(&format!(
                            "typedef struct {} {{\n{}}} {};\n",
                            cname,
                            field_decls.join(""),
                            cname
                        ));
                    }
                }
                cname
            }
            Type::Enum { variants, .. } => {
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if !self.emitted_types.contains(&key) {
                    let mut union_members = Vec::new();
                    for (vi, (_vn, vfields)) in variants.iter().enumerate() {
                        if !vfields.is_empty() {
                            let mut fs = Vec::new();
                            for (fi, (_fnm, fty)) in vfields.iter().enumerate() {
                                let fc = self.c_type(fty);
                                fs.push(format!("{} f{}; ", fc, fi));
                            }
                            union_members.push(format!("    struct {{ {}}} v{};\n", fs.join(""), vi));
                        }
                    }
                    if union_members.is_empty() {
                        union_members.push("    int _dummy;\n".into());
                    }
                    if self.emitted_types.insert(key) {
                        self.type_defs.push_str(&format!(
                            "typedef struct {} {{\n  int32_t tag;\n  union {{\n{}  }} data;\n}} {};\n",
                            cname,
                            union_members.join(""),
                            cname
                        ));
                    }
                }
                cname
            }
            Type::Union(alts) => {
                // If all alternatives are LiteralStr, represent directly as `zk_str`!
                if alts.iter().all(|a| matches!(a, Type::LiteralStr(_))) {
                    return "zk_str".into();
                }
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if !self.emitted_types.contains(&key) {
                    let mut members = Vec::new();
                    for (i, a) in alts.iter().enumerate() {
                        let ac = self.c_type(a);
                        if ac != "void" {
                            members.push(format!("    {} v{};\n", ac, i));
                        }
                    }
                    if members.is_empty() {
                        members.push("    int _dummy;\n".into());
                    }
                    if self.emitted_types.insert(key) {
                        self.type_defs.push_str(&format!(
                            "typedef struct {} {{\n  int32_t tag;\n  union {{\n{}  }} data;\n}} {};\n",
                            cname,
                            members.join(""),
                            cname
                        ));
                    }
                }
                cname
            }
            Type::Fn { params, ret, .. } => {
                let key = ty.c_mangle();
                let cname = format!("zk_{}", key);
                if !self.emitted_types.contains(&key) {
                    let rc = self.c_type(ret);
                    let mut pc: Vec<String> = params.iter().map(|p| self.c_type(p)).collect();
                    pc.push("void*".into());
                    if self.emitted_types.insert(key) {
                        self.type_defs.push_str(&format!(
                            "typedef struct {} {{\n  {} (*fn)({});\n  void* env;\n}} {};\n",
                            cname,
                            rc,
                            pc.join(", "),
                            cname
                        ));
                    }
                }
                cname
            }
        }
    }

    // ==================== Functions ====================

    fn emit_user_fn(&mut self, f: &FnDecl, c_fn_name: &str, param_types: &[Type], ret_ty: &Type) {
        let ret_c = self.c_type(ret_ty);
        let mut param_decls = Vec::new();
        self.push_scope();
        for (i, p) in f.params.iter().enumerate() {
            let pt = param_types.get(i).cloned().unwrap_or(Type::Int);
            let pc = self.c_type(&pt);
            let p_cname = format!("zk_v_{}", p.name);
            param_decls.push(format!("{} {}", pc, p_cname));
            self.bind_var(&p.name, p_cname, pt);
        }
        let param_sig = if param_decls.is_empty() {
            "void".into()
        } else {
            param_decls.join(", ")
        };
        let header = format!("static {} {}({})", ret_c, c_fn_name, param_sig);
        self.fn_decls.push_str(&format!("{};\n", header));

        let prev_ret = std::mem::replace(&mut self.cur_ret_ty, ret_ty.clone());
        let prev_ens = std::mem::replace(&mut self.cur_ensures, f.ensures.clone());

        let mut body_out = String::new();
        let (fn_file, fn_line) = self.zk_loc(f.span);
        let enable_trace = self.bench_iters.is_none();
        if enable_trace {
            body_out.push_str(&format!(
                "  zk_trace_push({}, {}, {});\n",
                c_str_lit(&f.name),
                c_str_lit(&fn_file),
                fn_line
            ));
        }

        // Emit `requires` contract assertions with exact `.zk` file & line!
        for req in &f.requires {
            let mut pre = String::new();
            let cond = self.emit_expr(req, &mut pre, Some(&Type::Bool));
            let (rf, rl) = self.zk_loc(req.span);
            body_out.push_str(&pre);
            body_out.push_str(&format!(
                "  zk_assert_cond(({}), \"前置契约 requires 未满足\", {}, {});\n",
                cond,
                c_str_lit(&rf),
                rl
            ));
        }

        self.defer_stacks.push(Vec::new());
        let tail_val = self.emit_block_stmts(&f.body, &mut body_out, Some(ret_ty));
        let defers = self.defer_stacks.pop().unwrap_or_default();

        if *ret_ty != Type::Void {
            if let Some(tv) = tail_val {
                let res_var = self.fresh("ret");
                body_out.push_str(&format!("  {} {} = {};\n", ret_c, res_var, tv));
                self.emit_ensures_check(&res_var, ret_ty, &mut body_out);
                for d in defers.iter().rev() {
                    body_out.push_str(d);
                }
                if enable_trace {
                    body_out.push_str("  zk_trace_pop();\n");
                }
                body_out.push_str(&format!("  return {};\n", res_var));
            } else {
                for d in defers.iter().rev() {
                    body_out.push_str(d);
                }
                if enable_trace {
                    body_out.push_str("  zk_trace_pop();\n");
                }
            }
        } else {
            if let Some(tv) = tail_val {
                if !tv.is_empty() {
                    body_out.push_str(&format!("  {};\n", tv));
                }
            }
            for d in defers.iter().rev() {
                body_out.push_str(d);
            }
            if enable_trace {
                body_out.push_str("  zk_trace_pop();\n");
            }
        }

        self.cur_ret_ty = prev_ret;
        self.cur_ensures = prev_ens;
        self.pop_scope();

        self.fn_defs
            .push_str(&format!("{} {{\n{}}}\n\n", header, body_out));
    }

    fn emit_test_fn(&mut self, t: &TestDecl, c_fn_name: &str) {
        self.push_scope();
        let prev_ret = std::mem::replace(&mut self.cur_ret_ty, Type::Void);
        let prev_ens = std::mem::take(&mut self.cur_ensures);
        self.defer_stacks.push(Vec::new());
        let mut body_out = String::new();
        if let Some(tv) = self.emit_block_stmts(&t.body, &mut body_out, None) {
            if !tv.is_empty() {
                body_out.push_str(&format!("  {};\n", tv));
            }
        }
        let defers = self.defer_stacks.pop().unwrap_or_default();
        for d in defers.iter().rev() {
            body_out.push_str(d);
        }
        self.cur_ret_ty = prev_ret;
        self.cur_ensures = prev_ens;
        self.pop_scope();
        self.fn_decls.push_str(&format!("static void {}(void);\n", c_fn_name));
        self.fn_defs
            .push_str(&format!("static void {}(void) {{\n{}}}\n\n", c_fn_name, body_out));
    }

    fn emit_ensures_check(&mut self, res_var: &str, ret_ty: &Type, out: &mut String) {
        if self.cur_ensures.is_empty() {
            return;
        }
        let ens_list = self.cur_ensures.clone();
        self.push_scope();
        match ret_ty {
            Type::Result(ok, _) if !matches!(**ok, Type::Void) => {
                out.push_str(&format!("  if ({}.is_ok) {{\n", res_var));
                self.bind_var("result", format!("{}.data.ok", res_var), (**ok).clone());
                for ens in &ens_list {
                    let mut pre = String::new();
                    let cond = self.emit_expr(ens, &mut pre, Some(&Type::Bool));
                    let (ef, el) = self.zk_loc(ens.span);
                    out.push_str(&pre);
                    out.push_str(&format!(
                        "    zk_assert_cond(({}), \"后置契约 ensures 未满足\", {}, {});\n",
                        cond,
                        c_str_lit(&ef),
                        el
                    ));
                }
                out.push_str("  }\n");
            }
            _ => {
                self.bind_var("result", res_var.to_string(), ret_ty.clone());
                for ens in &ens_list {
                    let mut pre = String::new();
                    let cond = self.emit_expr(ens, &mut pre, Some(&Type::Bool));
                    let (ef, el) = self.zk_loc(ens.span);
                    out.push_str(&pre);
                    out.push_str(&format!(
                        "  zk_assert_cond(({}), \"后置契约 ensures 未满足\", {}, {});\n",
                        cond,
                        c_str_lit(&ef),
                        el
                    ));
                }
            }
        }
        self.pop_scope();
    }

    fn emit_all_active_defers(&self, out: &mut String) {
        for stk in self.defer_stacks.iter().rev() {
            for d in stk.iter().rev() {
                out.push_str(d);
            }
        }
    }

    fn emit_block_stmts(
        &mut self,
        block: &Block,
        out: &mut String,
        expected: Option<&Type>,
    ) -> Option<String> {
        self.push_scope();
        for stmt in &block.stmts {
            self.emit_stmt(stmt, out);
        }
        let tail = block.tail.as_ref().map(|t| {
            let mut pre = String::new();
            let v = self.emit_expr(t, &mut pre, expected);
            out.push_str(&pre);
            v
        });
        self.pop_scope();
        tail
    }

    fn emit_stmt(&mut self, stmt: &Stmt, out: &mut String) {
        match stmt {
            Stmt::VarDecl {
                pattern, ty, value, ..
            } => {
                let explicit_ty = ty.as_ref().and_then(|te| self.resolve_ty(te).ok());
                let inferred = self.expr_ty(value.span);
                let val_ty = explicit_ty.clone().unwrap_or_else(|| {
                    if inferred == Type::Unknown {
                        Type::Int
                    } else {
                        inferred.widen()
                    }
                });
                let mut pre = String::new();
                let rhs = self.emit_expr(value, &mut pre, Some(&val_ty));
                out.push_str(&pre);
                let cty = self.c_type(&val_ty);

                match pattern {
                    BindingPattern::Ident(nm, _) => {
                        let cname = self.fresh(nm);
                        if cty != "void" {
                            out.push_str(&format!("  {} {} = {};\n", cty, cname, rhs));
                            self.bind_var(nm, cname, val_ty);
                        } else {
                            out.push_str(&format!("  {};\n", rhs));
                        }
                    }
                    BindingPattern::Object(fields, _) => {
                        let tmp = self.fresh("destr");
                        out.push_str(&format!("  {} {} = {};\n", cty, tmp, rhs));
                        if let Type::Object(map) = &val_ty {
                            for (f, alias) in fields {
                                let var_nm = alias.as_ref().unwrap_or(f);
                                let ft = map.get(f).cloned().unwrap_or(Type::Int);
                                let fcty = self.c_type(&ft);
                                let cname = self.fresh(var_nm);
                                out.push_str(&format!("  {} {} = {}.{};\n", fcty, cname, tmp, f));
                                self.bind_var(var_nm, cname, ft);
                            }
                        }
                    }
                    BindingPattern::Array(names, _) => {
                        let tmp = self.fresh("arrd");
                        out.push_str(&format!("  {} {} = {};\n", cty, tmp, rhs));
                        let elem_ty = match &val_ty {
                            Type::Array(i) => (**i).clone(),
                            _ => Type::Int,
                        };
                        let ecty = self.c_type(&elem_ty);
                        for (i, nm) in names.iter().enumerate() {
                            if nm != "_" {
                                let cname = self.fresh(nm);
                                out.push_str(&format!(
                                    "  {} {} = {}_get({}, {});\n",
                                    ecty, cname, cty, tmp, i
                                ));
                                self.bind_var(nm, cname, elem_ty.clone());
                            }
                        }
                    }
                    BindingPattern::Tuple(names, _) => {
                        let tmp = self.fresh("tupd");
                        out.push_str(&format!("  {} {} = {};\n", cty, tmp, rhs));
                        if let Type::Tuple(ts) = &val_ty {
                            for (i, nm) in names.iter().enumerate() {
                                if nm != "_" {
                                    let ft = ts.get(i).cloned().unwrap_or(Type::Int);
                                    let fcty = self.c_type(&ft);
                                    let cname = self.fresh(nm);
                                    out.push_str(&format!(
                                        "  {} {} = {}.f{};\n",
                                        fcty, cname, tmp, i
                                    ));
                                    self.bind_var(nm, cname, ft);
                                }
                            }
                        }
                    }
                }
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                let mut pre = String::new();
                let lhs = self.emit_lvalue(target, &mut pre);
                let lt = self.expr_ty(target.span);
                let rhs = self.emit_expr(value, &mut pre, if lt == Type::Unknown { None } else { Some(&lt) });
                out.push_str(&pre);
                let op_s = match op {
                    AssignOp::Assign => "=",
                    AssignOp::AddAssign => "+=",
                    AssignOp::SubAssign => "-=",
                    AssignOp::MulAssign => "*=",
                    AssignOp::DivAssign => "/=",
                    AssignOp::NullCoalesceAssign => "=",
                };
                out.push_str(&format!("  {} {} {};\n", lhs, op_s, rhs));
            }
            Stmt::Expr(e) => {
                let ty = self.expr_ty(e.span);
                let mut pre = String::new();
                let v = self.emit_expr(e, &mut pre, None);
                out.push_str(&pre);
                if !v.is_empty() {
                    // Draft mode auto-unwrap check for unhandled Result!
                    if matches!(ty, Type::Result(_, _)) && self.mode == BuildMode::Draft {
                        let tmp = self.fresh("draft");
                        let cty = self.c_type(&ty);
                        out.push_str(&format!(
                            "  {} {} = {};\n  if (!{}.is_ok) zk_panic_msg(\"[--draft 自动兜底] 未处理的 Result 返回了 Err\", __FILE__, __LINE__);\n",
                            cty, tmp, v, tmp
                        ));
                    } else if ty != Type::Void {
                        out.push_str(&format!("  (void)({});\n", v));
                    } else {
                        out.push_str(&format!("  {};\n", v));
                    }
                }
            }
            Stmt::Return(opt_e, _) => {
                let pop_line = if self.bench_iters.is_none() {
                    "  zk_trace_pop();\n"
                } else {
                    ""
                };
                if let Some(e) = opt_e {
                    let mut pre = String::new();
                    let ret_t = self.cur_ret_ty.clone();
                    let v = self.emit_expr(e, &mut pre, Some(&ret_t));
                    out.push_str(&pre);
                    if ret_t != Type::Void {
                        let cty = self.c_type(&ret_t);
                        let rvar = self.fresh("ret");
                        out.push_str(&format!("  {} {} = {};\n", cty, rvar, v));
                        self.emit_ensures_check(&rvar, &ret_t, out);
                        self.emit_all_active_defers(out);
                        out.push_str(pop_line);
                        out.push_str(&format!("  return {};\n", rvar));
                    } else {
                        self.emit_all_active_defers(out);
                        out.push_str(pop_line);
                        out.push_str("  return;\n");
                    }
                } else {
                    self.emit_all_active_defers(out);
                    out.push_str(pop_line);
                    out.push_str("  return;\n");
                }
            }
            Stmt::Break(_) => out.push_str("  break;\n"),
            Stmt::Continue(_) => out.push_str("  continue;\n"),
            Stmt::Loop { body, .. } => {
                out.push_str("  while (1) {\n");
                if let Some(tv) = self.emit_block_stmts(body, out, None) {
                    if !tv.is_empty() {
                        out.push_str(&format!("    {};\n", tv));
                    }
                }
                out.push_str("  }\n");
            }
            Stmt::While { cond, body, .. } => {
                out.push_str("  while (1) {\n");
                let mut pre = String::new();
                let c = self.emit_expr(cond, &mut pre, Some(&Type::Bool));
                out.push_str(&pre);
                out.push_str(&format!("    if (!({})) break;\n", c));
                if let Some(tv) = self.emit_block_stmts(body, out, None) {
                    if !tv.is_empty() {
                        out.push_str(&format!("    {};\n", tv));
                    }
                }
                out.push_str("  }\n");
            }
            Stmt::ForIn {
                var, iter, body, ..
            } => {
                // Fast-path `for i in a..b` / `a..=b` without allocating range array!
                if let ExprKind::Binary {
                    op: op @ (BinaryOp::Range | BinaryOp::RangeInc),
                    left,
                    right,
                } = &iter.kind
                {
                    let mut pre = String::new();
                    let s = self.emit_expr(left, &mut pre, Some(&Type::Int));
                    let e = self.emit_expr(right, &mut pre, Some(&Type::Int));
                    out.push_str(&pre);
                    let ivar = self.fresh(var);
                    let cmp = if *op == BinaryOp::RangeInc { "<=" } else { "<" };
                    out.push_str(&format!(
                        "  for (int64_t {} = {}; {} {} {}; {}++) {{\n",
                        ivar, s, ivar, cmp, e, ivar
                    ));
                    self.push_scope();
                    self.bind_var(var, ivar, Type::Int);
                    if let Some(tv) = self.emit_block_stmts(body, out, None) {
                        if !tv.is_empty() {
                            out.push_str(&format!("    {};\n", tv));
                        }
                    }
                    self.pop_scope();
                    out.push_str("  }\n");
                    return;
                }

                let iter_ty = self.expr_ty(iter.span);
                let mut pre = String::new();
                let it_expr = self.emit_expr(iter, &mut pre, None);
                out.push_str(&pre);
                let arr_tmp = self.fresh("iter");
                let arr_cty = self.c_type(&iter_ty);
                let elem_ty = match &iter_ty {
                    Type::Array(inner) => (**inner).clone(),
                    _ => Type::Int,
                };
                let ecty = self.c_type(&elem_ty);
                let idx_var = self.fresh("idx");
                let item_var = self.fresh(var);
                out.push_str(&format!("  {} {} = {};\n", arr_cty, arr_tmp, it_expr));
                out.push_str(&format!(
                    "  for (int64_t {} = 0; {} < {}.len; {}++) {{\n    {} {} = {}.data[{}];\n",
                    idx_var, idx_var, arr_tmp, idx_var, ecty, item_var, arr_tmp, idx_var
                ));
                self.push_scope();
                self.bind_var(var, item_var, elem_ty);
                if let Some(tv) = self.emit_block_stmts(body, out, None) {
                    if !tv.is_empty() {
                        out.push_str(&format!("    {};\n", tv));
                    }
                }
                self.pop_scope();
                out.push_str("  }\n");
            }
            Stmt::Defer { expr, .. } => {
                let mut dcode = String::new();
                let v = self.emit_expr(expr, &mut dcode, None);
                if !v.is_empty() {
                    dcode.push_str(&format!("  (void)({});\n", v));
                }
                if let Some(stk) = self.defer_stacks.last_mut() {
                    stk.push(dcode);
                }
            }
            Stmt::ComptimeBlock(_) => {}
        }
    }

    fn emit_lvalue(&mut self, expr: &Expr, pre: &mut String) -> String {
        match &expr.kind {
            ExprKind::Ident(nm) => self
                .lookup_var(nm)
                .map(|(c, _)| c)
                .unwrap_or_else(|| format!("zk_v_{}", nm)),
            ExprKind::FieldAccess { object, field, .. } => {
                let obj = self.emit_lvalue(object, pre);
                format!("{}.{}", obj, field)
            }
            ExprKind::Index { object, index } => {
                let obj = self.emit_lvalue(object, pre);
                let idx = self.emit_expr(index, pre, Some(&Type::Int));
                format!("{}.data[{}]", obj, idx)
            }
            _ => self.emit_expr(expr, pre, None),
        }
    }

    // ==================== Coercion & Boxing into Unions / Options / Structs ====================

    fn coerce(&mut self, c_val: String, from: &Type, to: &Type, pre: &mut String) -> String {
        if from == to
            || matches!(to, Type::Unknown | Type::Void | Type::Never)
            || matches!(from, Type::Unknown | Type::Never)
        {
            return c_val;
        }
        // Int -> Float
        if matches!(from, Type::Int | Type::LiteralInt(_)) && matches!(to, Type::Float) {
            return format!("((double)({}))", c_val);
        }
        // LiteralStr -> Str or LiteralStr union (both are zk_str!)
        if matches!(from, Type::LiteralStr(_)) && matches!(to, Type::Str) {
            return c_val;
        }
        if let Type::Union(alts) = to {
            if alts.iter().all(|a| matches!(a, Type::LiteralStr(_))) {
                return c_val;
            }
            // Box `from` into Tagged Union `to`!
            if let Some((tag_idx, alt_ty)) = alts
                .iter()
                .enumerate()
                .find(|(_, a)| from.is_assignable_to(a))
            {
                let u_cty = self.c_type(to);
                let inner_c = self.coerce(c_val, from, alt_ty, pre);
                let tmp = self.fresh("uni");
                pre.push_str(&format!(
                    "  {} {}; {}.tag = {}; {}.data.v{} = {};\n",
                    u_cty, tmp, tmp, tag_idx, tmp, tag_idx, inner_c
                ));
                return tmp;
            }
        }
        // Option<T> wrapping
        if let Type::Option(inner) = to {
            let opt_c = self.c_type(to);
            if matches!(from, Type::Null) {
                return format!("{}_none()", opt_c);
            }
            if !matches!(from, Type::Option(_)) {
                let iv = self.coerce(c_val, from, inner, pre);
                return format!("{}_some({})", opt_c, iv);
            }
        }
        // Structural object projection (subtype -> supertype with fewer fields)
        if let (Type::Object(_src_f), Type::Object(dst_f)) = (from, to) {
            if from != to {
                let dst_c = self.c_type(to);
                let src_c = self.c_type(from);
                let stmp = self.fresh("sub");
                let dtmp = self.fresh("sup");
                pre.push_str(&format!("  {} {} = {};\n  {} {};\n", src_c, stmp, c_val, dst_c, dtmp));
                for k in dst_f.keys() {
                    pre.push_str(&format!("  {}.{} = {}.{};\n", dtmp, k, stmp, k));
                }
                return dtmp;
            }
        }
        c_val
    }

    // ==================== Expressions ====================

    fn emit_expr(&mut self, expr: &Expr, pre: &mut String, expected: Option<&Type>) -> String {
        let inferred = self.expr_ty(expr.span);
        let raw = self.emit_expr_raw(expr, pre, expected, &inferred);
        if let Some(exp) = expected {
            // Avoid double-wrapping when `emit_expr_raw` already produced `exp` (like Ok/Err/Null/If/Match)
            let actual = if inferred == Type::Unknown {
                exp.clone()
            } else {
                inferred
            };
            if matches!(expr.kind, ExprKind::If { .. } | ExprKind::Match { .. } | ExprKind::Null) {
                return raw;
            }
            return self.coerce(raw, &actual, exp, pre);
        }
        raw
    }

    fn emit_expr_raw(
        &mut self,
        expr: &Expr,
        pre: &mut String,
        expected: Option<&Type>,
        inferred: &Type,
    ) -> String {
        // First: try Zero-Cost Loop Fusion on `.filter/.map/.take/.sum/.collect` chains!
        if let Some(fused) = self.try_emit_fused_pipeline(expr, pre) {
            return fused;
        }

        match &expr.kind {
            ExprKind::Int(n) => format!("{}LL", n),
            ExprKind::Float(f) => {
                let s = format!("{}", f);
                if s.contains('.') || s.contains('e') || s.contains('E') {
                    s
                } else {
                    format!("{}.0", s)
                }
            }
            ExprKind::Bool(b) => if *b { "true".into() } else { "false".into() },
            ExprKind::Null => {
                if let Some(exp @ Type::Option(_)) = expected {
                    let oc = self.c_type(exp);
                    format!("{}_none()", oc)
                } else if matches!(inferred, Type::Option(_)) {
                    let oc = self.c_type(inferred);
                    format!("{}_none()", oc)
                } else {
                    "0".into()
                }
            }
            ExprKind::String(s) => self.emit_str_lit(s),
            ExprKind::Ident(nm) => {
                if nm == "None" {
                    let t = expected.unwrap_or(inferred);
                    if matches!(t, Type::Option(_)) {
                        let oc = self.c_type(t);
                        return format!("{}_none()", oc);
                    }
                    return "0".into();
                }
                if let Some((cname, _)) = self.lookup_var(nm) {
                    return cname;
                }
                if let Some(sig) = self.info.fn_sigs.get(nm) {
                    if let Some(cn) = &sig.c_name {
                        return cn.clone();
                    }
                    return format!("zk_fn_{}", nm);
                }
                format!("zk_v_{}", nm)
            }
            ExprKind::Template(parts) => {
                let mut acc = "zk_str_lit(\"\", 0LL)".to_string();
                for p in parts {
                    let piece = match p {
                        TemplateExprPart::Literal(s) => {
                            if s.is_empty() {
                                continue;
                            }
                            self.emit_str_lit(s)
                        }
                        TemplateExprPart::Expr { expr: e, format_spec } => {
                            let et = self.expr_ty(e.span);
                            let ev = self.emit_expr(e, pre, None);
                            self.emit_to_string(&ev, &et, format_spec.as_deref(), pre)
                        }
                    };
                    acc = format!("zk_str_concat({}, {})", acc, piece);
                }
                let tmp = self.fresh("tpl");
                pre.push_str(&format!("  zk_str {} = {};\n", tmp, acc));
                tmp
            }
            ExprKind::TaggedTemplate { tag, parts } => match tag.as_str() {
                "sql" => {
                    let mut skel = String::new();
                    let qvar = self.fresh("sql");
                    let mut binds = String::new();
                    for p in parts {
                        match p {
                            TemplateExprPart::Literal(s) => skel.push_str(s),
                            TemplateExprPart::Expr { expr: e, .. } => {
                                skel.push('?');
                                let et = self.expr_ty(e.span);
                                let ev = self.emit_expr(e, pre, None);
                                match et {
                                    Type::Int | Type::LiteralInt(_) => {
                                        binds.push_str(&format!("  zk_sql_query_bind_i64(&{}, {});\n", qvar, ev));
                                    }
                                    Type::Float => {
                                        binds.push_str(&format!("  zk_sql_query_bind_f64(&{}, {});\n", qvar, ev));
                                    }
                                    _ => {
                                        let sv = self.emit_to_string(&ev, &et, None, pre);
                                        binds.push_str(&format!("  zk_sql_query_bind_str(&{}, {});\n", qvar, sv));
                                    }
                                }
                            }
                        }
                    }
                    pre.push_str(&format!(
                        "  zk_sql_query {} = zk_sql_query_new(zk_str_lit({}, {}LL));\n{}",
                        qvar,
                        c_str_lit(&skel),
                        skel.len(),
                        binds
                    ));
                    qvar
                }
                "re" => {
                    let mut pat = String::new();
                    for p in parts {
                        if let TemplateExprPart::Literal(s) = p {
                            pat.push_str(s);
                        }
                    }
                    format!("zk_regex_literal(zk_str_lit({}, {}LL))", c_str_lit(&pat), pat.len())
                }
                "json" => {
                    let mut acc = "zk_str_lit(\"\", 0LL)".to_string();
                    for p in parts {
                        let piece = match p {
                            TemplateExprPart::Literal(s) => {
                                format!("zk_str_lit({}, {}LL)", c_str_lit(s), s.len())
                            }
                            TemplateExprPart::Expr { expr: e, .. } => {
                                let et = self.expr_ty(e.span);
                                let ev = self.emit_expr(e, pre, None);
                                self.emit_to_string(&ev, &et, None, pre)
                            }
                        };
                        acc = format!("zk_str_concat({}, {})", acc, piece);
                    }
                    format!("zk_json_literal({})", acc)
                }
                _ => "zk_str_lit(\"\", 0LL)".into(),
            },
            ExprKind::Unary { op, expr: inner } => {
                let v = self.emit_expr(inner, pre, None);
                match op {
                    UnaryOp::Neg => format!("(-({}))", v),
                    UnaryOp::Not => format!("(!({}))", v),
                }
            }
            ExprKind::Binary { op, left, right } => self.emit_binary(*op, left, right, pre, inferred),
            ExprKind::IsType { expr: inner, target } => self.emit_is_type(inner, target, pre),
            ExprKind::Call { callee, args, .. } => self.emit_call(callee, args, pre, expected, inferred),
            ExprKind::MethodCall {
                receiver,
                method,
                type_args,
                args,
                optional,
            } => self.emit_method_call(receiver, method, type_args, args, *optional, pre, inferred),
            ExprKind::FieldAccess {
                object,
                field,
                optional,
            } => {
                // Enum unit variant: `Role.Admin`
                let ot = self.expr_ty(object.span);
                if let Type::Enum { variants, .. } = &ot {
                    if let Some(tag_idx) = variants.iter().position(|(vn, _)| vn == field) {
                        let ecty = self.c_type(&ot);
                        let tmp = self.fresh("ev");
                        pre.push_str(&format!(
                            "  {} {}; memset(&{}, 0, sizeof({})); {}.tag = {};\n",
                            ecty, tmp, tmp, tmp, tmp, tag_idx
                        ));
                        return tmp;
                    }
                }
                let ov = self.emit_expr(object, pre, None);
                if *optional {
                    if let Type::Option(_) = ot {
                        let res_cty = self.c_type(inferred);
                        let tmp = self.fresh("optf");
                        let obj_tmp = self.fresh("opto");
                        let octy = self.c_type(&ot);
                        pre.push_str(&format!("  {} {} = {};\n", octy, obj_tmp, ov));
                        pre.push_str(&format!(
                            "  {} {} = {}.is_some ? {}_some({}.val.{}) : {}_none();\n",
                            res_cty, tmp, obj_tmp, res_cty, obj_tmp, field, res_cty
                        ));
                        return tmp;
                    }
                }
                if field == "len" || field == "length" {
                    return format!("({}).len", ov);
                }
                if matches!(ot, Type::Tuple(_)) {
                    return format!("({}).f{}", ov, field);
                }
                format!("({}).{}", ov, field)
            }
            ExprKind::Index { object, index } => {
                let ot = self.expr_ty(object.span);
                let ov = self.emit_expr(object, pre, None);
                let iv = self.emit_expr(index, pre, None);
                match &ot {
                    Type::Array(_) => {
                        let ac = self.c_type(&ot);
                        format!("{}_get({}, {})", ac, ov, iv)
                    }
                    Type::Map(_, _) => {
                        let mc = self.c_type(&ot);
                        format!("{}_index({}, {})", mc, ov, iv)
                    }
                    Type::Str => format!("zk_str_at({}, {})", ov, iv),
                    _ => format!("({}).data[{}]", ov, iv),
                }
            }
            ExprKind::Slice {
                object,
                start,
                end,
                inclusive,
            } => {
                let ot = self.expr_ty(object.span);
                let ov = self.emit_expr(object, pre, None);
                let sv = start
                    .as_ref()
                    .map(|e| self.emit_expr(e, pre, Some(&Type::Int)))
                    .unwrap_or_else(|| "0LL".into());
                let (ev, has_end) = match end {
                    Some(e) => (self.emit_expr(e, pre, Some(&Type::Int)), "true"),
                    None => ("0LL".into(), "false"),
                };
                if ot == Type::Str {
                    format!("zk_str_slice({}, {}, {}, {}, {})", ov, sv, ev, has_end, inclusive)
                } else {
                    let ac = self.c_type(&ot);
                    format!("{}_slice({}, {}, {}, {}, {})", ac, ov, sv, ev, has_end, inclusive)
                }
            }
            ExprKind::Array(elems) => {
                let arr_ty = match expected {
                    Some(t @ Type::Array(_)) => t.clone(),
                    _ => inferred.clone(),
                };
                let elem_ty = match &arr_ty {
                    Type::Array(i) => (**i).clone(),
                    _ => Type::Int,
                };
                let ac = self.c_type(&arr_ty);
                let tmp = self.fresh("arr");
                pre.push_str(&format!(
                    "  {} {} = {}_with_cap({}LL);\n",
                    ac,
                    tmp,
                    ac,
                    elems.len().max(1)
                ));
                for el in elems {
                    match el {
                        ArrayElem::Single(e) => {
                            let ev = self.emit_expr(e, pre, Some(&elem_ty));
                            pre.push_str(&format!("  {}_push(&{}, {});\n", ac, tmp, ev));
                        }
                        ArrayElem::Spread(e) => {
                            let sv = self.emit_expr(e, pre, Some(&arr_ty));
                            let stmp = self.fresh("sp");
                            let idx = self.fresh("si");
                            pre.push_str(&format!(
                                "  {} {} = {};\n  for (int64_t {} = 0; {} < {}.len; {}++) {}_push(&{}, {}.data[{}]);\n",
                                ac, stmp, sv, idx, idx, stmp, idx, ac, tmp, stmp, idx
                            ));
                        }
                    }
                }
                tmp
            }
            ExprKind::Tuple(elems) => {
                if elems.is_empty() {
                    return String::new();
                }
                let cty = self.c_type(inferred);
                let tmp = self.fresh("tup");
                pre.push_str(&format!("  {} {};\n", cty, tmp));
                for (i, e) in elems.iter().enumerate() {
                    let ev = self.emit_expr(e, pre, None);
                    pre.push_str(&format!("  {}.f{} = {};\n", tmp, i, ev));
                }
                tmp
            }
            ExprKind::ListComp {
                elem,
                var,
                iter,
                cond,
            } => {
                let arr_ty = inferred.clone();
                let elem_ty = match &arr_ty {
                    Type::Array(i) => (**i).clone(),
                    _ => Type::Int,
                };
                let ac = self.c_type(&arr_ty);
                let out_tmp = self.fresh("comp");
                pre.push_str(&format!("  {} {} = {}_new();\n", ac, out_tmp, ac));

                let iter_ty = self.expr_ty(iter.span);
                let it_v = self.emit_expr(iter, pre, None);
                let it_c = self.c_type(&iter_ty);
                let it_tmp = self.fresh("cit");
                let idx = self.fresh("ci");
                let item_ty = match &iter_ty {
                    Type::Array(i) => (**i).clone(),
                    _ => Type::Int,
                };
                let item_c = self.c_type(&item_ty);
                let ivar = self.fresh(var);

                pre.push_str(&format!("  {} {} = {};\n", it_c, it_tmp, it_v));
                pre.push_str(&format!(
                    "  for (int64_t {} = 0; {} < {}.len; {}++) {{\n    {} {} = {}.data[{}];\n",
                    idx, idx, it_tmp, idx, item_c, ivar, it_tmp, idx
                ));
                self.push_scope();
                self.bind_var(var, ivar, item_ty);
                let mut body_pre = String::new();
                if let Some(c) = cond {
                    let cv = self.emit_expr(c, &mut body_pre, Some(&Type::Bool));
                    body_pre.push_str(&format!("    if ({}) {{\n", cv));
                    let ev = self.emit_expr(elem, &mut body_pre, Some(&elem_ty));
                    body_pre.push_str(&format!("      {}_push(&{}, {});\n    }}\n", ac, out_tmp, ev));
                } else {
                    let ev = self.emit_expr(elem, &mut body_pre, Some(&elem_ty));
                    body_pre.push_str(&format!("    {}_push(&{}, {});\n", ac, out_tmp, ev));
                }
                self.pop_scope();
                pre.push_str(&body_pre);
                pre.push_str("  }\n");
                out_tmp
            }
            ExprKind::Map(entries) => {
                let map_ty = match expected {
                    Some(t @ Type::Map(_, _)) => t,
                    _ => inferred,
                };
                let mc = self.c_type(map_ty);
                let tmp = self.fresh("map");
                pre.push_str(&format!("  {} {} = {}_new();\n", mc, tmp, mc));
                for (k, v) in entries {
                    let kv = self.emit_expr(k, pre, Some(&Type::Str));
                    let vv = self.emit_expr(v, pre, None);
                    pre.push_str(&format!("  {}_set(&{}, {}, {});\n", mc, tmp, kv, vv));
                }
                tmp
            }
            ExprKind::Object { type_name, fields } => {
                let obj_ty = inferred.clone();
                let cty = self.c_type(&obj_ty);
                let tmp = self.fresh("obj");
                pre.push_str(&format!("  {} {}; memset(&{}, 0, sizeof({}));\n", cty, tmp, tmp, tmp));
                let target_fields = match &obj_ty {
                    Type::Object(m) => m.clone(),
                    _ => BTreeMap::new(),
                };
                // First populate any struct default values
                if let Some(tn) = type_name {
                    if let Some(defs) = self.info.struct_defaults.get(tn).cloned() {
                        for (dk, dv) in defs {
                            if let Some(fty) = target_fields.get(&dk) {
                                let vv = self.emit_expr(&dv, pre, Some(fty));
                                pre.push_str(&format!("  {}.{} = {};\n", tmp, dk, vv));
                            }
                        }
                    }
                }
                for f in fields {
                    match f {
                        ObjectFieldInit::Spread { expr: se, .. } => {
                            let st = self.expr_ty(se.span);
                            let sv = self.emit_expr(se, pre, None);
                            let sc = self.c_type(&st);
                            let stmp = self.fresh("osp");
                            pre.push_str(&format!("  {} {} = {};\n", sc, stmp, sv));
                            if let Type::Object(sm) = st {
                                for k in sm.keys() {
                                    if target_fields.contains_key(k) {
                                        pre.push_str(&format!("  {}.{} = {}.{};\n", tmp, k, stmp, k));
                                    }
                                }
                            }
                        }
                        ObjectFieldInit::Field { name, value, .. } => {
                            let fty = target_fields.get(name);
                            let vv = self.emit_expr(value, pre, fty);
                            pre.push_str(&format!("  {}.{} = {};\n", tmp, name, vv));
                        }
                    }
                }
                tmp
            }
            ExprKind::WithUpdate {
                base,
                updates,
                in_place_reuse,
            } => {
                let bty = inferred.clone();
                let cty = self.c_type(&bty);
                let bv = self.emit_expr(base, pre, None);
                let tmp = self.fresh("with");
                if *in_place_reuse {
                    pre.push_str("  /* [zk FBIP 原地复用优化: 唯一所有权值直接原地更新] */\n");
                }
                pre.push_str(&format!("  {} {} = {};\n", cty, tmp, bv));
                for u in updates {
                    let vv = self.emit_expr(&u.value, pre, None);
                    pre.push_str(&format!("  {}.{} = {};\n", tmp, u.path.join("."), vv));
                }
                tmp
            }
            ExprKind::Block(b) => {
                let res_ty = expected.unwrap_or(inferred);
                let cty = self.c_type(res_ty);
                if cty == "void" {
                    pre.push_str("  {\n");
                    if let Some(tv) = self.emit_block_stmts(b, pre, None) {
                        if !tv.is_empty() {
                            pre.push_str(&format!("    {};\n", tv));
                        }
                    }
                    pre.push_str("  }\n");
                    String::new()
                } else {
                    let tmp = self.fresh("blk");
                    pre.push_str(&format!("  {} {};\n  {{\n", cty, tmp));
                    if let Some(tv) = self.emit_block_stmts(b, pre, Some(res_ty)) {
                        pre.push_str(&format!("    {} = {};\n", tmp, tv));
                    }
                    pre.push_str("  }\n");
                    tmp
                }
            }
            ExprKind::If {
                cond,
                let_binding,
                then_branch,
                else_branch,
            } => self.emit_if(cond, let_binding.as_deref(), then_branch, else_branch.as_deref(), pre, expected, inferred),
            ExprKind::Match { scrutinee, arms } => {
                self.emit_match(scrutinee, arms, pre, expected, inferred)
            }
            ExprKind::Lambda { params, body, .. } => {
                let fn_ty = match expected {
                    Some(t @ Type::Fn { .. }) => t.clone(),
                    _ => inferred.clone(),
                };
                self.emit_lambda_value(params, body, &fn_ty, pre)
            }
            ExprKind::Try(inner) => {
                let it = self.expr_ty(inner.span);
                let iv = self.emit_expr(inner, pre, None);
                let tmp = self.fresh("try");
                let icty = self.c_type(&it);
                pre.push_str(&format!("  {} {} = {};\n", icty, tmp, iv));
                match &it {
                    Type::Result(ok, _) => {
                        let cur_rc = self.c_type(&self.cur_ret_ty.clone());
                        let err_field = if matches!(**ok, Type::Void) { "err" } else { "data.err" };
                        pre.push_str(&format!("  if (!{}.is_ok) {{\n", tmp));
                        self.emit_all_active_defers(pre);
                        if matches!(self.cur_ret_ty, Type::Result(_, _)) {
                            pre.push_str(&format!("    return {}_err({}.{});\n", cur_rc, tmp, err_field));
                        } else {
                            pre.push_str("    zk_panic_msg(\"[?] 错误传播中止\", __FILE__, __LINE__);\n");
                        }
                        pre.push_str("  }\n");
                        if matches!(**ok, Type::Void) {
                            String::new()
                        } else {
                            format!("{}.data.ok", tmp)
                        }
                    }
                    Type::Option(_) => {
                        pre.push_str(&format!(
                            "  if (!{}.is_some) zk_panic_msg(\"Option 为 null\", __FILE__, __LINE__);\n",
                            tmp
                        ));
                        format!("{}.val", tmp)
                    }
                    _ => tmp,
                }
            }
            ExprKind::Catch {
                expr: inner,
                err_var,
                handler,
            } => {
                let it = self.expr_ty(inner.span);
                let iv = self.emit_expr(inner, pre, None);
                let icty = self.c_type(&it);
                let tmp = self.fresh("res");
                let out_ty = inferred.clone();
                let octy = self.c_type(&out_ty);
                let is_void = octy == "void";
                let res_var = if is_void { String::new() } else { self.fresh("caught") };
                pre.push_str(&format!("  {} {} = {};\n", icty, tmp, iv));
                if !is_void {
                    pre.push_str(&format!("  {} {};\n", octy, res_var));
                }
                match &it {
                    Type::Result(ok, err) => {
                        pre.push_str(&format!("  if ({}.is_ok) {{\n", tmp));
                        if !is_void && !matches!(**ok, Type::Void) {
                            pre.push_str(&format!("    {} = {}.data.ok;\n", res_var, tmp));
                        }
                        pre.push_str("  } else {\n");
                        self.push_scope();
                        if let Some(ev) = err_var {
                            let ef = if matches!(**ok, Type::Void) { "err" } else { "data.err" };
                            self.bind_var(ev, format!("{}.{}", tmp, ef), (**err).clone());
                        }
                        let mut hpre = String::new();
                        let hv = self.emit_expr(handler, &mut hpre, if is_void { None } else { Some(&out_ty) });
                        self.pop_scope();
                        pre.push_str(&hpre);
                        if !is_void && !hv.is_empty() {
                            pre.push_str(&format!("    {} = {};\n", res_var, hv));
                        } else if !hv.is_empty() {
                            pre.push_str(&format!("    {};\n", hv));
                        }
                        pre.push_str("  }\n");
                    }
                    Type::Option(_) => {
                        pre.push_str(&format!("  if ({}.is_some) {{\n", tmp));
                        if !is_void {
                            pre.push_str(&format!("    {} = {}.val;\n", res_var, tmp));
                        }
                        pre.push_str("  } else {\n");
                        let mut hpre = String::new();
                        let hv = self.emit_expr(handler, &mut hpre, if is_void { None } else { Some(&out_ty) });
                        pre.push_str(&hpre);
                        if !is_void && !hv.is_empty() {
                            pre.push_str(&format!("    {} = {};\n", res_var, hv));
                        } else if !hv.is_empty() {
                            pre.push_str(&format!("    {};\n", hv));
                        }
                        pre.push_str("  }\n");
                    }
                    _ => {
                        if !is_void {
                            pre.push_str(&format!("  {} = {};\n", res_var, tmp));
                        }
                    }
                }
                res_var
            }
            ExprKind::OrReturn {
                expr: inner,
                return_expr,
            } => {
                let it = self.expr_ty(inner.span);
                let iv = self.emit_expr(inner, pre, None);
                let icty = self.c_type(&it);
                let tmp = self.fresh("orret");
                pre.push_str(&format!("  {} {} = {};\n", icty, tmp, iv));
                let cond = match &it {
                    Type::Result(_, _) => format!("!{}.is_ok", tmp),
                    Type::Option(_) => format!("!{}.is_some", tmp),
                    _ => "0".into(),
                };
                pre.push_str(&format!("  if ({}) {{\n", cond));
                let mut rpre = String::new();
                let rty = self.cur_ret_ty.clone();
                let rv = self.emit_expr(return_expr, &mut rpre, Some(&rty));
                pre.push_str(&rpre);
                self.emit_all_active_defers(pre);
                pre.push_str(&format!("    return {};\n  }}\n", rv));
                match &it {
                    Type::Result(ok, _) if !matches!(**ok, Type::Void) => format!("{}.data.ok", tmp),
                    Type::Option(_) => format!("{}.val", tmp),
                    _ => tmp,
                }
            }
            ExprKind::Spawn(inner) => self.emit_spawn(inner, pre, inferred),
            ExprKind::Await(inner) => self.emit_await(inner, pre, inferred),
            ExprKind::Move(inner) | ExprKind::Comptime(inner) => self.emit_expr(inner, pre, expected),
            ExprKind::AutoClone(inner) => {
                let it = self.expr_ty(inner.span);
                let iv = self.emit_expr(inner, pre, None);
                self.emit_clone(&iv, &it)
            }
            ExprKind::Placeholder => "0".into(),
        }
    }

    // ==================== Zero-Cost Loop Fusion (`filter`/`map`/`take` -> `sum`/`collect`/`any`/`all`/`find`/`count`) ====================

    fn try_emit_fused_pipeline(&mut self, expr: &Expr, pre: &mut String) -> Option<String> {
        #[derive(Clone)]
        enum Stage<'b> {
            Filter(&'b Expr),
            Map(&'b Expr),
            Take(&'b Expr),
        }

        enum Sink<'b> {
            Sum,
            Collect,
            Any(&'b Expr),
            All(&'b Expr),
            Find(&'b Expr),
            Count(Option<&'b Expr>),
        }

        let mut stages: Vec<Stage> = Vec::new();
        let mut sink = Sink::Collect;
        let mut cur = expr;

        if let ExprKind::MethodCall {
            receiver,
            method,
            args,
            ..
        } = &cur.kind
        {
            if method == "sum" && args.is_empty() {
                sink = Sink::Sum;
                cur = receiver;
            } else if method == "collect" && args.is_empty() {
                sink = Sink::Collect;
                cur = receiver;
            } else if method == "any" && args.len() == 1 {
                sink = Sink::Any(&args[0].value);
                cur = receiver;
            } else if method == "all" && args.len() == 1 {
                sink = Sink::All(&args[0].value);
                cur = receiver;
            } else if method == "find" && args.len() == 1 {
                sink = Sink::Find(&args[0].value);
                cur = receiver;
            } else if method == "count" && args.len() <= 1 {
                sink = Sink::Count(args.first().map(|a| &a.value));
                cur = receiver;
            } else if !matches!(method.as_str(), "filter" | "map" | "take") {
                return None;
            }
        } else {
            return None;
        }

        loop {
            if let ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } = &cur.kind
            {
                match method.as_str() {
                    "filter" if args.len() == 1 => {
                        stages.push(Stage::Filter(&args[0].value));
                        cur = receiver;
                        continue;
                    }
                    "map" if args.len() == 1 => {
                        stages.push(Stage::Map(&args[0].value));
                        cur = receiver;
                        continue;
                    }
                    "take" if args.len() == 1 => {
                        stages.push(Stage::Take(&args[0].value));
                        cur = receiver;
                        continue;
                    }
                    _ => break,
                }
            }
            break;
        }

        let is_special_sink = !matches!(sink, Sink::Collect | Sink::Sum);
        if stages.is_empty() && !is_special_sink {
            return None;
        }
        let src_ty = self.expr_ty(cur.span);
        let Type::Array(src_elem_ty) = src_ty.clone() else {
            return None;
        };
        stages.reverse();

        let final_ty = self.expr_ty(expr.span);
        let src_val = self.emit_expr(cur, pre, None);
        let src_c = self.c_type(&src_ty);
        let src_tmp = self.fresh("fuse_src");
        let idx = self.fresh("fi");

        pre.push_str("  /* [zk 零开销惰性循环融合: 无中间数组分配] */\n");
        pre.push_str(&format!("  {} {} = {};\n", src_c, src_tmp, src_val));

        let out_var = self.fresh("fuse_out");
        let take_cnt_var = self.fresh("fuse_taken");
        let has_take = stages.iter().any(|s| matches!(s, Stage::Take(_)));
        if has_take {
            pre.push_str(&format!("  int64_t {} = 0;\n", take_cnt_var));
        }

        match sink {
            Sink::Sum => {
                let sum_c = self.c_type(&final_ty);
                pre.push_str(&format!("  {} {} = 0;\n", sum_c, out_var));
            }
            Sink::Collect => {
                let out_c = self.c_type(&final_ty);
                pre.push_str(&format!("  {} {} = {}_new();\n", out_c, out_var, out_c));
            }
            Sink::Any(_) => {
                pre.push_str(&format!("  bool {} = false;\n", out_var));
            }
            Sink::All(_) => {
                pre.push_str(&format!("  bool {} = true;\n", out_var));
            }
            Sink::Find(_) => {
                let opt_c = self.c_type(&final_ty);
                pre.push_str(&format!("  {} {} = {}_none();\n", opt_c, out_var, opt_c));
            }
            Sink::Count(_) => {
                pre.push_str(&format!("  int64_t {} = 0;\n", out_var));
            }
        }

        let mut cur_elem_ty = (*src_elem_ty).clone();
        let cur_elem_c = self.c_type(&cur_elem_ty);
        let mut cur_var = self.fresh("fe");

        pre.push_str(&format!(
            "  for (int64_t {} = 0; {} < {}.len; {}++) {{\n    {} {} = {}.data[{}];\n",
            idx, idx, src_tmp, idx, cur_elem_c, cur_var, src_tmp, idx
        ));

        for st in stages {
            match st {
                Stage::Filter(pred_expr) => {
                    let mut ppre = String::new();
                    let cond = self.inline_unary_fn(pred_expr, &cur_var, &cur_elem_ty, &mut ppre, Some(&Type::Bool));
                    pre.push_str(&ppre);
                    pre.push_str(&format!("    if (!({})) continue;\n", cond));
                }
                Stage::Map(map_expr) => {
                    let next_ty = match self.expr_ty(map_expr.span) {
                        Type::Fn { ret, .. } if *ret != Type::Unknown => *ret,
                        _ => cur_elem_ty.clone(),
                    };
                    let mut mpre = String::new();
                    let mapped = self.inline_unary_fn(map_expr, &cur_var, &cur_elem_ty, &mut mpre, Some(&next_ty));
                    let next_c = self.c_type(&next_ty);
                    let next_var = self.fresh("fm");
                    pre.push_str(&mpre);
                    pre.push_str(&format!("    {} {} = {};\n", next_c, next_var, mapped));
                    cur_var = next_var;
                    cur_elem_ty = next_ty;
                }
                Stage::Take(n_expr) => {
                    let mut tpre = String::new();
                    let nv = self.emit_expr(n_expr, &mut tpre, Some(&Type::Int));
                    pre.push_str(&tpre);
                    pre.push_str(&format!(
                        "    if ({} >= ({})) break;\n    {}++;\n",
                        take_cnt_var, nv, take_cnt_var
                    ));
                }
            }
        }

        match sink {
            Sink::Sum => {
                pre.push_str(&format!("    {} += {};\n  }}\n", out_var, cur_var));
            }
            Sink::Collect => {
                let out_c = self.c_type(&final_ty);
                pre.push_str(&format!("    {}_push(&{}, {});\n  }}\n", out_c, out_var, cur_var));
            }
            Sink::Any(pred) => {
                let mut ppre = String::new();
                let cond = self.inline_unary_fn(pred, &cur_var, &cur_elem_ty, &mut ppre, Some(&Type::Bool));
                pre.push_str(&ppre);
                pre.push_str(&format!("    if ({}) {{ {} = true; break; }}\n  }}\n", cond, out_var));
            }
            Sink::All(pred) => {
                let mut ppre = String::new();
                let cond = self.inline_unary_fn(pred, &cur_var, &cur_elem_ty, &mut ppre, Some(&Type::Bool));
                pre.push_str(&ppre);
                pre.push_str(&format!("    if (!({})) {{ {} = false; break; }}\n  }}\n", cond, out_var));
            }
            Sink::Find(pred) => {
                let opt_c = self.c_type(&final_ty);
                let mut ppre = String::new();
                let cond = self.inline_unary_fn(pred, &cur_var, &cur_elem_ty, &mut ppre, Some(&Type::Bool));
                pre.push_str(&ppre);
                pre.push_str(&format!(
                    "    if ({}) {{ {} = {}_some({}); break; }}\n  }}\n",
                    cond, out_var, opt_c, cur_var
                ));
            }
            Sink::Count(opt_pred) => {
                if let Some(pred) = opt_pred {
                    let mut ppre = String::new();
                    let cond = self.inline_unary_fn(pred, &cur_var, &cur_elem_ty, &mut ppre, Some(&Type::Bool));
                    pre.push_str(&ppre);
                    pre.push_str(&format!("    if ({}) {}++;\n  }}\n", cond, out_var));
                } else {
                    pre.push_str(&format!("    {}++;\n  }}\n", out_var));
                }
            }
        }

        Some(out_var)
    }

    /// Inline a 1-arg lambda or function identifier directly into a fused C loop!
    fn inline_unary_fn(
        &mut self,
        fn_expr: &Expr,
        arg_c: &str,
        arg_ty: &Type,
        pre: &mut String,
        expected_ret: Option<&Type>,
    ) -> String {
        match &fn_expr.kind {
            ExprKind::Lambda { params, body, .. } => {
                self.push_scope();
                if let Some(p) = params.first() {
                    self.bind_var(&p.name, arg_c.to_string(), arg_ty.clone());
                }
                let res = self.emit_expr(body, pre, expected_ret);
                self.pop_scope();
                res
            }
            ExprKind::Ident(fname) => {
                // If it's a top-level user function, call it directly (checking structural mono!)
                if let Some(sig) = self.info.fn_sigs.get(fname).cloned() {
                    let cfn = self
                        .info
                        .mono_instances
                        .get(&(fname.clone(), vec![arg_ty.clone().widen()]))
                        .map(|m| format!("zk_fn_{}", m.mangled))
                        .unwrap_or_else(|| format!("zk_fn_{}", fname));
                    let coerced = if let Some(p0) = sig.params.first() {
                        if cfn.contains("__m") {
                            arg_c.to_string()
                        } else {
                            self.coerce(arg_c.to_string(), arg_ty, &p0.1, pre)
                        }
                    } else {
                        arg_c.to_string()
                    };
                    return format!("{}({})", cfn, coerced);
                }
                if let Some((cname, _)) = self.lookup_var(fname) {
                    return format!("{}.fn({}, {}.env)", cname, arg_c, cname);
                }
                format!("zk_fn_{}({})", fname, arg_c)
            }
            _ => {
                let fv = self.emit_expr(fn_expr, pre, None);
                let tmp = self.fresh("cl");
                let ft = self.expr_ty(fn_expr.span);
                let fc = self.c_type(&ft);
                pre.push_str(&format!("  {} {} = {};\n", fc, tmp, fv));
                format!("{}.fn({}, {}.env)", tmp, arg_c, tmp)
            }
        }
    }

    // ==================== Binary, Parallel Pipe `||>`, `is`, If, Match ====================

    fn emit_binary(
        &mut self,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        pre: &mut String,
        inferred: &Type,
    ) -> String {
        // Multi-Core Parallel Pipe `arr ||> fn`!
        if op == BinaryOp::ParPipe {
            return self.emit_parallel_pipe(left, right, pre, inferred);
        }

        if op == BinaryOp::Range || op == BinaryOp::RangeInc {
            let lv = self.emit_expr(left, pre, Some(&Type::Int));
            let rv = self.emit_expr(right, pre, Some(&Type::Int));
            return format!("zk_range_i64({}, {}, {})", lv, rv, op == BinaryOp::RangeInc);
        }

        if op == BinaryOp::NullCoalesce {
            let lt = self.expr_ty(left.span);
            let lv = self.emit_expr(left, pre, None);
            let lcty = self.c_type(&lt);
            let tmp = self.fresh("nc");
            let out_ty = inferred.clone();
            let octy = self.c_type(&out_ty);
            let res = self.fresh("nc_res");
            pre.push_str(&format!("  {} {} = {};\n  {} {};\n", lcty, tmp, lv, octy, res));
            match &lt {
                Type::Option(_) => {
                    pre.push_str(&format!("  if ({}.is_some) {{ {} = {}.val; }} else {{\n", tmp, res, tmp));
                    let rv = self.emit_expr(right, pre, Some(&out_ty));
                    pre.push_str(&format!("    {} = {};\n  }}\n", res, rv));
                }
                Type::Result(_, _) => {
                    pre.push_str(&format!("  if ({}.is_ok) {{ {} = {}.data.ok; }} else {{\n", tmp, res, tmp));
                    let rv = self.emit_expr(right, pre, Some(&out_ty));
                    pre.push_str(&format!("    {} = {};\n  }}\n", res, rv));
                }
                _ => {
                    pre.push_str(&format!("  {} = {};\n", res, tmp));
                }
            }
            return res;
        }

        let lt = self.expr_ty(left.span);
        let rt = self.expr_ty(right.span);
        let lv = self.emit_expr(left, pre, None);
        let rv = self.emit_expr(right, pre, None);

        if op == BinaryOp::Add && (lt == Type::Str || rt == Type::Str) {
            return format!("zk_str_concat({}, {})", lv, rv);
        }
        if matches!(op, BinaryOp::Eq | BinaryOp::Neq)
            && (matches!(lt, Type::Str | Type::LiteralStr(_))
                || matches!(rt, Type::Str | Type::LiteralStr(_)))
        {
            return if op == BinaryOp::Eq {
                format!("zk_str_eq({}, {})", lv, rv)
            } else {
                format!("(!zk_str_eq({}, {}))", lv, rv)
            };
        }
        if matches!(op, BinaryOp::Eq | BinaryOp::Neq) && (matches!(lt, Type::Option(_)) && rt == Type::Null) {
            return if op == BinaryOp::Eq {
                format!("(!({}).is_some)", lv)
            } else {
                format!("(({}).is_some)", lv)
            };
        }

        let sym = match op {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Neq => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Lte => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Gte => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
            _ => "+",
        };
        format!("(({}) {} ({}))", lv, sym, rv)
    }

    fn emit_parallel_pipe(
        &mut self,
        left: &Expr,
        right: &Expr,
        pre: &mut String,
        inferred: &Type,
    ) -> String {
        let src_ty = self.expr_ty(left.span);
        let src_elem = match &src_ty {
            Type::Array(i) => (**i).clone(),
            _ => Type::Int,
        };
        let out_elem = match inferred {
            Type::Array(i) => (**i).clone(),
            _ => src_elem.clone(),
        };

        let src_c = self.c_type(&src_ty);
        let out_c = self.c_type(inferred);
        let se_c = self.c_type(&src_elem);
        let oe_c = self.c_type(&out_elem);

        let id = self.lambda_counter;
        self.lambda_counter += 1;
        let ctx_name = format!("zk_par_ctx_{}", id);
        let worker_name = format!("zk_par_fn_{}", id);

        // Capture visible immutable variables for RHS lambda if needed
        let visible = self.all_visible_vars();
        let mut ctx_fields = format!("  {}* in_data;\n  {}* out_data;\n", se_c, oe_c);
        for (zk, _cn, ty) in &visible {
            let ct = self.c_type(ty);
            ctx_fields.push_str(&format!("  {} cap_{};\n", ct, zk));
        }
        self.helper_fns
            .push_str(&format!("typedef struct {} {{\n{}}} {};\n", ctx_name, ctx_fields, ctx_name));

        let mut wbody = String::new();
        wbody.push_str(&format!("  {}* _c = ({}*)_raw;\n", ctx_name, ctx_name));
        wbody.push_str(&format!(
            "  for (int64_t _i = _start; _i < _end; _i++) {{\n    {} _elem = _c->in_data[_i];\n",
            se_c
        ));

        self.push_scope();
        for (zk, _cn, ty) in &visible {
            self.bind_var(zk, format!("_c->cap_{}", zk), ty.clone());
        }
        let mut ipre = String::new();
        let res_expr = self.inline_unary_fn(right, "_elem", &src_elem, &mut ipre, Some(&out_elem));
        self.pop_scope();

        wbody.push_str(&ipre);
        wbody.push_str(&format!("    _c->out_data[_i] = {};\n  }}\n", res_expr));
        self.helper_fns.push_str(&format!(
            "static void {}(int64_t _start, int64_t _end, void* _raw) {{\n{}}}\n\n",
            worker_name, wbody
        ));

        let src_val = self.emit_expr(left, pre, None);
        let stmp = self.fresh("par_in");
        let otmp = self.fresh("par_out");
        let ctmp = self.fresh("par_ctx");
        pre.push_str("  /* [zk 多核并行管道 ||>: 真 OS 线程池并行执行] */\n");
        pre.push_str(&format!("  {} {} = {};\n", src_c, stmp, src_val));
        pre.push_str(&format!(
            "  {} {} = {}_with_cap({}.len > 0 ? {}.len : 1);\n  {}.len = {}.len;\n",
            out_c, otmp, out_c, stmp, stmp, otmp, stmp
        ));
        pre.push_str(&format!(
            "  {} {}; {}.in_data = {}.data; {}.out_data = {}.data;\n",
            ctx_name, ctmp, ctmp, stmp, ctmp, otmp
        ));
        for (zk, cn, _) in &visible {
            pre.push_str(&format!("  {}.cap_{} = {};\n", ctmp, zk, cn));
        }
        pre.push_str(&format!(
            "  zk_parallel_for({}.len, {}, &{});\n",
            stmp, worker_name, ctmp
        ));
        otmp
    }

    fn emit_is_type(&mut self, inner: &Expr, target: &TypeExpr, pre: &mut String) -> String {
        let it = self.expr_ty(inner.span);
        let iv = self.emit_expr(inner, pre, None);
        if let TypeExpr::Named { name, .. } = target {
            match name.as_str() {
                "Ok" => return format!("({}).is_ok", iv),
                "Err" => return format!("(!({}).is_ok)", iv),
                "Some" => return format!("({}).is_some", iv),
                "None" => return format!("(!({}).is_some)", iv),
                _ => {}
            }
        }
        let target_ty = crate::types::resolve_type_expr(target, &self.info.type_aliases)
            .unwrap_or(Type::Unknown);
        match &it {
            Type::Union(alts) => {
                if alts.iter().all(|a| matches!(a, Type::LiteralStr(_))) {
                    if let Type::LiteralStr(s) = target_ty {
                        return format!("zk_str_eq({}, zk_str_lit({}, {}LL))", iv, c_str_lit(&s), s.len());
                    }
                    return "true".into();
                }
                let matched_tags: Vec<String> = alts
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.is_assignable_to(&target_ty) || target_ty.is_assignable_to(a))
                    .map(|(idx, _)| format!("(({}).tag == {})", iv, idx))
                    .collect();
                if matched_tags.is_empty() {
                    "false".into()
                } else {
                    format!("({})", matched_tags.join(" || "))
                }
            }
            Type::Option(_) => {
                if target_ty == Type::Null {
                    format!("(!({}).is_some)", iv)
                } else {
                    format!("(({}).is_some)", iv)
                }
            }
            _ => {
                if it.is_assignable_to(&target_ty) {
                    "true".into()
                } else {
                    "false".into()
                }
            }
        }
    }

    fn emit_if(
        &mut self,
        cond: &Expr,
        let_binding: Option<&str>,
        then_branch: &Block,
        else_branch: Option<&Expr>,
        pre: &mut String,
        expected: Option<&Type>,
        inferred: &Type,
    ) -> String {
        let res_ty = if else_branch.is_some() {
            expected.unwrap_or(inferred).clone()
        } else {
            Type::Void
        };
        let res_c = self.c_type(&res_ty);
        let res_var = if res_c != "void" {
            let r = self.fresh("if");
            pre.push_str(&format!("  {} {};\n", res_c, r));
            Some(r)
        } else {
            None
        };

        if let Some(bind_nm) = let_binding {
            let ct = self.expr_ty(cond.span);
            let cv = self.emit_expr(cond, pre, None);
            let ccty = self.c_type(&ct);
            let tmp = self.fresh("iflet");
            pre.push_str(&format!("  {} {} = {};\n", ccty, tmp, cv));
            let (check, val_expr, inner_ty) = match &ct {
                Type::Option(i) => (format!("{}.is_some", tmp), format!("{}.val", tmp), (**i).clone()),
                Type::Result(ok, _) => (format!("{}.is_ok", tmp), format!("{}.data.ok", tmp), (**ok).clone()),
                _ => ("true".into(), tmp.clone(), ct.clone()),
            };
            pre.push_str(&format!("  if ({}) {{\n", check));
            self.push_scope();
            let b_cname = self.fresh(bind_nm);
            let icty = self.c_type(&inner_ty);
            pre.push_str(&format!("    {} {} = {};\n", icty, b_cname, val_expr));
            self.bind_var(bind_nm, b_cname, inner_ty);
            if let Some(tv) = self.emit_block_stmts(then_branch, pre, if res_c != "void" { Some(&res_ty) } else { None }) {
                if let Some(rv) = &res_var {
                    pre.push_str(&format!("    {} = {};\n", rv, tv));
                } else if !tv.is_empty() {
                    pre.push_str(&format!("    {};\n", tv));
                }
            }
            self.pop_scope();
            if let Some(eb) = else_branch {
                pre.push_str("  } else {\n");
                let ev = self.emit_expr(eb, pre, if res_c != "void" { Some(&res_ty) } else { None });
                if let Some(rv) = &res_var {
                    pre.push_str(&format!("    {} = {};\n", rv, ev));
                } else if !ev.is_empty() {
                    pre.push_str(&format!("    {};\n", ev));
                }
            }
            pre.push_str("  }\n");
            return res_var.unwrap_or_default();
        }

        // Control-flow type narrowing for `if (x is T)`!
        let narrow = if let ExprKind::IsType { expr: inner, target } = &cond.kind {
            if let ExprKind::Ident(vn) = &inner.kind {
                crate::types::resolve_type_expr(target, &self.info.type_aliases)
                    .ok()
                    .and_then(|tt| self.lookup_var(vn).map(|(cn, ot)| (vn.clone(), cn, ot, tt)))
            } else {
                None
            }
        } else {
            None
        };

        let cv = self.emit_expr(cond, pre, Some(&Type::Bool));
        pre.push_str(&format!("  if ({}) {{\n", cv));
        self.push_scope();
        if let Some((ref vn, ref orig_cn, ref orig_ty, ref target_ty)) = narrow {
            self.bind_narrowed_union(vn, orig_cn, orig_ty, target_ty, true, pre);
        }
        if let Some(tv) = self.emit_block_stmts(then_branch, pre, if res_c != "void" { Some(&res_ty) } else { None }) {
            if let Some(rv) = &res_var {
                pre.push_str(&format!("    {} = {};\n", rv, tv));
            } else if !tv.is_empty() {
                pre.push_str(&format!("    {};\n", tv));
            }
        }
        self.pop_scope();

        if let Some(eb) = else_branch {
            pre.push_str("  } else {\n");
            self.push_scope();
            if let Some((ref vn, ref orig_cn, ref orig_ty, ref target_ty)) = narrow {
                self.bind_narrowed_union(vn, orig_cn, orig_ty, target_ty, false, pre);
            }
            let ev = self.emit_expr(eb, pre, if res_c != "void" { Some(&res_ty) } else { None });
            if let Some(rv) = &res_var {
                pre.push_str(&format!("    {} = {};\n", rv, ev));
            } else if !ev.is_empty() {
                pre.push_str(&format!("    {};\n", ev));
            }
            self.pop_scope();
            pre.push_str("  }\n");
        } else {
            pre.push_str("  }\n");
            // Early-return narrowing: `if (x is A) { return ... }` -> narrow `x` for rest of scope!
            if then_branch.stmts.iter().any(|s| matches!(s, Stmt::Return(_, _))) {
                if let Some((ref vn, ref orig_cn, ref orig_ty, ref target_ty)) = narrow {
                    self.bind_narrowed_union(vn, orig_cn, orig_ty, target_ty, false, pre);
                }
            }
        }

        res_var.unwrap_or_default()
    }

    fn bind_narrowed_union(
        &mut self,
        vn: &str,
        orig_cn: &str,
        orig_ty: &Type,
        target_ty: &Type,
        positive: bool,
        pre: &mut String,
    ) {
        if let Type::Union(alts) = orig_ty {
            if alts.iter().all(|a| matches!(a, Type::LiteralStr(_))) {
                return;
            }
            let matched: Vec<(usize, Type)> = alts
                .iter()
                .enumerate()
                .filter(|(_, a)| {
                    let hit = a.is_assignable_to(target_ty) || target_ty.is_assignable_to(a);
                    if positive { hit } else { !hit }
                })
                .map(|(i, a)| (i, a.clone()))
                .collect();
            if matched.len() == 1 {
                let (idx, mty) = &matched[0];
                let ncn = self.fresh(vn);
                let mcty = self.c_type(mty);
                pre.push_str(&format!("    {} {} = {}.data.v{};\n", mcty, ncn, orig_cn, idx));
                self.bind_var(vn, ncn, mty.clone());
            } else if matched.len() > 1 {
                // Re-pack remaining subset into smaller narrowed union if needed
                let sub_ty = Type::make_union(matched.iter().map(|(_, t)| t.clone()).collect());
                if sub_ty != *orig_ty {
                    let sub_c = self.c_type(&sub_ty);
                    let ncn = self.fresh(vn);
                    pre.push_str(&format!("    {} {}; memset(&{}, 0, sizeof({}));\n", sub_c, ncn, ncn, ncn));
                    if let Type::Union(sub_alts) = &sub_ty {
                        for (orig_idx, mty) in &matched {
                            if let Some(new_idx) = sub_alts.iter().position(|sa| sa == mty) {
                                pre.push_str(&format!(
                                    "    if ({}.tag == {}) {{ {}.tag = {}; {}.data.v{} = {}.data.v{}; }}\n",
                                    orig_cn, orig_idx, ncn, new_idx, ncn, new_idx, orig_cn, orig_idx
                                ));
                            }
                        }
                    }
                    self.bind_var(vn, ncn, sub_ty);
                }
            }
        } else if let Type::Option(inner) = orig_ty {
            if (positive && *target_ty != Type::Null) || (!positive && *target_ty == Type::Null) {
                let ncn = self.fresh(vn);
                let icty = self.c_type(inner);
                pre.push_str(&format!("    {} {} = {}.val;\n", icty, ncn, orig_cn));
                self.bind_var(vn, ncn, (**inner).clone());
            }
        }
    }

    fn emit_match(
        &mut self,
        scrutinee: &Expr,
        arms: &[MatchArm],
        pre: &mut String,
        expected: Option<&Type>,
        inferred: &Type,
    ) -> String {
        let st = self.expr_ty(scrutinee.span);
        let sv = self.emit_expr(scrutinee, pre, None);
        let scty = self.c_type(&st);
        let stmp = self.fresh("scr");
        pre.push_str(&format!("  {} {} = {};\n", scty, stmp, sv));

        let res_ty = expected.unwrap_or(inferred).clone();
        let res_c = self.c_type(&res_ty);
        let res_var = if res_c != "void" {
            let r = self.fresh("mres");
            pre.push_str(&format!("  {} {}; memset(&{}, 0, sizeof({}));\n", res_c, r, r, r));
            Some(r)
        } else {
            None
        };

        let matched_flag = self.fresh("mhit");
        pre.push_str(&format!("  bool {} = false;\n", matched_flag));

        for arm in arms {
            let mut pat_binds = String::new();
            self.push_scope();
            let cond = self.emit_pattern_match(&arm.pattern, &stmp, &st, &mut pat_binds);
            pre.push_str(&format!("  if (!{} && ({})) {{\n", matched_flag, cond));
            pre.push_str(&pat_binds);

            if let Some(g) = &arm.guard {
                let mut gpre = String::new();
                let gv = self.emit_expr(g, &mut gpre, Some(&Type::Bool));
                pre.push_str(&gpre);
                pre.push_str(&format!("    if ({}) {{\n", gv));
                pre.push_str(&format!("      {} = true;\n", matched_flag));
                let mut bpre = String::new();
                let bv = self.emit_expr(&arm.body, &mut bpre, if res_c != "void" { Some(&res_ty) } else { None });
                pre.push_str(&bpre);
                if let Some(rv) = &res_var {
                    pre.push_str(&format!("      {} = {};\n", rv, bv));
                }
                pre.push_str("    }\n");
            } else {
                pre.push_str(&format!("    {} = true;\n", matched_flag));
                let mut bpre = String::new();
                let bv = self.emit_expr(&arm.body, &mut bpre, if res_c != "void" { Some(&res_ty) } else { None });
                pre.push_str(&bpre);
                if let Some(rv) = &res_var {
                    pre.push_str(&format!("    {} = {};\n", rv, bv));
                }
            }
            self.pop_scope();
            pre.push_str("  }\n");
        }

        res_var.unwrap_or_default()
    }

    fn emit_pattern_match(
        &mut self,
        pat: &Pattern,
        val_c: &str,
        val_ty: &Type,
        binds: &mut String,
    ) -> String {
        match pat {
            Pattern::Wildcard(_) => "true".into(),
            Pattern::Ident(nm, _) => {
                let cname = self.fresh(nm);
                let ct = self.c_type(val_ty);
                binds.push_str(&format!("    {} {} = {};\n", ct, cname, val_c));
                self.bind_var(nm, cname, val_ty.clone());
                "true".into()
            }
            Pattern::Int(n, _) => format!("({} == {}LL)", val_c, n),
            Pattern::Float(f, _) => format!("({} == {})", val_c, f),
            Pattern::Bool(b, _) => format!("({} == {})", val_c, if *b { "true" } else { "false" }),
            Pattern::Null(_) => {
                if matches!(val_ty, Type::Option(_)) {
                    format!("(!{}.is_some)", val_c)
                } else {
                    format!("({} == 0)", val_c)
                }
            }
            Pattern::String(s, _) => {
                format!("zk_str_eq({}, zk_str_lit({}, {}LL))", val_c, c_str_lit(s), s.len())
            }
            Pattern::Range {
                start,
                end,
                inclusive,
                ..
            } => {
                let mut parts = Vec::new();
                if let Some(s) = start {
                    parts.push(format!("({} >= {}LL)", val_c, s));
                }
                if let Some(e) = end {
                    let op = if *inclusive { "<=" } else { "<" };
                    parts.push(format!("({} {} {}LL)", val_c, op, e));
                }
                if parts.is_empty() {
                    "true".into()
                } else {
                    format!("({})", parts.join(" && "))
                }
            }
            Pattern::Or(alts, _) => {
                let cs: Vec<String> = alts
                    .iter()
                    .map(|p| self.emit_pattern_match(p, val_c, val_ty, binds))
                    .collect();
                format!("({})", cs.join(" || "))
            }
            Pattern::IsType(te, _) => {
                let tt = crate::types::resolve_type_expr(te, &self.info.type_aliases)
                    .unwrap_or(Type::Unknown);
                if let Type::Union(alts) = val_ty {
                    if let Some((idx, _)) = alts
                        .iter()
                        .enumerate()
                        .find(|(_, a)| a.is_assignable_to(&tt))
                    {
                        return format!("({}.tag == {})", val_c, idx);
                    }
                }
                "false".into()
            }
            Pattern::Variant {
                variant, bindings, ..
            } => match (val_ty, variant.as_str()) {
                (Type::Result(ok, _), "Ok") => {
                    if let Some(b) = bindings.first() {
                        if !matches!(**ok, Type::Void) {
                            self.emit_pattern_match(b, &format!("{}.data.ok", val_c), ok, binds);
                        }
                    }
                    format!("({}.is_ok)", val_c)
                }
                (Type::Result(ok, err), "Err") => {
                    let ef = if matches!(**ok, Type::Void) { "err" } else { "data.err" };
                    if let Some(b) = bindings.first() {
                        self.emit_pattern_match(b, &format!("{}.{}", val_c, ef), err, binds);
                    }
                    format!("(!{}.is_ok)", val_c)
                }
                (Type::Option(inner), "Some") => {
                    if let Some(b) = bindings.first() {
                        self.emit_pattern_match(b, &format!("{}.val", val_c), inner, binds);
                    }
                    format!("({}.is_some)", val_c)
                }
                (Type::Option(_), "None") => format!("(!{}.is_some)", val_c),
                (Type::Enum { variants, .. }, vn) => {
                    if let Some((vi, (_, vfields))) =
                        variants.iter().enumerate().find(|(_, (n, _))| n == vn)
                    {
                        for (fi, (b, (_, ft))) in bindings.iter().zip(vfields.iter()).enumerate() {
                            self.emit_pattern_match(
                                b,
                                &format!("{}.data.v{}.f{}", val_c, vi, fi),
                                ft,
                                binds,
                            );
                        }
                        format!("({}.tag == {})", val_c, vi)
                    } else {
                        "false".into()
                    }
                }
                _ => "false".into(),
            },
            Pattern::Struct { fields, .. } => {
                let mut conds = Vec::new();
                for (fnm, fpat) in fields {
                    let ft = match val_ty {
                        Type::Object(m) => m.get(fnm).cloned().unwrap_or(Type::Int),
                        _ => Type::Int,
                    };
                    let c = self.emit_pattern_match(fpat, &format!("{}.{}", val_c, fnm), &ft, binds);
                    conds.push(c);
                }
                if conds.is_empty() {
                    "true".into()
                } else {
                    format!("({})", conds.join(" && "))
                }
            }
        }
    }

    // ==================== Calls, Builtins, Stdlib, Lambdas, Spawn/Await ====================

    fn emit_call(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        pre: &mut String,
        expected: Option<&Type>,
        inferred: &Type,
    ) -> String {
        if let ExprKind::Ident(nm) = &callee.kind {
            // Special constructors
            if nm == "Ok" {
                let rty = expected.unwrap_or(inferred).clone();
                let rc = self.c_type(&rty);
                if let Type::Result(ok, _) = &rty {
                    if matches!(**ok, Type::Void) {
                        return format!("{}_ok()", rc);
                    }
                    let v = args
                        .first()
                        .map(|a| self.emit_expr(&a.value, pre, Some(ok)))
                        .unwrap_or_else(|| "0".into());
                    return format!("{}_ok({})", rc, v);
                }
                return format!("{}_ok(0)", rc);
            }
            if nm == "Err" {
                let rty = expected.unwrap_or(inferred).clone();
                let rc = self.c_type(&rty);
                let err_t = match &rty {
                    Type::Result(_, e) => Some((**e).clone()),
                    _ => Some(Type::Str),
                };
                let v = args
                    .first()
                    .map(|a| self.emit_expr(&a.value, pre, err_t.as_ref()))
                    .unwrap_or_else(|| "zk_str_lit(\"error\", 5LL)".into());
                return format!("{}_err({})", rc, v);
            }
            if nm == "Some" {
                let oty = expected.unwrap_or(inferred).clone();
                let oc = self.c_type(&oty);
                let inner_t = match &oty {
                    Type::Option(i) => Some((**i).clone()),
                    _ => None,
                };
                let v = args
                    .first()
                    .map(|a| self.emit_expr(&a.value, pre, inner_t.as_ref()))
                    .unwrap_or_else(|| "0".into());
                return format!("{}_some({})", oc, v);
            }

            // Builtin global functions
            match nm.as_str() {
                "print" | "println" => {
                    if let Some(a) = args.first() {
                        let at = self.expr_ty(a.value.span);
                        let av = self.emit_expr(&a.value, pre, None);
                        match at {
                            Type::Int | Type::LiteralInt(_) => return format!("zk_print_i64({})", av),
                            Type::Float => return format!("zk_print_f64({})", av),
                            Type::Bool => return format!("zk_print_bool({})", av),
                            Type::Str | Type::LiteralStr(_) => return format!("zk_print_str({})", av),
                            _ => {
                                let sv = self.emit_to_string(&av, &at, None, pre);
                                return format!("zk_print_str({})", sv);
                            }
                        }
                    }
                    return "zk_print_str(zk_str_lit(\"\", 0LL))".into();
                }
                "assert" => {
                    let cv = args
                        .first()
                        .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Bool)))
                        .unwrap_or_else(|| "true".into());
                    let msg = args
                        .get(1)
                        .map(|a| match &a.value.kind {
                            ExprKind::String(s) => s.clone(),
                            _ => "断言条件为假".into(),
                        })
                        .unwrap_or_else(|| "断言条件为假".into());
                    let (zf, zl) = self.zk_loc(callee.span);
                    return format!("zk_assert_cond(({}), {}, {}, {})", cv, c_str_lit(&msg), c_str_lit(&zf), zl);
                }
                "assertEq" => {
                    if args.len() >= 2 {
                        let lt = self.expr_ty(args[0].value.span);
                        let lv = self.emit_expr(&args[0].value, pre, None);
                        let rv = self.emit_expr(&args[1].value, pre, None);
                        let eq = if matches!(lt, Type::Str | Type::LiteralStr(_)) {
                            format!("zk_str_eq({}, {})", lv, rv)
                        } else {
                            format!("(({}) == ({}))", lv, rv)
                        };
                        let (zf, zl) = self.zk_loc(callee.span);
                        return format!("zk_assert_cond({}, \"assertEq 两侧值不相等\", {}, {})", eq, c_str_lit(&zf), zl);
                    }
                }
                "panic" => {
                    let mv = args
                        .first()
                        .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Str)))
                        .unwrap_or_else(|| "zk_str_lit(\"panic\", 5LL)".into());
                    let (zf, zl) = self.zk_loc(callee.span);
                    return format!("zk_panic_msg(zk_str_cstr({}), {}, {})", mv, c_str_lit(&zf), zl);
                }
                "len" => {
                    let av = args
                        .first()
                        .map(|a| self.emit_expr(&a.value, pre, None))
                        .unwrap_or_else(|| "0".into());
                    return format!("({}).len", av);
                }
                "toString" => {
                    if let Some(a) = args.first() {
                        let at = self.expr_ty(a.value.span);
                        let av = self.emit_expr(&a.value, pre, None);
                        return self.emit_to_string(&av, &at, None, pre);
                    }
                }
                "parseInt" => {
                    let sv = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                    return format!("zk_parse_i64({})", sv);
                }
                "parseFloat" => {
                    let sv = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                    return format!("zk_parse_f64({})", sv);
                }
                "abs" => {
                    let v = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                    return format!("(({}) < 0 ? -({}) : ({}))", v, v, v);
                }
                "min" => {
                    let a = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                    let b = self.emit_expr(&args[1].value, pre, Some(&Type::Int));
                    return format!("(({}) < ({}) ? ({}) : ({}))", a, b, a, b);
                }
                "max" => {
                    let a = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                    let b = self.emit_expr(&args[1].value, pre, Some(&Type::Int));
                    return format!("(({}) > ({}) ? ({}) : ({}))", a, b, a, b);
                }
                "clamp" => {
                    let v = self.emit_expr(&args[0].value, pre, Some(&Type::Float));
                    let lo = self.emit_expr(&args[1].value, pre, Some(&Type::Float));
                    let hi = self.emit_expr(&args[2].value, pre, Some(&Type::Float));
                    return format!("(({}) < ({}) ? ({}) : (({}) > ({}) ? ({}) : ({})))", v, lo, lo, v, hi, hi, v);
                }
                "nowMs" => return "zk_time_now_ms()".into(),
                "sleepMs" => {
                    let v = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                    return format!("zk_time_sleep_ms({})", v);
                }
                "envGet" => {
                    let v = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                    return format!("zk_env_get({})", v);
                }
                "args" => return "zk_args()".into(),
                "channel" => return "zk_chan_i64_new()".into(),
                "mutex" => {
                    let v = args
                        .first()
                        .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Int)))
                        .unwrap_or_else(|| "0LL".into());
                    return format!("zk_mtx_i64_new({})", v);
                }
                _ => {}
            }

            // User-defined or extern C function call (supports named & default parameters + structural mono!)
            if let Some(sig) = self.info.fn_sigs.get(nm).cloned() {
                let user_decl = self.user_fns.get(nm).cloned();
                let mut ordered_arg_vals = Vec::new();
                let mut concrete_arg_types = Vec::new();

                // First check if a structural or generic monomorphized specialization exists
                let raw_arg_types: Vec<Type> = args
                    .iter()
                    .map(|a| self.expr_ty(a.value.span).widen())
                    .collect();
                let mono_spec = self
                    .info
                    .mono_instances
                    .get(&(nm.clone(), raw_arg_types.clone()))
                    .cloned();
                let mono_name = mono_spec.as_ref().map(|m| m.mangled.clone());

                for (pi, (pname, pty, _, _, _)) in sig.params.iter().enumerate() {
                    let provided = args
                        .iter()
                        .find(|a| a.name.as_deref() == Some(pname.as_str()))
                        .or_else(|| {
                            let pos_args: Vec<&CallArg> =
                                args.iter().filter(|a| a.name.is_none()).collect();
                            pos_args.get(pi).copied()
                        });
                    if let Some(arg) = provided {
                        let at = self.expr_ty(arg.value.span);
                        concrete_arg_types.push(at.clone());
                        let target_t = if mono_name.is_some() { None } else { Some(pty) };
                        let mut av = self.emit_expr(&arg.value, pre, target_t);
                        // For extern C functions taking `string`, convert `zk_str` -> `const char*`!
                        if sig.is_extern_c && *pty == Type::Str {
                            av = format!("zk_str_cstr({})", av);
                        }
                        ordered_arg_vals.push(av);
                    } else if let Some(def_e) = user_decl
                        .as_ref()
                        .and_then(|ud| ud.params.get(pi))
                        .and_then(|p| p.default.as_ref())
                    {
                        ordered_arg_vals.push(self.emit_expr(def_e, pre, Some(pty)));
                    } else {
                        ordered_arg_vals.push("0".into());
                    }
                }

                let cfn = if let Some(m) = mono_name {
                    format!("zk_fn_{}", m)
                } else if let Some(cn) = &sig.c_name {
                    cn.clone()
                } else {
                    format!("zk_fn_{}", nm)
                };
                let call_str = format!("{}({})", cfn, ordered_arg_vals.join(", "));
                if sig.is_extern_c && sig.ret == Type::Str {
                    return format!("zk_str_from_cstr({})", call_str);
                }
                return call_str;
            }
        }

        // Closure / indirect function call
        let ct = self.expr_ty(callee.span);
        let cv = self.emit_expr(callee, pre, None);
        let cty = self.c_type(&ct);
        let ftmp = self.fresh("fn");
        pre.push_str(&format!("  {} {} = {};\n", cty, ftmp, cv));
        let mut avals: Vec<String> = args
            .iter()
            .map(|a| self.emit_expr(&a.value, pre, None))
            .collect();
        avals.push(format!("{}.env", ftmp));
        format!("{}.fn({})", ftmp, avals.join(", "))
    }

    fn emit_method_call(
        &mut self,
        receiver: &Expr,
        method: &str,
        type_args: &[TypeExpr],
        args: &[CallArg],
        optional: bool,
        pre: &mut String,
        inferred: &Type,
    ) -> String {
        // Stdlib module calls
        if let ExprKind::Ident(mod_nm) = &receiver.kind {
            if let Some(res) = self.emit_stdlib_call(mod_nm, method, args, pre) {
                return res;
            }
            // Enum variant constructor with payload: `Role.Member(3)`
            if let Some(ref ety @ Type::Enum { ref variants, .. }) = self.info.enums.get(mod_nm).cloned() {
                if let Some((vi, (_, vfields))) = variants.iter().enumerate().find(|(_, (n, _))| n == method) {
                    let ecty = self.c_type(ety);
                    let tmp = self.fresh("ev");
                    pre.push_str(&format!(
                        "  {} {}; memset(&{}, 0, sizeof({})); {}.tag = {};\n",
                        ecty, tmp, tmp, tmp, tmp, vi
                    ));
                    for (fi, (a, (_, ft))) in args.iter().zip(vfields.iter()).enumerate() {
                        let av = self.emit_expr(&a.value, pre, Some(ft));
                        pre.push_str(&format!("  {}.data.v{}.f{} = {};\n", tmp, vi, fi, av));
                    }
                    return tmp;
                }
            }
        }

        let rec_ty_raw = self.expr_ty(receiver.span);
        let rec_val_raw = self.emit_expr(receiver, pre, None);

        // Optional chaining method call `opt?.method(...)`
        let (rec_ty, rec_val, opt_guard) = if optional {
            if let Type::Option(inner) = rec_ty_raw.clone() {
                let otmp = self.fresh("optm");
                let octy = self.c_type(&rec_ty_raw);
                pre.push_str(&format!("  {} {} = {};\n", octy, otmp, rec_val_raw));
                (*inner, format!("{}.val", otmp), Some(otmp))
            } else {
                (rec_ty_raw, rec_val_raw, None)
            }
        } else {
            (rec_ty_raw, rec_val_raw, None)
        };

        let call_expr = match (&rec_ty, method) {
            // Array methods
            (Type::Array(_), "sum") => {
                if matches!(rec_ty, Type::Array(ref i) if **i == Type::Float) {
                    format!("zk_arr_f64_sum({})", rec_val)
                } else {
                    format!("zk_arr_i64_sum({})", rec_val)
                }
            }
            (Type::Array(elem), "push") => {
                let ac = self.c_type(&rec_ty);
                let lval = self.emit_lvalue(receiver, pre);
                let av = self.emit_expr(&args[0].value, pre, Some(elem));
                format!("{}_push(&{}, {})", ac, lval, av)
            }
            (Type::Array(_), "join") => {
                let sep = args
                    .first()
                    .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Str)))
                    .unwrap_or_else(|| "zk_str_lit(\"\", 0LL)".into());
                format!("zk_arr_str_join({}, {})", rec_val, sep)
            }
            (Type::Array(_), "contains") => {
                let v = self.emit_expr(&args[0].value, pre, None);
                if matches!(rec_ty, Type::Array(ref i) if **i == Type::Str) {
                    format!("zk_arr_str_contains({}, {})", rec_val, v)
                } else {
                    format!("zk_arr_i64_contains({}, {})", rec_val, v)
                }
            }
            (Type::Array(_), "reverse" | "clone" | "sort" | "unique") => {
                let ac = self.c_type(&rec_ty);
                format!("{}_{}({})", ac, method, rec_val)
            }
            (Type::Array(_), "first") => {
                let opt_c = self.c_type(inferred);
                let ac = self.c_type(&rec_ty);
                let tmp = self.fresh("fst");
                pre.push_str(&format!("  {} {} = {};\n", ac, tmp, rec_val));
                format!("({}.len > 0 ? {}_some({}.data[0]) : {}_none())", tmp, opt_c, tmp, opt_c)
            }
            (Type::Array(_), "last") => {
                let opt_c = self.c_type(inferred);
                let ac = self.c_type(&rec_ty);
                let tmp = self.fresh("lst");
                pre.push_str(&format!("  {} {} = {};\n", ac, tmp, rec_val));
                format!("({}.len > 0 ? {}_some({}.data[{}.len - 1]) : {}_none())", tmp, opt_c, tmp, tmp, opt_c)
            }
            (Type::Array(elem), "flatMap") => {
                let out_c = self.c_type(inferred);
                let out_tmp = self.fresh("fm_out");
                let src_c = self.c_type(&rec_ty);
                let src_tmp = self.fresh("fm_src");
                let idx = self.fresh("fmi");
                let jdx = self.fresh("fmj");
                let ec = self.c_type(elem);
                let evar = self.fresh("fme");
                pre.push_str(&format!(
                    "  {} {} = {};\n  {} {} = {}_new();\n  for (int64_t {} = 0; {} < {}.len; {}++) {{\n    {} {} = {}.data[{}];\n",
                    src_c, src_tmp, rec_val, out_c, out_tmp, out_c, idx, idx, src_tmp, idx, ec, evar, src_tmp, idx
                ));
                let mut ipre = String::new();
                let sub_arr = self.inline_unary_fn(&args[0].value, &evar, elem, &mut ipre, Some(inferred));
                let sub_tmp = self.fresh("fmsub");
                pre.push_str(&ipre);
                pre.push_str(&format!(
                    "    {} {} = {};\n    for (int64_t {} = 0; {} < {}.len; {}++) {}_push(&{}, {}.data[{}]);\n  }}\n",
                    out_c, sub_tmp, sub_arr, jdx, jdx, sub_tmp, jdx, out_c, out_tmp, sub_tmp, jdx
                ));
                out_tmp
            }
            (Type::Array(_elem), "zip") => {
                let other_ty = self.expr_ty(args[0].value.span);
                let other_val = self.emit_expr(&args[0].value, pre, None);
                let ac = self.c_type(&rec_ty);
                let bc = self.c_type(&other_ty);
                let out_c = self.c_type(inferred);
                let tup_ty = match inferred {
                    Type::Array(i) => (**i).clone(),
                    _ => Type::Unknown,
                };
                let tup_c = self.c_type(&tup_ty);
                let atmp = self.fresh("za");
                let btmp = self.fresh("zb");
                let otmp = self.fresh("zo");
                let ntmp = self.fresh("zn");
                let idx = self.fresh("zi");
                let item = self.fresh("zp");
                pre.push_str(&format!(
                    "  {} {} = {};\n  {} {} = {};\n  int64_t {} = {}.len < {}.len ? {}.len : {}.len;\n  {} {} = {}_with_cap({} > 0 ? {} : 1);\n  for (int64_t {} = 0; {} < {}; {}++) {{\n    {} {}; {}.f0 = {}.data[{}]; {}.f1 = {}.data[{}];\n    {}_push(&{}, {});\n  }}\n",
                    ac, atmp, rec_val, bc, btmp, other_val, ntmp, atmp, btmp, atmp, btmp,
                    out_c, otmp, out_c, ntmp, ntmp, idx, idx, ntmp, idx,
                    tup_c, item, item, atmp, idx, item, btmp, idx, out_c, otmp, item
                ));
                otmp
            }
            (Type::Array(_), "take" | "skip") => {
                let ac = self.c_type(&rec_ty);
                let nv = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                format!("{}_{}({}, {})", ac, method, rec_val, nv)
            }
            (Type::Array(elem), "reduce" | "fold") => {
                let init_ty = self.expr_ty(args[0].value.span);
                let init_c = self.c_type(&init_ty);
                let init_v = self.emit_expr(&args[0].value, pre, None);
                let acc = self.fresh("acc");
                let src = self.fresh("rsrc");
                let sc = self.c_type(&rec_ty);
                let idx = self.fresh("ri");
                let ec = self.c_type(elem);
                let evar = self.fresh("re");
                pre.push_str(&format!(
                    "  {} {} = {};\n  {} {} = {};\n  for (int64_t {} = 0; {} < {}.len; {}++) {{\n    {} {} = {}.data[{}];\n",
                    sc, src, rec_val, init_c, acc, init_v, idx, idx, src, idx, ec, evar, src, idx
                ));
                if let ExprKind::Lambda { params, body, .. } = &args[1].value.kind {
                    self.push_scope();
                    if let Some(p0) = params.first() {
                        self.bind_var(&p0.name, acc.clone(), init_ty.clone());
                    }
                    if let Some(p1) = params.get(1) {
                        self.bind_var(&p1.name, evar.clone(), (**elem).clone());
                    }
                    let mut bpre = String::new();
                    let nv = self.emit_expr(body, &mut bpre, Some(&init_ty));
                    self.pop_scope();
                    pre.push_str(&bpre);
                    pre.push_str(&format!("    {} = {};\n", acc, nv));
                }
                pre.push_str("  }\n");
                acc
            }
            (Type::Array(_), "len") => format!("({}).len", rec_val),

            // String methods
            (Type::Str, "toUpper") => format!("zk_str_upper({})", rec_val),
            (Type::Str, "toLower") => format!("zk_str_lower({})", rec_val),
            (Type::Str, "trim") => format!("zk_str_trim({})", rec_val),
            (Type::Str, "clone") => format!("zk_str_clone({})", rec_val),
            (Type::Str, "urlDecode") => format!("zk_str_url_decode({})", rec_val),
            (Type::Str, "htmlEscape") => format!("zk_str_html_escape({})", rec_val),
            (Type::Str, "indexOf") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_str_index_of({}, {})", rec_val, a)
            }
            (Type::Str, "contains") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_str_contains({}, {})", rec_val, a)
            }
            (Type::Str, "startsWith") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_str_starts_with({}, {})", rec_val, a)
            }
            (Type::Str, "endsWith") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_str_ends_with({}, {})", rec_val, a)
            }
            (Type::Str, "split") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_str_split({}, {})", rec_val, a)
            }
            (Type::Str, "replace") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let b = self.emit_expr(&args[1].value, pre, Some(&Type::Str));
                format!("zk_str_replace({}, {}, {})", rec_val, a, b)
            }
            (Type::Str, "parse") => {
                let target = type_args
                    .first()
                    .and_then(|t| crate::types::resolve_type_expr(t, &self.info.type_aliases).ok())
                    .unwrap_or(Type::Int);
                if target == Type::Float {
                    format!("zk_parse_f64({})", rec_val)
                } else {
                    format!("zk_parse_i64({})", rec_val)
                }
            }
            (Type::Str, "len") => format!("({}).len", rec_val),

            // Map methods
            (Type::Map(_, _), "get") => {
                let mc = self.c_type(&rec_ty);
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("{}_get({}, {})", mc, rec_val, k)
            }
            (Type::Map(_, _), "set") => {
                let mc = self.c_type(&rec_ty);
                let lv = self.emit_lvalue(receiver, pre);
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let v = self.emit_expr(&args[1].value, pre, None);
                format!("{}_set(&{}, {}, {})", mc, lv, k, v)
            }
            (Type::Map(_, _), "has" | "contains") => {
                let mc = self.c_type(&rec_ty);
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("{}_has({}, {})", mc, rec_val, k)
            }
            (Type::Map(_, _), "keys") => {
                let mc = self.c_type(&rec_ty);
                format!("{}_keys({})", mc, rec_val)
            }
            (Type::Map(_, _), "remove" | "delete") => {
                let mc = self.c_type(&rec_ty);
                let lv = self.emit_lvalue(receiver, pre);
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("{}_remove(&{}, {})", mc, lv, k)
            }

            // Channel & Mutex
            (Type::Channel(_), "send") => {
                let v = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                format!("zk_chan_i64_send({}, {})", rec_val, v)
            }
            (Type::Channel(_), "recv") => format!("zk_chan_i64_recv({})", rec_val),
            (Type::Mutex(_), "get") => format!("zk_mtx_i64_get({})", rec_val),
            (Type::Mutex(_), "set") => {
                let v = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                format!("zk_mtx_i64_set({}, {})", rec_val, v)
            }
            (Type::Mutex(_), "update") => {
                if let Some(a) = args.first() {
                    let fn_ty = Type::Fn {
                        params: vec![Type::Int],
                        ret: Box::new(Type::Int),
                        is_async: false,
                        is_pure: false,
                    };
                    let lv = self.emit_expr(&a.value, pre, Some(&fn_ty));
                    let cty = self.c_type(&fn_ty);
                    let ftmp = self.fresh("mupd");
                    pre.push_str(&format!("  {} {} = {};\n", cty, ftmp, lv));
                    format!("zk_mtx_i64_update({}, {}.fn, {}.env)", rec_val, ftmp, ftmp)
                } else {
                    format!("zk_mtx_i64_get({})", rec_val)
                }
            }

            // SQLite Db
            (Type::SqlDb, "exec") => {
                let at = self.expr_ty(args[0].value.span);
                let av = self.emit_expr(&args[0].value, pre, None);
                if at == Type::SqlQuery {
                    format!("zk_sqlite_exec_query({}, {})", rec_val, av)
                } else {
                    format!("zk_sqlite_exec_str({}, {})", rec_val, av)
                }
            }
            (Type::SqlDb, "query" | "queryJson") => {
                let at = self.expr_ty(args[0].value.span);
                let av = self.emit_expr(&args[0].value, pre, None);
                if at == Type::SqlQuery {
                    format!("zk_sqlite_query({}, {})", rec_val, av)
                } else {
                    format!("zk_sqlite_query_str({}, {})", rec_val, av)
                }
            }
            (Type::SqlDb, "queryOne") => {
                let at = self.expr_ty(args[0].value.span);
                let av = self.emit_expr(&args[0].value, pre, None);
                if at == Type::SqlQuery {
                    format!("zk_sqlite_query_one({}, {})", rec_val, av)
                } else {
                    format!("zk_sqlite_query_one_str({}, {})", rec_val, av)
                }
            }
            (Type::SqlDb, "close") => format!("zk_sqlite_close({})", rec_val),

            // Regex
            (Type::Regex, "isMatch" | "test") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_regex_is_match({}, {})", rec_val, a)
            }
            (Type::Regex, "find") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_regex_find({}, {})", rec_val, a)
            }
            (Type::Regex, "findAll") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_regex_find_all({}, {})", rec_val, a)
            }
            (Type::Regex, "replace") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let b = self.emit_expr(&args[1].value, pre, Some(&Type::Str));
                format!("zk_regex_replace({}, {}, {})", rec_val, a, b)
            }
            (Type::Regex, "replaceAll") => {
                let a = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let b = self.emit_expr(&args[1].value, pre, Some(&Type::Str));
                format!("zk_regex_replace_all({}, {}, {})", rec_val, a, b)
            }

            // JsonVal
            (Type::JsonVal, "getStr") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_json_get_str({}, {})", rec_val, k)
            }
            (Type::JsonVal, "getRaw") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_json_get_raw({}, {})", rec_val, k)
            }
            (Type::JsonVal, "getVal") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_json_get_val({}, {})", rec_val, k)
            }
            (Type::JsonVal, "getInt") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_json_get_int({}, {})", rec_val, k)
            }
            (Type::JsonVal, "getBool") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_json_get_bool({}, {})", rec_val, k)
            }
            (Type::JsonVal, "has") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_json_has({}, {})", rec_val, k)
            }
            (Type::JsonVal, "len") => format!("zk_json_array_len({})", rec_val),
            (Type::JsonVal, "at") => {
                let idx = self.emit_expr(&args[0].value, pre, Some(&Type::Int));
                format!("zk_json_array_at({}, {})", rec_val, idx)
            }
            (Type::JsonVal, "stringify") => format!("zk_json_stringify_val({})", rec_val),

            // HttpServer, HttpReq & HttpResp
            (Type::HttpServer, "get" | "post" | "put" | "delete" | "patch" | "options") => {
                let meth = match method {
                    "get" => "GET",
                    "post" => "POST",
                    "put" => "PUT",
                    "delete" => "DELETE",
                    "patch" => "PATCH",
                    "options" => "OPTIONS",
                    _ => "GET",
                };
                let pat = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let h_ty = Type::Fn {
                    params: vec![Type::HttpReq],
                    ret: Box::new(Type::HttpResp),
                    is_async: false,
                    is_pure: false,
                };
                let hv = self.emit_expr(&args[1].value, pre, Some(&h_ty));
                let hc = self.c_type(&h_ty);
                let htmp = self.fresh("hnd");
                pre.push_str(&format!("  {} {} = {};\n", hc, htmp, hv));
                format!(
                    "zk_http_server_add_route({}, zk_str_lit(\"{}\", {}LL), {}, {}.fn, {}.env)",
                    rec_val,
                    meth,
                    meth.len(),
                    pat,
                    htmp,
                    htmp
                )
            }
            (Type::HttpServer, "ws") => {
                let pat = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let ws_ty = Type::Fn {
                    params: vec![Type::Str],
                    ret: Box::new(Type::Str),
                    is_async: false,
                    is_pure: false,
                };
                let hv = self.emit_expr(&args[1].value, pre, Some(&ws_ty));
                let hc = self.c_type(&ws_ty);
                let htmp = self.fresh("wsh");
                pre.push_str(&format!("  {} {} = {};\n", hc, htmp, hv));
                format!(
                    "zk_http_server_add_ws({}, {}, {}.fn, {}.env)",
                    rec_val, pat, htmp, htmp
                )
            }
            (Type::HttpServer, "wsBroadcast") => {
                let pat = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let msg = self.emit_expr(&args[1].value, pre, Some(&Type::Str));
                format!("zk_http_ws_broadcast({}, {}, {})", rec_val, pat, msg)
            }
            (Type::HttpServer, "startBackground") => {
                let p = args
                    .first()
                    .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Int)))
                    .unwrap_or_else(|| "0LL".into());
                format!("zk_http_server_start_bg({}, {})", rec_val, p)
            }
            (Type::HttpServer, "listen") => {
                let p = args
                    .first()
                    .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Int)))
                    .unwrap_or_else(|| "8080LL".into());
                format!("zk_http_server_listen({}, {})", rec_val, p)
            }
            (Type::HttpServer, "stop") => format!("zk_http_server_stop({})", rec_val),
            (Type::HttpServer, "port") => format!("({})->bound_port", rec_val),
            (Type::HttpReq, "param") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_httpreq_param({}, {})", rec_val, k)
            }
            (Type::HttpReq, "header") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_httpreq_header({}, {})", rec_val, k)
            }
            (Type::HttpReq, "queryParam") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_httpreq_query_param({}, {})", rec_val, k)
            }
            (Type::HttpReq, "cookie") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                format!("zk_httpreq_cookie({}, {})", rec_val, k)
            }
            (Type::HttpResp, "withHeader") => {
                let k = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let v = self.emit_expr(&args[1].value, pre, Some(&Type::Str));
                format!("zk_httpresp_with_header({}, {}, {})", rec_val, k, v)
            }
            (Type::HttpResp, "withCookie") => {
                let n = self.emit_expr(&args[0].value, pre, Some(&Type::Str));
                let v = self.emit_expr(&args[1].value, pre, Some(&Type::Str));
                let ma = args
                    .get(2)
                    .map(|a| self.emit_expr(&a.value, pre, Some(&Type::Int)))
                    .unwrap_or_else(|| "86400LL".into());
                format!("zk_httpresp_with_cookie({}, {}, {}, {})", rec_val, n, v, ma)
            }

            // Option & Result helper methods
            (Type::Option(_), "isSome") => format!("(({}).is_some)", rec_val),
            (Type::Option(_), "isNone") => format!("(!({}).is_some)", rec_val),
            (Type::Option(inner), "unwrapOr") => {
                let ot = self.c_type(&rec_ty);
                let tmp = self.fresh("optu");
                let def = self.emit_expr(&args[0].value, pre, Some(inner));
                pre.push_str(&format!("  {} {} = {};\n", ot, tmp, rec_val));
                format!("({}.is_some ? {}.val : ({}))", tmp, tmp, def)
            }
            (Type::Result(_, _), "isOk") => format!("(({}).is_ok)", rec_val),
            (Type::Result(_, _), "isErr") => format!("(!({}).is_ok)", rec_val),
            (Type::Result(ok, _), "unwrapOr") => {
                let rt = self.c_type(&rec_ty);
                let tmp = self.fresh("resu");
                let def = self.emit_expr(&args[0].value, pre, Some(ok));
                pre.push_str(&format!("  {} {} = {};\n", rt, tmp, rec_val));
                format!("({}.is_ok ? {}.data.ok : ({}))", tmp, tmp, def)
            }

            (_, "clone") => self.emit_clone(&rec_val, &rec_ty),
            (_, "toString") => self.emit_to_string(&rec_val, &rec_ty, None, pre),

            // Static `impl` / `trait` dispatch first, then UFCS fallback!
            _ => {
                let rec_key = rec_ty.c_mangle();
                if let Some(entry) = self.info.impl_methods.get(&(rec_key, method.to_string())).cloned() {
                    let mut avals = vec![rec_val];
                    for (i, a) in args.iter().enumerate() {
                        let exp_pt = entry.sig.params.get(i + 1).map(|p| &p.1);
                        avals.push(self.emit_expr(&a.value, pre, exp_pt));
                    }
                    format!("{}({})", entry.c_fn_name, avals.join(", "))
                } else {
                    let mut avals = vec![rec_val];
                    let mut all_types = vec![rec_ty.clone()];
                    for a in args {
                        all_types.push(self.expr_ty(a.value.span));
                        avals.push(self.emit_expr(&a.value, pre, None));
                    }
                    let cfn = self
                        .info
                        .mono_instances
                        .get(&(method.to_string(), all_types.into_iter().map(|t| t.widen()).collect()))
                        .map(|m| format!("zk_fn_{}", m.mangled))
                        .unwrap_or_else(|| format!("zk_fn_{}", method));
                    format!("{}({})", cfn, avals.join(", "))
                }
            }
        };

        if let Some(otmp) = opt_guard {
            let res_cty = self.c_type(inferred);
            let out_tmp = self.fresh("optres");
            pre.push_str(&format!(
                "  {} {} = {}.is_some ? {}_some({}) : {}_none();\n",
                res_cty, out_tmp, otmp, res_cty, call_expr, res_cty
            ));
            return out_tmp;
        }
        call_expr
    }

    fn emit_stdlib_call(
        &mut self,
        mod_nm: &str,
        method: &str,
        args: &[CallArg],
        pre: &mut String,
    ) -> Option<String> {
        let mut get_arg = |idx: usize, name: &str, def: &str, ty: Option<&Type>| -> String {
            let found = args
                .iter()
                .find(|a| a.name.as_deref() == Some(name))
                .or_else(|| args.get(idx));
            found
                .map(|a| self.emit_expr(&a.value, pre, ty))
                .unwrap_or_else(|| def.to_string())
        };

        let expr = match (mod_nm, method) {
            ("fs", "read") => format!("zk_fs_read({})", get_arg(0, "path", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("fs", "write") => {
                let p = get_arg(0, "path", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let c = get_arg(1, "content", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_fs_write({}, {})", p, c)
            }
            ("fs", "exists") => format!("zk_fs_exists({})", get_arg(0, "path", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("fs", "remove") => format!("zk_fs_remove({})", get_arg(0, "path", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("fs", "mkdir") => format!("zk_fs_mkdir({})", get_arg(0, "path", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("fs", "listDir") => format!("zk_fs_list_dir({})", get_arg(0, "dir", "zk_str_lit(\".\",1)", Some(&Type::Str))),

            ("path", "join") => {
                let a = get_arg(0, "a", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let b = get_arg(1, "b", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_path_join({}, {})", a, b)
            }
            ("path", "basename") => format!("zk_path_basename({})", get_arg(0, "p", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("path", "dirname") => format!("zk_path_dirname({})", get_arg(0, "p", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("path", "ext") => format!("zk_path_ext({})", get_arg(0, "p", "zk_str_lit(\"\",0)", Some(&Type::Str))),

            ("json", "parse") => format!("zk_json_parse({})", get_arg(0, "input", "zk_str_lit(\"{}\",2)", Some(&Type::Str))),
            ("json", "escape") => format!("zk_json_escape_str({})", get_arg(0, "input", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("json", "stringify") => {
                if let Some(a) = args.first() {
                    let at = self.expr_ty(a.value.span);
                    let av = self.emit_expr(&a.value, pre, None);
                    self.emit_json_stringify(&av, &at, pre)
                } else {
                    "zk_str_lit(\"null\", 4LL)".into()
                }
            }
            ("yaml", "get") => {
                let y = get_arg(0, "yaml", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let k = get_arg(1, "key", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_yaml_get({}, {})", y, k)
            }
            ("yaml", "parse") => format!("zk_yaml_parse_to_json({})", get_arg(0, "yaml", "zk_str_lit(\"\",0)", Some(&Type::Str))),

            ("regex", "compile") => format!("zk_regex_compile({})", get_arg(0, "pattern", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("regex", "isMatch") => {
                let p = get_arg(0, "pattern", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let t = get_arg(1, "text", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_regex_is_match(zk_regex_literal({}), {})", p, t)
            }
            ("regex", "find") => {
                let p = get_arg(0, "pattern", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let t = get_arg(1, "text", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_regex_find(zk_regex_literal({}), {})", p, t)
            }
            ("regex", "findAll") => {
                let p = get_arg(0, "pattern", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let t = get_arg(1, "text", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_regex_find_all(zk_regex_literal({}), {})", p, t)
            }
            ("regex", "replace") => {
                let p = get_arg(0, "pattern", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let t = get_arg(1, "text", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let r = get_arg(2, "repl", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_regex_replace(zk_regex_literal({}), {}, {})", p, t, r)
            }
            ("regex", "replaceAll") => {
                let p = get_arg(0, "pattern", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let t = get_arg(1, "text", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let r = get_arg(2, "repl", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_regex_replace_all(zk_regex_literal({}), {}, {})", p, t, r)
            }

            ("crypto", "sha256") => format!("zk_crypto_sha256({})", get_arg(0, "data", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("crypto", "hmacSha256") => {
                let k = get_arg(0, "key", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let m = get_arg(1, "msg", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_crypto_hmac_sha256({}, {})", k, m)
            }
            ("crypto", "base64Encode") => format!("zk_crypto_base64_encode({})", get_arg(0, "data", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("crypto", "base64Decode") => format!("zk_crypto_base64_decode({})", get_arg(0, "data", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("crypto", "hexEncode") => format!("zk_crypto_hex_encode({})", get_arg(0, "data", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("crypto", "randomHex") => format!("zk_crypto_random_hex({})", get_arg(0, "bytes", "16LL", Some(&Type::Int))),
            ("crypto", "uuid") => "zk_crypto_uuid()".into(),

            ("sqlite", "open") => format!("zk_sqlite_open({})", get_arg(0, "path", "zk_str_lit(\":memory:\",8)", Some(&Type::Str))),

            ("http", "server") => format!("zk_http_server_new({})", get_arg(0, "http3", "false", Some(&Type::Bool))),
            ("http", "text") => {
                let b = get_arg(0, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let st = get_arg(1, "status", "200LL", Some(&Type::Int));
                format!("zk_http_text({}, {})", b, st)
            }
            ("http", "html") => {
                let b = get_arg(0, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let st = get_arg(1, "status", "200LL", Some(&Type::Int));
                format!("zk_http_html({}, {})", b, st)
            }
            ("http", "response") => {
                let b = get_arg(0, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let st = get_arg(1, "status", "200LL", Some(&Type::Int));
                let ct = get_arg(2, "contentType", "zk_str_lit(\"text/plain; charset=utf-8\",25)", Some(&Type::Str));
                format!("zk_http_response({}, {}, {})", b, st, ct)
            }
            ("http", "redirect") => {
                let loc = get_arg(0, "url", "zk_str_lit(\"/\",1)", Some(&Type::Str));
                let st = get_arg(1, "status", "302LL", Some(&Type::Int));
                format!("zk_http_redirect({}, {})", loc, st)
            }
            ("http", "json") => {
                let st = get_arg(1, "status", "200LL", Some(&Type::Int));
                let b = if let Some(a) = args.first() {
                    let at = self.expr_ty(a.value.span);
                    let av = self.emit_expr(&a.value, pre, None);
                    if at == Type::Str { av } else { self.emit_json_stringify(&av, &at, pre) }
                } else {
                    "zk_str_lit(\"{}\", 2LL)".into()
                };
                format!("zk_http_json_resp({}, {})", b, st)
            }
            ("http", "get") => format!(
                "zk_http_client_req(zk_str_lit(\"GET\", 3LL), {}, zk_str_lit(\"\", 0LL))",
                get_arg(0, "url", "zk_str_lit(\"\",0)", Some(&Type::Str))
            ),
            ("http", "post") => {
                let u = get_arg(0, "url", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let b = get_arg(1, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_http_client_req(zk_str_lit(\"POST\", 4LL), {}, {})", u, b)
            }
            ("http", "put") => {
                let u = get_arg(0, "url", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let b = get_arg(1, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_http_client_req(zk_str_lit(\"PUT\", 3LL), {}, {})", u, b)
            }
            ("http", "patch") => {
                let u = get_arg(0, "url", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let b = get_arg(1, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_http_client_req(zk_str_lit(\"PATCH\", 5LL), {}, {})", u, b)
            }
            ("http", "delete") => {
                let u = get_arg(0, "url", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_http_client_req(zk_str_lit(\"DELETE\", 6LL), {}, zk_str_lit(\"\", 0LL))", u)
            }
            ("http", "request") => {
                let m = get_arg(0, "method", "zk_str_lit(\"GET\",3)", Some(&Type::Str));
                let u = get_arg(1, "url", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let b = get_arg(2, "body", "zk_str_lit(\"\",0)", Some(&Type::Str));
                let ah = get_arg(3, "auth", "zk_str_lit(\"\",0)", Some(&Type::Str));
                format!("zk_http_client_req_ex({}, {}, {}, {})", m, u, b, ah)
            }
            ("http", "urlDecode") => format!("zk_str_url_decode({})", get_arg(0, "s", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("http", "htmlEscape") => format!("zk_str_html_escape({})", get_arg(0, "s", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("http", "wsEchoTest") => {
                let p = get_arg(0, "port", "8080LL", Some(&Type::Int));
                let path = get_arg(1, "path", "zk_str_lit(\"/ws\",3)", Some(&Type::Str));
                let msg = get_arg(2, "msg", "zk_str_lit(\"ping\",4)", Some(&Type::Str));
                format!("zk_http_ws_echo_test({}, {}, {})", p, path, msg)
            }
            ("http", "h3FrameEncode") => {
                format!("zk_http_h3_frame_encode({})", get_arg(0, "payload", "zk_str_lit(\"\",0)", Some(&Type::Str)))
            }

            ("math", "sqrt") => format!("sqrt({})", get_arg(0, "x", "0.0", Some(&Type::Float))),
            ("math", "sin") => format!("sin({})", get_arg(0, "x", "0.0", Some(&Type::Float))),
            ("math", "cos") => format!("cos({})", get_arg(0, "x", "0.0", Some(&Type::Float))),
            ("math", "floor") => format!("floor({})", get_arg(0, "x", "0.0", Some(&Type::Float))),
            ("math", "ceil") => format!("ceil({})", get_arg(0, "x", "0.0", Some(&Type::Float))),
            ("math", "pow") => {
                let a = get_arg(0, "a", "0.0", Some(&Type::Float));
                let b = get_arg(1, "b", "1.0", Some(&Type::Float));
                format!("pow({}, {})", a, b)
            }

            ("time", "nowMs") => "zk_time_now_ms()".into(),
            ("time", "nowUs") => "zk_time_now_us()".into(),
            ("time", "nowIso") => "zk_time_now_iso()".into(),
            ("time", "formatIso") => format!("zk_time_format_iso({})", get_arg(0, "ms", "0LL", Some(&Type::Int))),
            ("time", "sleepMs") => format!("zk_time_sleep_ms({})", get_arg(0, "ms", "0LL", Some(&Type::Int))),

            ("js", "eval") => format!("zk_js_eval({})", get_arg(0, "code", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            ("sync", "channel") => "zk_chan_i64_new()".into(),
            ("sync", "mutex") => format!("zk_mtx_i64_new({})", get_arg(0, "val", "0LL", Some(&Type::Int))),
            ("env", "get") => format!("zk_env_get({})", get_arg(0, "key", "zk_str_lit(\"\",0)", Some(&Type::Str))),
            _ => return None,
        };
        Some(expr)
    }

    fn emit_lambda_value(
        &mut self,
        params: &[Param],
        body: &Expr,
        fn_ty: &Type,
        pre: &mut String,
    ) -> String {
        let (ptypes, rty) = match fn_ty {
            Type::Fn { params: pt, ret, .. } => (pt.clone(), (**ret).clone()),
            _ => (vec![Type::Int; params.len()], Type::Int),
        };
        let fn_struct = self.c_type(&Type::Fn {
            params: ptypes.clone(),
            ret: Box::new(rty.clone()),
            is_async: false,
            is_pure: false,
        });
        let ret_c = self.c_type(&rty);

        let id = self.lambda_counter;
        self.lambda_counter += 1;
        let env_struct = format!("zk_env_{}", id);
        let lfn_name = format!("zk_lam_{}", id);

        let visible = self.all_visible_vars();
        let mut env_fields = String::new();
        for (zk, _cn, ty) in &visible {
            let ct = self.c_type(ty);
            env_fields.push_str(&format!("  {} cap_{};\n", ct, zk));
        }
        if env_fields.is_empty() {
            env_fields.push_str("  int _dummy;\n");
        }
        self.helper_fns.push_str(&format!(
            "typedef struct {} {{\n{}}} {};\n",
            env_struct, env_fields, env_struct
        ));

        let mut pdecls = Vec::new();
        self.push_scope();
        for (zk, _cn, ty) in &visible {
            self.bind_var(zk, format!("_env->cap_{}", zk), ty.clone());
        }
        for (i, p) in params.iter().enumerate() {
            let pt = ptypes.get(i).cloned().unwrap_or(Type::Int);
            let pc = self.c_type(&pt);
            let pcn = format!("_lp_{}", p.name);
            pdecls.push(format!("{} {}", pc, pcn));
            self.bind_var(&p.name, pcn, pt);
        }
        pdecls.push("void* _raw_env".into());

        let prev_ret = std::mem::replace(&mut self.cur_ret_ty, rty.clone());
        let mut bcode = String::new();
        bcode.push_str(&format!("  {}* _env = ({}*)_raw_env; (void)_env;\n", env_struct, env_struct));
        let bval = self.emit_expr(body, &mut bcode, Some(&rty));
        if ret_c != "void" && !bval.is_empty() {
            bcode.push_str(&format!("  return {};\n", bval));
        }
        self.cur_ret_ty = prev_ret;
        self.pop_scope();

        self.helper_fns.push_str(&format!(
            "static {} {}({}) {{\n{}}}\n\n",
            ret_c,
            lfn_name,
            pdecls.join(", "),
            bcode
        ));

        let etmp = self.fresh("env");
        let ftmp = self.fresh("lam");
        pre.push_str(&format!(
            "  {}* {} = ({}*)calloc(1, sizeof({}));\n",
            env_struct, etmp, env_struct, env_struct
        ));
        for (zk, cn, _) in &visible {
            pre.push_str(&format!("  {}->cap_{} = {};\n", etmp, zk, cn));
        }
        pre.push_str(&format!(
            "  {} {} = {{ {}, {} }};\n",
            fn_struct, ftmp, lfn_name, etmp
        ));
        ftmp
    }

    fn emit_spawn(&mut self, inner: &Expr, pre: &mut String, inferred: &Type) -> String {
        let out_ty = match inferred {
            Type::Task(i) => (**i).clone(),
            other => other.clone(),
        };
        let out_c = self.c_type(&out_ty);

        let id = self.lambda_counter;
        self.lambda_counter += 1;
        let arg_struct = format!("zk_sp_arg_{}", id);
        let worker_fn = format!("zk_sp_fn_{}", id);

        let visible = self.all_visible_vars();
        let mut fields = String::new();
        for (zk, _cn, ty) in &visible {
            let ct = self.c_type(ty);
            fields.push_str(&format!("  {} cap_{};\n", ct, zk));
        }
        if fields.is_empty() {
            fields.push_str("  int _dummy;\n");
        }
        self.helper_fns.push_str(&format!(
            "typedef struct {} {{\n{}}} {};\n",
            arg_struct, fields, arg_struct
        ));

        self.push_scope();
        for (zk, _cn, ty) in &visible {
            self.bind_var(zk, format!("_a->cap_{}", zk), ty.clone());
        }
        let prev_ret = std::mem::replace(&mut self.cur_ret_ty, out_ty.clone());
        let mut wbody = String::new();
        wbody.push_str(&format!("  {}* _a = ({}*)_raw; (void)_a;\n", arg_struct, arg_struct));
        let val = self.emit_expr(inner, &mut wbody, Some(&out_ty));
        if out_c != "void" && !val.is_empty() {
            wbody.push_str(&format!(
                "  {}* _box = ({}*)malloc(sizeof({}));\n  *_box = {};\n  free(_a);\n  return (void*)_box;\n",
                out_c, out_c, out_c, val
            ));
        } else {
            wbody.push_str("  free(_a);\n  return NULL;\n");
        }
        self.cur_ret_ty = prev_ret;
        self.pop_scope();

        self.helper_fns.push_str(&format!(
            "static void* {}(void* _raw) {{\n{}}}\n\n",
            worker_fn, wbody
        ));

        let atmp = self.fresh("sparg");
        pre.push_str(&format!(
            "  {}* {} = ({}*)calloc(1, sizeof({}));\n",
            arg_struct, atmp, arg_struct, arg_struct
        ));
        for (zk, cn, _) in &visible {
            pre.push_str(&format!("  {}->cap_{} = {};\n", atmp, zk, cn));
        }
        format!("zk_spawn_task({}, {})", worker_fn, atmp)
    }

    fn emit_await(&mut self, inner: &Expr, pre: &mut String, inferred: &Type) -> String {
        // `await [task1, task2]` -> parallel launch/await returning tuple
        if let ExprKind::Array(elems) = &inner.kind {
            let mut task_vars = Vec::new();
            let mut item_types = Vec::new();
            for el in elems {
                if let ArrayElem::Single(e) = el {
                    let et = self.expr_ty(e.span);
                    let ev = self.emit_expr(e, pre, None);
                    task_vars.push((ev, et.clone()));
                    let inner_t = match et {
                        Type::Task(i) => *i,
                        other => other,
                    };
                    item_types.push(inner_t);
                }
            }
            let tup_ty = Type::Tuple(item_types.clone());
            let tcty = self.c_type(&tup_ty);
            let tmp = self.fresh("awall");
            pre.push_str(&format!("  {} {};\n", tcty, tmp));
            for (i, ((tv, raw_t), it)) in task_vars.into_iter().zip(item_types.iter()).enumerate() {
                if matches!(raw_t, Type::Task(_)) {
                    let ic = self.c_type(it);
                    let pvar = self.fresh("ap");
                    pre.push_str(&format!(
                        "  {}* {} = ({}*)zk_task_await({});\n  {}.f{} = *{}; free({});\n",
                        ic, pvar, ic, tv, tmp, i, pvar, pvar
                    ));
                } else {
                    pre.push_str(&format!("  {}.f{} = {};\n", tmp, i, tv));
                }
            }
            return tmp;
        }

        let it = self.expr_ty(inner.span);
        let iv = self.emit_expr(inner, pre, None);
        if let Type::Task(res_t) = it {
            let rc = self.c_type(&res_t);
            if rc == "void" {
                pre.push_str(&format!("  zk_task_await({});\n", iv));
                return String::new();
            }
            let pvar = self.fresh("awp");
            let vvar = self.fresh("awv");
            pre.push_str(&format!(
                "  {}* {} = ({}*)zk_task_await({});\n  {} {} = *{}; free({});\n",
                rc, pvar, rc, iv, rc, vvar, pvar, pvar
            ));
            vvar
        } else {
            let _ = inferred;
            iv
        }
    }

    // ==================== String & JSON Formatting Helpers ====================

    fn emit_clone(&mut self, val_c: &str, ty: &Type) -> String {
        match ty {
            Type::Str | Type::LiteralStr(_) => format!("zk_str_clone({})", val_c),
            Type::Array(_) => {
                let ac = self.c_type(ty);
                format!("{}_clone({})", ac, val_c)
            }
            Type::Object(_) => {
                let oc = self.c_type(ty);
                format!("{}_clone({})", oc, val_c)
            }
            _ => val_c.to_string(),
        }
    }

    fn emit_to_string(
        &mut self,
        val_c: &str,
        ty: &Type,
        fmt_spec: Option<&str>,
        pre: &mut String,
    ) -> String {
        match ty {
            Type::Str | Type::LiteralStr(_) => val_c.to_string(),
            Type::Int | Type::LiteralInt(_) => format!("zk_str_from_i64({})", val_c),
            Type::Float => {
                if let Some(spec) = fmt_spec {
                    if let Some(p) = spec.strip_prefix('.').and_then(|s| s.parse::<i32>().ok()) {
                        return format!("zk_str_from_f64_prec({}, {})", val_c, p);
                    }
                }
                format!("zk_str_from_f64({})", val_c)
            }
            Type::Bool => format!("zk_str_from_bool({})", val_c),
            Type::Array(inner) => match **inner {
                Type::Int => format!("zk_arr_i64_to_str({})", val_c),
                Type::Float => format!("zk_arr_f64_to_str({})", val_c),
                Type::Str => format!("zk_arr_str_to_str({})", val_c),
                _ => "zk_str_lit(\"[array]\", 7LL)".into(),
            },
            Type::JsonVal => format!("zk_json_stringify_val({})", val_c),
            Type::Object(_) => self.emit_json_stringify(val_c, ty, pre),
            Type::Option(inner) => {
                let tmp = self.fresh("os");
                let ot = self.c_type(ty);
                let ov = self.fresh("ov");
                pre.push_str(&format!("  {} {} = {};\n  zk_str {};\n  if ({}.is_some) {{\n", ot, ov, val_c, tmp, ov));
                let iv = self.emit_to_string(&format!("{}.val", ov), inner, fmt_spec, pre);
                pre.push_str(&format!("    {} = {};\n  }} else {{ {} = zk_str_lit(\"null\", 4LL); }}\n", tmp, iv, tmp));
                tmp
            }
            _ => format!("zk_str_from_i64((int64_t)({}))", val_c),
        }
    }

    fn emit_json_stringify(&mut self, val_c: &str, ty: &Type, pre: &mut String) -> String {
        match ty {
            Type::Str | Type::LiteralStr(_) => format!("zk_json_escape_str({})", val_c),
            Type::Int | Type::LiteralInt(_) => format!("zk_str_from_i64({})", val_c),
            Type::Float => format!("zk_str_from_f64({})", val_c),
            Type::Bool => format!("zk_str_from_bool({})", val_c),
            Type::JsonVal => format!("zk_json_stringify_val({})", val_c),
            Type::Object(fields) => {
                let cty = self.c_type(ty);
                let otmp = self.fresh("jobj");
                let out = self.fresh("jstr");
                pre.push_str(&format!(
                    "  {} {} = {};\n  zk_str {} = zk_str_lit(\"{{\", 1LL);\n",
                    cty, otmp, val_c, out
                ));
                for (idx, (k, ft)) in fields.iter().enumerate() {
                    if idx > 0 {
                        pre.push_str(&format!("  {} = zk_str_concat({}, zk_str_lit(\",\", 1LL));\n", out, out));
                    }
                    let key_lit = format!("\"{}\":", k);
                    pre.push_str(&format!(
                        "  {} = zk_str_concat({}, zk_str_lit({}, {}LL));\n",
                        out,
                        out,
                        c_str_lit(&key_lit),
                        key_lit.len()
                    ));
                    let fval = self.emit_json_stringify(&format!("{}.{}", otmp, k), ft, pre);
                    pre.push_str(&format!("  {} = zk_str_concat({}, {});\n", out, out, fval));
                }
                pre.push_str(&format!("  {} = zk_str_concat({}, zk_str_lit(\"}}\", 1LL));\n", out, out));
                out
            }
            Type::Array(inner) => {
                let cty = self.c_type(ty);
                let atmp = self.fresh("jarr");
                let out = self.fresh("jastr");
                let idx = self.fresh("jai");
                pre.push_str(&format!(
                    "  {} {} = {};\n  zk_str {} = zk_str_lit(\"[\", 1LL);\n  for (int64_t {} = 0; {} < {}.len; {}++) {{\n    if ({} > 0) {} = zk_str_concat({}, zk_str_lit(\",\", 1LL));\n",
                    cty, atmp, val_c, out, idx, idx, atmp, idx, idx, out, out
                ));
                let mut ipre = String::new();
                let elem_s = self.emit_json_stringify(&format!("{}.data[{}]", atmp, idx), inner, &mut ipre);
                pre.push_str(&ipre);
                pre.push_str(&format!(
                    "    {} = zk_str_concat({}, {});\n  }}\n  {} = zk_str_concat({}, zk_str_lit(\"]\", 1LL));\n",
                    out, out, elem_s, out, out
                ));
                out
            }
            Type::Option(inner) => {
                let cty = self.c_type(ty);
                let otmp = self.fresh("jopt");
                let out = self.fresh("jostr");
                pre.push_str(&format!(
                    "  {} {} = {};\n  zk_str {};\n  if ({}.is_some) {{\n",
                    cty, otmp, val_c, out, otmp
                ));
                let mut ipre = String::new();
                let iv = self.emit_json_stringify(&format!("{}.val", otmp), inner, &mut ipre);
                pre.push_str(&ipre);
                pre.push_str(&format!(
                    "    {} = {};\n  }} else {{ {} = zk_str_lit(\"null\", 4LL); }}\n",
                    out, iv, out
                ));
                out
            }
            _ => "zk_str_lit(\"null\", 4LL)".into(),
        }
    }
}

fn c_str_lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for b in s.as_bytes() {
        match *b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(*b as char),
            other => out.push_str(&format!("\\{:03o}", other)),
        }
    }
    out.push('"');
    out
}

fn strip_local_includes(header: &str) -> String {
    header
        .lines()
        .filter(|l| !l.trim_start().starts_with("#include \"zk_"))
        .collect::<Vec<_>>()
        .join("\n")
}
