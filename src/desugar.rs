use crate::ast::*;
use crate::span::Span;

pub struct Desugarer {
    counter: usize,
}

impl Desugarer {
    pub fn new() -> Self {
        Self { counter: 0 }
    }

    fn fresh(&mut self, prefix: &str) -> String {
        let id = self.counter;
        self.counter += 1;
        format!("__{}{}", prefix, id)
    }

    pub fn desugar_program(&mut self, prog: &mut Program) {
        for item in &mut prog.items {
            match item {
                Item::Function(f) => {
                    for p in &mut f.params {
                        if let Some(d) = &mut p.default {
                            self.desugar_expr(d);
                        }
                    }
                    for r in &mut f.requires {
                        self.desugar_expr(r);
                    }
                    for e in &mut f.ensures {
                        self.desugar_expr(e);
                    }
                    self.desugar_block(&mut f.body);
                }
                Item::Const(c) => self.desugar_expr(&mut c.value),
                Item::Struct(s) => {
                    for f in &mut s.fields {
                        if let Some(d) = &mut f.default {
                            self.desugar_expr(d);
                        }
                    }
                }
                Item::Trait(tr) => {
                    for m in &mut tr.methods {
                        if let Some(b) = &mut m.default_body {
                            self.desugar_block(b);
                        }
                    }
                }
                Item::Impl(im) => {
                    for m in &mut im.methods {
                        self.desugar_block(&mut m.body);
                    }
                }
                Item::ComptimeBlock(b) => self.desugar_block(b),
                Item::Test(t) => self.desugar_block(&mut t.body),
                _ => {}
            }
        }
    }

    fn desugar_block(&mut self, block: &mut Block) {
        for stmt in &mut block.stmts {
            self.desugar_stmt(stmt);
        }
        if let Some(tail) = &mut block.tail {
            self.desugar_expr(tail);
        }
    }

