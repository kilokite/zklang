use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::types::BuildMode;

#[derive(Debug, Clone)]
pub enum CCompilerKind {
    Msvc {
        cl_exe: PathBuf,
        vcvars64: PathBuf,
    },
    ZigCc(PathBuf),
    Clang(PathBuf),
    Gcc(PathBuf),
}

impl CCompilerKind {
    pub fn display_name(&self) -> String {
        match self {
            CCompilerKind::Msvc { cl_exe, .. } => format!("MSVC cl.exe ({})", cl_exe.display()),
            CCompilerKind::ZigCc(p) => format!("zig cc ({})", p.display()),
            CCompilerKind::Clang(p) => format!("clang ({})", p.display()),
            CCompilerKind::Gcc(p) => format!("gcc ({})", p.display()),
        }
    }
}

/// Zero-config C11 compiler discovery supporting MSVC (via vswhere), zig cc, clang, and gcc.
pub fn discover_c_compiler(target: Option<&str>) -> Result<CCompilerKind, String> {
    // If cross-compiling with `--target`, prefer `zig cc`
    if target.is_some() {
        if let Some(z) = which("zig") {
            return Ok(CCompilerKind::ZigCc(z));
        }
    }

    // On Windows, prefer MSVC x64 (produces true 64-bit zero-dependency static `/MT` `.exe`)!
    #[cfg(target_os = "windows")]
    {
        if let Some(msvc) = find_msvc_x64() {
            return Ok(msvc);
        }
    }

    if let Some(z) = which("zig") {
        return Ok(CCompilerKind::ZigCc(z));
    }
    if let Some(c) = which("clang") {
        return Ok(CCompilerKind::Clang(c));
    }
    if let Some(g) = which("gcc") {
        return Ok(CCompilerKind::Gcc(g));
    }

    Err("未找到可用的 C11 编译器（已探测 MSVC Build Tools、zig、clang、gcc）。请安装其中任意一个。".into())
}

#[cfg(target_os = "windows")]
fn find_msvc_x64() -> Option<CCompilerKind> {
    let vswhere = PathBuf::from(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    let mut roots: Vec<PathBuf> = Vec::new();
    if vswhere.exists() {
        if let Ok(out) = Command::new(&vswhere)
            .args(["-all", "-products", "*", "-property", "installationPath"])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout);
                for line in s.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        roots.push(PathBuf::from(trimmed));
                    }
                }
            }
        }
    }
    // Also probe common fallback directories
    for fallback in [
        r"D:\DevTools\VS2022BuildTools",
        r"C:\Program Files\Microsoft Visual Studio\2022\BuildTools",
        r"C:\Program Files\Microsoft Visual Studio\2022\Community",
    ] {
        let p = PathBuf::from(fallback);
        if p.exists() && !roots.contains(&p) {
            roots.push(p);
        }
    }

    for root in roots {
        let vcvars = root.join(r"VC\Auxiliary\Build\vcvars64.bat");
        let msvc_dir = root.join(r"VC\Tools\MSVC");
        if vcvars.exists() && msvc_dir.exists() {
            if let Ok(entries) = fs::read_dir(&msvc_dir) {
                let mut versions: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|p| p.is_dir())
                    .collect();
                versions.sort();
                versions.reverse();
                for ver in versions {
                    let cl = ver.join(r"bin\Hostx64\x64\cl.exe");
                    if cl.exists() {
                        return Some(CCompilerKind::Msvc {
                            cl_exe: cl,
                            vcvars64: vcvars,
                        });
                    }
                }
            }
        }
    }
    None
}

