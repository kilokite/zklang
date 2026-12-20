use crate::ast::*;

/// Canonical zero-config zk formatter (also powers `zk fmt` and `zk check --desugar`).
pub fn format_program(prog: &Program) -> String {
    let mut out = String::new();
    for (idx, item) in prog.items.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        fmt_item(item, &mut out);
        out.push('\n');
    }
    out
}

fn indent(n: usize) -> String {
    "  ".repeat(n)
}

fn fmt_item(item: &Item, out: &mut String) {
    match item {
        Item::Import(imp) => match &imp.kind {
            ImportKind::CHeader { header, alias } => {
                out.push_str(&format!("import c \"{}\"", header));
                if let Some(a) = alias {
                    out.push_str(&format!(" as {}", a));
                }
            }
            ImportKind::Default { alias, source } => {
                out.push_str(&format!("import {} from \"{}\"", alias, source));
            }
            ImportKind::Named { names, source } => {
                let parts: Vec<String> = names
                    .iter()
                    .map(|(n, a)| match a {
                        Some(al) => format!("{} as {}", n, al),
                        None => n.clone(),
                    })
                    .collect();
                out.push_str(&format!(
                    "import {{ {} }} from \"{}\"",
                    parts.join(", "),
                    source
                ));
            }
        },
        Item::ExternCFn(ext) => {
            out.push_str("extern c fn ");
            out.push_str(&ext.name);
            if ext.c_name != ext.name {
                out.push_str(&format!(" as \"{}\"", ext.c_name));
            }
            out.push('(');
            fmt_params(&ext.params, out);
            out.push(')');
            if let Some(rt) = &ext.ret_type {
                out.push_str(": ");
                fmt_type(rt, out);
            }
        }
        Item::TypeAlias(ta) => {
            if ta.exported {
                out.push_str("export ");
            }
            out.push_str(&format!("type {}", ta.name));
            if !ta.type_params.is_empty() {
                out.push_str(&format!("<{}>", ta.type_params.join(", ")));
            }
            out.push_str(" = ");
            fmt_type(&ta.ty, out);
        }
        Item::Struct(s) => {
            if s.exported {
                out.push_str("export ");
            }
            out.push_str(&format!("struct {}", s.name));
            if !s.type_params.is_empty() {
                out.push_str(&format!("<{}>", s.type_params.join(", ")));
            }
            out.push_str(" {\n");
            for f in &s.fields {
                out.push_str(&format!("  {}: ", f.name));
                fmt_type(&f.ty, out);
                if let Some(d) = &f.default {
                    out.push_str(" = ");
                    fmt_expr(d, 1, out);
                }
                out.push_str(",\n");
            }
            out.push('}');
        }
        Item::Enum(e) => {
            if e.exported {
                out.push_str("export ");
            }
            out.push_str(&format!("enum {}", e.name));
            if !e.type_params.is_empty() {
                out.push_str(&format!("<{}>", e.type_params.join(", ")));
            }
            out.push_str(" {\n");
            for v in &e.variants {
                out.push_str(&format!("  {}", v.name));
                if !v.fields.is_empty() {
                    out.push('(');
                    for (i, (fnm, fty)) in v.fields.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        if !fnm.starts_with('_') {
                            out.push_str(&format!("{}: ", fnm));
                        }
                        fmt_type(fty, out);
                    }
                    out.push(')');
                }
                out.push_str(",\n");
            }
            out.push('}');
        }
        Item::Const(c) => {
            if c.exported {
                out.push_str("export ");
            }
            if c.is_comptime {
                out.push_str("comptime ");
            }
            out.push_str(if c.is_mut { "let " } else { "const " });
            out.push_str(&c.name);
            if let Some(ty) = &c.ty {
                out.push_str(": ");
                fmt_type(ty, out);
            }
            out.push_str(" = ");
            fmt_expr(&c.value, 0, out);
        }
        Item::Trait(tr) => {
            if tr.exported {
                out.push_str("export ");
            }
            out.push_str(&format!("trait {} {{\n", tr.name));
            for m in &tr.methods {
                out.push_str("  ");
                if m.is_pure {
                    out.push_str("pure ");
                }
                out.push_str(&format!("fn {}(", m.name));
                fmt_params(&m.params, out);
                out.push(')');
                if let Some(rt) = &m.ret_type {
                    out.push_str(": ");
                    fmt_type(rt, out);
                }
                if let Some(b) = &m.default_body {
                    out.push(' ');
                    fmt_block(b, 1, out);
                }
                out.push('\n');
            }
            out.push('}');
        }
        Item::Impl(im) => {
            out.push_str("impl ");
            if let Some(tr) = &im.trait_name {
                out.push_str(&format!("{} for ", tr));
            }
            out.push_str(&format!("{} {{\n", im.target_type));
            for m in &im.methods {
                out.push_str("  ");
                let mut tmp = String::new();
                fmt_item(&Item::Function(m.clone()), &mut tmp);
                for (i, ln) in tmp.lines().enumerate() {
                    if i > 0 {
                        out.push_str("  ");
                    }
                    out.push_str(ln);
                    out.push('\n');
                }
            }
            out.push('}');
        }
        Item::ComptimeBlock(b) => {
            out.push_str("comptime ");
            fmt_block(b, 0, out);
        }
        Item::Test(t) => {
            out.push_str(&format!("test \"{}\" ", escape_str(&t.name)));
            fmt_block(&t.body, 0, out);
        }
        Item::Function(f) => {
            for a in &f.attrs {
                out.push_str(&format!("@{}", a.name));
                if !a.args.is_empty() {
                    let args: Vec<String> =
                        a.args.iter().map(|s| format!("\"{}\"", escape_str(s))).collect();
                    out.push_str(&format!("({})", args.join(", ")));
                }
                out.push('\n');
            }
            if f.exported {
                out.push_str("export ");
            }
            if f.is_comptime {
                out.push_str("comptime ");
            }
            if f.is_pure {
                out.push_str("pure ");
            }
            if f.is_async {
                out.push_str("async ");
            }
            out.push_str(&format!("fn {}", f.name));
            if !f.type_params.is_empty() {
                out.push_str(&format!("<{}>", f.type_params.join(", ")));
            }
            out.push('(');
            fmt_params(&f.params, out);
            out.push(')');
            if let Some(rt) = &f.ret_type {
                out.push_str(": ");
                fmt_type(rt, out);
            }
            for r in &f.requires {
                out.push_str("\n  requires ");
                fmt_expr(r, 1, out);
            }
            for e in &f.ensures {
                out.push_str("\n  ensures ");
                fmt_expr(e, 1, out);
            }
            out.push(' ');
            fmt_block(&f.body, 0, out);
        }
    }
}

