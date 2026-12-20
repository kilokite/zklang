use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn zk_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_zk"))
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn make_temp_dir(label: &str) -> PathBuf {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("zk_inttest_{}_{}_{}", std::process::id(), label, id));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn run_zk(args: &[&str], cwd: &Path) -> Output {
    Command::new(zk_bin())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("failed to execute zk binary")
}

fn stdout_str(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn stderr_str(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

#[test]
fn test_all_10_examples_compile_and_run_native() {
    let root = repo_root();
    let examples = [
        ("examples/01_hello_sugar.zk", "01_hello_sugar OK"),
        ("examples/02_functional_pipes.zk", "02_functional_pipes OK"),
        ("examples/03_structural_union.zk", "03_structural_union OK"),
        ("examples/04_borrow_modes.zk", "04_borrow_modes OK"),
        ("examples/05_comptime_embed.zk", "05_comptime_embed OK"),
        ("examples/06_multicore_async.zk", "06_multicore_async OK"),
        ("examples/07_stdlib_suite.zk", "07_stdlib_suite OK"),
        ("examples/08_http_ws_server.zk", "08_http_ws_server OK"),
        ("examples/09_c_and_js_interop.zk", "09_c_and_js_interop OK"),
        ("examples/10_ai_contracts.zk", "10_ai_contracts OK"),
    ];
    for (file, expected_marker) in examples {
        let out = run_zk(&["run", file], &root);
        assert!(
            out.status.success(),
            "Example {} failed!\nstdout:\n{}\nstderr:\n{}",
            file,
            stdout_str(&out),
            stderr_str(&out)
        );
        let so = stdout_str(&out);
        assert!(
            so.contains(expected_marker),
            "Example {} missing marker `{}` in stdout:\n{}",
            file,
            expected_marker,
            so
        );
    }
}

#[test]
fn test_release_build_loop_fusion_and_fbip_markers() {
    let root = repo_root();
    let tmp = make_temp_dir("release_opt");
    let out_exe = tmp.join(if cfg!(windows) { "pipes.exe" } else { "pipes" });
    let out = run_zk(
        &[
            "build",
            "--release",
            "examples/02_functional_pipes.zk",
            "-o",
            out_exe.to_str().unwrap(),
        ],
        &root,
    );
    assert!(out.status.success(), "release build failed: {}", stderr_str(&out));
    assert!(out_exe.is_file(), "single-file native executable not created");

    // Verify generated C11 contains both Loop Fusion and FBIP markers
    let gen_c = fs::read_to_string(root.join("examples/.zk-build/02_functional_pipes.c"))
        .expect("read generated C");
    assert!(gen_c.contains("零开销惰性循环融合"), "missing Loop Fusion optimization");
    assert!(gen_c.contains("FBIP 原地复用优化"), "missing FBIP in-place reuse optimization");

    // Execute the standalone native binary directly (zero runtime required!)
    let run_out = Command::new(&out_exe).output().expect("run native exe");
    assert!(run_out.status.success());
    assert!(stdout_str(&run_out).contains("02_functional_pipes OK"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_borrow_checker_dual_mode_and_zk_fix_autofix() {
    let tmp = make_temp_dir("borrow_fix");
    let src = r#"fn consume(move xs: i64[]): i64 {
  xs.sum()
}

fn main() {
  const nums = [1, 2, 3]
  const s = consume(nums)
  print(`s=${s}, len=${nums.len}`)
  assertEq(s, 6)
  assertEq(nums.len, 3)
}
"#;
    let file = tmp.join("borrow.zk");
    fs::write(&file, src).unwrap();

    // 1. `--dev` mode auto-clones with warning W0401 and succeeds!
    let dev_out = run_zk(&["run", "--dev", file.to_str().unwrap()], &tmp);
    assert!(dev_out.status.success(), "dev mode should auto-clone: {}", stderr_str(&dev_out));
    assert!(stderr_str(&dev_out).contains("W0401"));
    assert!(stdout_str(&dev_out).contains("s=6, len=3"));

    // 2. `--release` mode strictly rejects with E0401 + machine-applicable JSON fix!
    let rel_chk = run_zk(&["check", "--release", "--diagnostics=json", file.to_str().unwrap()], &tmp);
    assert!(!rel_chk.status.success(), "release mode must reject implicit move-clone");
    let json = stdout_str(&rel_chk);
    assert!(json.contains("\"code\":\"E0401\""), "expected E0401 in JSON: {}", json);
    assert!(json.contains("\"replacement\":\"nums.clone()\""), "expected FixIt in JSON: {}", json);

    // 3. `zk fix` automatically patches the source file!
    let fix_out = run_zk(&["fix", file.to_str().unwrap()], &tmp);
    assert!(fix_out.status.success(), "zk fix failed: {}", stderr_str(&fix_out));
    let fixed_src = fs::read_to_string(&file).unwrap();
    assert!(fixed_src.contains("consume(nums.clone())"), "fixed source was:\n{}", fixed_src);

    // 4. Now `--release` builds & runs cleanly with ZERO warnings!
    let rel_run = run_zk(&["run", "--release", file.to_str().unwrap()], &tmp);
    assert!(rel_run.status.success(), "release after fix failed: {}", stderr_str(&rel_run));
    assert!(stdout_str(&rel_run).contains("s=6, len=3"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_const_immutability_error_and_autofix() {
    let tmp = make_temp_dir("const_fix");
    let file = tmp.join("immut.zk");
    fs::write(
        &file,
        "fn main() {\n  const x = 10\n  x = 20\n  print(x)\n}\n",
    )
    .unwrap();

    let chk = run_zk(&["check", file.to_str().unwrap()], &tmp);
    assert!(!chk.status.success());
    assert!(stderr_str(&chk).contains("E0402"));

    let fix = run_zk(&["fix", file.to_str().unwrap()], &tmp);
    assert!(fix.status.success());
    let patched = fs::read_to_string(&file).unwrap();
    assert!(patched.contains("let x = 10"), "patched:\n{}", patched);

    let run = run_zk(&["run", file.to_str().unwrap()], &tmp);
    assert!(run.status.success());
    assert!(stdout_str(&run).contains("20"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_data_race_rejected_at_compile_time() {
    let tmp = make_temp_dir("data_race");
    let file = tmp.join("race.zk");
    fs::write(
        &file,
        r#"fn main() {
  let shared = 0
  const t = spawn {
    shared + 1
  }
  await t
}
"#,
    )
    .unwrap();

    let out = run_zk(&["check", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success(), "data race MUST fail compile-time check");
    assert!(stderr_str(&out).contains("E0501"), "stderr:\n{}", stderr_str(&out));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_par_pipe_data_race_rejected() {
    let tmp = make_temp_dir("par_race");
    let file = tmp.join("par_race.zk");
    fs::write(
        &file,
        r#"fn main() {
  let factor = 2
  const xs = [1, 2, 3]
  const ys = xs ||> (x => x * factor)
  print(ys)
}
"#,
    )
    .unwrap();

    let out = run_zk(&["check", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success(), "parallel pipe capturing mutable let MUST fail");
    assert!(stderr_str(&out).contains("E0501"), "stderr:\n{}", stderr_str(&out));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_strict_typing_forbids_js_coercion_and_enforces_exhaustive_match() {
    let tmp = make_temp_dir("strict_types");

    // 1. `"a" + 1` forbidden
    let f1 = tmp.join("coerce.zk");
    fs::write(&f1, "fn main() {\n  const x = \"a\" + 1\n  print(x)\n}\n").unwrap();
    let o1 = run_zk(&["check", f1.to_str().unwrap()], &tmp);
    assert!(!o1.status.success());
    assert!(stderr_str(&o1).contains("E0306"));

    // 2. Non-exhaustive enum match forbidden
    let f2 = tmp.join("nonexh.zk");
    fs::write(
        &f2,
        "enum Color { Red, Green, Blue }\nfn main() {\n  const c = Color.Red\n  const s = match c {\n    Color.Red => \"r\",\n  }\n  print(s)\n}\n",
    )
    .unwrap();
    let o2 = run_zk(&["check", f2.to_str().unwrap()], &tmp);
    assert!(!o2.status.success());
    assert!(stderr_str(&o2).contains("E0309"));
    assert!(stderr_str(&o2).contains("Green"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_unhandled_result_error_vs_draft_mode() {
    let tmp = make_temp_dir("draft_mode");
    let file = tmp.join("proto.zk");
    fs::write(
        &file,
        "fn mightFail(): i64 ! string { Ok(42) }\nfn main() {\n  mightFail()\n  print(\"draft ok\")\n}\n",
    )
    .unwrap();

    // Strict in dev/release
    let chk = run_zk(&["check", "--dev", file.to_str().unwrap()], &tmp);
    assert!(!chk.status.success());
    assert!(stderr_str(&chk).contains("E0308"));

    // Allowed in `--draft` prototype mode!
    let draft = run_zk(&["run", "--draft", file.to_str().unwrap()], &tmp);
    assert!(draft.status.success(), "draft mode failed: {}", stderr_str(&draft));
    assert!(stdout_str(&draft).contains("draft ok"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_comptime_static_sql_regex_json_and_assert_checks() {
    let tmp = make_temp_dir("comptime_err");

    let f_sql = tmp.join("bad_sql.zk");
    fs::write(&f_sql, "fn main() {\n  const q = sql`FROBNICATE users`\n}\n").unwrap();
    let o_sql = run_zk(&["check", f_sql.to_str().unwrap()], &tmp);
    assert!(!o_sql.status.success());
    assert!(stderr_str(&o_sql).contains("E0602"));

    let f_re = tmp.join("bad_re.zk");
    fs::write(&f_re, "fn main() {\n  const r = re`[abc`\n}\n").unwrap();
    let o_re = run_zk(&["check", f_re.to_str().unwrap()], &tmp);
    assert!(!o_re.status.success());
    assert!(stderr_str(&o_re).contains("E0603"));

    let f_json = tmp.join("bad_json.zk");
    fs::write(&f_json, "fn main() {\n  const j = json`{bad}`\n}\n").unwrap();
    let o_json = run_zk(&["check", f_json.to_str().unwrap()], &tmp);
    assert!(!o_json.status.success());
    assert!(stderr_str(&o_json).contains("E0604"));

    let f_assert = tmp.join("bad_assert.zk");
    fs::write(&f_assert, "comptime { assert(2 + 2 == 5, \"数学崩坏\") }\nfn main() {}\n").unwrap();
    let o_assert = run_zk(&["check", f_assert.to_str().unwrap()], &tmp);
    assert!(!o_assert.status.success());
    assert!(stderr_str(&o_assert).contains("E0606"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_sandbox_capability_isolation() {
    let root = repo_root();

    // Pure code succeeds in `--sandbox=pure`!
    let ok = run_zk(&["run", "--sandbox=pure", "examples/10_ai_contracts.zk"], &root);
    assert!(ok.status.success(), "pure sandbox failed on pure code: {}", stderr_str(&ok));

    // FS/HTTP/SQLite code rejected in `--sandbox=pure` with E0701!
    let blocked = run_zk(&["check", "--sandbox=pure", "examples/07_stdlib_suite.zk"], &root);
    assert!(!blocked.status.success());
    assert!(stderr_str(&blocked).contains("E0701"));

    // Write ops rejected in `--sandbox=readonly` with E0702!
    let ro = run_zk(&["check", "--sandbox=readonly", "examples/07_stdlib_suite.zk"], &root);
    assert!(!ro.status.success());
    assert!(stderr_str(&ro).contains("E0702"));
}

#[test]
fn test_ai_tools_map_doc_desugar_fmt_and_test_runner() {
    let root = repo_root();

    // `zk test`
    let t = run_zk(&["test", "examples/10_ai_contracts.zk"], &root);
    assert!(t.status.success(), "zk test failed: {}", stderr_str(&t));
    assert!(stdout_str(&t).contains("全部 2 项 zk 单元测试通过"));

    // `zk map --ai` and `--json`
    let m1 = run_zk(&["map", "examples/10_ai_contracts.zk", "--ai"], &root);
    assert!(m1.status.success());
    assert!(stdout_str(&m1).contains("@intent"));
    assert!(stdout_str(&m1).contains("requires unitPrice > 0"));

    let m2 = run_zk(&["map", "examples/10_ai_contracts.zk", "--json"], &root);
    assert!(m2.status.success());
    assert!(stdout_str(&m2).contains("\"zk_ai_map\""));

    // `zk doc --json`
    let d = run_zk(&["doc", "crypto", "--json"], &root);
    assert!(d.status.success());
    assert!(stdout_str(&d).contains("crypto.sha256"));

    // `zk fmt` idempotency on temp copy
    let tmp = make_temp_dir("fmt");
    let messy = tmp.join("messy.zk");
    fs::write(&messy, "pure   fn   add(a:i64,b:i64):i64{a+b}\nfn main(){print(add(1,2))}\n").unwrap();
    let f1 = run_zk(&["fmt", messy.to_str().unwrap()], &tmp);
    assert!(f1.status.success());
    let f2 = run_zk(&["fmt", "--check", messy.to_str().unwrap()], &tmp);
    assert!(f2.status.success(), "formatted file should pass --check");
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_dts_generator_produces_valid_typechecked_zk() {
    let root = repo_root();
    let tmp = make_temp_dir("dts");
    let out_zk = tmp.join("bindings.zk");
    let o = run_zk(
        &[
            "dts",
            "examples/sample_lib.d.ts",
            "-o",
            out_zk.to_str().unwrap(),
        ],
        &root,
    );
    assert!(o.status.success(), "zk dts failed: {}", stderr_str(&o));
    let chk = run_zk(&["check", out_zk.to_str().unwrap()], &tmp);
    assert!(chk.status.success(), "generated .zk binding failed typecheck:\n{}", stderr_str(&chk));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_native_package_manager_init_add_and_module_import() {
    let tmp = make_temp_dir("pkg_mgr");

    // Create a local library package `mylib`
    let lib_dir = tmp.join("mylib");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::write(
        lib_dir.join("src/lib.zk"),
        "export pure fn triple(n: i64): i64 => n * 3\n",
    )
    .unwrap();

    // `zk init demo_app`
    let init_o = run_zk(&["init", "demo_app"], &tmp);
    assert!(init_o.status.success(), "zk init failed: {}", stderr_str(&init_o));
    let app_dir = tmp.join("demo_app");
    assert!(app_dir.join("zk.toml").is_file());
    assert!(app_dir.join("zk.lock").is_file());

    // `zk add mylib --path ../mylib`
    let add_o = run_zk(&["add", "mylib", "--path", "../mylib"], &app_dir);
    assert!(add_o.status.success(), "zk add failed: {}", stderr_str(&add_o));
    assert!(app_dir.join("zk_modules/mylib/src/lib.zk").is_file());

    // Use `mylib` inside `demo_app/src/main.zk` and run!
    fs::write(
        app_dir.join("src/main.zk"),
        "import { triple } from \"mylib\"\nfn main() {\n  const v = 14 |> triple\n  assertEq(v, 42)\n  print(`pkg_ok=${v}`)\n}\n",
    )
    .unwrap();

    let run_o = run_zk(&["run", "."], &app_dir);
    assert!(run_o.status.success(), "pkg run failed: {}", stderr_str(&run_o));
    assert!(stdout_str(&run_o).contains("pkg_ok=42"));

    let pkg_ls = run_zk(&["pkg", "list"], &app_dir);
    assert!(pkg_ls.status.success());
    assert!(stdout_str(&pkg_ls).contains("mylib"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_runtime_contract_violation_traps_cleanly() {
    let tmp = make_temp_dir("contract_trap");
    let file = tmp.join("trap.zk");
    fs::write(
        &file,
        r#"pure fn safeDiv(a: i64, b: i64): i64
  requires b != 0
{
  a / b
}
fn main() {
  print(safeDiv(10, 0))
}
"#,
    )
    .unwrap();

    let out = run_zk(&["run", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success(), "contract violation should exit non-zero");
    assert!(
        stderr_str(&out).contains("前置契约 requires 未满足"),
        "expected Chinese contract message, got:\n{}",
        stderr_str(&out)
    );
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_dts_generated_binding_executes_real_js_module() {
    let tmp = make_temp_dir("dts_real_js");
    // Create a real JS module and matching .d.ts declaration
    fs::write(
        tmp.join("greeter.js"),
        "module.exports = { greetUser: (name, n) => `${name}!`.repeat(n) };\n",
    )
    .unwrap();
    let dts_path = tmp.join("greeter.d.ts");
    fs::write(
        &dts_path,
        "export declare function greetUser(name: string, n: number): string;\n",
    )
    .unwrap();

    let bind_zk = tmp.join("greeter_bind.zk");
    let gen = run_zk(
        &["dts", dts_path.to_str().unwrap(), "-o", bind_zk.to_str().unwrap()],
        &tmp,
    );
    assert!(gen.status.success(), "zk dts failed: {}", stderr_str(&gen));

    // Patch require path to `./greeter` (local file) and invoke from a compiled zk program!
    let bind_src = fs::read_to_string(&bind_zk)
        .unwrap()
        .replace("require('greeter')", "require('./greeter.js')");
    fs::write(&bind_zk, bind_src).unwrap();

    let caller = tmp.join("main.zk");
    fs::write(
        &caller,
        r#"import { greetUser } from "./greeter_bind"
fn main(): void ! string {
  const s = greetUser("zk", 3.0)?
  assertEq(s, "zk!zk!zk!")
  print(`dts_js_ok=${s}`)
  Ok(())
}
"#,
    )
    .unwrap();

    let run = run_zk(&["run", caller.to_str().unwrap()], &tmp);
    assert!(
        run.status.success(),
        "real JS interop via dts failed!\nstdout:\n{}\nstderr:\n{}",
        stdout_str(&run),
        stderr_str(&run)
    );
    assert!(stdout_str(&run).contains("dts_js_ok=zk!zk!zk!"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_release_native_performance_benchmark() {
    let tmp = make_temp_dir("perf_bench");
    let file = tmp.join("bench.zk");
    fs::write(
        &file,
        r#"import { time } from "std"

pure fn sumLoop(n: i64): i64 {
  let acc = 0
  for i in 0..n {
    acc += (i * 3) % 97
  }
  acc
}

fn main() {
  const t0 = time.nowMs()
  const ans = sumLoop(10_000_000)
  const dt = time.nowMs() - t0
  assert(ans > 0)
  print(`bench_10m_ans=${ans}, elapsed_ms=${dt}`)
}
"#,
    )
    .unwrap();

    let out_exe = tmp.join(if cfg!(windows) { "bench.exe" } else { "bench" });
    let b = run_zk(
        &["build", "--release", file.to_str().unwrap(), "-o", out_exe.to_str().unwrap()],
        &tmp,
    );
    assert!(b.status.success(), "bench build failed: {}", stderr_str(&b));

    let run = Command::new(&out_exe).output().expect("run bench exe");
    assert!(run.status.success());
    let so = stdout_str(&run);
    assert!(so.contains("bench_10m_ans="), "bench output: {}", so);
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_examples_11_to_14_compile_and_run_native() {
    let root = repo_root();
    let examples = [
        ("examples/11_generics_and_defaults.zk", "11_generics_and_defaults OK"),
        ("examples/12_functional_collections.zk", "12_functional_collections OK"),
        ("examples/13_advanced_stdlib_and_ws.zk", "13_advanced_stdlib_and_ws OK"),
        ("examples/14_zero_glue_c_and_bench.zk", "14_zero_glue_c_and_bench OK"),
    ];
    for (file, marker) in examples {
        let out = run_zk(&["run", file], &root);
        assert!(
            out.status.success(),
            "Example {} failed!\nstdout:\n{}\nstderr:\n{}",
            file,
            stdout_str(&out),
            stderr_str(&out)
        );
        assert!(
            stdout_str(&out).contains(marker),
            "Example {} missing `{}` in stdout:\n{}",
            file,
            marker,
            stdout_str(&out)
        );
    }
}

#[test]
fn test_short_circuit_loop_fusion_in_emitted_c() {
    let root = repo_root();
    let out = run_zk(&["build", "--release", "examples/12_functional_collections.zk"], &root);
    assert!(out.status.success(), "build failed: {}", stderr_str(&out));
    let gen_c = fs::read_to_string(root.join("examples/.zk-build/12_functional_collections.c"))
        .expect("read emitted C");
    let fused_hits = gen_c.matches("零开销惰性循环融合").count();
    assert!(
        fused_hits >= 4,
        "expected >= 4 short-circuit fused pipelines (any/all/find/count), found {}",
        fused_hits
    );
}

#[test]
fn test_named_struct_missing_required_field_rejected() {
    let tmp = make_temp_dir("missing_field");
    let file = tmp.join("miss.zk");
    fs::write(
        &file,
        "struct User { id: i64, name: string, active: bool = true }\nfn main() {\n  const u = User { id: 1 }\n  print(u.id)\n}\n",
    )
    .unwrap();
    let out = run_zk(&["check", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success());
    assert!(stderr_str(&out).contains("E0312"), "stderr:\n{}", stderr_str(&out));
    assert!(stderr_str(&out).contains("name"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_nested_with_invalid_field_rejected() {
    let tmp = make_temp_dir("nested_with");
    let file = tmp.join("nw.zk");
    fs::write(
        &file,
        "type Inner = { x: i64 }\ntype Outer = { inner: Inner }\nfn main() {\n  const o = Outer { inner: Inner { x: 1 } }\n  const o2 = o with { inner.nope: 2 }\n  print(o2.inner.x)\n}\n",
    )
    .unwrap();
    let out = run_zk(&["check", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success());
    assert!(stderr_str(&out).contains("E0304"), "stderr:\n{}", stderr_str(&out));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_borrow_checker_loop_move_dual_mode_and_autofix() {
    let tmp = make_temp_dir("loop_move");
    let file = tmp.join("lmove.zk");
    fs::write(
        &file,
        r#"fn consume(move s: string): i64 => s.len

fn main() {
  const msg = "hello"
  let total = 0
  for i in 0..3 {
    total += consume(msg)
  }
  assertEq(total, 15)
  print(`loop_move_ok=${total}`)
}
"#,
    )
    .unwrap();

    // Dev mode auto-clones with warning W0402 and succeeds
    let dev = run_zk(&["run", "--dev", file.to_str().unwrap()], &tmp);
    assert!(dev.status.success(), "dev mode failed: {}", stderr_str(&dev));
    assert!(stderr_str(&dev).contains("W0402"));
    assert!(stdout_str(&dev).contains("loop_move_ok=15"));

    // Release mode strictly rejects with E0404
    let rel = run_zk(&["check", "--release", file.to_str().unwrap()], &tmp);
    assert!(!rel.status.success());
    assert!(stderr_str(&rel).contains("E0404"));

    // `zk fix` auto-patches `consume(msg)` -> `consume(msg.clone())`
    let fix = run_zk(&["fix", file.to_str().unwrap()], &tmp);
    assert!(fix.status.success());
    let fixed = fs::read_to_string(&file).unwrap();
    assert!(fixed.contains("consume(msg.clone())"), "fixed:\n{}", fixed);

    // Release mode now succeeds cleanly!
    let rel_run = run_zk(&["run", "--release", file.to_str().unwrap()], &tmp);
    assert!(rel_run.status.success(), "release after fix failed: {}", stderr_str(&rel_run));
    assert!(stdout_str(&rel_run).contains("loop_move_ok=15"));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_borrow_checker_aliasing_mutable_borrows_rejected() {
    let tmp = make_temp_dir("mut_alias");
    let file = tmp.join("alias.zk");
    fs::write(
        &file,
        "fn touchBoth(mut a: i64, mut b: i64): i64 => a + b\nfn main() {\n  let x = 10\n  print(touchBoth(x, x))\n}\n",
    )
    .unwrap();
    let out = run_zk(&["check", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success());
    assert!(stderr_str(&out).contains("E0403"), "stderr:\n{}", stderr_str(&out));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_zk_bench_microbenchmark_runner() {
    let root = repo_root();
    let out = run_zk(
        &["bench", "examples/14_zero_glue_c_and_bench.zk", "--iters", "200"],
        &root,
    );
    assert!(out.status.success(), "zk bench failed: {}", stderr_str(&out));
    let so = stdout_str(&out);
    assert!(so.contains("benchCFastFib"), "bench output:\n{}", so);
    assert!(so.contains("benchFusedPipeline"), "bench output:\n{}", so);
    assert!(so.contains("ns/op") && so.contains("ops/s"), "bench output:\n{}", so);
}

#[test]
fn test_zk_repl_interactive_session() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(zk_bin())
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zk repl");

    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "pure fn dbl(x: i64): i64 => x * 2").unwrap();
        writeln!(stdin, "const base = 21").unwrap();
        writeln!(stdin, "base |> dbl").unwrap();
        writeln!(stdin, ":desugar 5 |> dbl").unwrap();
        writeln!(stdin, ":quit").unwrap();
    }

    let out = child.wait_with_output().expect("wait repl");
    assert!(out.status.success());
    let so = stdout_str(&out);
    assert!(so.contains("42"), "repl stdout:\n{}", so);
    assert!(so.contains("dbl(5)"), "repl desugar stdout:\n{}", so);
}

#[test]
fn test_zk_lsp_jsonrpc_full_protocol_flow() {
    use std::io::Write;
    use std::process::Stdio;

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    let doc_text = r#"@intent(\"计算平方\")\npure fn sq(n: i64): i64 => n * n\nfn main() {\n  const x = 1\n  x = 2\n}\n"#;
    let msgs = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_string(),
        format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":{{\"textDocument\":{{\"uri\":\"file:///test.zk\",\"languageId\":\"zk\",\"version\":1,\"text\":\"{}\"}}}}}}",
            doc_text
        ),
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/codeAction","params":{"textDocument":{"uri":"file:///test.zk"},"range":{"start":{"line":4,"character":0},"end":{"line":4,"character":5}},"context":{"diagnostics":[]}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///test.zk"},"position":{"line":1,"character":9}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///test.zk"},"position":{"line":2,"character":0}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":5,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///test.zk"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":6,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///test.zk"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":7,"method":"shutdown","params":null}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#.to_string(),
    ];

    let mut child = Command::new(zk_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zk lsp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        for m in &msgs {
            stdin.write_all(frame(m).as_bytes()).unwrap();
        }
        stdin.flush().unwrap();
    }

    let out = child.wait_with_output().expect("wait lsp");
    assert!(out.status.success(), "lsp exited non-zero: {}", stderr_str(&out));
    let so = stdout_str(&out);
    assert!(so.contains("\"zk-lsp\""), "missing initialize response:\n{}", so);
    assert!(so.contains("\"textDocument/publishDiagnostics\"") && so.contains("E0402"), "missing E0402 diagnostic:\n{}", so);
    assert!(so.contains("\"quickfix\"") && so.contains("\"newText\":\"let\""), "missing quickfix code action:\n{}", so);
    assert!(so.contains("计算平方"), "missing @intent hover info:\n{}", so);
    assert!(so.contains("crypto.uuid"), "missing stdlib completion:\n{}", so);
    assert!(so.contains("\"name\":\"sq\""), "missing documentSymbol:\n{}", so);
}

#[test]
fn test_example_15_traits_impls_loop_and_option_result_methods() {
    let root = repo_root();
    let out = run_zk(&["run", "--release", "examples/15_traits_and_impls.zk"], &root);
    assert!(
        out.status.success(),
        "15_traits_and_impls failed!\nstdout:\n{}\nstderr:\n{}",
        stdout_str(&out),
        stderr_str(&out)
    );
    assert!(stdout_str(&out).contains("15_traits_and_impls OK"));
}

#[test]
fn test_trait_missing_method_and_unsatisfied_bound_errors() {
    let tmp = make_temp_dir("trait_errs");

    // 1. Missing required trait method -> E0313
    let f1 = tmp.join("missing_m.zk");
    fs::write(
        &f1,
        "trait Greeter { fn hi(self): string }\nstruct Cat { name: string }\nimpl Greeter for Cat {}\nfn main() {}\n",
    )
    .unwrap();
    let o1 = run_zk(&["check", f1.to_str().unwrap()], &tmp);
    assert!(!o1.status.success());
    assert!(stderr_str(&o1).contains("E0313"), "stderr:\n{}", stderr_str(&o1));

    // 2. Calling bounded generic with type that does NOT implement trait -> E0314
    let f2 = tmp.join("bad_bound.zk");
    fs::write(
        &f2,
        "trait Printable { fn fmt(self): string }\nstruct Rock { kg: i64 }\nfn show<T: Printable>(x: T): string => x.fmt()\nfn main() {\n  const r = Rock { kg: 5 }\n  print(show(r))\n}\n",
    )
    .unwrap();
    let o2 = run_zk(&["check", f2.to_str().unwrap()], &tmp);
    assert!(!o2.status.success());
    assert!(stderr_str(&o2).contains("E0314"), "stderr:\n{}", stderr_str(&o2));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_wasm32_backend_compiles_and_executes_natively_in_nodejs() {
    let root = repo_root();
    let tmp = make_temp_dir("wasm32");
    let wasm_path = tmp.join("mod16.wasm");
    let wat_path = tmp.join("mod16.wat");

    let build = run_zk(
        &[
            "build",
            "--target",
            "wasm32",
            "--emit-wat",
            "examples/16_wasm_module.zk",
            "-o",
            wasm_path.to_str().unwrap(),
        ],
        &root,
    );
    assert!(
        build.status.success(),
        "wasm32 build failed!\nstdout:\n{}\nstderr:\n{}",
        stdout_str(&build),
        stderr_str(&build)
    );
    assert!(wasm_path.is_file(), ".wasm binary not emitted");
    assert!(wat_path.is_file(), ".wat text not emitted");

    // Verify WASM magic header `\0asm\x01\0\0\0`
    let bytes = fs::read(&wasm_path).unwrap();
    assert_eq!(&bytes[0..8], &[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]);

    // Execute the compiled .wasm binary LIVE inside Node.js WebAssembly engine!
    let js_script = format!(
        r#"
        const fs = require('fs');
        const bytes = fs.readFileSync({});
        WebAssembly.instantiate(bytes).then(({{ instance }}) => {{
          const e = instance.exports;
          const fib10 = Number(e.fib(10n));
          const sum10 = Number(e.sumWithOffset(10n));
          const fact6 = Number(e.fact(6n));
          const p3 = e.poly(3.0);
          if (fib10 !== 55) throw new Error('fib(10)=' + fib10);
          if (sum10 !== 155) throw new Error('sumWithOffset(10)=' + sum10);
          if (fact6 !== 720) throw new Error('fact(6)=' + fact6);
          if (Math.abs(p3 - 28.0) > 1e-9) throw new Error('poly(3)=' + p3);
          console.log(`wasm_ok: fib=${{fib10}}, sum=${{sum10}}, fact=${{fact6}}, poly=${{p3}}`);
        }}).catch(err => {{ console.error(err); process.exit(1); }});
        "#,
        serde_escape_path(&wasm_path)
    );
    let node_out = Command::new("node")
        .args(["-e", &js_script])
        .output()
        .expect("run node WebAssembly test");
    assert!(
        node_out.status.success(),
        "Node.js WebAssembly execution failed!\nstdout:\n{}\nstderr:\n{}",
        stdout_str(&node_out),
        stderr_str(&node_out)
    );
    assert!(stdout_str(&node_out).contains("wasm_ok: fib=55, sum=155, fact=720, poly=28"));
    let _ = fs::remove_dir_all(&tmp);
}


fn serde_escape_path(p: &Path) -> String {
    format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\"))
}

#[test]
fn test_source_mapped_zk_stack_trace_hides_c_internals() {
    let tmp = make_temp_dir("zk_trace");
    let file = tmp.join("trace_demo.zk");
    fs::write(
        &file,
        r#"fn innerBoom(x: i64): i64
  requires x > 0
{
  x * 2
}

fn middleStep(v: i64): i64 {
  innerBoom(v)
}

fn main() {
  print(middleStep(-3))
}
"#,
    )
    .unwrap();

    let out = run_zk(&["run", file.to_str().unwrap()], &tmp);
    assert!(!out.status.success());
    let se = stderr_str(&out);
    assert!(se.contains("前置契约 requires 未满足"), "stderr:\n{}", se);
    assert!(se.contains("trace_demo.zk:2"), "missing exact .zk line:\n{}", se);
    assert!(se.contains("调用栈 (Stack Trace):"), "missing stack trace header:\n{}", se);
    assert!(se.contains("at innerBoom (trace_demo.zk:1)"), "missing innerBoom frame:\n{}", se);
    assert!(se.contains("at middleStep (trace_demo.zk:7)"), "missing middleStep frame:\n{}", se);
    assert!(se.contains("at main (trace_demo.zk:11)"), "missing main frame:\n{}", se);
    assert!(!se.contains(".c:"), "MUST NOT leak generated .c filenames in trace:\n{}", se);
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_zk_audit_human_and_json_report() {
    let root = repo_root();

    // High-scoring file with @intent, pure fn, requires/ensures, and tests
    let out1 = run_zk(&["audit", "examples/17_stacktrace_and_audit.zk"], &root);
    assert!(out1.status.success(), "zk audit failed: {}", stderr_str(&out1));
    assert!(stdout_str(&out1).contains("综合评分"));

    let out2 = run_zk(&["audit", "examples/17_stacktrace_and_audit.zk", "--json"], &root);
    assert!(out2.status.success());
    let j = stdout_str(&out2);
    assert!(j.contains("\"score\":") && j.contains("\"intent_coverage_pct\":") && j.contains("\"tests\":1"), "json:\n{}", j);

    // Run 17 itself + tests
    let run17 = run_zk(&["run", "examples/17_stacktrace_and_audit.zk"], &root);
    assert!(run17.status.success());
    let test17 = run_zk(&["test", "examples/17_stacktrace_and_audit.zk"], &root);
    assert!(test17.status.success());
}

#[test]
fn test_zk_audit_on_entire_examples_directory() {
    let root = repo_root();
    let out = run_zk(&["audit", "examples", "--json"], &root);
    assert!(out.status.success(), "zk audit examples failed: {}", stderr_str(&out));
    let j = stdout_str(&out);
    assert!(j.contains("\"traits\":2"), "expected trait count in repo audit:\n{}", j);
    assert!(j.contains("\"impls\":4"), "expected impl count in repo audit:\n{}", j);
}

#[test]
fn test_lsp_reports_trait_and_impl_symbols() {
    use std::io::Write;
    use std::process::Stdio;

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    let doc = r#"trait Named { fn name(self): string }\nstruct Box { n: string }\nimpl Named for Box { fn name(self): string => self.n }\n"#;
    let msgs = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#.to_string(),
        format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":{{\"textDocument\":{{\"uri\":\"file:///tr.zk\",\"languageId\":\"zk\",\"version\":1,\"text\":\"{}\"}}}}}}",
            doc
        ),
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///tr.zk"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"shutdown","params":null}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#.to_string(),
    ];

    let mut child = Command::new(zk_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        for m in &msgs {
            stdin.write_all(frame(m).as_bytes()).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let so = stdout_str(&out);
    assert!(so.contains("\"name\":\"Named\""), "stdout:\n{}", so);
    assert!(so.contains("\"name\":\"impl Named for Box\""), "stdout:\n{}", so);
}

#[test]
fn test_zk_blog_release_check_unit_tests_and_fullstack_self_test() {
    let root = repo_root();

    // 1. Strict --release type & borrow check (0 errors, 0 warnings)
    let chk = run_zk(&["check", "--release", "examples/zk_blog"], &root);
    assert!(chk.status.success(), "zk_blog check failed:\n{}", stderr_str(&chk));
    assert!(stdout_str(&chk).contains("0 个错误，0 个警告"), "stdout:\n{}", stdout_str(&chk));

    // 2. Built-in unit tests
    let ut = run_zk(&["test", "examples/zk_blog"], &root);
    assert!(ut.status.success(), "zk_blog unit tests failed:\n{}", stderr_str(&ut));
    assert!(stdout_str(&ut).contains("全部 3 项 zk 单元测试通过"), "stdout:\n{}", stdout_str(&ut));

    // 3. Full-stack end-to-end self-test (build into isolated temp exe so a live running blog server is never disturbed)
    let tmp = make_temp_dir("zk_blog_st");
    let st_bin = tmp.join(if cfg!(windows) { "zk_blog_st.exe" } else { "zk_blog_st" });
    let bld = run_zk(
        &["build", "--release", "examples/zk_blog", "-o", st_bin.to_str().unwrap()],
        &root,
    );
    assert!(bld.status.success(), "zk_blog build failed:\n{}", stderr_str(&bld));
    let st = Command::new(&st_bin)
        .arg("--self-test")
        .current_dir(&root)
        .output()
        .expect("run zk_blog_st --self-test");
    assert!(st.status.success(), "zk_blog self-test failed:\n{}", stderr_str(&st));
    assert!(stdout_str(&st).contains("zk_blog 全栈端到端自检全部通过"), "stdout:\n{}", stdout_str(&st));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_zk_blog_audit_and_ai_map() {
    let root = repo_root();
    let aud = run_zk(&["audit", "examples/zk_blog", "--json"], &root);
    assert!(aud.status.success(), "audit failed:\n{}", stderr_str(&aud));
    let aj = stdout_str(&aud);
    assert!(aj.contains("\"files\":6"), "json:\n{}", aj);
    assert!(aj.contains("\"intent_coverage_pct\":100.0"), "json:\n{}", aj);
    assert!(aj.contains("\"implicit_clone_hotspots\":0"), "json:\n{}", aj);

    let map = run_zk(&["map", "examples/zk_blog", "--ai"], &root);
    assert!(map.status.success());
    let ms = stdout_str(&map);
    assert!(ms.contains("registerPublicRoutes") && ms.contains("registerAdminRoutes"), "map:\n{}", ms);
}

#[test]
fn test_v04_sqlite_multicolumn_update_where_parens_and_persistence() {
    let tmp = std::env::temp_dir().join(format!("zk_sql_v04_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let db_path = tmp.join("blog_test.db");
    let src_file = tmp.join("sql_v04.zk");
    let code = format!(
        r#"import {{ sqlite, json }} from "std"

fn main(): void ! string {{
  const path = "{db}"
  const db = sqlite.open(path)?
  db.exec(sql`CREATE TABLE IF NOT EXISTS items (id INTEGER, title TEXT, body TEXT, status TEXT, pinned INTEGER, views INTEGER)`)?
  const bodyMd = "  leading spaces\nline2\n\nline4"
  db.exec(sql`INSERT INTO items (id, title, body, status, pinned, views) VALUES (1, "Alpha", ${{bodyMd}}, "published", 0, 10)`)?
  db.exec(sql`INSERT INTO items (id, title, body, status, pinned, views) VALUES (2, "Beta ZK", "plain", "published", 1, 5)`)?
  db.exec(sql`INSERT INTO items (id, title, body, status, pinned, views) VALUES (3, "Gamma", "draft", "draft", 0, 1)`)?

  // Multi-column UPDATE + arithmetic increment
  db.exec(sql`UPDATE items SET title = "Alpha Updated", views = views + 5 WHERE id = 1`)?

  // Parenthesized WHERE with AND + OR + LIKE (verifies ? binding order!)
  const hit = db.query(sql`SELECT * FROM items WHERE status = "published" AND (title LIKE "%Updated%" OR title LIKE "%ZK%") ORDER BY pinned DESC, id DESC LIMIT 1 OFFSET 0`)?
  const arr = json.parse(hit)?
  assertEq(arr.len(), 1)
  assertEq(arr.at(0).getInt("id"), 2)

  const maxRow = db.queryOne(sql`SELECT MAX(id) FROM items`)?
  assertEq(json.parse(maxRow)?.getInt("max"), 3)
  db.close()

  // Reload from disk and verify exact leading-space Markdown preservation + updated values
  const db2 = sqlite.open(path)?
  const r1 = db2.queryOne(sql`SELECT * FROM items WHERE id = 1`)?
  const o1 = json.parse(r1)?
  assertEq(o1.getStr("title"), "Alpha Updated")
  assertEq(o1.getInt("views"), 15)
  assertEq(o1.getStr("body"), bodyMd)
  print("SQL_V04_OK")
  Ok(())
}}
"#,
        db = db_path.to_string_lossy().replace('\\', "/")
    );
    // Note: replace `json.parse(maxRow)?.getInt` with two-step binding to avoid `?.` optional chaining token
    let code = code.replace(
        "assertEq(json.parse(maxRow)?.getInt(\"max\"), 3)",
        "const mxObj = json.parse(maxRow)?\n  assertEq(mxObj.getInt(\"max\"), 3)",
    );
    fs::write(&src_file, code).unwrap();

    let out = run_zk(&["run", "--release", src_file.to_str().unwrap()], &tmp);
    assert!(out.status.success(), "stderr:\n{}", stderr_str(&out));
    assert!(stdout_str(&out).contains("SQL_V04_OK"), "stdout:\n{}", stdout_str(&out));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_v04_http_rest_methods_query_decode_and_large_embedded_blob() {
    let tmp = std::env::temp_dir().join(format!("zk_http_v04_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    // Create a 24 KB asset (exceeds MSVC 16 KB C2026 literal limit!)
    let mut big_html = String::from("<!DOCTYPE html><html><body><h1>BIG_BLOB_START</h1>");
    for i in 0..400 {
        big_html.push_str(&format!("<p>第 {} 段嵌入式大文件静态资源校验内容 — zk single-file binary</p>\n", i));
    }
    big_html.push_str("<footer>BIG_BLOB_END</footer></body></html>");
    fs::write(tmp.join("big.html"), &big_html).unwrap();

    let src_file = tmp.join("http_v04.zk");
    let code = r#"import { http, json, time } from "std"

comptime const BIG_PAGE = embed("big.html")

fn main(): void ! string {
  const app = http.server(false)
  app.get("/big", (req) => http.html(BIG_PAGE, 200).withHeader("X-Engine", "zk-0.4"))
  app.put("/items/:id", (req) => {
    const id = req.param("id")
    const q = req.queryParam("q")
    const auth = req.header("authorization")
    http.json(`{"id":${json.escape(id)},"q":${json.escape(q)},"auth":${json.escape(auth)},"body":${req.body}}`, 200)
  })
  app.delete("/items/:id", (req) => http.json(`{"deleted":${json.escape(req.param("id"))}}`, 200))
  app.get("/xml", (req) => http.response("<ok/>", 200, "application/xml"))

  app.startBackground(0)?
  const base = `http://127.0.0.1:${app.port()}`

  const rBig = http.get(`${base}/big`)?
  assertEq(rBig.status, 200)
  assert(rBig.body.len() > 20000)
  assert(rBig.body.contains("BIG_BLOB_START"))
  assert(rBig.body.contains("BIG_BLOB_END"))

  const rPut = http.request("PUT", `${base}/items/42?q=%E4%B8%AD%E6%96%87+zk`, "{\"v\":99}", "Bearer tok123")?
  assertEq(rPut.status, 200)
  const pj = json.parse(rPut.body)?
  assertEq(pj.getStr("id"), "42")
  assertEq(pj.getStr("q"), "中文 zk")
  assertEq(pj.getStr("auth"), "Bearer tok123")

  const rDel = http.delete(`${base}/items/42`)?
  assertEq(rDel.status, 200)
  assert(rDel.body.contains("\"deleted\":\"42\""))

  const arrJson = json.stringify([10, 20, 30])
  assertEq(arrJson, "[10,20,30]")
  assert(time.nowIso().len() >= 19)

  app.stop()?
  print("HTTP_V04_OK")
  Ok(())
}
"#;
    fs::write(&src_file, code).unwrap();

    let out = run_zk(&["run", "--release", src_file.to_str().unwrap()], &tmp);
    assert!(out.status.success(), "stderr:\n{}", stderr_str(&out));
    assert!(stdout_str(&out).contains("HTTP_V04_OK"), "stdout:\n{}", stdout_str(&out));
    let _ = fs::remove_dir_all(&tmp);
}


#[test]
fn test_v04_cli_init_web_template_and_recursive_fmt() {
    let tmp = std::env::temp_dir().join(format!("zk_cli_v04_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    // 1. Scaffold a full-stack web project via `zk init my_web --template web`
    let init_out = run_zk(&["init", "my_web", "--template", "web"], &tmp);
    assert!(init_out.status.success(), "zk init --template web failed:\n{}", stderr_str(&init_out));
    let web_dir = tmp.join("my_web");
    assert!(web_dir.join("zk.toml").exists());
    assert!(web_dir.join("web/index.html").exists());
    assert!(web_dir.join("src/main.zk").exists());

    // 2. Run the generated web template's unit test
    let t_out = run_zk(&["test", web_dir.to_str().unwrap()], &tmp);
    assert!(t_out.status.success(), "web template test failed:\n{}", stderr_str(&t_out));

    // 3. Test recursive directory formatting (`zk fmt <dir>` then `zk fmt <dir> --check`)
    let fmt1 = run_zk(&["fmt", web_dir.to_str().unwrap()], &tmp);
    assert!(fmt1.status.success(), "zk fmt dir failed:\n{}", stderr_str(&fmt1));
    let fmt2 = run_zk(&["fmt", web_dir.to_str().unwrap(), "--check"], &tmp);
    assert!(fmt2.status.success(), "zk fmt dir --check failed:\n{}", stderr_str(&fmt2));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_lsp_multifile_zk_blog_zero_false_errors_hover_and_definition() {
    use std::io::Write;
    use std::process::Stdio;

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
    }

    fn json_escape_str(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    let root = repo_root();
    let blog_files = [
        "examples/zk_blog/src/models.zk",
        "examples/zk_blog/src/auth.zk",
        "examples/zk_blog/src/db.zk",
        "examples/zk_blog/src/routes_public.zk",
        "examples/zk_blog/src/routes_admin.zk",
        "examples/zk_blog/src/main.zk",
    ];

    let mut msgs = vec![
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_string(),
    ];

    let mut main_uri = String::new();
    let mut main_text = String::new();
    for rel in &blog_files {
        let full = root.join(rel);
        let text = fs::read_to_string(&full).expect("read blog file");
        // Simulate real VS Code Windows URI with lowercase `%3a`
        let uri = format!(
            "file:///{}",
            full.to_string_lossy().replace('\\', "/").replacen(':', "%3a", 1)
        );
        if rel.ends_with("main.zk") {
            main_uri = uri.clone();
            main_text = text.clone();
        }
        msgs.push(format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":{{\"textDocument\":{{\"uri\":{},\"languageId\":\"zk\",\"version\":1,\"text\":{}}}}}}}",
            json_escape_str(&uri),
            json_escape_str(&text)
        ));
    }

    // Locate `initBlogDatabase(db)` in main.zk for cross-file Hover & Go-to-Definition
    let init_line = main_text
        .lines()
        .position(|l| l.contains("initBlogDatabase(db)"))
        .expect("initBlogDatabase call line");
    let init_col = main_text
        .lines()
        .nth(init_line)
        .unwrap()
        .find("initBlogDatabase")
        .unwrap()
        + 2;

    msgs.push(format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"textDocument/hover\",\"params\":{{\"textDocument\":{{\"uri\":{}}},\"position\":{{\"line\":{},\"character\":{}}}}}}}",
        json_escape_str(&main_uri),
        init_line,
        init_col
    ));
    msgs.push(format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"textDocument/definition\",\"params\":{{\"textDocument\":{{\"uri\":{}}},\"position\":{{\"line\":{},\"character\":{}}}}}}}",
        json_escape_str(&main_uri),
        init_line,
        init_col
    ));

    // Also test didChange containing literal `"method"` & `"text"` inside `.zk` source
    let modified = format!("{}\n// \"method\": \"fake\", \"text\": \"inside_code\"\n", main_text);
    msgs.push(format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didChange\",\"params\":{{\"textDocument\":{{\"uri\":{},\"version\":2}},\"contentChanges\":[{{\"text\":{}}}]}}}}",
        json_escape_str(&main_uri),
        json_escape_str(&modified)
    ));
    msgs.push(format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didClose\",\"params\":{{\"textDocument\":{{\"uri\":{}}}}}}}",
        json_escape_str(&main_uri)
    ));
    msgs.push(r#"{"jsonrpc":"2.0","id":20,"method":"shutdown","params":null}"#.to_string());
    msgs.push(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#.to_string());

    let mut child = Command::new(zk_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn zk lsp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        for m in &msgs {
            stdin.write_all(frame(m).as_bytes()).unwrap();
        }
        stdin.flush().unwrap();
    }

    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "lsp exited non-zero: {}", stderr_str(&out));
    let so = stdout_str(&out);

    // Must have ZERO diagnostics on every single zk_blog file!
    assert!(!so.contains("\"severity\":1"), "Expected 0 LSP errors across all zk_blog files, got:\n{}", so);
    assert!(!so.contains("E0305") && !so.contains("E0605"), "False positive errors leaked:\n{}", so);
    // Cross-file hover shows initBlogDatabase signature & origin `db.zk`
    assert!(so.contains("fn initBlogDatabase") && so.contains("db.zk"), "Missing cross-file hover:\n{}", so);
    // Cross-file go-to-definition resolves to db.zk URI
    assert!(so.contains("\"id\":11") && so.contains("db.zk\""), "Missing cross-file definition:\n{}", so);
}





