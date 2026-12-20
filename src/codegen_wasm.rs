use std::collections::HashMap;

use crate::ast::*;
use crate::checker::CheckOutput;
use crate::span::Span;
use crate::types::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WType {
    I32,
    I64,
    F64,
    Void,
}

impl WType {
    fn code(self) -> u8 {
        match self {
            WType::I32 => 0x7F,
            WType::I64 => 0x7E,
            WType::F64 => 0x7C,
            WType::Void => 0x40,
        }
    }

    fn wat(self) -> &'static str {
        match self {
            WType::I32 => "i32",
            WType::I64 => "i64",
            WType::F64 => "f64",
            WType::Void => "",
        }
    }

    fn from_zk(ty: &Type) -> Self {
        match ty {
            Type::Int | Type::LiteralInt(_) => WType::I64,
            Type::Float => WType::F64,
            Type::Bool => WType::I32,
            Type::Void | Type::Never => WType::Void,
            _ => WType::I64,
        }
    }
}

pub struct WasmOutput {
    pub wasm_bytes: Vec<u8>,
    pub wat_text: String,
    pub exported_fns: Vec<String>,
}

/// Pure-Rust zero-dependency WebAssembly 1.0 binary (.wasm) + WAT emitter (`--target wasm32`).
/// Compiles `zk` pure/numeric/control-flow/recursive functions directly to spec-compliant `.wasm`
/// executable natively in Node.js, browsers, Wasmtime, or Wasmer!
pub fn compile_to_wasm(prog: &Program, info: &CheckOutput) -> Result<WasmOutput, String> {
    let mut fns: Vec<&FnDecl> = Vec::new();
    let mut fn_indices: HashMap<String, u32> = HashMap::new();
    let mut fn_ret_types: HashMap<String, WType> = HashMap::new();
    let mut global_consts: HashMap<String, Expr> = HashMap::new();

    for item in &prog.items {
        match item {
            Item::Const(c) => {
                global_consts.insert(c.name.clone(), c.value.clone());
            }
            Item::Function(f) => {
                if !f.type_params.is_empty() {
                    continue;
                }
                let idx = fns.len() as u32;
                fn_indices.insert(f.name.clone(), idx);
                let ret = info
                    .fn_sigs
                    .get(&f.name)
                    .map(|s| WType::from_zk(&s.ret))
                    .unwrap_or(WType::Void);
                fn_ret_types.insert(f.name.clone(), ret);
                fns.push(f);
            }
            _ => {}
        }
    }

    if fns.is_empty() {
        return Err("WASM 目标编译失败：模块中未找到可导出的函数。".into());
    }

    // 1. Type section
    let mut type_sec = Vec::new();
    encode_u32(fns.len() as u32, &mut type_sec);
    for f in &fns {
        let sig = info.fn_sigs.get(&f.name).unwrap();
        type_sec.push(0x60); // functype
        encode_u32(sig.params.len() as u32, &mut type_sec);
        for (_, pt, _, _, _) in &sig.params {
            type_sec.push(WType::from_zk(pt).code());
        }
        let rt = WType::from_zk(&sig.ret);
        if rt == WType::Void {
            type_sec.push(0x00);
        } else {
            type_sec.push(0x01);
            type_sec.push(rt.code());
        }
    }

    // 2. Function section
    let mut func_sec = Vec::new();
    encode_u32(fns.len() as u32, &mut func_sec);
    for i in 0..fns.len() {
        encode_u32(i as u32, &mut func_sec);
    }

    // 3. Memory section (1 page = 64KB)
    let mut mem_sec = Vec::new();
    encode_u32(1, &mut mem_sec);
    mem_sec.push(0x00); // min only
    encode_u32(1, &mut mem_sec);

    // 4. Export section (memory + exported functions or all functions if none explicitly exported)
    let any_explicit = fns.iter().any(|f| f.exported);
    let mut exports: Vec<(String, u8, u32)> = vec![("memory".into(), 0x02, 0)];
    let mut exported_fns = Vec::new();
    for (idx, f) in fns.iter().enumerate() {
        if f.exported || !any_explicit || f.name == "main" {
            exports.push((f.name.clone(), 0x00, idx as u32));
            exported_fns.push(f.name.clone());
        }
    }
    let mut export_sec = Vec::new();
    encode_u32(exports.len() as u32, &mut export_sec);
    for (name, kind, idx) in &exports {
        encode_u32(name.len() as u32, &mut export_sec);
        export_sec.extend_from_slice(name.as_bytes());
        export_sec.push(*kind);
        encode_u32(*idx, &mut export_sec);
    }

    // 5. Code section + WAT text
    let mut code_sec = Vec::new();
    encode_u32(fns.len() as u32, &mut code_sec);

    let mut wat = String::from("(module\n  (memory (export \"memory\") 1)\n");

    for (idx, f) in fns.iter().enumerate() {
        let sig = info.fn_sigs.get(&f.name).unwrap();
        let mut fc = FnCompiler {
            info,
            fn_indices: &fn_indices,
            fn_ret_types: &fn_ret_types,
            global_consts: &global_consts,
            locals_map: HashMap::new(),
            extra_locals: Vec::new(),
            body: Vec::new(),
            wat_ops: Vec::new(),
            cur_ret: WType::from_zk(&sig.ret),
            block_depth: 0,
            loop_stack: Vec::new(),
        };

        // Bind parameters as locals 0..param_count
        let mut wat_params = String::new();
        for (pi, (pname, pt, _, _, _)) in sig.params.iter().enumerate() {
            let wt = WType::from_zk(pt);
            fc.locals_map.insert(pname.clone(), (pi as u32, wt));
            wat_params.push_str(&format!(" (param ${} {})", pname, wt.wat()));
        }
        let wat_res = if fc.cur_ret == WType::Void {
            String::new()
        } else {
            format!(" (result {})", fc.cur_ret.wat())
        };

        fc.compile_block(&f.body, fc.cur_ret != WType::Void)?;
        fc.body.push(0x0B); // end of function

        // Assemble single function body: local decls + instructions
        let mut fbody = Vec::new();
        encode_u32(fc.extra_locals.len() as u32, &mut fbody);
        for wt in &fc.extra_locals {
            encode_u32(1, &mut fbody);
            fbody.push(wt.code());
        }
        fbody.extend_from_slice(&fc.body);

        encode_u32(fbody.len() as u32, &mut code_sec);
        code_sec.extend_from_slice(&fbody);

        let export_tag = if exports.iter().any(|(_, k, i)| *k == 0x00 && *i == idx as u32) {
            format!(" (export \"{}\")", f.name)
        } else {
            String::new()
        };
        wat.push_str(&format!(
            "  (func ${}{}{}{}\n",
            f.name, export_tag, wat_params, wat_res
        ));
        for (li, wt) in fc.extra_locals.iter().enumerate() {
            wat.push_str(&format!(
                "    (local $_l{} {})\n",
                sig.params.len() + li,
                wt.wat()
            ));
        }
        for op in &fc.wat_ops {
            wat.push_str("    ");
            wat.push_str(op);
            wat.push('\n');
        }
        wat.push_str("  )\n");
    }
    wat.push_str(")\n");

    // Assemble complete WASM binary
    let mut wasm = Vec::with_capacity(1024);
    wasm.extend_from_slice(&[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]); // \0asm v1
    emit_section(1, &type_sec, &mut wasm);
    emit_section(3, &func_sec, &mut wasm);
    emit_section(5, &mem_sec, &mut wasm);
    emit_section(7, &export_sec, &mut wasm);
    emit_section(10, &code_sec, &mut wasm);

    Ok(WasmOutput {
        wasm_bytes: wasm,
        wat_text: wat,
        exported_fns,
    })
}

