#![allow(dead_code)]

mod ai_tools;
mod ast;
mod borrow;
mod c_header;
mod cc;
mod checker;
mod codegen_c;
mod codegen_wasm;
mod comptime;
mod desugar;
mod diagnostic;
mod dts;
mod formatter;
mod lexer;
mod lsp;
mod parser;
mod pkg;
mod repl;
mod span;
mod token;
mod types;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use borrow::BorrowChecker;
use cc::{compile_c_to_native, CompileOptions};
use checker::TypeChecker;
use codegen_c::CCodegen;
use comptime::ComptimeEvaluator;
use desugar::Desugarer;
use diagnostic::{apply_fixes, has_errors, render_diagnostics_json, Diagnostic};
use formatter::format_program;
use pkg::{add_dependency, init_project, install_dependencies, load_with_modules, ZkManifest};
use span::SourceMap;
use types::{BuildMode, SandboxMode};

const VERSION: &str = "0.4.0";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_help();
        return;
    }
    if matches!(args[0].as_str(), "-V" | "--version" | "version") {
        println!("zk {} (C11 原生编译型 · AI 原生 · 函数式组合语言)", VERSION);
        return;
    }

    let code = match args[0].as_str() {
        "build" => cmd_build(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "fix" => cmd_fix(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "test" => cmd_test(&args[1..]),
        "bench" => cmd_bench(&args[1..]),
        "repl" => repl::run_repl(),
        "lsp" => lsp::run_lsp_server(),
        "watch" => cmd_watch(&args[1..]),
        "init" => cmd_init(&args[1..]),
        "add" => cmd_add(&args[1..]),
        "install" => cmd_install(),
        "pkg" => cmd_pkg(&args[1..]),
        "map" => cmd_map(&args[1..]),
        "doc" => cmd_doc(&args[1..]),
        "audit" => cmd_audit(&args[1..]),
        "dts" => cmd_dts(&args[1..]),
        other => {
            eprintln!("未知命令 `{}`。运行 `zk --help` 查看全部可用命令。", other);
            1
        }
    };
    if code != 0 {
        process::exit(code);
    }
}

fn print_help() {
    println!(
        r#"zk {VERSION} — 融合 JS/TS 手感、函数式组合、Rust 零开销安全与 AI 原生能力的编译型语言

用法:
  zk <命令> [参数...]

核心开发命令:
  build <路径>     编译为单文件零依赖原生二进制（或 --target wasm32 输出 .wasm/.wat）
                   选项: --dev | --release | --draft | --target <triple|wasm32> | -o <输出> | --emit-c | --emit-wat | --diagnostics=json
  run <路径>       编译并立即运行
                   选项: --dev | --release | --draft | --sandbox=pure|readonly|full [-- 程序参数...]
  check <路径>     静态强类型、简化借用与契约检查
                   选项: --dev | --release | --draft | --sandbox=... | --diagnostics=json | --desugar
  fix <路径>       一键应用编译器生成的确定性 AST 自动修复补丁
                   选项: --release | --dev | --dry-run
  fmt <路径>       按 zk 唯一规范风格格式化单文件或整个目录（支持 --check）
  test <路径>      编译并运行所有 `test "..."` 与 `@test` 单元测试
  bench <路径>     以 `--release` 运行 `@bench` 原生微基准测试（支持 --iters N）
  repl             启动交互式原生编译 REPL
  watch <路径>     递归监听项目源码与前端模板变更，自动热编译重启
  lsp              启动内置 JSON-RPC 2.0 LSP 语言服务器（VS Code / Neovim / AI IDE）

AI 原生与生态工具:
  map [路径]       生成极省 Token 的项目语义索引（支持 --ai / --json）
  doc [关键词]     检索内置标准库签名（支持 --json，消除 AI 幻觉）
  audit [路径]     AI 工程健康度与安全评分审计（支持 --json）
  dts <file.d.ts>  将 TypeScript `.d.ts` 自动转换为强类型 `.zk` 绑定（支持 -o <输出>）

原生包管理:
  init [项目名]    初始化 zk 项目（支持 `--template web` 生成全栈 HTTP+SQLite 脚手架）
  add <包名>       添加依赖到 zk.toml 并安装（支持 --path <本地路径>）
  install          安装 zk.toml 中的全部依赖并更新 zk.lock
  pkg list         查看当前项目依赖列表
"#
    );
}

struct ParsedFlags {
    target_path: Option<PathBuf>,
    mode: BuildMode,
    sandbox: SandboxMode,
    json_diag: bool,
    emit_c: bool,
    emit_wat: bool,
    desugar: bool,
    dry_run: bool,
    check_only: bool,
    out_path: Option<PathBuf>,
    cross_target: Option<String>,
    passthrough_args: Vec<String>,
}

fn parse_flags(args: &[String]) -> ParsedFlags {
    let mut f = ParsedFlags {
        target_path: None,
        mode: BuildMode::Dev,
        sandbox: SandboxMode::Full,
        json_diag: false,
        emit_c: false,
        emit_wat: false,
        desugar: false,
        dry_run: false,
        check_only: false,
        out_path: None,
        cross_target: None,
        passthrough_args: Vec::new(),
    };
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            f.passthrough_args = args[i + 1..].to_vec();
            break;
        } else if a == "--release" {
            f.mode = BuildMode::Release;
        } else if a == "--dev" {
            f.mode = BuildMode::Dev;
        } else if a == "--draft" {
            f.mode = BuildMode::Draft;
        } else if a == "--diagnostics=json" || a == "--json" {
            f.json_diag = true;
        } else if a == "--emit-c" {
            f.emit_c = true;
        } else if a == "--emit-wat" {
            f.emit_wat = true;
        } else if a == "--desugar" {
            f.desugar = true;
        } else if a == "--dry-run" {
            f.dry_run = true;
        } else if a == "--check" {
            f.check_only = true;
        } else if a == "--sandbox=pure" {
            f.sandbox = SandboxMode::Pure;
        } else if a == "--sandbox=readonly" {
            f.sandbox = SandboxMode::ReadOnly;
        } else if a == "--sandbox=full" {
            f.sandbox = SandboxMode::Full;
        } else if a == "-o" && i + 1 < args.len() {
            i += 1;
            f.out_path = Some(PathBuf::from(&args[i]));
        } else if a == "--target" && i + 1 < args.len() {
            i += 1;
            f.cross_target = Some(args[i].clone());
        } else if !a.starts_with('-') && f.target_path.is_none() {
            f.target_path = Some(PathBuf::from(a));
        }
        i += 1;
    }
    f
}

