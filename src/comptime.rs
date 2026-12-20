use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::diagnostic::Diagnostic;
use crate::span::Span;

#[derive(Debug, Clone)]
pub enum ComptimeVal {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Array(Vec<ComptimeVal>),
    Void,
}

impl ComptimeVal {
    pub fn to_expr(&self, span: Span) -> Expr {
        match self {
            ComptimeVal::Int(n) => Expr::new(ExprKind::Int(*n), span),
            ComptimeVal::Float(f) => Expr::new(ExprKind::Float(*f), span),
            ComptimeVal::Bool(b) => Expr::new(ExprKind::Bool(*b), span),
            ComptimeVal::Str(s) => Expr::new(ExprKind::String(s.clone()), span),
            ComptimeVal::Array(vs) => Expr::new(
                ExprKind::Array(
                    vs.iter()
                        .map(|v| ArrayElem::Single(v.to_expr(span)))
                        .collect(),
                ),
                span,
            ),
            ComptimeVal::Void => Expr::new(ExprKind::Null, span),
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            ComptimeVal::Int(n) => n.to_string(),
            ComptimeVal::Float(f) => format!("{}", f),
            ComptimeVal::Bool(b) => b.to_string(),
            ComptimeVal::Str(s) => s.clone(),
            ComptimeVal::Array(vs) => {
                let s: Vec<String> = vs.iter().map(|v| v.as_str()).collect();
                format!("[{}]", s.join(", "))
            }
            ComptimeVal::Void => "void".into(),
        }
    }
}

/// Full compile-time evaluation engine (`comptime const`, `comptime { ... }`, `embed(...)`,
/// `embedJson(...)`, and static SQL / Regex / JSON template validation).
pub struct ComptimeEvaluator {
    base_dir: PathBuf,
    consts: HashMap<String, ComptimeVal>,
    pure_fns: HashMap<String, FnDecl>,
    pub diagnostics: Vec<Diagnostic>,
}

impl ComptimeEvaluator {
    pub fn new(base_dir: impl AsRef<Path>) -> Self {
        Self {
            base_dir: base_dir.as_ref().to_path_buf(),
            consts: HashMap::new(),
            pure_fns: HashMap::new(),
            diagnostics: Vec::new(),
        }
    }

    pub fn evaluate_program(&mut self, prog: &mut Program) {
        // Register all comptime/pure functions first so comptime blocks can call them!
        for item in &prog.items {
            if let Item::Function(f) = item {
                if f.is_pure || f.is_comptime {
                    self.pure_fns.insert(f.name.clone(), f.clone());
                }
            }
        }

        // First pass: top-level comptime consts & comptime blocks
        for item in &mut prog.items {
            match item {
                Item::Const(c) if c.is_comptime => {
                    let mut env = self.consts.clone();
                    match self.eval_expr(&c.value, &mut env, 0) {
                        Ok(val) => {
                            self.consts.insert(c.name.clone(), val.clone());
                            c.value = val.to_expr(c.value.span);
                        }
                        Err(d) => self.diagnostics.push(d),
                    }
                }
                Item::ComptimeBlock(blk) => {
                    let mut env = self.consts.clone();
                    if let Err(d) = self.eval_block(blk, &mut env, 0) {
                        self.diagnostics.push(d);
                    }
                    // Preserve any newly defined comptime consts
                    for (k, v) in env {
                        self.consts.entry(k).or_insert(v);
                    }
                }
                _ => {}
            }
        }

        // Second pass: inline `comptime` expressions, `comptime const` inside functions,
        // and compile-time tagged templates (`sql`, `re`, `json`) everywhere!
        for item in &mut prog.items {
            match item {
                Item::Function(f) => self.rewrite_block(&mut f.body),
                Item::Impl(im) => {
                    for m in &mut im.methods {
                        self.rewrite_block(&mut m.body);
                    }
                }
                Item::Test(t) => self.rewrite_block(&mut t.body),
                Item::Const(c) if !c.is_comptime => self.rewrite_expr(&mut c.value),
                _ => {}
            }
        }
    }