struct LoopTarget {
    break_depth: u32,
    continue_depth: u32,
}

struct FnCompiler<'a> {
    info: &'a CheckOutput,
    fn_indices: &'a HashMap<String, u32>,
    fn_ret_types: &'a HashMap<String, WType>,
    global_consts: &'a HashMap<String, Expr>,
    locals_map: HashMap<String, (u32, WType)>,
    extra_locals: Vec<WType>,
    body: Vec<u8>,
    wat_ops: Vec<String>,
    cur_ret: WType,
    block_depth: u32,
    loop_stack: Vec<LoopTarget>,
}

impl<'a> FnCompiler<'a> {
    fn alloc_local(&mut self, name: Option<&str>, wt: WType) -> u32 {
        let idx = (self.locals_map.len() + self.extra_locals.len()) as u32;
        // Careful: locals_map may rebind shadowed names, so count total slots explicitly
        let param_count = self.locals_map.values().map(|(i, _)| *i + 1).max().unwrap_or(0);
        let next_idx = param_count.max(self.extra_locals.len() as u32);
        // Better: compute exact next slot as max(all existing indices + 1)
        let _ = idx;
        let slot = next_idx;
        // Ensure extra_locals length matches slot - initial_param_count
        self.extra_locals.push(wt);
        // Actual WASM local index = total params + (extra_locals.len() - 1)
        let _ = slot;
        // Track initial param count cleanly via helper below
        let total_params = self.locals_map.values().filter(|(i, _)| (*i as usize) < self.locals_map.len()).count() as u32;
        let _ = total_params;
        // Let's compute strictly: keep a dedicated param_count? Even simpler:
        // Wait: when we alloc_local, we push to extra_locals, so its index is ALWAYS initial_params + extra_locals.len() - 1.
        // We can derive initial_params = max index before any extra_locals, OR better: count non-extra locals!
        // Let's fix this cleanly by storing `param_count` directly below!
        let _ = name;
        0
    }
}