fn resolve_entry_file(path_opt: Option<&Path>) -> Result<(PathBuf, Option<ZkManifest>, PathBuf), String> {
    let p = path_opt.unwrap_or_else(|| Path::new("."));
    if p.is_file() {
        let dir = p.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        let manifest = ZkManifest::load(&dir).or_else(|| dir.parent().and_then(ZkManifest::load));
        return Ok((p.to_path_buf(), manifest, dir));
    }
    if p.is_dir() {
        if let Some(m) = ZkManifest::load(p) {
            let entry = p.join(&m.entry);
            return Ok((entry, Some(m), p.to_path_buf()));
        }
        let default_main = p.join("src/main.zk");
        if default_main.is_file() {
            return Ok((default_main, None, p.to_path_buf()));
        }
        return Err(format!("目录 `{}` 中未找到 `zk.toml` 或 `src/main.zk`", p.display()));
    }
    Err(format!("找不到路径 `{}`", p.display()))
}

struct FrontendResult {
    sm: SourceMap,
    prog: ast::Program,
    check_out: checker::CheckOutput,
    diags: Vec<Diagnostic>,
}

fn run_frontend(
    entry: &Path,
    mode: BuildMode,
    sandbox: SandboxMode,
) -> Result<FrontendResult, String> {
    let mut sm = SourceMap::new();
    let (mut prog, mut diags) = load_with_modules(entry, &mut sm)?;

    // 1. Canonical desugaring
    Desugarer::new().desugar_program(&mut prog);

    // 2. Compile-time evaluation (`comptime`, `embed`, SQL/Regex/JSON validation)
    let base_dir = entry.parent().unwrap_or_else(|| Path::new("."));
    let mut ct = ComptimeEvaluator::new(base_dir);
    ct.evaluate_program(&mut prog);
    diags.extend(ct.diagnostics);

    // 3. Strong structural + union + generic + narrowing type checking (+ C header auto-import)
    let check_out = TypeChecker::with_base_dir(mode, sandbox, base_dir.to_path_buf()).check_program(&prog);
    diags.extend(check_out.diagnostics.clone());

    // 4. Simplified Borrow Checker + Dual-mode Auto-Clone + FBIP + Data-Race Detection
    let mut bc = BorrowChecker::new(mode, &check_out);
    bc.analyze_program(&mut prog);
    diags.extend(bc.diagnostics);

    Ok(FrontendResult {
        sm,
        prog,
        check_out,
        diags,
    })
}