fn fmt_params(params: &[Param], out: &mut String) {
    for (i, p) in params.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        if p.is_mut {
            out.push_str("mut ");
        }
        if p.is_move {
            out.push_str("move ");
        }
        out.push_str(&p.name);
        if let Some(t) = &p.ty {
            out.push_str(": ");
            fmt_type(t, out);
        }
        if let Some(d) = &p.default {
            out.push_str(" = ");
            fmt_expr(d, 0, out);
        }
    }
}

pub fn fmt_type(ty: &TypeExpr, out: &mut String) {
    match ty {
        TypeExpr::Named { name, args, .. } => {
            out.push_str(name);
            if !args.is_empty() {
                out.push('<');
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    fmt_type(a, out);
                }
                out.push('>');
            }
        }
        TypeExpr::Object { fields, .. } => {
            out.push_str("{ ");
            for (i, (k, t, opt)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(k);
                if *opt {
                    out.push('?');
                }
                out.push_str(": ");
                fmt_type(t, out);
            }
            out.push_str(" }");
        }
        TypeExpr::LiteralStr(s, _) => out.push_str(&format!("\"{}\"", escape_str(s))),
        TypeExpr::LiteralInt(n, _) => out.push_str(&n.to_string()),
        TypeExpr::Array(inner, _) => {
            fmt_type(inner, out);
            out.push_str("[]");
        }
        TypeExpr::Map(k, v, _) => {
            out.push_str("Map<");
            fmt_type(k, out);
            out.push_str(", ");
            fmt_type(v, out);
            out.push('>');
        }
        TypeExpr::Optional(inner, _) => {
            fmt_type(inner, out);
            out.push('?');
        }
        TypeExpr::Result(ok, err, _) => {
            fmt_type(ok, out);
            out.push_str(" ! ");
            fmt_type(err, out);
        }
        TypeExpr::Union(items, _) => {
            for (i, t) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(" | ");
                }
                fmt_type(t, out);
            }
        }
        TypeExpr::Intersection(items, _) => {
            for (i, t) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(" & ");
                }
                fmt_type(t, out);
            }
        }
        TypeExpr::Fn { params, ret, .. } => {
            out.push('(');
            for (i, p) in params.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_type(p, out);
            }
            out.push_str(") => ");
            fmt_type(ret, out);
        }
        TypeExpr::Tuple(items, _) => {
            out.push('(');
            for (i, t) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_type(t, out);
            }
            out.push(')');
        }
    }
}