    fn desugar_stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::VarDecl { value, .. } => {
                self.desugar_expr(value);
                if contains_placeholder(value) {
                    let wrapped = self.wrap_placeholder_lambda(value.clone());
                    *value = wrapped;
                }
            }
            Stmt::Assign { target, op, value, span } => {
                self.desugar_expr(target);
                self.desugar_expr(value);
                if matches!(op, AssignOp::NullCoalesceAssign) {
                    let sp = *span;
                    let lhs_clone = target.clone();
                    let rhs_clone = value.clone();
                    *op = AssignOp::Assign;
                    *value = Expr::new(
                        ExprKind::Binary {
                            op: BinaryOp::NullCoalesce,
                            left: Box::new(lhs_clone),
                            right: Box::new(rhs_clone),
                        },
                        sp,
                    );
                }
            }
            Stmt::Expr(e) => self.desugar_expr(e),
            Stmt::Return(Some(e), _) => {
                self.desugar_expr(e);
                if contains_placeholder(e) {
                    *e = self.wrap_placeholder_lambda(e.clone());
                }
            }
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::While { cond, body, .. } => {
                self.desugar_expr(cond);
                self.desugar_block(body);
            }
            Stmt::Loop { body, .. } => self.desugar_block(body),
            Stmt::ForIn { iter, body, .. } => {
                self.desugar_expr(iter);
                self.desugar_block(body);
            }
            Stmt::Defer { expr, .. } => self.desugar_expr(expr),
            Stmt::ComptimeBlock(b) => self.desugar_block(b),
        }
    }

    fn desugar_expr(&mut self, expr: &mut Expr) {
        let sp = expr.span;
        match &mut expr.kind {
            ExprKind::Binary { op, left, right } => {
                let op_val = *op;
                self.desugar_expr(left);

                if op_val == BinaryOp::Pipe {
                    let lhs = (**left).clone();
                    let mut rhs = (**right).clone();
                    if contains_placeholder(&rhs) {
                        replace_placeholder(&mut rhs, &lhs);
                        self.desugar_expr(&mut rhs);
                        *expr = rhs;
                    } else {
                        self.desugar_expr(&mut rhs);
                        *expr = pipe_apply(lhs, rhs, sp);
                    }
                    return;
                }

                if op_val == BinaryOp::Compose {
                    self.desugar_expr(right);
                    let f = (**left).clone();
                    let g = (**right).clone();
                    let pname = self.fresh("x");
                    let pexpr = Expr::new(ExprKind::Ident(pname.clone()), sp);
                    let first_call = apply_fn_expr(f, pexpr, sp);
                    let second_call = apply_fn_expr(g, first_call, sp);
                    *expr = Expr::new(
                        ExprKind::Lambda {
                            is_async: false,
                            params: vec![Param {
                                name: pname,
                                is_mut: false,
                                is_move: false,
                                ty: None,
                                default: None,
                                span: sp,
                            }],
                            body: Box::new(second_call),
                        },
                        sp,
                    );
                    return;
                }

                if op_val == BinaryOp::TryPipe {
                    let lhs = (**left).clone();
                    let mut rhs = (**right).clone();
                    let ok_var = self.fresh("ok");
                    let err_var = self.fresh("err");
                    let ok_ident = Expr::new(ExprKind::Ident(ok_var.clone()), sp);
                    let ok_body = if contains_placeholder(&rhs) {
                        replace_placeholder(&mut rhs, &ok_ident);
                        self.desugar_expr(&mut rhs);
                        rhs
                    } else {
                        self.desugar_expr(&mut rhs);
                        pipe_apply(ok_ident, rhs, sp)
                    };
                    let err_body = Expr::new(
                        ExprKind::Call {
                            callee: Box::new(Expr::new(ExprKind::Ident("Err".into()), sp)),
                            type_args: Vec::new(),
                            args: vec![CallArg {
                                name: None,
                                value: Expr::new(ExprKind::Ident(err_var.clone()), sp),
                                is_spread: false,
                                span: sp,
                            }],
                        },
                        sp,
                    );
                    *expr = Expr::new(
                        ExprKind::Match {
                            scrutinee: Box::new(lhs),
                            arms: vec![
                                MatchArm {
                                    pattern: Pattern::Variant {
                                        enum_name: None,
                                        variant: "Ok".into(),
                                        bindings: vec![Pattern::Ident(ok_var, sp)],
                                        span: sp,
                                    },
                                    guard: None,
                                    body: ok_body,
                                    span: sp,
                                },
                                MatchArm {
                                    pattern: Pattern::Variant {
                                        enum_name: None,
                                        variant: "Err".into(),
                                        bindings: vec![Pattern::Ident(err_var, sp)],
                                        span: sp,
                                    },
                                    guard: None,
                                    body: err_body,
                                    span: sp,
                                },
                            ],
                        },
                        sp,
                    );
                    return;
                }

                if op_val == BinaryOp::ParPipe {
                    // Keep ParPipe as first-class AST node for multicore codegen,
                    // but wrap placeholder rhs into a lambda!
                    if contains_placeholder(right) {
                        let wrapped = self.wrap_placeholder_lambda((**right).clone());
                        **right = wrapped;
                    }
                    self.desugar_expr(right);
                    return;
                }

                self.desugar_expr(right);
            }
            ExprKind::Unary { expr: inner, .. } => self.desugar_expr(inner),
            ExprKind::IsType { expr: inner, .. } => self.desugar_expr(inner),
            ExprKind::Call { callee, args, .. } => {
                self.desugar_expr(callee);
                // Check if any direct arg is a bare Placeholder (partial application: `mul(_, 2)`)
                let has_direct_placeholder = args
                    .iter()
                    .any(|a| matches!(a.value.kind, ExprKind::Placeholder));
                if has_direct_placeholder {
                    let mut lambda_params = Vec::new();
                    for a in args.iter_mut() {
                        if matches!(a.value.kind, ExprKind::Placeholder) {
                            let pn = self.fresh("p");
                            lambda_params.push(Param {
                                name: pn.clone(),
                                is_mut: false,
                                is_move: false,
                                ty: None,
                                default: None,
                                span: a.span,
                            });
                            a.value = Expr::new(ExprKind::Ident(pn), a.span);
                        } else {
                            self.desugar_expr(&mut a.value);
                        }
                    }
                    let call_clone = expr.clone();
                    *expr = Expr::new(
                        ExprKind::Lambda {
                            is_async: false,
                            params: lambda_params,
                            body: Box::new(call_clone),
                        },
                        sp,
                    );
                } else {
                    for a in args.iter_mut() {
                        if contains_placeholder(&a.value) {
                            let wrapped = self.wrap_placeholder_lambda(a.value.clone());
                            a.value = wrapped;
                        }
                        self.desugar_expr(&mut a.value);
                    }
                }
            }
            ExprKind::MethodCall { receiver, args, .. } => {
                self.desugar_expr(receiver);
                for a in args.iter_mut() {
                    if contains_placeholder(&a.value) {
                        let wrapped = self.wrap_placeholder_lambda(a.value.clone());
                        a.value = wrapped;
                    }
                    self.desugar_expr(&mut a.value);
                }
            }
            ExprKind::FieldAccess { object, .. } => self.desugar_expr(object),
            ExprKind::Index { object, index } => {
                self.desugar_expr(object);
                self.desugar_expr(index);
            }
            ExprKind::Slice {
                object, start, end, ..
            } => {
                self.desugar_expr(object);
                if let Some(s) = start {
                    self.desugar_expr(s);
                }
                if let Some(e) = end {
                    self.desugar_expr(e);
                }
            }
            ExprKind::Template(parts) | ExprKind::TaggedTemplate { parts, .. } => {
                for p in parts {
                    if let TemplateExprPart::Expr { expr: e, .. } = p {
                        self.desugar_expr(e);
                    }
                }
            }
            ExprKind::Array(elems) => {
                for el in elems {
                    match el {
                        ArrayElem::Single(e) | ArrayElem::Spread(e) => self.desugar_expr(e),
                    }
                }
            }
            ExprKind::Tuple(elems) => {
                for e in elems {
                    self.desugar_expr(e);
                }
            }
            ExprKind::ListComp {
                elem, iter, cond, ..
            } => {
                self.desugar_expr(elem);
                self.desugar_expr(iter);
                if let Some(c) = cond {
                    self.desugar_expr(c);
                }
            }
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.desugar_expr(k);
                    self.desugar_expr(v);
                }
            }
            ExprKind::Object { fields, .. } => {
                for f in fields {
                    match f {
                        ObjectFieldInit::Field { value, .. } => self.desugar_expr(value),
                        ObjectFieldInit::Spread { expr: e, .. } => self.desugar_expr(e),
                    }
                }
            }
            ExprKind::WithUpdate { base, updates, .. } => {
                self.desugar_expr(base);
                for u in updates {
                    self.desugar_expr(&mut u.value);
                }
            }
            ExprKind::Block(b) => self.desugar_block(b),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.desugar_expr(cond);
                self.desugar_block(then_branch);
                if let Some(eb) = else_branch {
                    self.desugar_expr(eb);
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.desugar_expr(scrutinee);
                for arm in arms {
                    if let Some(g) = &mut arm.guard {
                        self.desugar_expr(g);
                    }
                    self.desugar_expr(&mut arm.body);
                }
            }
            ExprKind::Lambda { body, .. } => self.desugar_expr(body),
            ExprKind::Try(inner)
            | ExprKind::Await(inner)
            | ExprKind::Spawn(inner)
            | ExprKind::Move(inner)
            | ExprKind::Comptime(inner)
            | ExprKind::AutoClone(inner) => self.desugar_expr(inner),
            ExprKind::Catch { expr: e, handler, .. } => {
                self.desugar_expr(e);
                self.desugar_expr(handler);
            }
            ExprKind::OrReturn { expr: e, return_expr } => {
                self.desugar_expr(e);
                self.desugar_expr(return_expr);
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Null
            | ExprKind::Ident(_)
            | ExprKind::Placeholder => {}
        }
    }

    fn wrap_placeholder_lambda(&mut self, mut body: Expr) -> Expr {
        let sp = body.span;
        let pname = self.fresh("it");
        let ident = Expr::new(ExprKind::Ident(pname.clone()), sp);
        replace_placeholder(&mut body, &ident);
        self.desugar_expr(&mut body);
        Expr::new(
            ExprKind::Lambda {
                is_async: false,
                params: vec![Param {
                    name: pname,
                    is_mut: false,
                    is_move: false,
                    ty: None,
                    default: None,
                    span: sp,
                }],
                body: Box::new(body),
            },
            sp,
        )
    }
}