fn print_diagnostics(diags: &[Diagnostic], sm: &SourceMap, as_json: bool) {
    if as_json {
        println!("{}", render_diagnostics_json(diags, sm));
    } else {
        for d in diags {
            eprintln!("{}", d.render_human(sm));
        }
    }
}

fn build_binary(
    entry: &Path,
    manifest: Option<&ZkManifest>,
    project_dir: &Path,
    flags: &ParsedFlags,
    test_mode: bool,
) -> Result<(PathBuf, FrontendResult), i32> {
    build_binary_with_bench(entry, manifest, project_dir, flags, test_mode, None)
}

fn build_binary_with_bench(
    entry: &Path,
    manifest: Option<&ZkManifest>,
    project_dir: &Path,
    flags: &ParsedFlags,
    test_mode: bool,
    bench_iters: Option<u64>,
) -> Result<(PathBuf, FrontendResult), i32> {
    let res = match run_frontend(entry, flags.mode, flags.sandbox) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("错误: {}", e);
            return Err(1);
        }
    };

    if has_errors(&res.diags) {
        print_diagnostics(&res.diags, &res.sm, flags.json_diag);
        return Err(1);
    }
    if !res.diags.is_empty() && !flags.json_diag {
        print_diagnostics(&res.diags, &res.sm, false);
    }

    let c_code = CCodegen::with_bench(&res.check_out, &res.sm, flags.mode, test_mode, bench_iters).generate(&res.prog);
    let stem = entry
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("zk_app");
    let build_dir = project_dir.join(".zk-build");
    let _ = fs::create_dir_all(&build_dir);
    let suffix = if bench_iters.is_some() {
        "_bench"
    } else if test_mode {
        "_test"
    } else {
        ""
    };
    let c_file = build_dir.join(format!("{}{}.c", stem, suffix));

    if let Err(e) = fs::write(&c_file, &c_code) {
        eprintln!("无法写入生成的 C11 文件: {}", e);
        return Err(1);
    }

    if flags.emit_c {
        let emit_path = flags
            .out_path
            .clone()
            .unwrap_or_else(|| entry.with_extension("c"));
        let _ = fs::write(&emit_path, &c_code);
        println!("已输出标准 C11 代码: {}", emit_path.display());
    }

    let out_bin = if let Some(o) = &flags.out_path {
        if flags.emit_c {
            default_bin_path(&build_dir, stem, test_mode)
        } else {
            o.clone()
        }
    } else {
        default_bin_path(&build_dir, stem, test_mode)
    };

    let mut include_dirs = vec![project_dir.to_path_buf()];
    let mut extra_c_files = Vec::new();
    if let Some(m) = manifest {
        for inc in &m.c_includes {
            include_dirs.push(project_dir.join(inc));
        }
        for src in &m.c_sources {
            extra_c_files.push(project_dir.join(src));
        }
    }

    let opts = CompileOptions {
        c_file: &c_file,
        out_bin: &out_bin,
        mode: flags.mode,
        target: flags.cross_target.as_deref(),
        include_dirs: &include_dirs,
        extra_c_files: &extra_c_files,
    };

    match compile_c_to_native(&opts) {
        Ok(_cc_name) => Ok((out_bin, res)),
        Err(err) => {
            eprintln!("{}", err);
            Err(1)
        }
    }
}

fn default_bin_path(dir: &Path, stem: &str, test_mode: bool) -> PathBuf {
    let suffix = if test_mode { "_test" } else { "" };
    if cfg!(windows) {
        dir.join(format!("{}{}.exe", stem, suffix))
    } else {
        dir.join(format!("{}{}", stem, suffix))
    }
}

