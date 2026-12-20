use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::ast::TypeExpr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    Dev,
    Release,
    Draft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    Full,
    ReadOnly,
    Pure,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    Void,
    Null,
    Never,
    LiteralStr(String),
    LiteralInt(i64),
    Array(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Tuple(Vec<Type>),
    Option(Box<Type>),
    Result(Box<Type>, Box<Type>),
    /// Structural record type (fields canonically ordered by name).
    Object(BTreeMap<String, Type>),
    /// Algebraic Data Type enum.
    Enum {
        name: String,
        variants: Vec<(String, Vec<(String, Type)>)>,
    },
    /// Tagged union `A | B | ...` (flattened & sorted).
    Union(Vec<Type>),
    Fn {
        params: Vec<Type>,
        ret: Box<Type>,
        is_async: bool,
        is_pure: bool,
    },
    Task(Box<Type>),
    Channel(Box<Type>),
    Mutex(Box<Type>),
    // Builtin opaque handle types
    JsonVal,
    Regex,
    SqlDb,
    SqlQuery,
    HttpServer,
    HttpReq,
    HttpResp,
    /// Generic type parameter (`T`, `U`, `A`, ...)
    TypeParam(String),
    /// Dynamic/unknown only for internal error recovery or JS bridge values.
    Unknown,
}

impl Type {
    /// Copy types (and thread-safe Arc-like handles) never trigger ownership move conflicts.
    pub fn is_copy(&self) -> bool {
        matches!(
            self,
            Type::Int
                | Type::Float
                | Type::Bool
                | Type::Void
                | Type::Null
                | Type::Never
                | Type::LiteralInt(_)
                | Type::Channel(_)
                | Type::Mutex(_)
                | Type::SqlDb
                | Type::HttpServer
        )
    }

    /// Whether this type can safely cross thread boundaries (`spawn` / `||>`).
    pub fn is_sendable(&self) -> bool {
        match self {
            Type::HttpServer | Type::HttpReq => false,
            Type::Array(inner) | Type::Option(inner) | Type::Task(inner) | Type::Channel(inner) | Type::Mutex(inner) => {
                inner.is_sendable()
            }
            Type::Result(ok, err) => ok.is_sendable() && err.is_sendable(),
            Type::Object(fields) => fields.values().all(|t| t.is_sendable()),
            Type::Union(alts) | Type::Tuple(alts) => alts.iter().all(|t| t.is_sendable()),
            _ => true,
        }
    }

    /// Normalize union: flatten nested unions, collapse duplicates, simplify singletons.
    pub fn make_union(mut items: Vec<Type>) -> Type {
        let mut flat = Vec::new();
        for t in items.drain(..) {
            match t {
                Type::Union(sub) => flat.extend(sub),
                Type::Never => {}
                other => flat.push(other),
            }
        }
        // Check for T | null -> Option<T> when 2 items
        flat.sort();
        flat.dedup();
        if flat.is_empty() {
            return Type::Never;
        }
        if flat.len() == 1 {
            return flat.pop().unwrap();
        }
        if flat.len() == 2 && flat.contains(&Type::Null) {
            let other = flat.into_iter().find(|t| *t != Type::Null).unwrap();
            return match other {
                Type::Option(_) => other,
                _ => Type::Option(Box::new(other)),
            };
        }
        Type::Union(flat)
    }

    /// Compute structural intersection `A & B`.
    pub fn make_intersection(items: Vec<Type>) -> Result<Type, String> {
        let mut merged: BTreeMap<String, Type> = BTreeMap::new();
        for t in items {
            match t {
                Type::Object(fields) => {
                    for (k, v) in fields {
                        merged.insert(k, v);
                    }
                }
                other => {
                    return Err(format!(
                        "交叉类型 `&` 目前仅支持结构体/对象形状组合，但遇到了 `{}`",
                        other
                    ));
                }
            }
        }
        Ok(Type::Object(merged))
    }

