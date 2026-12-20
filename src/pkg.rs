use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{ImportKind, Item, Program};
use crate::diagnostic::Diagnostic;
use crate::parser::Parser;
use crate::span::SourceMap;

#[derive(Debug, Clone, Default)]
pub struct ZkManifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub dependencies: BTreeMap<String, String>,
    pub c_sources: Vec<String>,
    pub c_includes: Vec<String>,
}

impl ZkManifest {
    pub fn load(dir: &Path) -> Option<Self> {
        let p = dir.join("zk.toml");
        let text = fs::read_to_string(&p).ok()?;
        Some(Self::parse(&text))
    }

    pub fn parse(text: &str) -> Self {
        let mut m = ZkManifest {
            name: "app".into(),
            version: "0.1.0".into(),
            entry: "src/main.zk".into(),
            dependencies: BTreeMap::new(),
            c_sources: Vec::new(),
            c_includes: Vec::new(),
        };
        let mut section = String::new();
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim().to_string();
                let val = v.trim().trim_matches('"').to_string();
                match section.as_str() {
                    "package" | "" => match key.as_str() {
                        "name" => m.name = val,
                        "version" => m.version = val,
                        "entry" => m.entry = val,
                        _ => {}
                    },
                    "dependencies" => {
                        m.dependencies.insert(key, val);
                    }
                    "c_deps" => {
                        if key == "sources" {
                            for item in parse_toml_str_array(v.trim()) {
                                m.c_sources.push(item);
                            }
                        } else if key == "includes" {
                            for item in parse_toml_str_array(v.trim()) {
                                m.c_includes.push(item);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        m
    }

    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        out.push_str("[package]\n");
        out.push_str(&format!("name = \"{}\"\n", self.name));
        out.push_str(&format!("version = \"{}\"\n", self.version));
        out.push_str(&format!("entry = \"{}\"\n", self.entry));
        out.push_str("\n[dependencies]\n");
        for (k, v) in &self.dependencies {
            out.push_str(&format!("{} = \"{}\"\n", k, v));
        }
        if !self.c_sources.is_empty() || !self.c_includes.is_empty() {
            out.push_str("\n[c_deps]\n");
            let srcs: Vec<String> = self.c_sources.iter().map(|s| format!("\"{}\"", s)).collect();
            let incs: Vec<String> = self.c_includes.iter().map(|s| format!("\"{}\"", s)).collect();
            out.push_str(&format!("sources = [{}]\n", srcs.join(", ")));
            out.push_str(&format!("includes = [{}]\n", incs.join(", ")));
        }
        out
    }
}

fn parse_toml_str_array(raw: &str) -> Vec<String> {
    let trimmed = raw.trim().trim_start_matches('[').trim_end_matches(']');
    trimmed
        .split(',')
        .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn init_project(dir: &Path, name: &str) -> Result<(), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| format!("无法创建 src 目录: {}", e))?;
    let manifest = ZkManifest {
        name: name.to_string(),
        version: "0.1.0".into(),
        entry: "src/main.zk".into(),
        dependencies: BTreeMap::new(),
        c_sources: Vec::new(),
        c_includes: Vec::new(),
    };
    fs::write(dir.join("zk.toml"), manifest.to_toml())
        .map_err(|e| format!("无法写入 zk.toml: {}", e))?;

    let main_zk = format!(
        r#"@intent("欢迎入口程序")
pure fn greet(name: string): string => `你好, ${{name}}！欢迎来到 zk 语言世界。`

fn main() {{
  const msg = "{name}" |> greet
  print(msg)
}}

test "问候函数测试" {{
  assertEq(greet("zk"), "你好, zk！欢迎来到 zk 语言世界。")
}}
"#,
        name = name
    );
    fs::write(dir.join("src/main.zk"), main_zk)
        .map_err(|e| format!("无法写入 src/main.zk: {}", e))?;
    write_lockfile(dir, &manifest)?;
    Ok(())
}

pub fn init_web_project(dir: &Path, name: &str) -> Result<(), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| format!("无法创建 src 目录: {}", e))?;
    fs::create_dir_all(dir.join("web")).map_err(|e| format!("无法创建 web 目录: {}", e))?;
    let manifest = ZkManifest {
        name: name.to_string(),
        version: "0.1.0".into(),
        entry: "src/main.zk".into(),
        dependencies: BTreeMap::new(),
        c_sources: Vec::new(),
        c_includes: Vec::new(),
    };
    fs::write(dir.join("zk.toml"), manifest.to_toml())
        .map_err(|e| format!("无法写入 zk.toml: {}", e))?;