fn cmd_build(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let (entry, manifest, dir) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };

    // Native Pure-Rust WebAssembly backend (`--target wasm32` / `wasm`)!
    if matches!(
        flags.cross_target.as_deref(),
        Some("wasm32") | Some("wasm") | Some("wasm32-unknown-unknown")
    ) {
        let res = match run_frontend(&entry, flags.mode, flags.sandbox) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("错误: {}", e);
                return 1;
            }
        };
        if has_errors(&res.diags) {
            print_diagnostics(&res.diags, &res.sm, flags.json_diag);
            return 1;
        }
        match codegen_wasm::compile_to_wasm(&res.prog, &res.check_out) {
            Ok(wout) => {
                let out_wasm = flags
                    .out_path
                    .clone()
                    .unwrap_or_else(|| entry.with_extension("wasm"));
                if let Some(p) = out_wasm.parent() {
                    if !p.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(p);
                    }
                }
                if let Err(e) = fs::write(&out_wasm, &wout.wasm_bytes) {
                    eprintln!("写入 WASM 二进制失败: {}", e);
                    return 1;
                }
                if flags.emit_wat {
                    let wat_path = out_wasm.with_extension("wat");
                    let _ = fs::write(&wat_path, &wout.wat_text);
                    println!("已输出 WAT 文本 -> {}", wat_path.display());
                }
                println!(
                    "WASM 编译成功 -> {} ({} 字节, 导出函数: {})",
                    out_wasm.display(),
                    wout.wasm_bytes.len(),
                    wout.exported_fns.join(", ")
                );
                return 0;
            }
            Err(e) => {
                eprintln!("错误: {}", e);
                return 1;
            }
        }
    }

    match build_binary(&entry, manifest.as_ref(), &dir, &flags, false) {
        Ok((bin, res)) => {
            if flags.json_diag {
                println!("{}", render_diagnostics_json(&res.diags, &res.sm));
            } else {
                println!("编译成功 -> {}", bin.display());
            }
            0
        }
        Err(code) => code,
    }
}

fn cmd_run(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let (entry, manifest, dir) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    let (bin, _) = match build_binary(&entry, manifest.as_ref(), &dir, &flags, false) {
        Ok(b) => b,
        Err(code) => return code,
    };
    match Command::new(&bin).args(&flags.passthrough_args).status() {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            eprintln!("无法运行生成的原生二进制 `{}`: {}", bin.display(), e);
            1
        }
    }
}

fn cmd_check(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let (entry, _, _) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    let res = match run_frontend(&entry, flags.mode, flags.sandbox) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };

    if flags.desugar {
        println!("{}", format_program(&res.prog));
    }

    if flags.json_diag {
        println!("{}", render_diagnostics_json(&res.diags, &res.sm));
    } else if res.diags.is_empty() {
        println!("检查通过：0 个错误，0 个警告 ({})", entry.display());
    } else {
        print_diagnostics(&res.diags, &res.sm, false);
    }

    if has_errors(&res.diags) { 1 } else { 0 }
}

fn cmd_fix(args: &[String]) -> i32 {
    let mut flags = parse_flags(args);
    // Default `zk fix` checks in Release strict mode unless user explicitly passed `--dev`
    if !args.iter().any(|a| a == "--dev" || a == "--draft") {
        flags.mode = BuildMode::Release;
    }
    let (entry, _, _) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    let res = match run_frontend(&entry, flags.mode, flags.sandbox) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    match apply_fixes(&res.sm, &res.diags, flags.dry_run) {
        Ok(summaries) if summaries.is_empty() => {
            println!("没有可自动应用的修复补丁。");
            0
        }
        Ok(summaries) => {
            for s in summaries {
                let verb = if flags.dry_run { "将应用" } else { "已自动应用" };
                println!("{} {} 处修复 -> {}:", verb, s.applied_count, s.file);
                for t in s.titles {
                    println!("  - {}", t);
                }
            }
            0
        }
        Err(e) => {
            eprintln!("自动修复失败: {}", e);
            1
        }
    }
}

fn collect_fmt_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|e| format!("无法读取目录 {}: {}", path.display(), e))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if matches!(name.as_str(), "target" | ".git" | ".zk-build" | "node_modules" | "zk_modules") {
                continue;
            }
            if p.is_dir() {
                collect_fmt_files(&p, out)?;
            } else if p.extension().and_then(|e| e.to_str()) == Some("zk") {
                out.push(p);
            }
        }
    }
    Ok(())
}