    fn rewrite_block(&mut self, block: &mut Block) {
        for stmt in &mut block.stmts {
            match stmt {
                Stmt::VarDecl {
                    is_comptime,
                    pattern,
                    value,
                    ..
                } => {
                    if *is_comptime {
                        let mut env = self.consts.clone();
                        match self.eval_expr(value, &mut env, 0) {
                            Ok(val) => {
                                if let BindingPattern::Ident(nm, _) = pattern {
                                    self.consts.insert(nm.clone(), val.clone());
                                }
                                *value = val.to_expr(value.span);
                            }
                            Err(d) => self.diagnostics.push(d),
                        }
                    } else {
                        self.rewrite_expr(value);
                    }
                }
                Stmt::Assign { target, value, .. } => {
                    self.rewrite_expr(target);
                    self.rewrite_expr(value);
                }
                Stmt::Expr(e) | Stmt::Return(Some(e), _) | Stmt::Defer { expr: e, .. } => {
                    self.rewrite_expr(e);
                }
                Stmt::While { cond, body, .. } => {
                    self.rewrite_expr(cond);
                    self.rewrite_block(body);
                }
                Stmt::Loop { body, .. } => self.rewrite_block(body),
                Stmt::ForIn { iter, body, .. } => {
                    self.rewrite_expr(iter);
                    self.rewrite_block(body);
                }
                Stmt::ComptimeBlock(b) => {
                    let mut env = self.consts.clone();
                    if let Err(d) = self.eval_block(b, &mut env, 0) {
                        self.diagnostics.push(d);
                    }
                }
                _ => {}
            }
        }
        if let Some(tail) = &mut block.tail {
            self.rewrite_expr(tail);
        }
    }

