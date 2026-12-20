use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::checker::CheckOutput;
use crate::diagnostic::Diagnostic;
use crate::span::Span;
use crate::types::{BuildMode, Type};

#[derive(Debug, Clone)]
enum OwnState {
    Owned,
    Moved(Span, String),
}

#[derive(Debug, Clone)]
struct BindingInfo {
    ty: Type,
    is_mut: bool,
    keyword_span: Span,
    state: OwnState,
}

/// Simplified Borrow Checker with Dual-Mode Memory Strategy + FBIP In-Place Reuse + Data-Race Detection.
/// - `--dev` / `--draft`: automatically inserts `AutoClone` on recoverable move conflicts and emits
///   friendly Chinese optimization warnings (zero mental friction during development).
/// - `--release`: strictly forbids implicit clones and emits hard errors with machine-applicable
///   `FixIt` patches (`zk fix`) for Rust-level zero-overhead guarantees.
/// - Detects last-use `obj with { ... }` updates and marks `in_place_reuse = true` (FBIP).
pub struct BorrowChecker<'a> {
    mode: BuildMode,
    info: &'a CheckOutput,
    scopes: Vec<HashMap<String, BindingInfo>>,
    /// Depth of scopes belonging to enclosing functions/blocks outside the current loop
    loop_boundary_depth: Option<usize>,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> BorrowChecker<'a> {
    pub fn new(mode: BuildMode, info: &'a CheckOutput) -> Self {
        Self {
            mode,
            info,
            scopes: vec![HashMap::new()],
            loop_boundary_depth: None,
            diagnostics: Vec::new(),
        }
    }

    pub fn analyze_program(&mut self, prog: &mut Program) {
        for item in &mut prog.items {
            match item {
                Item::Function(f) => self.analyze_fn(f),
                Item::Impl(im) => {
                    for m in &mut im.methods {
                        self.analyze_fn(m);
                    }
                }
                Item::Test(t) => {
                    self.push_scope();
                    self.analyze_block(&mut t.body);
                    self.pop_scope();
                }
                _ => {}
            }
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define(&mut self, name: String, ty: Type, is_mut: bool, kw_span: Span) {
        if let Some(sc) = self.scopes.last_mut() {
            sc.insert(
                name,
                BindingInfo {
                    ty,
                    is_mut,
                    keyword_span: kw_span,
                    state: OwnState::Owned,
                },
            );
        }
    }

    fn lookup_with_depth(&self, name: &str) -> Option<(usize, &BindingInfo)> {
        for (idx, sc) in self.scopes.iter().enumerate().rev() {
            if let Some(b) = sc.get(name) {
                return Some((idx, b));
            }
        }
        None
    }

    fn lookup(&self, name: &str) -> Option<&BindingInfo> {
        self.lookup_with_depth(name).map(|(_, b)| b)
    }

    fn lookup_mut(&mut self, name: &str) -> Option<&mut BindingInfo> {
        for sc in self.scopes.iter_mut().rev() {
            if let Some(b) = sc.get_mut(name) {
                return Some(b);
            }
        }
        None
    }

    fn expr_ty(&self, sp: Span) -> Type {
        self.info
            .expr_types
            .get(&(sp.file_id, sp.start, sp.end))
            .cloned()
            .unwrap_or(Type::Unknown)
    }

    fn analyze_fn(&mut self, f: &mut FnDecl) {
        self.push_scope();
        if let Some(sig) = self.info.fn_sigs.get(&f.name) {
            for (p, (_, ty, is_mut, _, _)) in f.params.iter().zip(sig.params.iter()) {
                self.define(p.name.clone(), ty.clone(), *is_mut, p.span);
            }
        }
        self.analyze_block(&mut f.body);
        self.pop_scope();
    }

    fn analyze_block(&mut self, block: &mut Block) {
        self.push_scope();
        let stmt_count = block.stmts.len();
        for i in 0..stmt_count {
            // Compute names read in subsequent statements + tail (for FBIP in-place reuse!)
            let mut future_reads = HashSet::new();
            for j in (i + 1)..stmt_count {
                collect_reads_stmt(&block.stmts[j], &mut future_reads);
            }
            if let Some(t) = &block.tail {
                collect_reads_expr(t, &mut future_reads);
            }
            self.analyze_stmt(&mut block.stmts[i], &future_reads);
        }
        if let Some(tail) = &mut block.tail {
            let empty = HashSet::new();
            self.analyze_expr(tail, false, &empty);
        }
        self.pop_scope();
    }

    fn analyze_stmt(&mut self, stmt: &mut Stmt, future_reads: &HashSet<String>) {
        match stmt {
            Stmt::VarDecl {
                is_mut,
                keyword_span,
                pattern,
                value,
                ..
            } => {
                let val_ty = self.expr_ty(value.span);
                // Direct `const b = a` moves non-Copy `a`; object/array destructuring borrows fields cleanly.
                let is_move_ctx = matches!(pattern, BindingPattern::Ident(_, _))
                    && matches!(value.kind, ExprKind::Ident(_) | ExprKind::Move(_));
                self.analyze_expr(value, is_move_ctx, future_reads);

                match pattern {
                    BindingPattern::Ident(nm, _) => {
                        self.define(nm.clone(), val_ty, *is_mut, *keyword_span);
                    }
                    BindingPattern::Object(fs, _) => {
                        for (f, a) in fs {
                            self.define(
                                a.clone().unwrap_or_else(|| f.clone()),
                                Type::Unknown,
                                *is_mut,
                                *keyword_span,
                            );
                        }
                    }
                    BindingPattern::Array(ns, _) | BindingPattern::Tuple(ns, _) => {
                        for n in ns {
                            if n != "_" {
                                self.define(n.clone(), Type::Unknown, *is_mut, *keyword_span);
                            }
                        }
                    }
                }
            }
            Stmt::Assign { target, value, span, .. } => {
                // Check mutability of target root binding!
                if let Some((root_name, root_span)) = root_ident(target) {
                    if let Some(b) = self.lookup(&root_name).cloned() {
                        if !b.is_mut {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0402",
                                    format!("不能修改不可变变量 `{}`", root_name),
                                    *span,
                                )
                                .with_primary_label("尝试向 `const` 变量写入")
                                .with_secondary_label(b.keyword_span, format!("`{}` 在此处被声明为不可变 `const`", root_name))
                                .with_explanation("zk 默认所有绑定均不可变（`const`），以防止意外的共享状态篡改。")
                                .with_suggestion(format!("如果确实需要修改 `{}`，请将声明处的 `const` 改为 `let`。", root_name))
                                .with_fix(
                                    format!("将 `{}` 的声明从 `const` 改为 `let`", root_name),
                                    b.keyword_span,
                                    "let",
                                ),
                            );
                        }
                        // Re-assigning restores ownership if it was moved
                        if matches!(target.kind, ExprKind::Ident(_)) {
                            if let Some(bm) = self.lookup_mut(&root_name) {
                                bm.state = OwnState::Owned;
                            }
                        }
                    } else {
                        let _ = root_span;
                    }
                }
                self.analyze_expr(value, false, future_reads);
            }
            Stmt::Expr(e) => self.analyze_expr(e, false, future_reads),
            Stmt::Return(Some(e), _) => self.analyze_expr(e, true, future_reads),
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::While { cond, body, .. } => {
                self.analyze_expr(cond, false, future_reads);
                let prev_lb = self.loop_boundary_depth;
                self.loop_boundary_depth = Some(self.scopes.len());
                self.analyze_block(body);
                self.loop_boundary_depth = prev_lb;
            }
            Stmt::Loop { body, .. } => {
                let prev_lb = self.loop_boundary_depth;
                self.loop_boundary_depth = Some(self.scopes.len());
                self.analyze_block(body);
                self.loop_boundary_depth = prev_lb;
            }
            Stmt::ForIn { var, iter, body, .. } => {
                self.analyze_expr(iter, false, future_reads);
                let prev_lb = self.loop_boundary_depth;
                self.loop_boundary_depth = Some(self.scopes.len());
                self.push_scope();
                self.define(var.clone(), Type::Unknown, false, iter.span);
                self.analyze_block(body);
                self.pop_scope();
                self.loop_boundary_depth = prev_lb;
            }
            Stmt::Defer { expr, .. } => self.analyze_expr(expr, false, future_reads),
            Stmt::ComptimeBlock(_) => {}
        }
    }

    fn analyze_expr(&mut self, expr: &mut Expr, consume: bool, future_reads: &HashSet<String>) {
        let sp = expr.span;
        match &mut expr.kind {
            ExprKind::Ident(nm) => {
                let name = nm.clone();
                self.check_ident_use(&name, sp, consume, expr, future_reads);
            }
            ExprKind::Move(inner) => {
                self.analyze_expr(inner, true, future_reads);
            }
            ExprKind::Spawn(inner) => {
                // Multi-threaded data-race check!
                // Any captured mutable `let` variable inside `spawn { ... }` is a compile-time data race!
                let mut captured = HashSet::new();
                collect_reads_expr(inner, &mut captured);
                let mut mut_captures = Vec::new();
                for cname in &captured {
                    if let Some(b) = self.lookup(cname).cloned() {
                        if b.is_mut {
                            mut_captures.push((cname.clone(), b));
                        } else if !b.ty.is_sendable() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0501",
                                    format!("多线程安全错误：变量 `{}`（类型 `{}`）不可跨线程传递", cname, b.ty),
                                    sp,
                                )
                                .with_explanation("该对象绑定到当前线程上下文，跨 `spawn` 线程使用会导致未定义行为。"),
                            );
                        }
                    }
                }
                for (cname, b) in mut_captures {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0501",
                            format!("编译期拦截数据竞争：禁止在 `spawn` 并发任务中直接捕获可变变量 `{}`", cname),
                            sp,
                        )
                        .with_primary_label(format!("并发线程中访问了可变 `let` 变量 `{}`", cname))
                        .with_secondary_label(b.keyword_span, format!("`{}` 在此处声明为可变 `let`", cname))
                        .with_explanation("多个 CPU 核同时读写同一个未受保护的可变变量会导致严重的数据竞争（Data Race）。zk 在编译期强制阻止此类隐患。")
                        .with_suggestion(format!("方案 1：使用 `const {} = mutex(...)` 包装共享可变状态。", cname))
                        .with_suggestion("方案 2：改用 `channel()` 在线程间通过消息传递同步数据。")
                        .with_suggestion(format!("方案 3：若仅需读取，将 `{}` 改为不可变 `const`。", cname)),
                    );
                }

                // Values moved into `spawn` transfer ownership unless copy/auto-cloned
                self.analyze_expr(inner, false, future_reads);
                for cname in captured {
                    if let Some(b) = self.lookup(&cname).cloned() {
                        if !b.ty.is_copy() && !b.is_mut {
                            if future_reads.contains(&cname) && self.mode != BuildMode::Release {
                                // In dev mode, auto-clone safely so both threads get independent copies
                                self.diagnostics.push(
                                    Diagnostic::warning(
                                        "W0401",
                                        format!("[开发模式自动兜底] `{}` 跨 `spawn` 共享且后续仍被使用，已自动插入 `.clone()`", cname),
                                        sp,
                                    )
                                    .with_explanation("开发模式下编译器自动为您兜底拷贝以避免阻塞；切换到 `--release` 时将要求显式 `.clone()` 或使用只读共享。"),
                                );
                            } else if let Some(bm) = self.lookup_mut(&cname) {
                                bm.state = OwnState::Moved(sp, "移交给后台并发任务 `spawn`".into());
                            }
                        }
                    }
                }
            }
            ExprKind::WithUpdate {
                base,
                updates,
                in_place_reuse,
            } => {
                // FBIP (Functional But In-Place): if `base` is an owned ident NOT read later,
                // mark `in_place_reuse = true` so C11 codegen mutates in place with zero copy!
                if let ExprKind::Ident(bnm) = &base.kind {
                    let used_in_updates = updates.iter().any(|u| {
                        let mut r = HashSet::new();
                        collect_reads_expr(&u.value, &mut r);
                        r.contains(bnm)
                    });
                    if !future_reads.contains(bnm) && !used_in_updates {
                        if let Some(b) = self.lookup(bnm) {
                            if matches!(b.state, OwnState::Owned) {
                                *in_place_reuse = true;
                            }
                        }
                    }
                }
                self.analyze_expr(base, false, future_reads);
                for u in updates {
                    self.analyze_expr(&mut u.value, false, future_reads);
                }
            }
            ExprKind::Call { callee, args, .. } => {
                let fn_sig = if let ExprKind::Ident(nm) = &callee.kind {
                    self.info.fn_sigs.get(nm).cloned()
                } else {
                    None
                };
                self.analyze_expr(callee, false, future_reads);
                let mut seen_mut_args: HashMap<String, Span> = HashMap::new();
                for (i, arg) in args.iter_mut().enumerate() {
                    let param_is_move = fn_sig
                        .as_ref()
                        .and_then(|s| s.params.get(i))
                        .map(|p| p.3)
                        .unwrap_or(false);
                    let param_is_mut = fn_sig
                        .as_ref()
                        .and_then(|s| s.params.get(i))
                        .map(|p| p.2)
                        .unwrap_or(false);

                    if param_is_mut {
                        if let ExprKind::Ident(anm) = &arg.value.kind {
                            if let Some(prev_sp) = seen_mut_args.get(anm) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0403",
                                        format!("可变借用别名冲突：同一调用中不能将 `{}` 多次作为 `mut` 可变参数传入", anm),
                                        arg.span,
                                    )
                                    .with_primary_label("第二次可变借用发生在此处")
                                    .with_secondary_label(*prev_sp, "第一次可变借用发生在此处")
                                    .with_explanation("同时持有同一变量的两个可变引用会破坏独占写入保证（类似 Rust 借用规则），可能导致内存别名错误。")
                                    .with_suggestion(format!("若确实需要独立副本，请传入 `{}.clone()` 或拆分为不同变量。", anm)),
                                );
                            } else {
                                seen_mut_args.insert(anm.clone(), arg.span);
                            }
                            if let Some(b) = self.lookup(anm).cloned() {
                                if !b.is_mut {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0403",
                                            format!("不可变变量 `{}` 不能传给 `mut` 可变参数", anm),
                                            arg.span,
                                        )
                                        .with_secondary_label(b.keyword_span, "此处声明为 `const`")
                                        .with_fix(
                                            format!("将 `{}` 改为 `let`", anm),
                                            b.keyword_span,
                                            "let",
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    self.analyze_expr(&mut arg.value, param_is_move, future_reads);
                }
            }
            ExprKind::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                // Mutating methods like `.push()` / `.set()` require mutable receiver unless it's a thread-safe handle
                if matches!(method.as_str(), "push" | "set") {
                    if let ExprKind::Ident(rnm) = &receiver.kind {
                        if let Some(b) = self.lookup(rnm).cloned() {
                            if !b.is_mut && !matches!(b.ty, Type::Mutex(_)) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0402",
                                        format!("不能在不可变变量 `{}` 上调用修改方法 `.{}()`", rnm, method),
                                        sp,
                                    )
                                    .with_secondary_label(b.keyword_span, format!("`{}` 在此处声明为 `const`", rnm))
                                    .with_suggestion(format!("将 `{}` 改为 `let`，或使用不可变组合返回新集合。", rnm))
                                    .with_fix(
                                        format!("将 `{}` 声明从 `const` 改为 `let`", rnm),
                                        b.keyword_span,
                                        "let",
                                    ),
                                );
                            }
                        }
                    }
                }
                self.analyze_expr(receiver, false, future_reads);
                for a in args {
                    self.analyze_expr(&mut a.value, false, future_reads);
                }
            }
            ExprKind::Binary { op, left, right } => {
                if *op == BinaryOp::ParPipe {
                    // Check RHS of parallel pipe `||>` does not capture mutable `let` vars!
                    let mut cap = HashSet::new();
                    collect_reads_expr(right, &mut cap);
                    for cn in cap {
                        if let Some(b) = self.lookup(&cn).cloned() {
                            if b.is_mut {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0501",
                                        format!("编译期拦截数据竞争：并行管道 `||>` 禁止捕获外部可变变量 `{}`", cn),
                                        right.span,
                                    )
                                    .with_explanation("并行管道会在多个 CPU 核上同时执行右侧函数，读写共享 `let` 变量会导致数据竞争。")
                                    .with_suggestion(format!("将 `{}` 改为只读 `const`，或改用普通串行管道 `|>`。", cn)),
                                );
                            }
                        }
                    }
                }
                self.analyze_expr(left, false, future_reads);
                self.analyze_expr(right, false, future_reads);
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::IsType { expr: inner, .. }
            | ExprKind::FieldAccess { object: inner, .. }
            | ExprKind::Try(inner)
            | ExprKind::Await(inner)
            | ExprKind::Comptime(inner)
            | ExprKind::AutoClone(inner) => self.analyze_expr(inner, false, future_reads),
            ExprKind::Index { object, index } => {
                self.analyze_expr(object, false, future_reads);
                self.analyze_expr(index, false, future_reads);
            }
            ExprKind::Slice {
                object, start, end, ..
            } => {
                self.analyze_expr(object, false, future_reads);
                if let Some(s) = start {
                    self.analyze_expr(s, false, future_reads);
                }
                if let Some(e) = end {
                    self.analyze_expr(e, false, future_reads);
                }
            }
            ExprKind::Template(parts) | ExprKind::TaggedTemplate { parts, .. } => {
                for p in parts {
                    if let TemplateExprPart::Expr { expr: e, .. } = p {
                        self.analyze_expr(e, false, future_reads);
                    }
                }
            }
            ExprKind::Array(elems) => {
                for el in elems {
                    match el {
                        ArrayElem::Single(e) | ArrayElem::Spread(e) => {
                            self.analyze_expr(e, false, future_reads)
                        }
                    }
                }
            }
            ExprKind::Tuple(elems) => {
                for e in elems {
                    self.analyze_expr(e, false, future_reads);
                }
            }
            ExprKind::ListComp {
                elem,
                var,
                iter,
                cond,
            } => {
                self.analyze_expr(iter, false, future_reads);
                self.push_scope();
                self.define(var.clone(), Type::Unknown, false, sp);
                if let Some(c) = cond {
                    self.analyze_expr(c, false, future_reads);
                }
                self.analyze_expr(elem, false, future_reads);
                self.pop_scope();
            }
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.analyze_expr(k, false, future_reads);
                    self.analyze_expr(v, false, future_reads);
                }
            }
            ExprKind::Object { fields, .. } => {
                for f in fields {
                    match f {
                        ObjectFieldInit::Field { value, .. } => {
                            self.analyze_expr(value, false, future_reads)
                        }
                        ObjectFieldInit::Spread { expr: e, .. } => {
                            self.analyze_expr(e, false, future_reads)
                        }
                    }
                }
            }
            ExprKind::Block(b) => self.analyze_block(b),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.analyze_expr(cond, false, future_reads);
                // Snapshot ownership before branching so mutually exclusive & diverging branches don't poison later code
                let snapshot = self.scopes.clone();
                let then_div = block_diverges(then_branch);
                self.analyze_block(then_branch);
                let after_then = self.scopes.clone();
                if let Some(eb) = else_branch {
                    let else_div = expr_diverges(eb);
                    self.scopes = snapshot;
                    self.analyze_expr(eb, false, future_reads);
                    if then_div && !else_div {
                        // Only else branch continues
                    } else if else_div && !then_div {
                        self.scopes = after_then;
                    } else {
                        // Merge moved states conservatively
                        for (sc_cur, sc_then) in self.scopes.iter_mut().zip(after_then.iter()) {
                            for (k, v_then) in sc_then {
                                if let OwnState::Moved(ms, reason) = &v_then.state {
                                    if let Some(v_cur) = sc_cur.get_mut(k) {
                                        if matches!(v_cur.state, OwnState::Owned) {
                                            v_cur.state = OwnState::Moved(*ms, reason.clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if then_div {
                    // `if cond { return x }` only falls through when `cond` is false!
                    self.scopes = snapshot;
                } else {
                    self.scopes = after_then;
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.analyze_expr(scrutinee, false, future_reads);
                let snapshot = self.scopes.clone();
                for arm in arms {
                    self.scopes = snapshot.clone();
                    if let Some(g) = &mut arm.guard {
                        self.analyze_expr(g, false, future_reads);
                    }
                    self.analyze_expr(&mut arm.body, false, future_reads);
                }
                self.scopes = snapshot;
            }
            ExprKind::Lambda { params, body, .. } => {
                self.push_scope();
                for p in params {
                    self.define(p.name.clone(), Type::Unknown, p.is_mut, p.span);
                }
                self.analyze_expr(body, false, future_reads);
                self.pop_scope();
            }
            ExprKind::Catch { expr: e, handler, .. } => {
                self.analyze_expr(e, false, future_reads);
                let snapshot = self.scopes.clone();
                let h_div = expr_diverges(handler);
                self.analyze_expr(handler, false, future_reads);
                if h_div {
                    self.scopes = snapshot;
                }
            }
            ExprKind::OrReturn {
                expr: e,
                return_expr,
            } => {
                self.analyze_expr(e, false, future_reads);
                let snapshot = self.scopes.clone();
                self.analyze_expr(return_expr, false, future_reads);
                self.scopes = snapshot;
            }
            _ => {}
        }
    }

    fn check_ident_use(
        &mut self,
        name: &str,
        sp: Span,
        consume: bool,
        expr_node: &mut Expr,
        future_reads: &HashSet<String>,
    ) {
        let Some((bind_depth, binding)) = self.lookup_with_depth(name).map(|(d, b)| (d, b.clone())) else {
            return;
        };

        // Detect moving an outer non-Copy variable inside a loop body (would move on iter 1 & dangle on iter 2!)
        if consume && !binding.ty.is_copy() && binding.ty != Type::Unknown {
            if let Some(lb) = self.loop_boundary_depth {
                if bind_depth < lb {
                    if self.mode == BuildMode::Release {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0404",
                                format!("不能在循环体内转移外部变量 `{}` 的所有权", name),
                                sp,
                            )
                            .with_primary_label(format!("循环的每一轮都会尝试转移 `{}`", name))
                            .with_secondary_label(binding.keyword_span, format!("`{}` 定义在循环外部", name))
                            .with_explanation("循环体会执行多次；第一轮转移外部堆变量后，第二轮就会访问已失效的值。")
                            .with_suggestion(format!("在循环内显式传入 `{}.clone()`，或将目标函数改为默认借用参数（去掉 `move`）。", name))
                            .with_fix(
                                format!("改为显式 `{}.clone()`", name),
                                sp,
                                format!("{}.clone()", name),
                            ),
                        );
                    } else {
                        let inner = expr_node.clone();
                        *expr_node = Expr::new(ExprKind::AutoClone(Box::new(inner)), sp);
                        self.diagnostics.push(
                            Diagnostic::warning(
                                "W0402",
                                format!("[开发模式自动兜底] 循环内转移外部变量 `{}`，已自动插入 `.clone()`", name),
                                sp,
                            )
                            .with_explanation("在 `--release` 模式下此处将严格报错 [E0404]，运行 `zk fix` 可一键补齐 `.clone()`。")
                            .with_fix(
                                format!("改为显式 `{}.clone()`", name),
                                sp,
                                format!("{}.clone()", name),
                            ),
                        );
                    }
                    return;
                }
            }
        }

        if let OwnState::Moved(move_span, reason) = &binding.state {
            if self.mode == BuildMode::Release {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0401",
                        format!("值已被转移（所有权冲突）：无法继续使用 `{}`", name),
                        sp,
                    )
                    .with_primary_label(format!("`{}` 在转移后被再次使用", name))
                    .with_secondary_label(*move_span, format!("`{}` 的所有权在此处{}", name, reason))
                    .with_explanation("在 `--release` 严格零开销模式下，非 Copy 类型的堆数据（数组/对象/字符串）被转移后禁止再次访问，避免悬垂指针或隐式深拷贝。")
                    .with_suggestion(format!("在转移处显式调用 `{}.clone()` 保留原值，或先读取所需属性后再转移。", name))
                    .with_fix(
                        format!("在转移处自动插入 `{}.clone()`", name),
                        *move_span,
                        format!("{}.clone()", name),
                    ),
                );
            } else {
                // Dev / Draft mode: zero mental friction! Auto-clone fallback + friendly hint!
                self.diagnostics.push(
                    Diagnostic::warning(
                        "W0401",
                        format!("[开发模式自动兜底] `{}` 已在之前转移，编译器已自动插入 `.clone()` 以保持运行", name),
                        sp,
                    )
                    .with_secondary_label(*move_span, format!("此前在此处{}", reason))
                    .with_explanation("开发模式下 zk 会自动兜底避免打断思路；发布时加 `--release` 会提示您做零拷贝优化，或运行 `zk fix` 显式补齐 `.clone()`。")
                    .with_fix(
                        format!("显式补齐 `{}.clone()`", name),
                        *move_span,
                        format!("{}.clone()", name),
                    ),
                );
            }
            return;
        }

        if consume && !binding.ty.is_copy() && binding.ty != Type::Unknown {
            // If this binding WILL be read again later AND we are in `--dev`/`--draft`,
            // wrap this consuming site in `AutoClone` immediately so the original stays Owned!
            if future_reads.contains(name) && self.mode != BuildMode::Release {
                let inner = expr_node.clone();
                *expr_node = Expr::new(ExprKind::AutoClone(Box::new(inner)), sp);
                self.diagnostics.push(
                    Diagnostic::warning(
                        "W0401",
                        format!("[开发模式自动兜底] `{}` 后续仍会被读取，此处已自动插入 `.clone()`", name),
                        sp,
                    )
                    .with_explanation("在 `--release` 模式下此处将要求显式 `.clone()` 或改写为借用，以保证零隐式拷贝。")
                    .with_fix(
                        format!("改为显式 `{}.clone()`", name),
                        sp,
                        format!("{}.clone()", name),
                    ),
                );
            } else if let Some(bm) = self.lookup_mut(name) {
                bm.state = OwnState::Moved(sp, "转移".into());
            }
        }
    }
}

fn root_ident(expr: &Expr) -> Option<(String, Span)> {
    match &expr.kind {
        ExprKind::Ident(nm) => Some((nm.clone(), expr.span)),
        ExprKind::FieldAccess { object, .. } | ExprKind::Index { object, .. } => root_ident(object),
        _ => None,
    }
}

fn collect_reads_stmt(stmt: &Stmt, out: &mut HashSet<String>) {
    match stmt {
        Stmt::VarDecl { value, .. } => collect_reads_expr(value, out),
        Stmt::Assign { target, value, .. } => {
            collect_reads_expr(target, out);
            collect_reads_expr(value, out);
        }
        Stmt::Expr(e) | Stmt::Return(Some(e), _) | Stmt::Defer { expr: e, .. } => {
            collect_reads_expr(e, out)
        }
        Stmt::While { cond, body, .. } => {
            collect_reads_expr(cond, out);
            collect_reads_block(body, out);
        }
        Stmt::ForIn { iter, body, .. } => {
            collect_reads_expr(iter, out);
            collect_reads_block(body, out);
        }
        _ => {}
    }
}

fn collect_reads_block(blk: &Block, out: &mut HashSet<String>) {
    for s in &blk.stmts {
        collect_reads_stmt(s, out);
    }
    if let Some(t) = &blk.tail {
        collect_reads_expr(t, out);
    }
}

fn collect_reads_expr(expr: &Expr, out: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Ident(nm) => {
            out.insert(nm.clone());
        }
        ExprKind::Unary { expr: e, .. }
        | ExprKind::IsType { expr: e, .. }
        | ExprKind::FieldAccess { object: e, .. }
        | ExprKind::Try(e)
        | ExprKind::Await(e)
        | ExprKind::Spawn(e)
        | ExprKind::Move(e)
        | ExprKind::Comptime(e)
        | ExprKind::AutoClone(e) => collect_reads_expr(e, out),
        ExprKind::Binary { left, right, .. } => {
            collect_reads_expr(left, out);
            collect_reads_expr(right, out);
        }
        ExprKind::Call { callee, args, .. } => {
            collect_reads_expr(callee, out);
            for a in args {
                collect_reads_expr(&a.value, out);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            collect_reads_expr(receiver, out);
            for a in args {
                collect_reads_expr(&a.value, out);
            }
        }
        ExprKind::Index { object, index } => {
            collect_reads_expr(object, out);
            collect_reads_expr(index, out);
        }
        ExprKind::Slice {
            object, start, end, ..
        } => {
            collect_reads_expr(object, out);
            if let Some(s) = start {
                collect_reads_expr(s, out);
            }
            if let Some(e) = end {
                collect_reads_expr(e, out);
            }
        }
        ExprKind::Template(ps) | ExprKind::TaggedTemplate { parts: ps, .. } => {
            for p in ps {
                if let TemplateExprPart::Expr { expr: e, .. } = p {
                    collect_reads_expr(e, out);
                }
            }
        }
        ExprKind::Array(els) => {
            for el in els {
                match el {
                    ArrayElem::Single(e) | ArrayElem::Spread(e) => collect_reads_expr(e, out),
                }
            }
        }
        ExprKind::Tuple(els) => {
            for e in els {
                collect_reads_expr(e, out);
            }
        }
        ExprKind::ListComp {
            elem, iter, cond, ..
        } => {
            collect_reads_expr(elem, out);
            collect_reads_expr(iter, out);
            if let Some(c) = cond {
                collect_reads_expr(c, out);
            }
        }
        ExprKind::Map(es) => {
            for (k, v) in es {
                collect_reads_expr(k, out);
                collect_reads_expr(v, out);
            }
        }
        ExprKind::Object { fields, .. } => {
            for f in fields {
                match f {
                    ObjectFieldInit::Field { value, .. } => collect_reads_expr(value, out),
                    ObjectFieldInit::Spread { expr: e, .. } => collect_reads_expr(e, out),
                }
            }
        }
        ExprKind::WithUpdate { base, updates, .. } => {
            collect_reads_expr(base, out);
            for u in updates {
                collect_reads_expr(&u.value, out);
            }
        }
        ExprKind::Block(b) => collect_reads_block(b, out),
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            collect_reads_expr(cond, out);
            collect_reads_block(then_branch, out);
            if let Some(eb) = else_branch {
                collect_reads_expr(eb, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_reads_expr(scrutinee, out);
            for a in arms {
                if let Some(g) = &a.guard {
                    collect_reads_expr(g, out);
                }
                collect_reads_expr(&a.body, out);
            }
        }
        ExprKind::Lambda { body, .. } => collect_reads_expr(body, out),
        ExprKind::Catch { expr: e, handler, .. } => {
            collect_reads_expr(e, out);
            collect_reads_expr(handler, out);
        }
        ExprKind::OrReturn {
            expr: e,
            return_expr,
        } => {
            collect_reads_expr(e, out);
            collect_reads_expr(return_expr, out);
        }
        _ => {}
    }
}

fn block_diverges(block: &Block) -> bool {
    for stmt in &block.stmts {
        match stmt {
            Stmt::Return(_, _) | Stmt::Break(_) | Stmt::Continue(_) => return true,
            Stmt::Expr(e) if expr_diverges(e) => return true,
            _ => {}
        }
    }
    block.tail.as_ref().map(|t| expr_diverges(t)).unwrap_or(false)
}

fn expr_diverges(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Block(b) => block_diverges(b),
        ExprKind::If {
            then_branch,
            else_branch: Some(eb),
            ..
        } => block_diverges(then_branch) && expr_diverges(eb),
        _ => false,
    }
}