fn cmd_fmt(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let Some(path) = flags.target_path else {
        eprintln!("用法: zk fmt <文件.zk | 目录> [--check]");
        return 1;
    };
    let mut files = Vec::new();
    if let Err(e) = collect_fmt_files(&path, &mut files) {
        eprintln!("{}", e);
        return 1;
    }
    if files.is_empty() {
        eprintln!("路径 `{}` 下未找到 `.zk` 源文件", path.display());
        return 1;
    }
    files.sort();
    let mut dirty = 0usize;
    for fpath in &files {
        let content = match fs::read_to_string(fpath) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("无法读取 `{}`: {}", fpath.display(), e);
                return 1;
            }
        };
        let mut sm = SourceMap::new();
        let fid = sm.add_file(fpath.clone(), content.clone());
        let (prog, diags) = parser::Parser::parse_source(&content, fid);
        if has_errors(&diags) {
            print_diagnostics(&diags, &sm, false);
            return 1;
        }
        let formatted = format_program(&prog);
        if flags.check_only {
            if formatted != content {
                eprintln!("格式不符合规范（运行 `zk fmt {}` 修复）", fpath.display());
                dirty += 1;
            }
        } else {
            if let Err(e) = fs::write(fpath, &formatted) {
                eprintln!("写入格式化结果失败: {}", e);
                return 1;
            }
            println!("已按 zk 唯一规范格式化: {}", fpath.display());
        }
    }
    if flags.check_only {
        if dirty == 0 {
            println!("格式符合 zk 唯一规范 ({} 个文件): {}", files.len(), path.display());
            0
        } else {
            1
        }
    } else {
        0
    }
}

fn cmd_test(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let (entry, manifest, dir) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    let (bin, _) = match build_binary(&entry, manifest.as_ref(), &dir, &flags, true) {
        Ok(b) => b,
        Err(code) => return code,
    };
    match Command::new(&bin).status() {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            eprintln!("运行测试二进制失败: {}", e);
            1
        }
    }
}

fn cmd_bench(args: &[String]) -> i32 {
    let mut flags = parse_flags(args);
    flags.mode = BuildMode::Release;
    let mut iters: u64 = 1000;
    for i in 0..args.len() {
        if args[i] == "--iters" && i + 1 < args.len() {
            if let Ok(n) = args[i + 1].parse::<u64>() {
                iters = n.max(1);
            }
        }
    }
    let (entry, manifest, dir) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    let (bin, _) = match build_binary_with_bench(&entry, manifest.as_ref(), &dir, &flags, false, Some(iters)) {
        Ok(b) => b,
        Err(code) => return code,
    };
    match Command::new(&bin).status() {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            eprintln!("运行基准测试二进制失败: {}", e);
            1
        }
    }
}

fn project_watch_fingerprint(dir: &Path, entry: &Path) -> u64 {
    let mut acc: u64 = 14695981039346656037;
    let mut stack = vec![dir.to_path_buf()];
    if entry.is_file() {
        if let Ok(m) = fs::metadata(entry) {
            if let Ok(t) = m.modified() {
                if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                    acc = acc.wrapping_mul(1099511628211) ^ d.as_nanos() as u64 ^ m.len();
                }
            }
        }
    }
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            let nm = ent.file_name().to_string_lossy().to_string();
            if matches!(nm.as_str(), ".git" | ".zk-build" | "target" | "node_modules" | "zk_modules") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("zk") | Some("html") | Some("css") | Some("js") | Some("toml")
            ) {
                if let Ok(m) = fs::metadata(&p) {
                    if let Ok(t) = m.modified() {
                        if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                            acc = acc.wrapping_mul(1099511628211) ^ d.as_nanos() as u64 ^ m.len();
                        }
                    }
                }
            }
        }
    }
    acc
}