    fn rewrite_expr(&mut self, expr: &mut Expr) {
        let sp = expr.span;
        if let ExprKind::Call { callee, .. } = &expr.kind {
            if let ExprKind::Ident(nm) = &callee.kind {
                if nm == "embed" || nm == "embedJson" {
                    let mut env = self.consts.clone();
                    match self.eval_expr(expr, &mut env, 0) {
                        Ok(val) => {
                            *expr = val.to_expr(sp);
                            return;
                        }
                        Err(d) => {
                            self.diagnostics.push(d);
                            return;
                        }
                    }
                }
            }
        }
        match &mut expr.kind {
            ExprKind::Comptime(inner) => {
                let mut env = self.consts.clone();
                match self.eval_expr(inner, &mut env, 0) {
                    Ok(val) => {
                        *expr = val.to_expr(sp);
                        return;
                    }
                    Err(d) => self.diagnostics.push(d),
                }
            }
            ExprKind::Call { callee, args, .. } => {
                self.rewrite_expr(callee);
                for a in args {
                    self.rewrite_expr(&mut a.value);
                }
            }
            ExprKind::TaggedTemplate { tag, parts } => {
                self.validate_tagged_template(tag, parts, sp);
                for p in parts {
                    if let TemplateExprPart::Expr { expr: e, .. } = p {
                        self.rewrite_expr(e);
                    }
                }
            }
            ExprKind::Template(parts) => {
                for p in parts {
                    if let TemplateExprPart::Expr { expr: e, .. } = p {
                        self.rewrite_expr(e);
                    }
                }
            }
            ExprKind::Unary { expr: e, .. }
            | ExprKind::IsType { expr: e, .. }
            | ExprKind::FieldAccess { object: e, .. }
            | ExprKind::Try(e)
            | ExprKind::Await(e)
            | ExprKind::Spawn(e)
            | ExprKind::Move(e)
            | ExprKind::AutoClone(e) => self.rewrite_expr(e),
            ExprKind::Binary { left, right, .. } => {
                self.rewrite_expr(left);
                self.rewrite_expr(right);
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                self.rewrite_expr(receiver);
                for a in args {
                    self.rewrite_expr(&mut a.value);
                }
            }
            ExprKind::Index { object, index } => {
                self.rewrite_expr(object);
                self.rewrite_expr(index);
            }
            ExprKind::Slice {
                object, start, end, ..
            } => {
                self.rewrite_expr(object);
                if let Some(s) = start {
                    self.rewrite_expr(s);
                }
                if let Some(e) = end {
                    self.rewrite_expr(e);
                }
            }
            ExprKind::Array(elems) => {
                for el in elems {
                    match el {
                        ArrayElem::Single(e) | ArrayElem::Spread(e) => self.rewrite_expr(e),
                    }
                }
            }
            ExprKind::Tuple(elems) => {
                for e in elems {
                    self.rewrite_expr(e);
                }
            }
            ExprKind::ListComp {
                elem, iter, cond, ..
            } => {
                self.rewrite_expr(elem);
                self.rewrite_expr(iter);
                if let Some(c) = cond {
                    self.rewrite_expr(c);
                }
            }
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.rewrite_expr(k);
                    self.rewrite_expr(v);
                }
            }
            ExprKind::Object { fields, .. } => {
                for f in fields {
                    match f {
                        ObjectFieldInit::Field { value, .. } => self.rewrite_expr(value),
                        ObjectFieldInit::Spread { expr: e, .. } => self.rewrite_expr(e),
                    }
                }
            }
            ExprKind::WithUpdate { base, updates, .. } => {
                self.rewrite_expr(base);
                for u in updates {
                    self.rewrite_expr(&mut u.value);
                }
            }
            ExprKind::Block(b) => self.rewrite_block(b),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.rewrite_expr(cond);
                self.rewrite_block(then_branch);
                if let Some(eb) = else_branch {
                    self.rewrite_expr(eb);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.rewrite_expr(scrutinee);
                for a in arms {
                    if let Some(g) = &mut a.guard {
                        self.rewrite_expr(g);
                    }
                    self.rewrite_expr(&mut a.body);
                }
            }
            ExprKind::Lambda { body, .. } => self.rewrite_expr(body),
            ExprKind::Catch { expr: e, handler, .. } => {
                self.rewrite_expr(e);
                self.rewrite_expr(handler);
            }
            ExprKind::OrReturn {
                expr: e,
                return_expr,
            } => {
                self.rewrite_expr(e);
                self.rewrite_expr(return_expr);
            }
            _ => {}
        }
    }

    fn validate_tagged_template(&mut self, tag: &str, parts: &[TemplateExprPart], span: Span) {
        let mut skeleton = String::new();
        for p in parts {
            match p {
                TemplateExprPart::Literal(s) => skeleton.push_str(s),
                TemplateExprPart::Expr { .. } => skeleton.push_str("?"),
            }
        }
        let trimmed = skeleton.trim();

        match tag {
            "sql" => {
                let upper = trimmed.to_uppercase();
                let valid_starts = [
                    "SELECT ", "INSERT ", "UPDATE ", "DELETE ", "CREATE ", "DROP ", "BEGIN",
                    "COMMIT", "ROLLBACK",
                ];
                if !valid_starts.iter().any(|k| upper.starts_with(k)) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0602",
                            format!("编译期 SQL 语法校验失败：无效的 SQL 起始关键字 `{}`", trimmed),
                            span,
                        )
                        .with_explanation("zk 的 `sql` 标记模板会在编译期自动校验 SQL 语句结构，并将 `${expr}` 自动转换为 `?` 参数化占位以杜绝 SQL 注入。")
                        .with_suggestion("请确保 SQL 以 SELECT / INSERT / UPDATE / DELETE / CREATE / BEGIN / COMMIT 等合法关键字开头。"),
                    );
                }
                if upper.starts_with("SELECT ") && !upper.contains(" FROM ") && !upper.contains("1") {
                    self.diagnostics.push(
                        Diagnostic::error("E0602", "编译期 SQL 校验失败：SELECT 语句缺少 FROM 子句", span)
                            .with_suggestion("检查 SQL 语句中是否漏写了 `FROM 表名`。"),
                    );
                }
            }
            "re" => {
                if let Err(reason) = validate_regex_syntax(trimmed) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0603",
                            format!("编译期正则表达式校验失败：{}", reason),
                            span,
                        )
                        .with_explanation("`re` 标记模板在编译期检查括号、字符集与量词合法性，避免运行时崩溃。"),
                    );
                }
            }
            "json" => {
                // Only validate purely literal JSON templates at compile time
                let has_interp = parts
                    .iter()
                    .any(|p| matches!(p, TemplateExprPart::Expr { .. }));
                if !has_interp {
                    if let Err(reason) = validate_json_syntax(trimmed) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0604",
                                format!("编译期 JSON 校验失败：{}", reason),
                                span,
                            )
                            .with_explanation("`json` 标记模板在编译期静态验证 JSON 合法性。"),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn eval_block(
        &self,
        blk: &Block,
        env: &mut HashMap<String, ComptimeVal>,
        depth: usize,
    ) -> Result<(ComptimeVal, bool), Diagnostic> {
        if depth > 64 {
            return Err(Diagnostic::error(
                "E0601",
                "comptime 编译期求值递归深度超过上限 (64)",
                blk.span,
            ));
        }
        let mut last = ComptimeVal::Void;
        for stmt in &blk.stmts {
            match stmt {
                Stmt::VarDecl { pattern, value, .. } => {
                    let (v, ret) = self.eval_expr_flow(value, env, depth + 1)?;
                    if ret {
                        return Ok((v, true));
                    }
                    if let BindingPattern::Ident(nm, _) = pattern {
                        env.insert(nm.clone(), v);
                    }
                }
                Stmt::Assign {
                    target, op, value, ..
                } => {
                    let (v, ret) = self.eval_expr_flow(value, env, depth + 1)?;
                    if ret {
                        return Ok((v, true));
                    }
                    if let ExprKind::Ident(nm) = &target.kind {
                        match op {
                            AssignOp::Assign => {
                                env.insert(nm.clone(), v);
                            }
                            AssignOp::AddAssign => {
                                if let (Some(ComptimeVal::Int(a)), ComptimeVal::Int(b)) =
                                    (env.get(nm), v)
                                {
                                    env.insert(nm.clone(), ComptimeVal::Int(a + b));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Stmt::Expr(e) => {
                    let (v, ret) = self.eval_expr_flow(e, env, depth + 1)?;
                    if ret {
                        return Ok((v, true));
                    }
                    last = v;
                }
                Stmt::Return(Some(e), _) => {
                    let v = self.eval_expr(e, env, depth + 1)?;
                    return Ok((v, true));
                }
                Stmt::Return(None, _) => return Ok((ComptimeVal::Void, true)),
                Stmt::While { cond, body, .. } => {
                    let mut iters = 0usize;
                    while matches!(self.eval_expr(cond, env, depth + 1)?, ComptimeVal::Bool(true)) {
                        let (v, ret) = self.eval_block(body, env, depth + 1)?;
                        if ret {
                            return Ok((v, true));
                        }
                        iters += 1;
                        if iters > 10_000 {
                            return Err(Diagnostic::error(
                                "E0601",
                                "comptime 循环超过 10000 次步数限制",
                                body.span,
                            ));
                        }
                    }
                }
                Stmt::ForIn { var, iter, body, .. } => {
                    if let ComptimeVal::Array(items) = self.eval_expr(iter, env, depth + 1)? {
                        for it in items {
                            env.insert(var.clone(), it);
                            let (v, ret) = self.eval_block(body, env, depth + 1)?;
                            if ret {
                                return Ok((v, true));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(tail) = &blk.tail {
            let (v, ret) = self.eval_expr_flow(tail, env, depth + 1)?;
            return Ok((v, ret));
        }
        Ok((last, false))
    }

    fn eval_expr_flow(
        &self,
        expr: &Expr,
        env: &mut HashMap<String, ComptimeVal>,
        depth: usize,
    ) -> Result<(ComptimeVal, bool), Diagnostic> {
        match &expr.kind {
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                if matches!(self.eval_expr(cond, env, depth + 1)?, ComptimeVal::Bool(true)) {
                    self.eval_block(then_branch, env, depth + 1)
                } else if let Some(eb) = else_branch {
                    self.eval_expr_flow(eb, env, depth + 1)
                } else {
                    Ok((ComptimeVal::Void, false))
                }
            }
            ExprKind::Block(b) => self.eval_block(b, env, depth + 1),
            _ => Ok((self.eval_expr(expr, env, depth)?, false)),
        }
    }

    fn eval_expr(
        &self,
        expr: &Expr,
        env: &mut HashMap<String, ComptimeVal>,
        depth: usize,
    ) -> Result<ComptimeVal, Diagnostic> {
        if depth > 64 {
            return Err(Diagnostic::error(
                "E0601",
                "comptime 表达式递归超过上限",
                expr.span,
            ));
        }
        match &expr.kind {
            ExprKind::Int(n) => Ok(ComptimeVal::Int(*n)),
            ExprKind::Float(f) => Ok(ComptimeVal::Float(*f)),
            ExprKind::Bool(b) => Ok(ComptimeVal::Bool(*b)),
            ExprKind::String(s) => Ok(ComptimeVal::Str(s.clone())),
            ExprKind::Ident(nm) => env
                .get(nm)
                .or_else(|| self.consts.get(nm))
                .cloned()
                .ok_or_else(|| {
                    Diagnostic::error(
                        "E0601",
                        format!("comptime 编译期求值中未找到常量 `{}`", nm),
                        expr.span,
                    )
                    .with_explanation("编译期求值只能访问 `comptime const`、字面量或当前纯函数参数。")
                }),
            ExprKind::Template(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        TemplateExprPart::Literal(s) => out.push_str(s),
                        TemplateExprPart::Expr { expr: e, .. } => {
                            let v = self.eval_expr(e, env, depth + 1)?;
                            out.push_str(&v.as_str());
                        }
                    }
                }
                Ok(ComptimeVal::Str(out))
            }
            ExprKind::Unary { op, expr: inner } => {
                let v = self.eval_expr(inner, env, depth + 1)?;
                match (op, v) {
                    (UnaryOp::Neg, ComptimeVal::Int(n)) => Ok(ComptimeVal::Int(-n)),
                    (UnaryOp::Neg, ComptimeVal::Float(f)) => Ok(ComptimeVal::Float(-f)),
                    (UnaryOp::Not, ComptimeVal::Bool(b)) => Ok(ComptimeVal::Bool(!b)),
                    _ => Err(Diagnostic::error(
                        "E0601",
                        "comptime 一元运算类型不匹配",
                        expr.span,
                    )),
                }
            }
            ExprKind::Binary { op, left, right } => {
                let lv = self.eval_expr(left, env, depth + 1)?;
                let rv = self.eval_expr(right, env, depth + 1)?;
                match (op, lv, rv) {
                    (BinaryOp::Add, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Int(a + b))
                    }
                    (BinaryOp::Sub, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Int(a - b))
                    }
                    (BinaryOp::Mul, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Int(a * b))
                    }
                    (BinaryOp::Div, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        if b == 0 {
                            return Err(Diagnostic::error(
                                "E0601",
                                "comptime 编译期检测到除以 0 错误",
                                expr.span,
                            ));
                        }
                        Ok(ComptimeVal::Int(a / b))
                    }
                    (BinaryOp::Mod, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Int(a % b))
                    }
                    (BinaryOp::Add, ComptimeVal::Float(a), ComptimeVal::Float(b)) => {
                        Ok(ComptimeVal::Float(a + b))
                    }
                    (BinaryOp::Mul, ComptimeVal::Float(a), ComptimeVal::Float(b)) => {
                        Ok(ComptimeVal::Float(a * b))
                    }
                    (BinaryOp::Add, ComptimeVal::Str(a), ComptimeVal::Str(b)) => {
                        Ok(ComptimeVal::Str(format!("{}{}", a, b)))
                    }
                    (BinaryOp::Eq, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Bool(a == b))
                    }
                    (BinaryOp::Neq, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Bool(a != b))
                    }
                    (BinaryOp::Lt, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Bool(a < b))
                    }
                    (BinaryOp::Lte, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Bool(a <= b))
                    }
                    (BinaryOp::Gt, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Bool(a > b))
                    }
                    (BinaryOp::Gte, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Bool(a >= b))
                    }
                    (BinaryOp::Eq, ComptimeVal::Str(a), ComptimeVal::Str(b)) => {
                        Ok(ComptimeVal::Bool(a == b))
                    }
                    (BinaryOp::And, ComptimeVal::Bool(a), ComptimeVal::Bool(b)) => {
                        Ok(ComptimeVal::Bool(a && b))
                    }
                    (BinaryOp::Or, ComptimeVal::Bool(a), ComptimeVal::Bool(b)) => {
                        Ok(ComptimeVal::Bool(a || b))
                    }
                    (BinaryOp::Range, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Array((a..b).map(ComptimeVal::Int).collect()))
                    }
                    (BinaryOp::RangeInc, ComptimeVal::Int(a), ComptimeVal::Int(b)) => {
                        Ok(ComptimeVal::Array((a..=b).map(ComptimeVal::Int).collect()))
                    }
                    _ => Err(Diagnostic::error(
                        "E0601",
                        "comptime 不支持的二元运算或类型组合",
                        expr.span,
                    )),
                }
            }
            ExprKind::Array(elems) => {
                let mut out = Vec::new();
                for el in elems {
                    if let ArrayElem::Single(e) = el {
                        out.push(self.eval_expr(e, env, depth + 1)?);
                    }
                }
                Ok(ComptimeVal::Array(out))
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                if matches!(self.eval_expr(cond, env, depth + 1)?, ComptimeVal::Bool(true)) {
                    Ok(self.eval_block(then_branch, env, depth + 1)?.0)
                } else if let Some(eb) = else_branch {
                    self.eval_expr(eb, env, depth + 1)
                } else {
                    Ok(ComptimeVal::Void)
                }
            }
            ExprKind::Block(b) => Ok(self.eval_block(b, env, depth + 1)?.0),
            ExprKind::Call { callee, args, .. } => {
                let ExprKind::Ident(fname) = &callee.kind else {
                    return Err(Diagnostic::error(
                        "E0601",
                        "comptime 中仅支持调用具名纯函数或编译期内建函数",
                        expr.span,
                    ));
                };

                // Builtin comptime functions
                if fname == "embed" || fname == "embedJson" {
                    let Some(first) = args.first() else {
                        return Err(Diagnostic::error(
                            "E0605",
                            format!("`{}` 需要传入一个文件路径字符串参数", fname),
                            expr.span,
                        ));
                    };
                    let ComptimeVal::Str(rel) = self.eval_expr(&first.value, env, depth + 1)? else {
                        return Err(Diagnostic::error(
                            "E0605",
                            format!("`{}` 的路径参数必须在编译期为字符串", fname),
                            first.span,
                        ));
                    };
                    let mut full_path = self.base_dir.join(&rel);
                    if !full_path.exists() {
                        if let Some(parent) = self.base_dir.parent() {
                            let alt = parent.join(&rel);
                            if alt.exists() {
                                full_path = alt;
                            }
                        }
                    }
                    let content = fs::read_to_string(&full_path).map_err(|e| {
                        Diagnostic::error(
                            "E0605",
                            format!("编译期静态打包失败：无法读取文件 `{}` ({})", rel, e),
                            first.span,
                        )
                        .with_explanation("`embed` 会在编译期把外部文件内容直接内嵌进单文件可执行程序中。")
                    })?;
                    if fname == "embedJson" {
                        if let Err(err) = validate_json_syntax(content.trim()) {
                            return Err(Diagnostic::error(
                                "E0604",
                                format!("编译期 `embedJson(\"{}\")` JSON 校验失败：{}", rel, err),
                                first.span,
                            ));
                        }
                    }
                    return Ok(ComptimeVal::Str(content));
                }

                if fname == "assert" {
                    let Some(first) = args.first() else {
                        return Ok(ComptimeVal::Void);
                    };
                    let ok = self.eval_expr(&first.value, env, depth + 1)?;
                    if !matches!(ok, ComptimeVal::Bool(true)) {
                        let msg = if let Some(m) = args.get(1) {
                            self.eval_expr(&m.value, env, depth + 1)?.as_str()
                        } else {
                            "编译期断言条件为假".into()
                        };
                        return Err(Diagnostic::error(
                            "E0606",
                            format!("编译期断言失败：{}", msg),
                            expr.span,
                        ));
                    }
                    return Ok(ComptimeVal::Void);
                }

                if fname == "validateJson" {
                    if let Some(first) = args.first() {
                        let ComptimeVal::Str(s) = self.eval_expr(&first.value, env, depth + 1)? else {
                            return Err(Diagnostic::error("E0604", "validateJson 参数必须是字符串", first.span));
                        };
                        validate_json_syntax(s.trim()).map_err(|e| {
                            Diagnostic::error("E0604", format!("编译期 JSON 校验失败：{}", e), first.span)
                        })?;
                        return Ok(ComptimeVal::Bool(true));
                    }
                }

                // Call user-defined `pure fn` / `comptime fn`
                let Some(fdecl) = self.pure_fns.get(fname).cloned() else {
                    return Err(Diagnostic::error(
                        "E0601",
                        format!("函数 `{}` 未声明为 `pure fn` 或 `comptime fn`，无法在编译期执行", fname),
                        expr.span,
                    )
                    .with_suggestion(format!("将函数 `{}` 标记为 `pure fn {}` 后即可用于编译期求值。", fname, fname)));
                };

                let mut fn_env = self.consts.clone();
                for (i, p) in fdecl.params.iter().enumerate() {
                    let val = if let Some(arg) = args.get(i) {
                        self.eval_expr(&arg.value, env, depth + 1)?
                    } else if let Some(def) = &p.default {
                        self.eval_expr(def, env, depth + 1)?
                    } else {
                        return Err(Diagnostic::error(
                            "E0601",
                            format!("comptime 调用 `{}` 缺少参数 `{}`", fname, p.name),
                            expr.span,
                        ));
                    };
                    fn_env.insert(p.name.clone(), val);
                }
                Ok(self.eval_block(&fdecl.body, &mut fn_env, depth + 1)?.0)
            }
            ExprKind::Comptime(inner) => self.eval_expr(inner, env, depth + 1),
            _ => Err(Diagnostic::error(
                "E0601",
                "该表达式无法在编译期求值",
                expr.span,
            )),
        }
    }
}