fn which(exe: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let candidate = if ext.is_empty() {
                dir.join(exe)
            } else {
                dir.join(format!("{}.{}", exe, ext))
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub struct CompileOptions<'a> {
    pub c_file: &'a Path,
    pub out_bin: &'a Path,
    pub mode: BuildMode,
    pub target: Option<&'a str>,
    pub include_dirs: &'a [PathBuf],
    pub extra_c_files: &'a [PathBuf],
}

/// Compiles generated C11 into a single zero-dependency static native executable.
/// Strictly shields users from raw C compiler output by wrapping any unexpected internal failure cleanly.
pub fn compile_c_to_native(opts: &CompileOptions) -> Result<String, String> {
    let cc = discover_c_compiler(opts.target)?;
    if let Some(parent) = opts.out_bin.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }

    match &cc {
        CCompilerKind::Msvc { vcvars64, .. } => {
            let opt_flag = if opts.mode == BuildMode::Release {
                "/O2"
            } else {
                "/Od"
            };
            let obj_dir = opts
                .c_file
                .parent()
                .unwrap_or_else(|| Path::new("."));
            let win_path = |p: &Path| p.to_string_lossy().replace('/', "\\");
            let mut inc_flags = String::new();
            for d in opts.include_dirs {
                inc_flags.push_str(&format!(" /I\"{}\"", win_path(d)));
            }
            let mut extra_srcs = String::new();
            for s in opts.extra_c_files {
                extra_srcs.push_str(&format!(" \"{}\"", win_path(s)));
            }
            let pid = std::process::id();
            let stem = opts
                .out_bin
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("zk_out");
            let batch_path = obj_dir.join(format!("_zk_msvc_{}_{}.cmd", stem, pid));
            let obj_path = obj_dir.join(format!("{}_{}.obj", stem, pid));
            let script = format!(
                "@echo off\r\ncall \"{}\" >nul 2>&1\r\ncl /nologo /std:c11 /utf-8 /MT {} /W1 /Fo:\"{}\" /Fe:\"{}\"{} \"{}\"{} ws2_32.lib bcrypt.lib\r\n",
                win_path(vcvars64),
                opt_flag,
                win_path(&obj_path),
                win_path(opts.out_bin),
                inc_flags,
                win_path(opts.c_file),
                extra_srcs
            );
            fs::write(&batch_path, &script)
                .map_err(|e| format!("无法写入构建脚本: {}", e))?;

            let output = Command::new("cmd")
                .args(["/C", &win_path(&batch_path)])
                .output()
                .map_err(|e| format!("无法调用 MSVC 编译器: {}", e))?;

            let _ = fs::remove_file(&batch_path);
            let _ = fs::remove_file(&obj_path);

            if !output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "内部原生后端编译失败（请联系或检查 C FFI 签名，详情已隔离）：\n{}\n{}",
                    stdout.trim(),
                    stderr.trim()
                ));
            }
            Ok(cc.display_name())
        }
        CCompilerKind::ZigCc(zig) => {
            let mut cmd = Command::new(zig);
            cmd.arg("cc").arg("-std=c11");
            if opts.mode == BuildMode::Release {
                cmd.arg("-O2");
            }
            if let Some(t) = opts.target {
                cmd.arg("-target").arg(t);
            }
            for d in opts.include_dirs {
                cmd.arg(format!("-I{}", d.display()));
            }
            cmd.arg(opts.c_file);
            for s in opts.extra_c_files {
                cmd.arg(s);
            }
            cmd.arg("-o").arg(opts.out_bin);
            if cfg!(windows) && opts.target.map(|t| t.contains("windows")).unwrap_or(true) {
                cmd.args(["-lws2_32", "-lbcrypt"]);
            } else {
                cmd.args(["-lm", "-lpthread"]);
            }
            run_cc_cmd(cmd, cc.display_name())
        }
        CCompilerKind::Clang(bin) | CCompilerKind::Gcc(bin) => {
            let mut cmd = Command::new(bin);
            cmd.arg("-std=c11");
            if opts.mode == BuildMode::Release {
                cmd.arg("-O2");
            }
            for d in opts.include_dirs {
                cmd.arg(format!("-I{}", d.display()));
            }
            cmd.arg(opts.c_file);
            for s in opts.extra_c_files {
                cmd.arg(s);
            }
            cmd.arg("-o").arg(opts.out_bin);
            if cfg!(windows) {
                cmd.args(["-static", "-lws2_32", "-lbcrypt"]);
            } else {
                cmd.args(["-lm", "-lpthread"]);
            }
            run_cc_cmd(cmd, cc.display_name())
        }
    }
}

fn run_cc_cmd(mut cmd: Command, name: String) -> Result<String, String> {
    let output = cmd
        .output()
        .map_err(|e| format!("无法启动 C 编译器 {}: {}", name, e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "内部原生后端编译失败（已隔离底层细节）：\n{}\n{}",
            stdout.trim(),
            stderr.trim()
        ));
    }
    Ok(name)
}