fn cmd_watch(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let (entry, manifest, dir) = match resolve_entry_file(flags.target_path.as_deref()) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("错误: {}", e);
            return 1;
        }
    };
    println!(
        "zk watch 已启动，正在递归监听 {}（含 .zk / web 前端资源，按 Ctrl+C 退出）...",
        dir.display()
    );
    let mut last_fp: Option<u64> = None;
    let mut running_child: Option<process::Child> = None;
    loop {
        let cur_fp = project_watch_fingerprint(&dir, &entry);
        if Some(cur_fp) != last_fp {
            last_fp = Some(cur_fp);
            if let Some(mut ch) = running_child.take() {
                let _ = ch.kill();
                let _ = ch.wait();
            }
            println!("\n--- [zk watch] 检测到源码/资源变更，热编译并启动 ---");
            if let Ok((bin, _)) = build_binary(&entry, manifest.as_ref(), &dir, &flags, false) {
                match Command::new(&bin).args(&flags.passthrough_args).spawn() {
                    Ok(child) => running_child = Some(child),
                    Err(e) => eprintln!("启动进程失败: {}", e),
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
}

fn cmd_init(args: &[String]) -> i32 {
    let mut name: Option<String> = None;
    let mut template = "basic".to_string();
    let mut i = 0;
    while i < args.len() {
        if (args[i] == "--template" || args[i] == "-t") && i + 1 < args.len() {
            template = args[i + 1].clone();
            i += 2;
            continue;
        }
        if !args[i].starts_with('-') && name.is_none() {
            name = Some(args[i].clone());
        }
        i += 1;
    }
    let proj_name = name.clone().unwrap_or_else(|| "my_zk_app".into());
    let dir = if let Some(n) = name {
        PathBuf::from(n)
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    };
    let res = if template == "web" {
        pkg::init_web_project(&dir, &proj_name)
    } else {
        init_project(&dir, &proj_name)
    };
    match res {
        Ok(()) => {
            println!("已初始化 zk ({}) 项目 `{}` -> {}", template, proj_name, dir.display());
            0
        }
        Err(e) => {
            eprintln!("初始化失败: {}", e);
            1
        }
    }
}

fn cmd_add(args: &[String]) -> i32 {
    if args.is_empty() {
        eprintln!("用法: zk add <包名> [--path <本地路径>]");
        return 1;
    }
    let pkg_name = &args[0];
    let mut spec = "0.1.0".to_string();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--path" && i + 1 < args.len() {
            spec = format!("path:{}", args[i + 1]);
            i += 2;
            continue;
        }
        i += 1;
    }
    let dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match add_dependency(&dir, pkg_name, &spec) {
        Ok(()) => {
            println!("已添加并安装依赖 `{}` ({})", pkg_name, spec);
            0
        }
        Err(e) => {
            eprintln!("添加依赖失败: {}", e);
            1
        }
    }
}

fn cmd_install() -> i32 {
    let dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match install_dependencies(&dir) {
        Ok(list) => {
            println!("已安装 {} 个依赖并更新 zk.lock:", list.len());
            for item in list {
                println!("  - {}", item);
            }
            0
        }
        Err(e) => {
            eprintln!("安装依赖失败: {}", e);
            1
        }
    }
}

fn cmd_pkg(args: &[String]) -> i32 {
    let dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let sub = args.first().map(|s| s.as_str()).unwrap_or("list");
    if sub == "list" {
        match ZkManifest::load(&dir) {
            Some(m) => {
                println!("项目: {} v{}", m.name, m.version);
                if m.dependencies.is_empty() {
                    println!("依赖: (无)");
                } else {
                    for (k, v) in m.dependencies {
                        println!("  - {} = {}", k, v);
                    }
                }
                0
            }
            None => {
                eprintln!("当前目录未找到 zk.toml");
                1
            }
        }
    } else {
        eprintln!("未知子命令 `zk pkg {}`", sub);
        1
    }
}

fn cmd_map(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let target = flags.target_path.unwrap_or_else(|| PathBuf::from("."));
    match ai_tools::generate_ai_map(&target, flags.json_diag) {
        Ok(s) => {
            println!("{}", s);
            0
        }
        Err(e) => {
            eprintln!("生成语义索引失败: {}", e);
            1
        }
    }
}

fn cmd_doc(args: &[String]) -> i32 {
    let as_json = args.iter().any(|a| a == "--json");
    let query = args.iter().find(|a| !a.starts_with('-')).map(|s| s.as_str());
    println!("{}", ai_tools::query_docs(query, as_json));
    0
}

fn cmd_audit(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let target = flags.target_path.unwrap_or_else(|| PathBuf::from("."));
    match ai_tools::audit_project(&target, flags.json_diag) {
        Ok(s) => {
            println!("{}", s);
            0
        }
        Err(e) => {
            eprintln!("审计失败: {}", e);
            1
        }
    }
}

fn cmd_dts(args: &[String]) -> i32 {
    let flags = parse_flags(args);
    let Some(path) = flags.target_path else {
        eprintln!("用法: zk dts <声明文件.d.ts> [-o <输出.zk>]");
        return 1;
    };
    let content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("无法读取 `{}`: {}", path.display(), e);
            return 1;
        }
    };
    let mod_spec = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("js_mod")
        .trim_end_matches(".d");
    let generated = dts::generate_zk_bindings_from_dts(&content, mod_spec);
    if let Some(out) = flags.out_path {
        if let Err(e) = fs::write(&out, &generated) {
            eprintln!("无法写入 `{}`: {}", out.display(), e);
            return 1;
        }
        println!("已生成强类型 zk 绑定 -> {}", out.display());
    } else {
        print!("{}", generated);
    }
    0
}