fn pipe_apply(lhs: Expr, rhs: Expr, sp: Span) -> Expr {
    match rhs.kind {
        ExprKind::Call {
            callee,
            type_args,
            mut args,
        } => {
            args.insert(
                0,
                CallArg {
                    name: None,
                    span: lhs.span,
                    value: lhs,
                    is_spread: false,
                },
            );
            Expr::new(
                ExprKind::Call {
                    callee,
                    type_args,
                    args,
                },
                sp,
            )
        }
        _ => apply_fn_expr(rhs, lhs, sp),
    }
}

fn apply_fn_expr(callee: Expr, arg: Expr, sp: Span) -> Expr {
    Expr::new(
        ExprKind::Call {
            callee: Box::new(callee),
            type_args: Vec::new(),
            args: vec![CallArg {
                name: None,
                span: arg.span,
                value: arg,
                is_spread: false,
            }],
        },
        sp,
    )
}

fn contains_placeholder(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Placeholder => true,
        ExprKind::Unary { expr, .. }
        | ExprKind::IsType { expr, .. }
        | ExprKind::FieldAccess { object: expr, .. }
        | ExprKind::Try(expr)
        | ExprKind::Await(expr)
        | ExprKind::Move(expr) => contains_placeholder(expr),
        ExprKind::Binary { left, right, .. } => {
            contains_placeholder(left) || contains_placeholder(right)
        }
        ExprKind::Call { callee, args, .. } => {
            contains_placeholder(callee) || args.iter().any(|a| contains_placeholder(&a.value))
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            contains_placeholder(receiver) || args.iter().any(|a| contains_placeholder(&a.value))
        }
        ExprKind::Index { object, index } => {
            contains_placeholder(object) || contains_placeholder(index)
        }
        ExprKind::Array(elems) => elems.iter().any(|e| match e {
            ArrayElem::Single(x) | ArrayElem::Spread(x) => contains_placeholder(x),
        }),
        ExprKind::Tuple(elems) => elems.iter().any(contains_placeholder),
        ExprKind::Object { fields, .. } => fields.iter().any(|f| match f {
            ObjectFieldInit::Field { value, .. } => contains_placeholder(value),
            ObjectFieldInit::Spread { expr, .. } => contains_placeholder(expr),
        }),
        ExprKind::WithUpdate { base, updates, .. } => {
            contains_placeholder(base) || updates.iter().any(|u| contains_placeholder(&u.value))
        }
        _ => false,
    }
}