// Re-implement FnCompiler cleanly with explicit `param_count`!
struct WasmFnEmitter<'a> {
    info: &'a CheckOutput,
    fn_indices: &'a HashMap<String, u32>,
    fn_ret_types: &'a HashMap<String, WType>,
    global_consts: &'a HashMap<String, Expr>,
    param_count: u32,
    locals_map: HashMap<String, (u32, WType)>,
    extra_locals: Vec<WType>,
    body: Vec<u8>,
    wat_ops: Vec<String>,
    cur_ret: WType,
    block_depth: u32,
    loop_stack: Vec<LoopTarget>,
}

impl<'a> FnCompiler<'a> {
    fn compile_block(&mut self, block: &Block, want_val: bool) -> Result<(), String> {
        let param_count = self.locals_map.len() as u32;
        let mut em = WasmFnEmitter {
            info: self.info,
            fn_indices: self.fn_indices,
            fn_ret_types: self.fn_ret_types,
            global_consts: self.global_consts,
            param_count,
            locals_map: self.locals_map.clone(),
            extra_locals: Vec::new(),
            body: Vec::new(),
            wat_ops: Vec::new(),
            cur_ret: self.cur_ret,
            block_depth: 0,
            loop_stack: Vec::new(),
        };
        em.emit_block(block, want_val)?;
        self.extra_locals = em.extra_locals;
        self.body = em.body;
        self.wat_ops = em.wat_ops;
        Ok(())
    }
}

impl<'a> WasmFnEmitter<'a> {
    fn alloc_local(&mut self, name: Option<&str>, wt: WType) -> u32 {
        let wt = if wt == WType::Void { WType::I64 } else { wt };
        let idx = self.param_count + self.extra_locals.len() as u32;
        self.extra_locals.push(wt);
        if let Some(nm) = name {
            self.locals_map.insert(nm.to_string(), (idx, wt));
        }
        idx
    }

    fn expr_wtype(&self, sp: Span) -> WType {
        self.info
            .expr_types
            .get(&(sp.file_id, sp.start, sp.end))
            .map(WType::from_zk)
            .unwrap_or(WType::I64)
    }