fn fmt_block(block: &Block, depth: usize, out: &mut String) {
    out.push_str("{\n");
    for stmt in &block.stmts {
        out.push_str(&indent(depth + 1));
        fmt_stmt(stmt, depth + 1, out);
        out.push('\n');
    }
    if let Some(tail) = &block.tail {
        out.push_str(&indent(depth + 1));
        fmt_expr(tail, depth + 1, out);
        out.push('\n');
    }
    out.push_str(&indent(depth));
    out.push('}');
}

fn fmt_stmt(stmt: &Stmt, depth: usize, out: &mut String) {
    match stmt {
        Stmt::VarDecl {
            is_mut,
            is_comptime,
            pattern,
            ty,
            value,
            ..
        } => {
            if *is_comptime {
                out.push_str("comptime ");
            }
            out.push_str(if *is_mut { "let " } else { "const " });
            match pattern {
                BindingPattern::Ident(n, _) => out.push_str(n),
                BindingPattern::Object(fs, _) => {
                    let s: Vec<String> = fs
                        .iter()
                        .map(|(k, a)| match a {
                            Some(al) => format!("{}: {}", k, al),
                            None => k.clone(),
                        })
                        .collect();
                    out.push_str(&format!("{{ {} }}", s.join(", ")));
                }
                BindingPattern::Array(ns, _) => out.push_str(&format!("[{}]", ns.join(", "))),
                BindingPattern::Tuple(ns, _) => out.push_str(&format!("({})", ns.join(", "))),
            }
            if let Some(t) = ty {
                out.push_str(": ");
                fmt_type(t, out);
            }
            out.push_str(" = ");
            fmt_expr(value, depth, out);
        }
        Stmt::Assign { target, op, value, .. } => {
            fmt_expr(target, depth, out);
            let op_s = match op {
                AssignOp::Assign => " = ",
                AssignOp::AddAssign => " += ",
                AssignOp::SubAssign => " -= ",
                AssignOp::MulAssign => " *= ",
                AssignOp::DivAssign => " /= ",
                AssignOp::NullCoalesceAssign => " ??= ",
            };
            out.push_str(op_s);
            fmt_expr(value, depth, out);
        }
        Stmt::Expr(e) => fmt_expr(e, depth, out),
        Stmt::Return(None, _) => out.push_str("return"),
        Stmt::Return(Some(e), _) => {
            out.push_str("return ");
            fmt_expr(e, depth, out);
        }
        Stmt::Break(_) => out.push_str("break"),
        Stmt::Continue(_) => out.push_str("continue"),
        Stmt::While { cond, body, .. } => {
            out.push_str("while ");
            fmt_expr(cond, depth, out);
            out.push(' ');
            fmt_block(body, depth, out);
        }
        Stmt::Loop { body, .. } => {
            out.push_str("loop ");
            fmt_block(body, depth, out);
        }
        Stmt::ForIn { var, iter, body, .. } => {
            out.push_str(&format!("for {} in ", var));
            fmt_expr(iter, depth, out);
            out.push(' ');
            fmt_block(body, depth, out);
        }
        Stmt::Defer { expr, .. } => {
            out.push_str("defer ");
            fmt_expr(expr, depth, out);
        }
        Stmt::ComptimeBlock(b) => {
            out.push_str("comptime ");
            fmt_block(b, depth, out);
        }
    }
}