    /// Widen literal types `"vip"` -> `string`, `42` -> `i64` for mutable bindings or general inference.
    pub fn widen(&self) -> Type {
        match self {
            Type::LiteralStr(_) => Type::Str,
            Type::LiteralInt(_) => Type::Int,
            _ => self.clone(),
        }
    }

    /// Substitute generic type parameters (`T -> i64`, etc.) recursively.
    pub fn substitute(&self, env: &HashMap<String, Type>) -> Type {
        if env.is_empty() {
            return self.clone();
        }
        match self {
            Type::TypeParam(name) => env.get(name).cloned().unwrap_or_else(|| self.clone()),
            Type::Array(inner) => Type::Array(Box::new(inner.substitute(env))),
            Type::Map(k, v) => Type::Map(Box::new(k.substitute(env)), Box::new(v.substitute(env))),
            Type::Tuple(ts) => Type::Tuple(ts.iter().map(|t| t.substitute(env)).collect()),
            Type::Option(inner) => Type::Option(Box::new(inner.substitute(env))),
            Type::Result(ok, err) => Type::Result(Box::new(ok.substitute(env)), Box::new(err.substitute(env))),
            Type::Object(fields) => Type::Object(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), v.substitute(env)))
                    .collect(),
            ),
            Type::Union(alts) => Type::make_union(alts.iter().map(|t| t.substitute(env)).collect()),
            Type::Fn {
                params,
                ret,
                is_async,
                is_pure,
            } => Type::Fn {
                params: params.iter().map(|p| p.substitute(env)).collect(),
                ret: Box::new(ret.substitute(env)),
                is_async: *is_async,
                is_pure: *is_pure,
            },
            Type::Task(i) => Type::Task(Box::new(i.substitute(env))),
            Type::Channel(i) => Type::Channel(Box::new(i.substitute(env))),
            Type::Mutex(i) => Type::Mutex(Box::new(i.substitute(env))),
            _ => self.clone(),
        }
    }

    pub fn has_type_params(&self) -> bool {
        match self {
            Type::TypeParam(_) => true,
            Type::Array(i) | Type::Option(i) | Type::Task(i) | Type::Channel(i) | Type::Mutex(i) => {
                i.has_type_params()
            }
            Type::Map(k, v) | Type::Result(k, v) => k.has_type_params() || v.has_type_params(),
            Type::Tuple(ts) | Type::Union(ts) => ts.iter().any(|t| t.has_type_params()),
            Type::Object(m) => m.values().any(|t| t.has_type_params()),
            Type::Fn { params, ret, .. } => {
                params.iter().any(|t| t.has_type_params()) || ret.has_type_params()
            }
            _ => false,
        }
    }

    /// Infer generic parameter bindings by matching pattern `self` against concrete argument `actual`.
    pub fn unify_generic(&self, actual: &Type, bindings: &mut HashMap<String, Type>) {
        match (self, actual) {
            (Type::TypeParam(name), concrete) if !matches!(concrete, Type::Unknown) => {
                bindings.entry(name.clone()).or_insert_with(|| concrete.widen());
            }
            (Type::Array(a), Type::Array(b))
            | (Type::Option(a), Type::Option(b))
            | (Type::Task(a), Type::Task(b))
            | (Type::Channel(a), Type::Channel(b))
            | (Type::Mutex(a), Type::Mutex(b)) => a.unify_generic(b, bindings),
            (Type::Result(ok1, err1), Type::Result(ok2, err2)) => {
                ok1.unify_generic(ok2, bindings);
                err1.unify_generic(err2, bindings);
            }
            (Type::Tuple(t1), Type::Tuple(t2)) => {
                for (a, b) in t1.iter().zip(t2.iter()) {
                    a.unify_generic(b, bindings);
                }
            }
            (Type::Object(m1), Type::Object(m2)) => {
                for (k, v1) in m1 {
                    if let Some(v2) = m2.get(k) {
                        v1.unify_generic(v2, bindings);
                    }
                }
            }
            (Type::Fn { params: p1, ret: r1, .. }, Type::Fn { params: p2, ret: r2, .. }) => {
                for (a, b) in p1.iter().zip(p2.iter()) {
                    a.unify_generic(b, bindings);
                }
                r1.unify_generic(r2, bindings);
            }
            _ => {}
        }
    }

    /// Check if `self` is assignable to `expected` (structural subtyping + union + literal + Option).
    pub fn is_assignable_to(&self, expected: &Type) -> bool {
        if self == expected
            || matches!(self, Type::Never | Type::Unknown | Type::TypeParam(_))
            || matches!(expected, Type::Unknown | Type::TypeParam(_))
        {
            return true;
        }
        // Empty tuple `()` is equivalent to `void`
        if matches!(self, Type::Tuple(ts) if ts.is_empty()) && matches!(expected, Type::Void) {
            return true;
        }
        if matches!(self, Type::Void) && matches!(expected, Type::Tuple(ts) if ts.is_empty()) {
            return true;
        }
        // Literal widening
        if matches!(self, Type::LiteralStr(_)) && matches!(expected, Type::Str) {
            return true;
        }
        if matches!(self, Type::LiteralInt(_)) && matches!(expected, Type::Int) {
            return true;
        }
        // Allow string -> string literal union? Only if exact literal matches, handled by Union below.
        // Option<T> accepts T or null
        if let Type::Option(inner) = expected {
            if matches!(self, Type::Null) || self.is_assignable_to(inner) {
                return true;
            }
            if let Type::Option(self_inner) = self {
                return self_inner.is_assignable_to(inner);
            }
        }
        // Result covariance
        if let (Type::Result(ok1, err1), Type::Result(ok2, err2)) = (self, expected) {
            return ok1.is_assignable_to(ok2) && err1.is_assignable_to(err2);
        }
        // Union target: `self` assignable to `A | B` if assignable to any member (or if self is Union, all members assignable)
        if let Type::Union(alts) = expected {
            if let Type::Union(self_alts) = self {
                return self_alts
                    .iter()
                    .all(|sa| alts.iter().any(|ea| sa.is_assignable_to(ea)));
            }
            if alts.iter().any(|ea| self.is_assignable_to(ea)) {
                return true;
            }
            // LiteralStr union check: if self is Str and expected is Union of LiteralStr, reject (strict!)
        }
        // Structural object subtyping: `self` must have every field required by `expected` with compatible types!
        if let (Type::Object(src_fields), Type::Object(dst_fields)) = (self, expected) {
            return dst_fields.iter().all(|(k, expected_ty)| {
                src_fields
                    .get(k)
                    .map(|actual_ty| actual_ty.is_assignable_to(expected_ty))
                    .unwrap_or(false)
            });
        }
        // Array element compatibility (allow empty array `Array(Unknown)` to match any `Array(T)`)
        if let (Type::Array(a), Type::Array(b)) = (self, expected) {
            return a.is_assignable_to(b);
        }
        if let (Type::Map(k1, v1), Type::Map(k2, v2)) = (self, expected) {
            return k1.is_assignable_to(k2) && v1.is_assignable_to(v2);
        }
        if let (Type::Tuple(t1), Type::Tuple(t2)) = (self, expected) {
            return t1.len() == t2.len()
                && t1
                    .iter()
                    .zip(t2.iter())
                    .all(|(a, b)| a.is_assignable_to(b));
        }
        if let (
            Type::Fn {
                params: p1,
                ret: r1,
                ..
            },
            Type::Fn {
                params: p2,
                ret: r2,
                ..
            },
        ) = (self, expected)
        {
            return p1.len() == p2.len()
                && p2
                    .iter()
                    .zip(p1.iter())
                    .all(|(a, b)| a.is_assignable_to(b))
                && r1.is_assignable_to(r2);
        }
        if let (Type::Task(a), Type::Task(b)) = (self, expected) {
            return a.is_assignable_to(b);
        }
        if let (Type::Channel(a), Type::Channel(b)) = (self, expected) {
            return a.is_assignable_to(b);
        }
        if let (Type::Mutex(a), Type::Mutex(b)) = (self, expected) {
            return a.is_assignable_to(b);
        }
        false
    }

    /// Narrow `self` when `x is target` is true / false.
    pub fn narrow_positive(&self, target: &Type) -> Type {
        if let Type::Union(alts) = self {
            let matched: Vec<Type> = alts
                .iter()
                .filter(|a| a.is_assignable_to(target) || target.is_assignable_to(a))
                .cloned()
                .collect();
            if !matched.is_empty() {
                return Type::make_union(matched);
            }
        }
        if let Type::Option(inner) = self {
            if matches!(target, Type::Null) {
                return Type::Null;
            }
            if inner.is_assignable_to(target) {
                return (**inner).clone();
            }
        }
        target.clone()
    }

    pub fn narrow_negative(&self, target: &Type) -> Type {
        if let Type::Union(alts) = self {
            let remaining: Vec<Type> = alts
                .iter()
                .filter(|a| !a.is_assignable_to(target))
                .cloned()
                .collect();
            if !remaining.is_empty() {
                return Type::make_union(remaining);
            }
        }
        if let Type::Option(inner) = self {
            if matches!(target, Type::Null) {
                return (**inner).clone();
            }
        }
        self.clone()
    }

    /// Stable C-identifier mangling key for codegen.
    pub fn c_mangle(&self) -> String {
        match self {
            Type::Int | Type::LiteralInt(_) => "i64".into(),
            Type::Float => "f64".into(),
            Type::Bool => "bool".into(),
            Type::Str | Type::LiteralStr(_) => "str".into(),
            Type::Void => "void".into(),
            Type::Null => "null".into(),
            Type::Never => "void".into(),
            Type::Array(inner) => format!("arr_{}", inner.c_mangle()),
            Type::Map(k, v) => format!("map_{}_{}", k.c_mangle(), v.c_mangle()),
            Type::Tuple(ts) => {
                let parts: Vec<String> = ts.iter().map(|t| t.c_mangle()).collect();
                format!("tup_{}", hash_short(&parts.join("__")))
            }
            Type::Option(inner) => format!("opt_{}", inner.c_mangle()),
            Type::Result(ok, err) => format!("res_{}_{}", ok.c_mangle(), err.c_mangle()),
            Type::Object(fields) => {
                let sig: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{}_{}", k, v.c_mangle()))
                    .collect();
                format!("obj_{}", hash_short(&sig.join("__")))
            }
            Type::Enum { name, .. } => format!("enum_{}", name),
            Type::Union(alts) => {
                let sig: Vec<String> = alts.iter().map(|t| t.c_mangle()).collect();
                format!("uni_{}", hash_short(&sig.join("__")))
            }
            Type::Fn { params, ret, .. } => {
                let ps: Vec<String> = params.iter().map(|t| t.c_mangle()).collect();
                format!("fn_{}_{}", hash_short(&ps.join("_")), ret.c_mangle())
            }
            Type::Task(inner) => format!("task_{}", inner.c_mangle()),
            Type::Channel(inner) => format!("chan_{}", inner.c_mangle()),
            Type::Mutex(inner) => format!("mtx_{}", inner.c_mangle()),
            Type::JsonVal => "json".into(),
            Type::Regex => "regex".into(),
            Type::SqlDb => "sqldb".into(),
            Type::SqlQuery => "sqlq".into(),
            Type::HttpServer => "httpsrv".into(),
            Type::HttpReq => "httpreq".into(),
            Type::HttpResp => "httpresp".into(),
            Type::TypeParam(n) => format!("tp_{}", n),
            Type::Unknown => "any".into(),
        }
    }
}