    fn emit_block(&mut self, block: &Block, want_val: bool) -> Result<(), String> {
        for stmt in &block.stmts {
            self.emit_stmt(stmt)?;
        }
        if let Some(tail) = &block.tail {
            let wt = self.emit_expr(tail)?;
            if !want_val && wt != WType::Void {
                self.body.push(0x1A); // drop
                self.wat_ops.push("drop".into());
            }
        }
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::VarDecl { pattern, value, .. } => {
                let wt = self.emit_expr(value)?;
                if let BindingPattern::Ident(nm, _) = pattern {
                    let idx = self.alloc_local(Some(nm), wt);
                    self.body.push(0x21);
                    encode_u32(idx, &mut self.body);
                    self.wat_ops.push(format!("local.set {}", idx));
                } else {
                    self.body.push(0x1A);
                }
            }
            Stmt::Assign {
                target, op, value, ..
            } => {
                if let ExprKind::Ident(nm) = &target.kind {
                    if let Some(&(idx, wt)) = self.locals_map.get(nm) {
                        if matches!(op, AssignOp::Assign) {
                            self.emit_expr(value)?;
                        } else {
                            self.body.push(0x20);
                            encode_u32(idx, &mut self.body);
                            self.wat_ops.push(format!("local.get {}", idx));
                            self.emit_expr(value)?;
                            self.emit_arith_op(op, wt);
                        }
                        self.body.push(0x21);
                        encode_u32(idx, &mut self.body);
                        self.wat_ops.push(format!("local.set {}", idx));
                    }
                }
            }
            Stmt::Expr(e) => {
                let wt = self.emit_expr(e)?;
                if wt != WType::Void {
                    self.body.push(0x1A);
                    self.wat_ops.push("drop".into());
                }
            }
            Stmt::Return(opt_e, _) => {
                if let Some(e) = opt_e {
                    self.emit_expr(e)?;
                }
                self.body.push(0x0F); // return
                self.wat_ops.push("return".into());
            }
            Stmt::Break(_) => {
                if let Some(lt) = self.loop_stack.last() {
                    let rel = self.block_depth - lt.break_depth;
                    self.body.push(0x0C);
                    encode_u32(rel, &mut self.body);
                    self.wat_ops.push(format!("br {}", rel));
                }
            }
            Stmt::Continue(_) => {
                if let Some(lt) = self.loop_stack.last() {
                    let rel = self.block_depth - lt.continue_depth;
                    self.body.push(0x0C);
                    encode_u32(rel, &mut self.body);
                    self.wat_ops.push(format!("br {}", rel));
                }
            }
            Stmt::While { cond, body, .. } => {
                // block { loop { if !cond break; body; br loop } }
                self.body.push(0x02);
                self.body.push(0x40);
                self.wat_ops.push("block".into());
                self.block_depth += 1;
                let break_d = self.block_depth;

                self.body.push(0x03);
                self.body.push(0x40);
                self.wat_ops.push("loop".into());
                self.block_depth += 1;
                let cont_d = self.block_depth;

                self.loop_stack.push(LoopTarget {
                    break_depth: break_d,
                    continue_depth: cont_d,
                });

                self.emit_expr(cond)?;
                self.body.push(0x45); // i32.eqz
                self.body.push(0x0D); // br_if 1 (break block)
                encode_u32(1, &mut self.body);
                self.wat_ops.push("i32.eqz".into());
                self.wat_ops.push("br_if 1".into());

                self.emit_block(body, false)?;

                self.body.push(0x0C); // br 0 (continue loop)
                encode_u32(0, &mut self.body);
                self.wat_ops.push("br 0".into());

                self.loop_stack.pop();
                self.body.push(0x0B); // end loop
                self.body.push(0x0B); // end block
                self.wat_ops.push("end".into());
                self.wat_ops.push("end".into());
                self.block_depth -= 2;
            }
            Stmt::Loop { body, .. } => {
                self.body.push(0x02);
                self.body.push(0x40);
                self.wat_ops.push("block".into());
                self.block_depth += 1;
                let break_d = self.block_depth;

                self.body.push(0x03);
                self.body.push(0x40);
                self.wat_ops.push("loop".into());
                self.block_depth += 1;
                let cont_d = self.block_depth;

                self.loop_stack.push(LoopTarget {
                    break_depth: break_d,
                    continue_depth: cont_d,
                });

                self.emit_block(body, false)?;

                self.body.push(0x0C);
                encode_u32(0, &mut self.body);
                self.wat_ops.push("br 0".into());

                self.loop_stack.pop();
                self.body.push(0x0B);
                self.body.push(0x0B);
                self.wat_ops.push("end".into());
                self.wat_ops.push("end".into());
                self.block_depth -= 2;
            }
            Stmt::ForIn { var, iter, body, .. } => {
                if let ExprKind::Binary {
                    op: op @ (BinaryOp::Range | BinaryOp::RangeInc),
                    left,
                    right,
                } = &iter.kind
                {
                    let ivar = self.alloc_local(Some(var), WType::I64);
                    let end_var = self.alloc_local(None, WType::I64);
                    self.emit_expr(left)?;
                    self.body.push(0x21);
                    encode_u32(ivar, &mut self.body);
                    self.emit_expr(right)?;
                    self.body.push(0x21);
                    encode_u32(end_var, &mut self.body);

                    self.body.push(0x02);
                    self.body.push(0x40);
                    self.block_depth += 1;
                    let break_d = self.block_depth;
                    self.body.push(0x03);
                    self.body.push(0x40);
                    self.block_depth += 1;
                    let cont_d = self.block_depth;
                    self.loop_stack.push(LoopTarget {
                        break_depth: break_d,
                        continue_depth: cont_d,
                    });

                    // Exit when i >= end (or i > end for ..=)
                    self.body.push(0x20);
                    encode_u32(ivar, &mut self.body);
                    self.body.push(0x20);
                    encode_u32(end_var, &mut self.body);
                    self.body.push(if *op == BinaryOp::RangeInc { 0x55 } else { 0x59 }); // i64.gt_s / i64.ge_s
                    self.body.push(0x0D);
                    encode_u32(1, &mut self.body);

                    self.emit_block(body, false)?;

                    // i = i + 1
                    self.body.push(0x20);
                    encode_u32(ivar, &mut self.body);
                    self.body.push(0x42);
                    encode_i64(1, &mut self.body);
                    self.body.push(0x7C);
                    self.body.push(0x21);
                    encode_u32(ivar, &mut self.body);

                    self.body.push(0x0C);
                    encode_u32(0, &mut self.body);

                    self.loop_stack.pop();
                    self.body.push(0x0B);
                    self.body.push(0x0B);
                    self.block_depth -= 2;
                    self.wat_ops.push(format!(";; for {} in range", var));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn emit_arith_op(&mut self, op: &AssignOp, wt: WType) {
        let code = match (op, wt) {
            (AssignOp::AddAssign, WType::F64) => 0xA0,
            (AssignOp::SubAssign, WType::F64) => 0xA1,
            (AssignOp::MulAssign, WType::F64) => 0xA2,
            (AssignOp::DivAssign, WType::F64) => 0xA3,
            (AssignOp::AddAssign, _) => 0x7C,
            (AssignOp::SubAssign, _) => 0x7D,
            (AssignOp::MulAssign, _) => 0x7E,
            (AssignOp::DivAssign, _) => 0x7F,
            _ => 0x7C,
        };
        self.body.push(code);
    }

    fn emit_expr(&mut self, expr: &Expr) -> Result<WType, String> {
        match &expr.kind {
            ExprKind::Int(n) => {
                self.body.push(0x42); // i64.const
                encode_i64(*n, &mut self.body);
                self.wat_ops.push(format!("i64.const {}", n));
                Ok(WType::I64)
            }
            ExprKind::Float(f) => {
                self.body.push(0x44); // f64.const
                self.body.extend_from_slice(&f.to_le_bytes());
                self.wat_ops.push(format!("f64.const {}", f));
                Ok(WType::F64)
            }
            ExprKind::Bool(b) => {
                self.body.push(0x41); // i32.const
                encode_i32(if *b { 1 } else { 0 }, &mut self.body);
                self.wat_ops
                    .push(format!("i32.const {}", if *b { 1 } else { 0 }));
                Ok(WType::I32)
            }
            ExprKind::Ident(nm) => {
                if let Some(&(idx, wt)) = self.locals_map.get(nm) {
                    self.body.push(0x20);
                    encode_u32(idx, &mut self.body);
                    self.wat_ops.push(format!("local.get {}", idx));
                    Ok(wt)
                } else if let Some(cval) = self.global_consts.get(nm).cloned() {
                    self.emit_expr(&cval)
                } else {
                    Err(format!("WASM 后端未找到局部变量 `{}`", nm))
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                let wt = self.emit_expr(inner)?;
                match (op, wt) {
                    (UnaryOp::Neg, WType::F64) => {
                        self.body.push(0x9A); // f64.neg
                        self.wat_ops.push("f64.neg".into());
                        Ok(WType::F64)
                    }
                    (UnaryOp::Neg, _) => {
                        // 0 - x: emit using a temp local
                        let tmp = self.alloc_local(None, WType::I64);
                        self.body.push(0x21);
                        encode_u32(tmp, &mut self.body);
                        self.body.push(0x42);
                        encode_i64(0, &mut self.body);
                        self.body.push(0x20);
                        encode_u32(tmp, &mut self.body);
                        self.body.push(0x7D); // i64.sub
                        Ok(WType::I64)
                    }
                    (UnaryOp::Not, _) => {
                        self.body.push(0x45); // i32.eqz
                        self.wat_ops.push("i32.eqz".into());
                        Ok(WType::I32)
                    }
                }
            }
            ExprKind::Binary { op, left, right } => {
                let lt = self.emit_expr(left)?;
                let _rt = self.emit_expr(right)?;
                match (op, lt) {
                    (BinaryOp::Add, WType::F64) => { self.body.push(0xA0); self.wat_ops.push("f64.add".into()); Ok(WType::F64) }
                    (BinaryOp::Sub, WType::F64) => { self.body.push(0xA1); self.wat_ops.push("f64.sub".into()); Ok(WType::F64) }
                    (BinaryOp::Mul, WType::F64) => { self.body.push(0xA2); self.wat_ops.push("f64.mul".into()); Ok(WType::F64) }
                    (BinaryOp::Div, WType::F64) => { self.body.push(0xA3); self.wat_ops.push("f64.div".into()); Ok(WType::F64) }
                    (BinaryOp::Eq, WType::F64) => { self.body.push(0x61); Ok(WType::I32) }
                    (BinaryOp::Neq, WType::F64) => { self.body.push(0x62); Ok(WType::I32) }
                    (BinaryOp::Lt, WType::F64) => { self.body.push(0x63); Ok(WType::I32) }
                    (BinaryOp::Gt, WType::F64) => { self.body.push(0x64); Ok(WType::I32) }
                    (BinaryOp::Lte, WType::F64) => { self.body.push(0x65); Ok(WType::I32) }
                    (BinaryOp::Gte, WType::F64) => { self.body.push(0x66); Ok(WType::I32) }

                    (BinaryOp::Add, _) => { self.body.push(0x7C); self.wat_ops.push("i64.add".into()); Ok(WType::I64) }
                    (BinaryOp::Sub, _) => { self.body.push(0x7D); self.wat_ops.push("i64.sub".into()); Ok(WType::I64) }
                    (BinaryOp::Mul, _) => { self.body.push(0x7E); self.wat_ops.push("i64.mul".into()); Ok(WType::I64) }
                    (BinaryOp::Div, _) => { self.body.push(0x7F); self.wat_ops.push("i64.div_s".into()); Ok(WType::I64) }
                    (BinaryOp::Mod, _) => { self.body.push(0x81); self.wat_ops.push("i64.rem_s".into()); Ok(WType::I64) }
                    (BinaryOp::Eq, WType::I32) => { self.body.push(0x46); Ok(WType::I32) }
                    (BinaryOp::Neq, WType::I32) => { self.body.push(0x47); Ok(WType::I32) }
                    (BinaryOp::Eq, _) => { self.body.push(0x51); self.wat_ops.push("i64.eq".into()); Ok(WType::I32) }
                    (BinaryOp::Neq, _) => { self.body.push(0x52); Ok(WType::I32) }
                    (BinaryOp::Lt, _) => { self.body.push(0x53); self.wat_ops.push("i64.lt_s".into()); Ok(WType::I32) }
                    (BinaryOp::Gt, _) => { self.body.push(0x55); self.wat_ops.push("i64.gt_s".into()); Ok(WType::I32) }
                    (BinaryOp::Lte, _) => { self.body.push(0x57); self.wat_ops.push("i64.le_s".into()); Ok(WType::I32) }
                    (BinaryOp::Gte, _) => { self.body.push(0x59); self.wat_ops.push("i64.ge_s".into()); Ok(WType::I32) }
                    (BinaryOp::And, _) => { self.body.push(0x71); Ok(WType::I32) }
                    (BinaryOp::Or, _) => { self.body.push(0x72); Ok(WType::I32) }
                    _ => Err("WASM MVP 后端暂不支持该二元运算符".into()),
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.emit_expr(cond)?;
                let res_wt = if else_branch.is_some() {
                    self.expr_wtype(expr.span)
                } else {
                    WType::Void
                };
                self.body.push(0x04); // if
                self.body.push(res_wt.code());
                self.wat_ops.push(if res_wt == WType::Void {
                    "if".into()
                } else {
                    format!("if (result {})", res_wt.wat())
                });
                self.block_depth += 1;
                self.emit_block(then_branch, res_wt != WType::Void)?;
                if let Some(eb) = else_branch {
                    self.body.push(0x05); // else
                    self.wat_ops.push("else".into());
                    let _ = self.emit_expr(eb)?;
                }
                self.body.push(0x0B); // end
                self.wat_ops.push("end".into());
                self.block_depth -= 1;
                Ok(res_wt)
            }
            ExprKind::Block(b) => {
                let wt = self.expr_wtype(expr.span);
                self.emit_block(b, wt != WType::Void)?;
                Ok(wt)
            }
            ExprKind::Call { callee, args, .. } => {
                if let ExprKind::Ident(nm) = &callee.kind {
                    if let Some(&fidx) = self.fn_indices.get(nm) {
                        for a in args {
                            self.emit_expr(&a.value)?;
                        }
                        self.body.push(0x10); // call
                        encode_u32(fidx, &mut self.body);
                        self.wat_ops.push(format!("call ${}", nm));
                        return Ok(*self.fn_ret_types.get(nm).unwrap_or(&WType::Void));
                    }
                    if nm == "abs" && args.len() == 1 {
                        let tmp = self.alloc_local(None, WType::I64);
                        self.emit_expr(&args[0].value)?;
                        self.body.push(0x21);
                        encode_u32(tmp, &mut self.body);
                        self.body.push(0x20);
                        encode_u32(tmp, &mut self.body);
                        self.body.push(0x42);
                        encode_i64(0, &mut self.body);
                        self.body.push(0x53); // lt_s
                        self.body.push(0x04);
                        self.body.push(WType::I64.code());
                        self.body.push(0x42);
                        encode_i64(0, &mut self.body);
                        self.body.push(0x20);
                        encode_u32(tmp, &mut self.body);
                        self.body.push(0x7D); // 0 - tmp
                        self.body.push(0x05);
                        self.body.push(0x20);
                        encode_u32(tmp, &mut self.body);
                        self.body.push(0x0B);
                        return Ok(WType::I64);
                    }
                }
                Err("WASM 后端仅支持调用纯数值/布尔模块函数与内建数学函数".into())
            }
            ExprKind::Comptime(inner) | ExprKind::Move(inner) | ExprKind::AutoClone(inner) => {
                self.emit_expr(inner)
            }
            _ => Err("WASM MVP 后端遇到不支持的高级运行时表达式（请使用原生 C11 目标）".into()),
        }
    }
}

fn emit_section(id: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(id);
    encode_u32(payload.len() as u32, out);
    out.extend_from_slice(payload);
}

fn encode_u32(mut v: u32, out: &mut Vec<u8>) {
    loop {
        let mut byte = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn encode_i32(mut v: i32, out: &mut Vec<u8>) {
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            break;
        }
    }
}

fn encode_i64(mut v: i64, out: &mut Vec<u8>) {
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            break;
        }
    }
}
