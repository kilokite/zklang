use std::fs;
use std::io::{self, BufRead, Write};
use std::process::Command;

use crate::borrow::BorrowChecker;
use crate::cc::{compile_c_to_native, CompileOptions};
use crate::checker::TypeChecker;
use crate::codegen_c::CCodegen;
use crate::comptime::ComptimeEvaluator;
use crate::desugar::Desugarer;
use crate::diagnostic::has_errors;
use crate::formatter::format_program;
use crate::parser::Parser;
use crate::span::SourceMap;
use crate::types::{BuildMode, SandboxMode};

/// Interactive stateful native-compiled zk REPL (`zk repl`).
pub fn run_repl() -> i32 {
    println!("zk 交互式原生 REPL (v0.2.0) — 输入表达式或语句回车即编译执行");
    println!("内置指令: :help  :clear  :desugar <表达式>  :quit");

    let mut decls: Vec<String> = Vec::new();
    let mut stmts: Vec<String> = Vec::new();
    let tmp_dir = std::env::temp_dir().join(format!("zk_repl_{}", std::process::id()));
    let _ = fs::create_dir_all(&tmp_dir);

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut reader = stdin.lock();

    loop {
        print!("zk> ");
        let _ = stdout.flush();
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if matches!(trimmed, ":quit" | ":q" | ":exit") {
            break;
        }
        if trimmed == ":help" {
            println!("  直接输入表达式（如 `10 |> (_ * 3)` 或 `[1,2,3].map(_ * 2).sum()`）自动求值打印");
            println!("  输入 `const`/`let`/`fn`/`struct`/`type`/`enum` 定义并在当前会话持久保留");
            println!("  :clear             清空当前会话历史");
            println!("  :desugar <代码>    查看语法糖脱糖后的规范核心代码");
            println!("  :quit              退出 REPL");
            continue;
        }
        if trimmed == ":clear" {
            decls.clear();
            stmts.clear();
            println!("已清空 REPL 会话。");
            continue;
        }
        if let Some(snippet) = trimmed.strip_prefix(":desugar ") {
            let wrapped = format!("fn main() {{\n  {}\n}}\n", snippet.trim());
            let (mut prog, diags) = Parser::parse_source(&wrapped, 0);
            if has_errors(&diags) {
                let mut sm = SourceMap::new();
                sm.add_file("<repl>", wrapped);
                for d in &diags {
                    eprintln!("{}", d.render_human(&sm));
                }
            } else {
                Desugarer::new().desugar_program(&mut prog);
                println!("{}", format_program(&prog));
            }
            continue;
        }

        let is_top_decl = trimmed.starts_with("fn ")
            || trimmed.starts_with("pure fn ")
            || trimmed.starts_with("async fn ")
            || trimmed.starts_with("struct ")
            || trimmed.starts_with("enum ")
            || trimmed.starts_with("type ")
            || trimmed.starts_with("import ");
        let is_stmt = trimmed.starts_with("const ")
            || trimmed.starts_with("let ")
            || trimmed.starts_with("for ")
            || trimmed.starts_with("while ")
            || trimmed.starts_with("print(")
            || trimmed.starts_with("println(");

        let mut trial_decls = decls.clone();
        let mut trial_stmts = stmts.clone();
        let mut eval_print_line = String::new();

        if is_top_decl {
            trial_decls.push(trimmed.to_string());
        } else if is_stmt {
            trial_stmts.push(trimmed.to_string());
        } else {
            eval_print_line = format!("  print({})", trimmed);
        }

        let mut src = String::new();
        for d in &trial_decls {
            src.push_str(d);
            src.push('\n');
        }
        src.push_str("fn main() {\n");
        for s in &trial_stmts {
            src.push_str("  ");
            src.push_str(s);
            src.push('\n');
        }
        if !eval_print_line.is_empty() {
            src.push_str(&eval_print_line);
            src.push('\n');
        }
        src.push_str("}\n");

        let mut sm = SourceMap::new();
        let fid = sm.add_file("<repl>", src.clone());
        let (mut prog, mut diags) = Parser::parse_source(&src, fid);
        Desugarer::new().desugar_program(&mut prog);
        let mut ct = ComptimeEvaluator::new(&tmp_dir);
        ct.evaluate_program(&mut prog);
        diags.extend(ct.diagnostics);
        let chk = TypeChecker::with_base_dir(BuildMode::Dev, SandboxMode::Full, tmp_dir.clone())
            .check_program(&prog);
        diags.extend(chk.diagnostics.clone());
        let mut bc = BorrowChecker::new(BuildMode::Dev, &chk);
        bc.analyze_program(&mut prog);
        diags.extend(bc.diagnostics);

        if has_errors(&diags) {
            for d in &diags {
                eprintln!("{}", d.render_human(&sm));
            }
            continue;
        }

        let c_code = CCodegen::new(&chk, &sm, BuildMode::Dev, false).generate(&prog);
        let c_file = tmp_dir.join("repl_eval.c");
        let bin = tmp_dir.join(if cfg!(windows) { "repl_eval.exe" } else { "repl_eval" });
        if fs::write(&c_file, &c_code).is_err() {
            continue;
        }
        let opts = CompileOptions {
            c_file: &c_file,
            out_bin: &bin,
            mode: BuildMode::Dev,
            target: None,
            include_dirs: std::slice::from_ref(&tmp_dir),
            extra_c_files: &[],
        };
        match compile_c_to_native(&opts) {
            Ok(_) => {
                if let Ok(out) = Command::new(&bin).output() {
                    let s = String::from_utf8_lossy(&out.stdout);
                    if !s.is_empty() {
                        print!("{}", s);
                    }
                    let e = String::from_utf8_lossy(&out.stderr);
                    if !e.is_empty() {
                        eprint!("{}", e);
                    }
                    if out.status.success() {
                        if is_top_decl {
                            decls = trial_decls;
                        } else if is_stmt && !trimmed.starts_with("print") {
                            stmts = trial_stmts;
                        }
                    }
                }
            }
            Err(e) => eprintln!("{}", e),
        }
    }

    let _ = fs::remove_dir_all(&tmp_dir);
    0
}