pub fn hash_short(s: &str) -> String {
    // FNV-1a 64-bit deterministic hash for clean, collision-free C identifiers
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", (h & 0xffff_ffff) as u32)
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Int => write!(f, "i64"),
            Type::Float => write!(f, "f64"),
            Type::Bool => write!(f, "bool"),
            Type::Str => write!(f, "string"),
            Type::Void => write!(f, "void"),
            Type::Null => write!(f, "null"),
            Type::Never => write!(f, "never"),
            Type::LiteralStr(s) => write!(f, "\"{}\"", s),
            Type::LiteralInt(n) => write!(f, "{}", n),
            Type::Array(t) => write!(f, "{}[]", t),
            Type::Map(k, v) => write!(f, "Map<{}, {}>", k, v),
            Type::Tuple(ts) => {
                let s: Vec<String> = ts.iter().map(|t| t.to_string()).collect();
                write!(f, "({})", s.join(", "))
            }
            Type::Option(t) => write!(f, "{}?", t),
            Type::Result(ok, err) => write!(f, "{} ! {}", ok, err),
            Type::Object(fields) => {
                let s: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k, v))
                    .collect();
                write!(f, "{{ {} }}", s.join(", "))
            }
            Type::Enum { name, .. } => write!(f, "{}", name),
            Type::Union(alts) => {
                let s: Vec<String> = alts.iter().map(|t| t.to_string()).collect();
                write!(f, "{}", s.join(" | "))
            }
            Type::Fn { params, ret, .. } => {
                let s: Vec<String> = params.iter().map(|t| t.to_string()).collect();
                write!(f, "({}) => {}", s.join(", "), ret)
            }
            Type::Task(t) => write!(f, "Task<{}>", t),
            Type::Channel(t) => write!(f, "Channel<{}>", t),
            Type::Mutex(t) => write!(f, "Mutex<{}>", t),
            Type::JsonVal => write!(f, "Json"),
            Type::Regex => write!(f, "Regex"),
            Type::SqlDb => write!(f, "SqliteDb"),
            Type::SqlQuery => write!(f, "SqlQuery"),
            Type::HttpServer => write!(f, "HttpServer"),
            Type::HttpReq => write!(f, "HttpRequest"),
            Type::HttpResp => write!(f, "HttpResponse"),
            Type::TypeParam(n) => write!(f, "{}", n),
            Type::Unknown => write!(f, "unknown"),
        }
    }
}