pub fn fmt_expr(expr: &Expr, depth: usize, out: &mut String) {
    match &expr.kind {
        ExprKind::Int(n) => out.push_str(&n.to_string()),
        ExprKind::Float(f) => out.push_str(&format!("{}", f)),
        ExprKind::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        ExprKind::Null => out.push_str("null"),
        ExprKind::String(s) => out.push_str(&format!("\"{}\"", escape_str(s))),
        ExprKind::Ident(s) => out.push_str(s),
        ExprKind::Placeholder => out.push('_'),
        ExprKind::Template(parts) => {
            out.push('`');
            fmt_template_parts(parts, depth, out);
            out.push('`');
        }
        ExprKind::TaggedTemplate { tag, parts } => {
            out.push_str(tag);
            out.push('`');
            fmt_template_parts(parts, depth, out);
            out.push('`');
        }
        ExprKind::Unary { op, expr } => {
            out.push_str(match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            });
            fmt_expr(expr, depth, out);
        }
        ExprKind::Binary { op, left, right } => {
            fmt_expr(left, depth, out);
            let sym = match op {
                BinaryOp::Add => " + ",
                BinaryOp::Sub => " - ",
                BinaryOp::Mul => " * ",
                BinaryOp::Div => " / ",
                BinaryOp::Mod => " % ",
                BinaryOp::Eq => " == ",
                BinaryOp::Neq => " != ",
                BinaryOp::Lt => " < ",
                BinaryOp::Lte => " <= ",
                BinaryOp::Gt => " > ",
                BinaryOp::Gte => " >= ",
                BinaryOp::And => " && ",
                BinaryOp::Or => " || ",
                BinaryOp::NullCoalesce => " ?? ",
                BinaryOp::Pipe => " |> ",
                BinaryOp::Compose => " >> ",
                BinaryOp::TryPipe => " |?> ",
                BinaryOp::ParPipe => " ||> ",
                BinaryOp::Range => "..",
                BinaryOp::RangeInc => "..=",
            };
            out.push_str(sym);
            fmt_expr(right, depth, out);
        }
        ExprKind::IsType { expr, target } => {
            fmt_expr(expr, depth, out);
            out.push_str(" is ");
            fmt_type(target, out);
        }
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            fmt_expr(callee, depth, out);
            if !type_args.is_empty() {
                out.push('<');
                for (i, t) in type_args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    fmt_type(t, out);
                }
                out.push('>');
            }
            out.push('(');
            fmt_call_args(args, depth, out);
            out.push(')');
        }
        ExprKind::MethodCall {
            receiver,
            method,
            type_args,
            args,
            optional,
        } => {
            fmt_expr(receiver, depth, out);
            out.push_str(if *optional { "?." } else { "." });
            out.push_str(method);
            if !type_args.is_empty() {
                out.push('<');
                for (i, t) in type_args.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    fmt_type(t, out);
                }
                out.push('>');
            }
            out.push('(');
            fmt_call_args(args, depth, out);
            out.push(')');
        }
        ExprKind::FieldAccess {
            object,
            field,
            optional,
        } => {
            fmt_expr(object, depth, out);
            out.push_str(if *optional { "?." } else { "." });
            out.push_str(field);
        }
        ExprKind::Index { object, index } => {
            fmt_expr(object, depth, out);
            out.push('[');
            fmt_expr(index, depth, out);
            out.push(']');
        }
        ExprKind::Slice {
            object,
            start,
            end,
            inclusive,
        } => {
            fmt_expr(object, depth, out);
            out.push('[');
            if let Some(s) = start {
                fmt_expr(s, depth, out);
            }
            out.push_str(if *inclusive { "..=" } else { ".." });
            if let Some(e) = end {
                fmt_expr(e, depth, out);
            }
            out.push(']');
        }
        ExprKind::Array(elems) => {
            out.push('[');
            for (i, el) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                match el {
                    ArrayElem::Single(e) => fmt_expr(e, depth, out),
                    ArrayElem::Spread(e) => {
                        out.push_str("...");
                        fmt_expr(e, depth, out);
                    }
                }
            }
            out.push(']');
        }
        ExprKind::Tuple(elems) => {
            out.push('(');
            for (i, e) in elems.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(e, depth, out);
            }
            out.push(')');
        }
        ExprKind::ListComp {
            elem,
            var,
            iter,
            cond,
        } => {
            out.push('[');
            fmt_expr(elem, depth, out);
            out.push_str(&format!(" for {} in ", var));
            fmt_expr(iter, depth, out);
            if let Some(c) = cond {
                out.push_str(" if ");
                fmt_expr(c, depth, out);
            }
            out.push(']');
        }
        ExprKind::Map(entries) => {
            out.push_str("#{ ");
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                fmt_expr(k, depth, out);
                out.push_str(": ");
                fmt_expr(v, depth, out);
            }
            out.push_str(" }");
        }
        ExprKind::Object { type_name, fields } => {
            if let Some(tn) = type_name {
                out.push_str(tn);
                out.push(' ');
            }
            out.push_str("{ ");
            for (i, f) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                match f {
                    ObjectFieldInit::Field { name, value, .. } => {
                        out.push_str(name);
                        out.push_str(": ");
                        fmt_expr(value, depth, out);
                    }
                    ObjectFieldInit::Spread { expr, .. } => {
                        out.push_str("...");
                        fmt_expr(expr, depth, out);
                    }
                }
            }
            out.push_str(" }");
        }
        ExprKind::WithUpdate {
            base,
            updates,
            in_place_reuse,
        } => {
            fmt_expr(base, depth, out);
            if *in_place_reuse {
                out.push_str(" /* FBIP 原地复用 */");
            }
            out.push_str(" with { ");
            for (i, u) in updates.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&u.path.join("."));
                out.push_str(": ");
                fmt_expr(&u.value, depth, out);
            }
            out.push_str(" }");
        }
        ExprKind::Block(b) => fmt_block(b, depth, out),
        ExprKind::If {
            cond,
            let_binding,
            then_branch,
            else_branch,
        } => {
            out.push_str("if ");
            if let Some(nm) = let_binding {
                out.push_str(&format!("(const {} = ", nm));
                fmt_expr(cond, depth, out);
                out.push_str(") ");
            } else {
                fmt_expr(cond, depth, out);
                out.push(' ');
            }
            fmt_block(then_branch, depth, out);
            if let Some(eb) = else_branch {
                out.push_str(" else ");
                fmt_expr(eb, depth, out);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            out.push_str("match ");
            fmt_expr(scrutinee, depth, out);
            out.push_str(" {\n");
            for arm in arms {
                out.push_str(&indent(depth + 1));
                fmt_pattern(&arm.pattern, out);
                if let Some(g) = &arm.guard {
                    out.push_str(" if ");
                    fmt_expr(g, depth + 1, out);
                }
                out.push_str(" => ");
                fmt_expr(&arm.body, depth + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&indent(depth));
            out.push('}');
        }
        ExprKind::Lambda {
            is_async,
            params,
            body,
        } => {
            if *is_async {
                out.push_str("async ");
            }
            out.push('(');
            fmt_params(params, out);
            out.push_str(") => ");
            fmt_expr(body, depth, out);
        }
        ExprKind::Try(inner) => {
            fmt_expr(inner, depth, out);
            out.push('?');
        }
        ExprKind::Catch {
            expr,
            err_var,
            handler,
        } => {
            fmt_expr(expr, depth, out);
            out.push_str(" catch ");
            if let Some(ev) = err_var {
                out.push_str(&format!("({}) => ", ev));
            }
            fmt_expr(handler, depth, out);
        }
        ExprKind::OrReturn { expr, return_expr } => {
            fmt_expr(expr, depth, out);
            out.push_str(" or return ");
            fmt_expr(return_expr, depth, out);
        }
        ExprKind::Await(e) => {
            out.push_str("await ");
            fmt_expr(e, depth, out);
        }
        ExprKind::Spawn(e) => {
            out.push_str("spawn ");
            fmt_expr(e, depth, out);
        }
        ExprKind::Move(e) => {
            out.push_str("move ");
            fmt_expr(e, depth, out);
        }
        ExprKind::Comptime(e) => {
            out.push_str("comptime ");
            fmt_expr(e, depth, out);
        }
        ExprKind::AutoClone(e) => {
            fmt_expr(e, depth, out);
            out.push_str(".clone() /* auto */");
        }
    }
}