pub fn validate_regex_syntax(pat: &str) -> Result<(), String> {
    let mut paren = 0i32;
    let mut in_class = false;
    let mut chars = pat.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.next().is_none() {
                return Err("末尾存在悬空的转义反斜杠 `\\`".into());
            }
            continue;
        }
        if in_class {
            if c == ']' {
                in_class = false;
            }
            continue;
        }
        match c {
            '[' => in_class = true,
            ']' => return Err("多余的字符集闭合符号 `]`".into()),
            '(' => paren += 1,
            ')' => {
                paren -= 1;
                if paren < 0 {
                    return Err("括号 `)` 缺少匹配的 `(`".into());
                }
            }
            _ => {}
        }
    }
    if in_class {
        return Err("字符集 `[...` 未闭合".into());
    }
    if paren != 0 {
        return Err("分组括号 `(...` 未闭合".into());
    }
    Ok(())
}

pub fn validate_json_syntax(input: &str) -> Result<(), String> {
    struct Jp<'a> {
        b: &'a [u8],
        p: usize,
    }
    impl<'a> Jp<'a> {
        fn ws(&mut self) {
            while self.p < self.b.len() && matches!(self.b[self.p], b' ' | b'\t' | b'\r' | b'\n') {
                self.p += 1;
            }
        }
        fn parse_val(&mut self) -> Result<(), String> {
            self.ws();
            if self.p >= self.b.len() {
                return Err("意外到达 JSON 末尾".into());
            }
            match self.b[self.p] {
                b'{' => self.parse_obj(),
                b'[' => self.parse_arr(),
                b'"' => self.parse_str(),
                b't' => self.expect(b"true"),
                b'f' => self.expect(b"false"),
                b'n' => self.expect(b"null"),
                b'-' | b'0'..=b'9' => self.parse_num(),
                c => Err(format!("非法字符 `{}`", c as char)),
            }
        }
        fn expect(&mut self, lit: &[u8]) -> Result<(), String> {
            if self.b[self.p..].starts_with(lit) {
                self.p += lit.len();
                Ok(())
            } else {
                Err(format!("预期 `{}`", String::from_utf8_lossy(lit)))
            }
        }
        fn parse_str(&mut self) -> Result<(), String> {
            self.p += 1;
            while self.p < self.b.len() {
                match self.b[self.p] {
                    b'"' => {
                        self.p += 1;
                        return Ok(());
                    }
                    b'\\' => {
                        self.p += 2;
                    }
                    _ => self.p += 1,
                }
            }
            Err("JSON 字符串未闭合".into())
        }
        fn parse_num(&mut self) -> Result<(), String> {
            if self.b[self.p] == b'-' {
                self.p += 1;
            }
            let start = self.p;
            while self.p < self.b.len() && self.b[self.p].is_ascii_digit() {
                self.p += 1;
            }
            if self.p == start {
                return Err("无效 JSON 数字".into());
            }
            if self.p < self.b.len() && self.b[self.p] == b'.' {
                self.p += 1;
                while self.p < self.b.len() && self.b[self.p].is_ascii_digit() {
                    self.p += 1;
                }
            }
            Ok(())
        }
        fn parse_obj(&mut self) -> Result<(), String> {
            self.p += 1;
            self.ws();
            if self.p < self.b.len() && self.b[self.p] == b'}' {
                self.p += 1;
                return Ok(());
            }
            loop {
                self.ws();
                if self.p >= self.b.len() || self.b[self.p] != b'"' {
                    return Err("JSON 对象键必须为双引号字符串".into());
                }
                self.parse_str()?;
                self.ws();
                if self.p >= self.b.len() || self.b[self.p] != b':' {
                    return Err("JSON 对象键值对缺少 `:`".into());
                }
                self.p += 1;
                self.parse_val()?;
                self.ws();
                if self.p < self.b.len() && self.b[self.p] == b',' {
                    self.p += 1;
                } else {
                    break;
                }
            }
            if self.p < self.b.len() && self.b[self.p] == b'}' {
                self.p += 1;
                Ok(())
            } else {
                Err("JSON 对象缺少闭合 `}`".into())
            }
        }
        fn parse_arr(&mut self) -> Result<(), String> {
            self.p += 1;
            self.ws();
            if self.p < self.b.len() && self.b[self.p] == b']' {
                self.p += 1;
                return Ok(());
            }
            loop {
                self.parse_val()?;
                self.ws();
                if self.p < self.b.len() && self.b[self.p] == b',' {
                    self.p += 1;
                } else {
                    break;
                }
            }
            if self.p < self.b.len() && self.b[self.p] == b']' {
                self.p += 1;
                Ok(())
            } else {
                Err("JSON 数组缺少闭合 `]`".into())
            }
        }
    }
    let mut jp = Jp {
        b: input.as_bytes(),
        p: 0,
    };
    jp.parse_val()?;
    jp.ws();
    if jp.p != jp.b.len() {
        return Err("JSON 末尾存在多余字符".into());
    }
    Ok(())
}