pub fn resolve_type_expr(
    te: &TypeExpr,
    aliases: &HashMap<String, Type>,
) -> Result<Type, String> {
    resolve_type_expr_with_generics(te, aliases, &HashMap::new())
}

pub fn resolve_type_expr_with_generics(
    te: &TypeExpr,
    aliases: &HashMap<String, Type>,
    generic_structs: &HashMap<String, (Vec<String>, BTreeMap<String, Type>)>,
) -> Result<Type, String> {
    match te {
        TypeExpr::Named { name, args, .. } => match name.as_str() {
            "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "int" | "usize" => {
                Ok(Type::Int)
            }
            "f32" | "f64" | "float" | "number" => Ok(Type::Float),
            "bool" | "boolean" => Ok(Type::Bool),
            "string" | "str" | "String" => Ok(Type::Str),
            "void" | "unit" => Ok(Type::Void),
            "null" => Ok(Type::Null),
            "never" => Ok(Type::Never),
            "any" => Ok(Type::Unknown),
            "Json" => Ok(Type::JsonVal),
            "Regex" => Ok(Type::Regex),
            "SqliteDb" => Ok(Type::SqlDb),
            "SqlQuery" => Ok(Type::SqlQuery),
            "HttpServer" => Ok(Type::HttpServer),
            "HttpRequest" | "HttpReq" => Ok(Type::HttpReq),
            "HttpResponse" | "HttpResp" => Ok(Type::HttpResp),
            "Array" => {
                let inner = args
                    .first()
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Unknown);
                Ok(Type::Array(Box::new(inner)))
            }
            "Option" => {
                let inner = args
                    .first()
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Unknown);
                Ok(Type::Option(Box::new(inner)))
            }
            "Result" => {
                let ok = args
                    .first()
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Unknown);
                let err = args
                    .get(1)
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Str);
                Ok(Type::Result(Box::new(ok), Box::new(err)))
            }
            "Task" | "Promise" => {
                let inner = args
                    .first()
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Void);
                Ok(Type::Task(Box::new(inner)))
            }
            "Channel" => {
                let inner = args
                    .first()
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Int);
                Ok(Type::Channel(Box::new(inner)))
            }
            "Mutex" => {
                let inner = args
                    .first()
                    .map(|a| resolve_type_expr_with_generics(a, aliases, generic_structs))
                    .transpose()?
                    .unwrap_or(Type::Int);
                Ok(Type::Mutex(Box::new(inner)))
            }
            other => {
                if !args.is_empty() {
                    if let Some((tparams, template_fields)) = generic_structs.get(other) {
                        let mut subst = HashMap::new();
                        for (tp, arg_te) in tparams.iter().zip(args.iter()) {
                            let resolved_arg =
                                resolve_type_expr_with_generics(arg_te, aliases, generic_structs)?;
                            subst.insert(tp.clone(), resolved_arg);
                        }
                        let inst_fields: BTreeMap<String, Type> = template_fields
                            .iter()
                            .map(|(k, v)| (k.clone(), v.substitute(&subst)))
                            .collect();
                        return Ok(Type::Object(inst_fields));
                    }
                }
                if let Some(t) = aliases.get(other) {
                    Ok(t.clone())
                } else {
                    Err(format!("未定义的类型 `{}`", other))
                }
            }
        },
        TypeExpr::LiteralStr(s, _) => Ok(Type::LiteralStr(s.clone())),
        TypeExpr::LiteralInt(n, _) => Ok(Type::LiteralInt(*n)),
        TypeExpr::Object { fields, .. } => {
            let mut map = BTreeMap::new();
            for (k, v, opt) in fields {
                let mut resolved = resolve_type_expr_with_generics(v, aliases, generic_structs)?;
                if *opt {
                    resolved = Type::Option(Box::new(resolved));
                }
                map.insert(k.clone(), resolved);
            }
            Ok(Type::Object(map))
        }
        TypeExpr::Array(inner, _) => Ok(Type::Array(Box::new(resolve_type_expr_with_generics(
            inner,
            aliases,
            generic_structs,
        )?))),
        TypeExpr::Map(k, v, _) => Ok(Type::Map(
            Box::new(resolve_type_expr_with_generics(k, aliases, generic_structs)?),
            Box::new(resolve_type_expr_with_generics(v, aliases, generic_structs)?),
        )),
        TypeExpr::Optional(inner, _) => Ok(Type::Option(Box::new(
            resolve_type_expr_with_generics(inner, aliases, generic_structs)?,
        ))),
        TypeExpr::Result(ok, err, _) => Ok(Type::Result(
            Box::new(resolve_type_expr_with_generics(ok, aliases, generic_structs)?),
            Box::new(resolve_type_expr_with_generics(err, aliases, generic_structs)?),
        )),
        TypeExpr::Union(items, _) => {
            let mut resolved = Vec::new();
            for it in items {
                resolved.push(resolve_type_expr_with_generics(it, aliases, generic_structs)?);
            }
            Ok(Type::make_union(resolved))
        }
        TypeExpr::Intersection(items, _) => {
            let mut resolved = Vec::new();
            for it in items {
                resolved.push(resolve_type_expr_with_generics(it, aliases, generic_structs)?);
            }
            Type::make_intersection(resolved)
        }
        TypeExpr::Fn { params, ret, .. } => {
            let mut ps = Vec::new();
            for p in params {
                ps.push(resolve_type_expr_with_generics(p, aliases, generic_structs)?);
            }
            let r = resolve_type_expr_with_generics(ret, aliases, generic_structs)?;
            Ok(Type::Fn {
                params: ps,
                ret: Box::new(r),
                is_async: false,
                is_pure: false,
            })
        }
        TypeExpr::Tuple(items, _) => {
            let mut ts = Vec::new();
            for it in items {
                ts.push(resolve_type_expr_with_generics(it, aliases, generic_structs)?);
            }
            Ok(Type::Tuple(ts))
        }
    }
}