fn replace_placeholder(expr: &mut Expr, replacement: &Expr) {
    match &mut expr.kind {
        ExprKind::Placeholder => {
            *expr = replacement.clone();
        }
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::IsType { expr: inner, .. }
        | ExprKind::FieldAccess { object: inner, .. }
        | ExprKind::Try(inner)
        | ExprKind::Await(inner)
        | ExprKind::Move(inner) => replace_placeholder(inner, replacement),
        ExprKind::Binary { left, right, .. } => {
            replace_placeholder(left, replacement);
            replace_placeholder(right, replacement);
        }
        ExprKind::Call { callee, args, .. } => {
            replace_placeholder(callee, replacement);
            for a in args {
                replace_placeholder(&mut a.value, replacement);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            replace_placeholder(receiver, replacement);
            for a in args {
                replace_placeholder(&mut a.value, replacement);
            }
        }
        ExprKind::Index { object, index } => {
            replace_placeholder(object, replacement);
            replace_placeholder(index, replacement);
        }
        ExprKind::Array(elems) => {
            for e in elems {
                match e {
                    ArrayElem::Single(x) | ArrayElem::Spread(x) => {
                        replace_placeholder(x, replacement)
                    }
                }
            }
        }
        ExprKind::Tuple(elems) => {
            for e in elems {
                replace_placeholder(e, replacement);
            }
        }
        ExprKind::Object { fields, .. } => {
            for f in fields {
                match f {
                    ObjectFieldInit::Field { value, .. } => replace_placeholder(value, replacement),
                    ObjectFieldInit::Spread { expr, .. } => replace_placeholder(expr, replacement),
                }
            }
        }
        ExprKind::WithUpdate { base, updates, .. } => {
            replace_placeholder(base, replacement);
            for u in updates {
                replace_placeholder(&mut u.value, replacement);
            }
        }
        _ => {}
    }
}