fn fmt_template_parts(parts: &[TemplateExprPart], depth: usize, out: &mut String) {
    for p in parts {
        match p {
            TemplateExprPart::Literal(s) => out.push_str(s),
            TemplateExprPart::Expr { expr, format_spec } => {
                out.push_str("${");
                fmt_expr(expr, depth, out);
                if let Some(fs) = format_spec {
                    out.push(':');
                    out.push_str(fs);
                }
                out.push('}');
            }
        }
    }
}

fn fmt_call_args(args: &[CallArg], depth: usize, out: &mut String) {
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        if a.is_spread {
            out.push_str("...");
        }
        if let Some(nm) = &a.name {
            out.push_str(nm);
            out.push_str(": ");
        }
        fmt_expr(&a.value, depth, out);
    }
}

fn fmt_pattern(pat: &Pattern, out: &mut String) {
    match pat {
        Pattern::Wildcard(_) => out.push('_'),
        Pattern::Ident(s, _) => out.push_str(s),
        Pattern::Int(n, _) => out.push_str(&n.to_string()),
        Pattern::Float(f, _) => out.push_str(&f.to_string()),
        Pattern::Bool(b, _) => out.push_str(if *b { "true" } else { "false" }),
        Pattern::Null(_) => out.push_str("null"),
        Pattern::String(s, _) => out.push_str(&format!("\"{}\"", escape_str(s))),
        Pattern::Range {
            start,
            end,
            inclusive,
            ..
        } => {
            if let Some(s) = start {
                out.push_str(&s.to_string());
            }
            out.push_str(if *inclusive { "..=" } else { ".." });
            if let Some(e) = end {
                out.push_str(&e.to_string());
            }
        }
        Pattern::Or(ps, _) => {
            for (i, p) in ps.iter().enumerate() {
                if i > 0 {
                    out.push_str(" | ");
                }
                fmt_pattern(p, out);
            }
        }
        Pattern::IsType(ty, _) => {
            out.push_str("is ");
            fmt_type(ty, out);
        }
        Pattern::Variant {
            enum_name,
            variant,
            bindings,
            ..
        } => {
            if let Some(en) = enum_name {
                out.push_str(en);
                out.push('.');
            }
            out.push_str(variant);
            if !bindings.is_empty() {
                out.push('(');
                for (i, b) in bindings.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    fmt_pattern(b, out);
                }
                out.push(')');
            }
        }
        Pattern::Struct { fields, .. } => {
            out.push_str("{ ");
            for (i, (k, p)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(k);
                out.push_str(": ");
                fmt_pattern(p, out);
            }
            out.push_str(" }");
        }
    }
}

fn escape_str(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}