    let index_html = format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <title>{name} — zk Full-Stack App</title>
  <style>
    body {{ font-family: system-ui, sans-serif; max-width: 720px; margin: 48px auto; padding: 0 20px; background: #0f172a; color: #e2e8f0; }}
    .card {{ background: #1e293b; padding: 20px; border-radius: 12px; margin-top: 16px; }}
    button {{ background: #38bdf8; color: #0f172a; border: none; padding: 8px 16px; border-radius: 8px; cursor: pointer; font-weight: 600; }}
  </style>
</head>
<body>
  <h1>🚀 {name} (zk 原生单文件 Web 应用)</h1>
  <p>前端 HTML 由 <code>comptime embed()</code> 静态打包进原生二进制，零外部依赖！</p>
  <div class="card">
    <button onclick="loadHealth()">检查 /api/health</button>
    <pre id="out">点击按钮请求后端 API...</pre>
  </div>
  <script>
    async function loadHealth() {{
      const res = await fetch('/api/health');
      document.getElementById('out').textContent = JSON.stringify(await res.json(), null, 2);
    }}
  </script>
</body>
</html>
"#,
        name = name
    );
    fs::write(dir.join("web/index.html"), index_html)
        .map_err(|e| format!("无法写入 web/index.html: {}", e))?;

    let main_zk = format!(
        r#"import {{ http, sqlite, time }} from "std"

comptime const INDEX_HTML = embed("web/index.html")

@intent("启动 {name} 原生 HTTP + SQLite 服务")
fn main(): void ! string {{
  const db = sqlite.open(":memory:")?
  db.exec(sql`CREATE TABLE IF NOT EXISTS notes (id INTEGER, title TEXT, created_at TEXT)`)?
  const now = time.nowIso()
  db.exec(sql`INSERT INTO notes VALUES (1, "欢迎使用 zk Web 脚手架", ${{now}})`)?

  const app = http.server(false)
  app.get("/", (req) => http.html(INDEX_HTML, 200))
  app.get("/api/health", (req) => http.json({{ ok: true, app: "{name}", time: time.nowIso() }}, 200))
  app.get("/api/notes", (req) => {{
    const rows = db.query("SELECT * FROM notes ORDER BY id DESC") catch "[]"
    http.json(rows, 200)
  }})

  print("服务已启动: http://127.0.0.1:8080")
  app.listen(8080)?
  Ok(())
}}

test "Web 模板时间戳格式化测试" {{
  assert(time.nowIso().len() >= 19)
}}
"#,
        name = name
    );
    fs::write(dir.join("src/main.zk"), main_zk)
        .map_err(|e| format!("无法写入 src/main.zk: {}", e))?;
    write_lockfile(dir, &manifest)?;
    Ok(())
}

pub fn add_dependency(dir: &Path, pkg_name: &str, spec: &str) -> Result<(), String> {
    let mut manifest = ZkManifest::load(dir)
        .ok_or_else(|| "当前目录未找到 zk.toml，请先运行 `zk init` 初始化项目。".to_string())?;
    manifest
        .dependencies
        .insert(pkg_name.to_string(), spec.to_string());
    fs::write(dir.join("zk.toml"), manifest.to_toml())
        .map_err(|e| format!("无法更新 zk.toml: {}", e))?;
    install_dependencies(dir)?;
    Ok(())
}

pub fn install_dependencies(dir: &Path) -> Result<Vec<String>, String> {
    let manifest = ZkManifest::load(dir)
        .ok_or_else(|| "当前目录未找到 zk.toml。".to_string())?;
    let mod_dir = dir.join("zk_modules");
    fs::create_dir_all(&mod_dir).map_err(|e| format!("无法创建 zk_modules: {}", e))?;
    let mut installed = Vec::new();
    for (name, spec) in &manifest.dependencies {
        let dest = mod_dir.join(name);
        if let Some(rel_path) = spec.strip_prefix("path:") {
            let src_path = dir.join(rel_path);
            copy_dir_recursive(&src_path, &dest)?;
            installed.push(format!("{} (path:{})", name, rel_path));
        } else {
            // Create local stub package structure if not already cached
            if !dest.exists() {
                fs::create_dir_all(dest.join("src"))
                    .map_err(|e| format!("无法创建依赖目录 {}: {}", name, e))?;
                let lib_code = format!(
                    "export pure fn version(): string => \"{}:{}\"\n",
                    name, spec
                );
                fs::write(dest.join("src/lib.zk"), lib_code)
                    .map_err(|e| format!("无法写入依赖模块: {}", e))?;
            }
            installed.push(format!("{}@{}", name, spec));
        }
    }
    write_lockfile(dir, &manifest)?;
    Ok(installed)
}

fn write_lockfile(dir: &Path, manifest: &ZkManifest) -> Result<(), String> {
    let mut lock = String::from("# zk.lock — 自动生成，请勿手动修改\nversion = 1\n\n");
    for (k, v) in &manifest.dependencies {
        let hash = crate::types::hash_short(&format!("{}={}", k, v));
        lock.push_str(&format!(
            "[[package]]\nname = \"{}\"\nspec = \"{}\"\nchecksum = \"fnv1a:{}\"\n\n",
            k, v, hash
        ));
    }
    fs::write(dir.join("zk.lock"), lock).map_err(|e| format!("无法写入 zk.lock: {}", e))?;
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录失败: {}", e))?;
    for entry in fs::read_dir(src).map_err(|e| format!("读取依赖目录 {} 失败: {}", src.display(), e))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let dpath = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dpath)?;
        } else {
            fs::copy(entry.path(), dpath).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn normalize_path_key(p: &Path) -> String {
    let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut s = canon.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// Recursively resolve local (`./foo`) and package (`pkg_name` in `zk_modules/`) imports,
/// merging imported definitions into a unified compilation unit.
pub fn load_with_modules(
    entry_file: &Path,
    sm: &mut SourceMap,
) -> Result<(Program, Vec<Diagnostic>), String> {
    let empty: HashMap<String, String> = HashMap::new();
    let (prog, diags, _) = load_with_modules_and_overrides(entry_file, None, sm, &empty)?;
    Ok((prog, diags))
}

/// Module loader with optional in-memory text overrides (used by `zk lsp` so open unsaved
/// VS Code tabs participate in cross-file typechecking, hover, and go-to-definition!).
/// Returns `(merged_program, parse_and_import_diagnostics, entry_file_id)`.
pub fn load_with_modules_and_overrides(
    entry_file: &Path,
    entry_text_override: Option<&str>,
    sm: &mut SourceMap,
    overrides: &HashMap<String, String>,
) -> Result<(Program, Vec<Diagnostic>, usize), String> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut merged_items: Vec<Item> = Vec::new();
    let mut all_diags: Vec<Diagnostic> = Vec::new();
    let root_dir = entry_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let entry_fid = load_recursive(
        entry_file,
        entry_text_override,
        &root_dir,
        sm,
        overrides,
        &mut visited,
        &mut merged_items,
        &mut all_diags,
        true,
    )?
    .unwrap_or(0);
    Ok((Program { items: merged_items }, all_diags, entry_fid))
}

#[allow(clippy::too_many_arguments)]
fn load_recursive(
    file: &Path,
    direct_override: Option<&str>,
    project_root: &Path,
    sm: &mut SourceMap,
    overrides: &HashMap<String, String>,
    visited: &mut HashSet<String>,
    out_items: &mut Vec<Item>,
    out_diags: &mut Vec<Diagnostic>,
    is_entry: bool,
) -> Result<Option<usize>, String> {
    let key = normalize_path_key(file);
    if !visited.insert(key.clone()) {
        return Ok(None);
    }
    let content = if let Some(txt) = direct_override {
        txt.to_string()
    } else if let Some(txt) = overrides.get(&key) {
        txt.clone()
    } else {
        fs::read_to_string(file)
            .map_err(|e| format!("无法读取源文件 `{}`: {}", file.display(), e))?
    };
    let file_id = sm.add_file(file.to_path_buf(), content.clone());
    let (prog, diags) = Parser::parse_source(&content, file_id);
    out_diags.extend(diags);

    let cur_dir = file.parent().unwrap_or_else(|| Path::new("."));

    // First load dependencies so their symbols appear before callers
    for item in &prog.items {
        if let Item::Import(imp) = item {
            let source = match &imp.kind {
                ImportKind::Named { source, .. } | ImportKind::Default { source, .. } => {
                    Some(source.as_str())
                }
                ImportKind::CHeader { .. } => None,
            };
            if let Some(src) = source {
                if src == "std" || src.starts_with("std:") {
                    continue;
                }
                if let Some(dep_file) = resolve_module_path(src, cur_dir, project_root) {
                    load_recursive(
                        &dep_file,
                        None,
                        project_root,
                        sm,
                        overrides,
                        visited,
                        out_items,
                        out_diags,
                        false,
                    )?;
                } else {
                    out_diags.push(
                        Diagnostic::error(
                            "E0311",
                            format!("找不到导入的模块 `{}`", src),
                            imp.span,
                        )
                        .with_explanation("本地模块请以 `./` 或 `../` 开头，第三方包请先用 `zk add` 安装到 `zk_modules/`。"),
                    );
                }
            }
        }
    }

    for item in prog.items {
        // Avoid duplicate `main` or tests from imported library modules
        if !is_entry {
            if let Item::Function(ref f) = item {
                if f.name == "main" {
                    continue;
                }
            }
            if matches!(item, Item::Test(_)) {
                continue;
            }
        }
        out_items.push(item);
    }
    Ok(Some(file_id))
}

pub fn resolve_module_path(spec: &str, cur_dir: &Path, project_root: &Path) -> Option<PathBuf> {
    if spec.starts_with("./") || spec.starts_with("../") {
        let base = cur_dir.join(spec);
        if base.is_file() {
            return Some(base);
        }
        let with_ext = base.with_extension("zk");
        if with_ext.is_file() {
            return Some(with_ext);
        }
        let idx = base.join("mod.zk");
        if idx.is_file() {
            return Some(idx);
        }
        return None;
    }
    // Search zk_modules/<spec>/src/lib.zk or zk_modules/<spec>/lib.zk walking upward
    let mut dir = Some(cur_dir);
    while let Some(d) = dir {
        for cand in [
            d.join("zk_modules").join(spec).join("src/lib.zk"),
            d.join("zk_modules").join(spec).join("lib.zk"),
            d.join("zk_modules").join(format!("{}.zk", spec)),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
        dir = d.parent();
    }
    let _ = project_root;
    None
}
