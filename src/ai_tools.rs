use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{ImportKind, Item};
use crate::diagnostic::json_str;
use crate::formatter::{fmt_expr, fmt_type};
use crate::parser::Parser;

#[derive(Debug, Clone)]
pub struct StdDocEntry {
    pub module: &'static str,
    pub symbol: &'static str,
    pub signature: &'static str,
    pub description: &'static str,
}

pub fn stdlib_docs() -> Vec<StdDocEntry> {
    vec![
        StdDocEntry { module: "std:fs", symbol: "fs.read", signature: "fs.read(path: string): string ! string", description: "读取整个 UTF-8 文本文件" },
        StdDocEntry { module: "std:fs", symbol: "fs.write", signature: "fs.write(path: string, content: string): void ! string", description: "写入文本文件（只读沙盒禁用）" },
        StdDocEntry { module: "std:fs", symbol: "fs.exists", signature: "fs.exists(path: string): bool", description: "判断路径是否存在" },
        StdDocEntry { module: "std:fs", symbol: "fs.remove", signature: "fs.remove(path: string): void ! string", description: "删除指定文件" },
        StdDocEntry { module: "std:fs", symbol: "fs.mkdir", signature: "fs.mkdir(path: string): void ! string", description: "创建目录" },
        StdDocEntry { module: "std:fs", symbol: "fs.listDir", signature: "fs.listDir(dir: string): string[]", description: "列出目录中的所有文件名" },
        StdDocEntry { module: "std:path", symbol: "path.join", signature: "path.join(a: string, b: string): string", description: "安全拼接两段路径" },
        StdDocEntry { module: "std:path", symbol: "path.basename", signature: "path.basename(p: string): string", description: "提取路径文件名" },
        StdDocEntry { module: "std:path", symbol: "path.dirname", signature: "path.dirname(p: string): string", description: "提取父目录路径" },
        StdDocEntry { module: "std:path", symbol: "path.ext", signature: "path.ext(p: string): string", description: "提取文件扩展名（含 `.`）" },
        StdDocEntry { module: "std:json", symbol: "json.parse", signature: "json.parse(input: string): Json ! string", description: "原生高速解析 JSON 字符串（支持 .getStr/.getInt/.getBool/.has/.getRaw/.getVal/.len/.at）" },
        StdDocEntry { module: "std:json", symbol: "json.stringify", signature: "json.stringify(val: T): string", description: "将结构体/数组/Option/基础值序列化为 JSON" },
        StdDocEntry { module: "std:json", symbol: "json.escape", signature: "json.escape(s: string): string", description: "返回 RFC 8259 转义并带引号的 JSON 字符串字面量" },
        StdDocEntry { module: "std:yaml", symbol: "yaml.get", signature: "yaml.get(yaml: string, dotKey: string): string", description: "按点路径读取 YAML 字段（如 `server.port`）" },
        StdDocEntry { module: "std:yaml", symbol: "yaml.parse", signature: "yaml.parse(yaml: string): string", description: "将 YAML 转为 JSON 字符串" },
        StdDocEntry { module: "std:regex", symbol: "regex.compile", signature: "regex.compile(pattern: string): Regex ! string", description: "编译正则表达式（支持分组 `(...)`、`|` 与量词）" },
        StdDocEntry { module: "std:regex", symbol: "regex.isMatch", signature: "regex.isMatch(pattern: string, text: string): bool", description: "判断文本是否匹配正则" },
        StdDocEntry { module: "std:regex", symbol: "regex.find", signature: "regex.find(pattern: string, text: string): string", description: "提取首个匹配子串" },
        StdDocEntry { module: "std:regex", symbol: "regex.findAll", signature: "regex.findAll(pattern: string, text: string): string[]", description: "提取全部不重叠匹配子串数组" },
        StdDocEntry { module: "std:regex", symbol: "regex.replace", signature: "regex.replace(pattern: string, text: string, repl: string): string", description: "替换首个匹配子串" },
        StdDocEntry { module: "std:regex", symbol: "regex.replaceAll", signature: "regex.replaceAll(pattern: string, text: string, repl: string): string", description: "全局替换全部匹配子串" },
        StdDocEntry { module: "std:crypto", symbol: "crypto.sha256", signature: "crypto.sha256(data: string): string", description: "计算 FIPS 180-4 SHA-256 十六进制摘要" },
        StdDocEntry { module: "std:crypto", symbol: "crypto.hmacSha256", signature: "crypto.hmacSha256(key: string, msg: string): string", description: "计算 RFC 2104 HMAC-SHA256" },
        StdDocEntry { module: "std:crypto", symbol: "crypto.base64Encode", signature: "crypto.base64Encode(data: string): string", description: "Base64 编码" },
        StdDocEntry { module: "std:crypto", symbol: "crypto.base64Decode", signature: "crypto.base64Decode(data: string): string", description: "Base64 解码" },
        StdDocEntry { module: "std:crypto", symbol: "crypto.randomHex", signature: "crypto.randomHex(bytes: i64): string", description: "生成加密安全随机十六进制字符串" },
        StdDocEntry { module: "std:crypto", symbol: "crypto.uuid", signature: "crypto.uuid(): string", description: "生成 RFC 4122 v4 随机 UUID" },
        StdDocEntry { module: "std:http", symbol: "app.ws", signature: "app.ws(pattern: string, handler: (string) => string): void", description: "注册自定义 RFC 6455 WebSocket 路由处理器" },
        StdDocEntry { module: "std:sqlite", symbol: "sqlite.open", signature: "sqlite.open(path: string): SqliteDb ! string", description: "打开内存 (`:memory:`) 或持久化文件嵌入式 SQL 数据库" },
        StdDocEntry { module: "std:sqlite", symbol: "db.exec", signature: "db.exec(sql: SqlQuery | string): i64 ! string", description: "执行 CREATE/INSERT/UPDATE/DELETE（配合 `sql` 模板防注入）" },
        StdDocEntry { module: "std:sqlite", symbol: "db.query", signature: "db.query(sql: SqlQuery | string): string ! string", description: "执行 SELECT 并返回 JSON 数组" },
        StdDocEntry { module: "std:sqlite", symbol: "db.queryOne", signature: "db.queryOne(sql: SqlQuery | string): string ! string", description: "执行 SELECT 并返回首条记录 JSON" },
        StdDocEntry { module: "std:http", symbol: "http.server", signature: "http.server(http3: bool = false): HttpServer", description: "创建原生多线程 HTTP/1.1 + WebSocket + HTTP/3 服务端（支持 get/post/put/patch/delete/options/ws/wsBroadcast）" },
        StdDocEntry { module: "std:http", symbol: "http.response", signature: "http.response(body: string, status: i64, contentType: string): HttpResponse", description: "构造自定义 Content-Type 的 HTTP 响应（如 XML/RSS/CSS/JS）" },
        StdDocEntry { module: "std:http", symbol: "http.redirect", signature: "http.redirect(url: string, status: i64 = 302): HttpResponse", description: "构造 HTTP 重定向响应" },
        StdDocEntry { module: "std:http", symbol: "http.request", signature: "http.request(method: string, url: string, body: string, auth: string = \"\"): HttpResponse ! string", description: "发起带自定义方法与 Authorization 头的原生 HTTP 请求" },
        StdDocEntry { module: "std:http", symbol: "http.get", signature: "http.get(url: string): HttpResponse ! string", description: "发起原生 HTTP GET 请求" },
        StdDocEntry { module: "std:http", symbol: "http.post", signature: "http.post(url: string, body: string): HttpResponse ! string", description: "发起原生 HTTP POST 请求" },
        StdDocEntry { module: "std:http", symbol: "http.put", signature: "http.put(url: string, body: string): HttpResponse ! string", description: "发起原生 HTTP PUT 请求" },
        StdDocEntry { module: "std:http", symbol: "http.delete", signature: "http.delete(url: string): HttpResponse ! string", description: "发起原生 HTTP DELETE 请求" },
        StdDocEntry { module: "std:http", symbol: "http.json", signature: "http.json(body: T, status: i64 = 200): HttpResponse", description: "构造 JSON HTTP 响应（支持 .withHeader/.withCookie）" },
        StdDocEntry { module: "std:http", symbol: "http.urlDecode", signature: "http.urlDecode(s: string): string", description: "解码 URL 百分号编码（%XX 与 +）" },
        StdDocEntry { module: "std:http", symbol: "http.htmlEscape", signature: "http.htmlEscape(s: string): string", description: "对 HTML/XML 特殊字符做安全转义防 XSS" },
        StdDocEntry { module: "std:time", symbol: "time.nowIso", signature: "time.nowIso(): string", description: "返回当前本地时间戳字符串（YYYY-MM-DD HH:MM:SS）" },
        StdDocEntry { module: "std:time", symbol: "time.formatIso", signature: "time.formatIso(ms: i64): string", description: "将毫秒时间戳格式化为 YYYY-MM-DD HH:MM:SS" },
        StdDocEntry { module: "std:http", symbol: "http.wsEchoTest", signature: "http.wsEchoTest(port: i64, path: string, msg: string): string", description: "发起原生 RFC 6455 WebSocket 握手并收发文本帧" },
        StdDocEntry { module: "std:http", symbol: "http.h3FrameEncode", signature: "http.h3FrameEncode(payload: string): string", description: "编码 RFC 9114 HTTP/3 DATA 帧并返回 Hex" },
        StdDocEntry { module: "std:sync", symbol: "channel", signature: "channel(): Channel<i64>", description: "创建多线程安全消息通道（send/recv）" },
        StdDocEntry { module: "std:sync", symbol: "mutex", signature: "mutex(init: i64): Mutex<i64>", description: "创建互斥保护状态容器（get/set/update）" },
        StdDocEntry { module: "std:js", symbol: "js.eval", signature: "js.eval(code: string): string ! string", description: "通过 JS 桥接执行 JS/npm 逻辑并返回序列化结果" },
        StdDocEntry { module: "comptime", symbol: "embed", signature: "embed(path: string): string", description: "编译期读取外部文件并静态打包进单文件可执行程序" },
        StdDocEntry { module: "comptime", symbol: "embedJson", signature: "embedJson(path: string): string", description: "编译期读取并静态校验 JSON 文件后内嵌进二进制" },
    ]
}

pub fn query_docs(query: Option<&str>, as_json: bool) -> String {
    let q = query.unwrap_or("").to_lowercase();
    let hits: Vec<StdDocEntry> = stdlib_docs()
        .into_iter()
        .filter(|e| {
            q.is_empty()
                || e.module.to_lowercase().contains(&q)
                || e.symbol.to_lowercase().contains(&q)
                || e.description.to_lowercase().contains(&q)
        })
        .collect();

    if as_json {
        let items: Vec<String> = hits
            .iter()
            .map(|e| {
                format!(
                    "{{\"module\":{},\"symbol\":{},\"signature\":{},\"description\":{}}}",
                    json_str(e.module),
                    json_str(e.symbol),
                    json_str(e.signature),
                    json_str(e.description)
                )
            })
            .collect();
        return format!("{{\"results\":[{}]}}", items.join(","));
    }

    let mut out = String::new();
    out.push_str("=== zk 内置标准库文档索引 ===\n");
    for e in hits {
        out.push_str(&format!("[{}] {}\n  {}\n", e.module, e.signature, e.description));
    }
    out
}

/// Generate ultra-compact AI-friendly semantic map of a file or directory (`zk map --ai`).
pub fn generate_ai_map(target: &Path, as_json: bool) -> Result<String, String> {
    let mut files = Vec::new();
    collect_zk_files(target, &mut files)?;
    files.sort();

    if as_json {
        let mut file_objs = Vec::new();
        for f in &files {
            let content = fs::read_to_string(f).map_err(|e| e.to_string())?;
            let (prog, _) = Parser::parse_source(&content, 0);
            let mut types_j = Vec::new();
            let mut fns_j = Vec::new();
            let mut imports_j = Vec::new();
            for item in &prog.items {
                match item {
                    Item::Import(imp) => {
                        let s = match &imp.kind {
                            ImportKind::Named { source, .. } | ImportKind::Default { source, .. } => {
                                source.clone()
                            }
                            ImportKind::CHeader { header, .. } => format!("c:{}", header),
                        };
                        imports_j.push(json_str(&s));
                    }
                    Item::TypeAlias(ta) => {
                        let mut ts = String::new();
                        fmt_type(&ta.ty, &mut ts);
                        types_j.push(format!(
                            "{{\"kind\":\"type\",\"name\":{},\"def\":{}}}",
                            json_str(&ta.name),
                            json_str(&ts)
                        ));
                    }
                    Item::Struct(s) => {
                        let fs: Vec<String> = s
                            .fields
                            .iter()
                            .map(|fl| {
                                let mut ts = String::new();
                                fmt_type(&fl.ty, &mut ts);
                                format!("{}: {}", fl.name, ts)
                            })
                            .collect();
                        types_j.push(format!(
                            "{{\"kind\":\"struct\",\"name\":{},\"def\":{}}}",
                            json_str(&s.name),
                            json_str(&format!("{{ {} }}", fs.join(", ")))
                        ));
                    }
                    Item::Enum(e) => {
                        let vs: Vec<String> = e.variants.iter().map(|v| v.name.clone()).collect();
                        types_j.push(format!(
                            "{{\"kind\":\"enum\",\"name\":{},\"variants\":[{}]}}",
                            json_str(&e.name),
                            vs.iter().map(|v| json_str(v)).collect::<Vec<_>>().join(",")
                        ));
                    }
                    Item::Function(fn_decl) => {
                        let intent = fn_decl
                            .attrs
                            .iter()
                            .find(|a| a.name == "intent")
                            .and_then(|a| a.args.first())
                            .cloned()
                            .unwrap_or_default();
                        let sig = format_fn_sig_compact(fn_decl);
                        let reqs: Vec<String> = fn_decl
                            .requires
                            .iter()
                            .map(|r| {
                                let mut s = String::new();
                                fmt_expr(r, 0, &mut s);
                                json_str(&s)
                            })
                            .collect();
                        let enss: Vec<String> = fn_decl
                            .ensures
                            .iter()
                            .map(|r| {
                                let mut s = String::new();
                                fmt_expr(r, 0, &mut s);
                                json_str(&s)
                            })
                            .collect();
                        fns_j.push(format!(
                            "{{\"name\":{},\"signature\":{},\"pure\":{},\"async\":{},\"intent\":{},\"requires\":[{}],\"ensures\":[{}]}}",
                            json_str(&fn_decl.name),
                            json_str(&sig),
                            fn_decl.is_pure,
                            fn_decl.is_async,
                            json_str(&intent),
                            reqs.join(","),
                            enss.join(",")
                        ));
                    }
                    _ => {}
                }
            }
            file_objs.push(format!(
                "{{\"file\":{},\"imports\":[{}],\"types\":[{}],\"functions\":[{}]}}",
                json_str(&f.to_string_lossy()),
                imports_j.join(","),
                types_j.join(","),
                fns_j.join(",")
            ));
        }
        return Ok(format!("{{\"zk_ai_map\":[{}]}}", file_objs.join(",")));
    }

    let mut out = String::new();
    out.push_str("# zk AI 语义骨架索引 (Token-Compact Repo Map)\n");
    for f in &files {
        let content = fs::read_to_string(f).map_err(|e| e.to_string())?;
        let (prog, _) = Parser::parse_source(&content, 0);
        out.push_str(&format!("\n## {}\n", f.display()));
        for item in &prog.items {
            match item {
                Item::TypeAlias(ta) => {
                    let mut ts = String::new();
                    fmt_type(&ta.ty, &mut ts);
                    out.push_str(&format!("  type {} = {}\n", ta.name, ts));
                }
                Item::Struct(s) => {
                    let fs: Vec<String> = s
                        .fields
                        .iter()
                        .map(|fl| {
                            let mut ts = String::new();
                            fmt_type(&fl.ty, &mut ts);
                            format!("{}: {}", fl.name, ts)
                        })
                        .collect();
                    out.push_str(&format!("  struct {} {{ {} }}\n", s.name, fs.join(", ")));
                }
                Item::Enum(e) => {
                    let vs: Vec<String> = e.variants.iter().map(|v| v.name.clone()).collect();
                    out.push_str(&format!("  enum {} = {}\n", e.name, vs.join(" | ")));
                }
                Item::Function(fn_decl) => {
                    if let Some(intent) = fn_decl
                        .attrs
                        .iter()
                        .find(|a| a.name == "intent")
                        .and_then(|a| a.args.first())
                    {
                        out.push_str(&format!("  // @intent: {}\n", intent));
                    }
                    out.push_str(&format!("  {}\n", format_fn_sig_compact(fn_decl)));
                    for r in &fn_decl.requires {
                        let mut s = String::new();
                        fmt_expr(r, 0, &mut s);
                        out.push_str(&format!("    requires {}\n", s));
                    }
                    for e in &fn_decl.ensures {
                        let mut s = String::new();
                        fmt_expr(e, 0, &mut s);
                        out.push_str(&format!("    ensures {}\n", s));
                    }
                }
                Item::Test(t) => {
                    out.push_str(&format!("  test \"{}\"\n", t.name));
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

fn format_fn_sig_compact(f: &crate::ast::FnDecl) -> String {
    let mut s = String::new();
    if f.is_pure {
        s.push_str("pure ");
    }
    if f.is_async {
        s.push_str("async ");
    }
    s.push_str(&format!("fn {}(", f.name));
    for (i, p) in f.params.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        if p.is_mut {
            s.push_str("mut ");
        }
        s.push_str(&p.name);
        if let Some(t) = &p.ty {
            s.push_str(": ");
            fmt_type(t, &mut s);
        }
    }
    s.push(')');
    if let Some(rt) = &f.ret_type {
        s.push_str(": ");
        fmt_type(rt, &mut s);
    }
    s
}

fn collect_zk_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if path.extension().and_then(|e| e.to_str()) == Some("zk") {
            out.push(path.to_path_buf());
        }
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
                collect_zk_files(&p, out)?;
            } else if p.extension().and_then(|e| e.to_str()) == Some("zk") {
                out.push(p);
            }
        }
    }
    Ok(())
}

/// AI Engineering Quality & Safety Auditor (`zk audit <path> [--json]`).
/// Measures pure-function ratio, `@intent` & contract coverage, trait/test coverage,
/// ownership clone hotspots, and produces an actionable 0–100 score.
pub fn audit_project(target: &Path, as_json: bool) -> Result<String, String> {
    let mut files = Vec::new();
    collect_zk_files(target, &mut files)?;
    files.sort();
    if files.is_empty() {
        return Err(format!("路径 `{}` 下未找到 `.zk` 源文件", target.display()));
    }

    let mut total_fns = 0usize;
    let mut pure_fns = 0usize;
    let mut intent_fns = 0usize;
    let mut contract_fns = 0usize;
    let mut total_tests = 0usize;
    let mut total_traits = 0usize;
    let mut total_impls = 0usize;
    let mut clone_warnings = 0usize;
    let mut tips: Vec<String> = Vec::new();

    for f in &files {
        let content = fs::read_to_string(f).map_err(|e| e.to_string())?;
        let (mut prog, _) = Parser::parse_source(&content, 0);
        for item in &prog.items {
            match item {
                Item::Function(fd) => {
                    total_fns += 1;
                    if fd.is_pure {
                        pure_fns += 1;
                    }
                    if fd.attrs.iter().any(|a| a.name == "intent") {
                        intent_fns += 1;
                    }
                    if !fd.requires.is_empty() || !fd.ensures.is_empty() {
                        contract_fns += 1;
                    }
                    if fd.attrs.iter().any(|a| a.name == "test") {
                        total_tests += 1;
                    }
                }
                Item::Test(_) => total_tests += 1,
                Item::Trait(_) => total_traits += 1,
                Item::Impl(_) => total_impls += 1,
                _ => {}
            }
        }
        crate::desugar::Desugarer::new().desugar_program(&mut prog);
        let chk = crate::checker::TypeChecker::new(
            crate::types::BuildMode::Dev,
            crate::types::SandboxMode::Full,
        )
        .check_program(&prog);
        let mut bc = crate::borrow::BorrowChecker::new(crate::types::BuildMode::Dev, &chk);
        bc.analyze_program(&mut prog);
        clone_warnings += bc
            .diagnostics
            .iter()
            .filter(|d| d.code == "W0401" || d.code == "W0402")
            .count();
    }

    let denom = total_fns.max(1) as f64;
    let pure_pct = (pure_fns as f64 / denom) * 100.0;
    let intent_pct = (intent_fns as f64 / denom) * 100.0;
    let contract_pct = (contract_fns as f64 / denom) * 100.0;

    let mut score: i32 = 55;
    score += ((pure_pct / 100.0) * 15.0) as i32;
    score += ((intent_pct / 100.0) * 15.0) as i32;
    score += ((contract_pct / 100.0) * 10.0) as i32;
    if total_tests > 0 {
        score += 5;
    }
    score -= (clone_warnings as i32 * 5).min(20);
    let score = score.clamp(0, 100);

    if intent_pct < 50.0 {
        tips.push("建议为核心函数补充 `@intent(\"...\")` 意图标注，可大幅提升 AI 跨文件理解准确率。".into());
    }
    if contract_pct < 25.0 {
        tips.push("建议为关键数值/业务边界函数补充 `requires` / `ensures` 契约以实现运行期自动护航。".into());
    }
    if total_tests == 0 {
        tips.push("未检测到内置 `test \"...\" { ... }` 单元测试，建议补齐后使用 `zk test` 持续验证。".into());
    }
    if clone_warnings > 0 {
        tips.push(format!(
            "检测到 {} 处开发模式隐式克隆兜底（W0401/W0402），建议运行 `zk fix` 后用 `--release` 验证零拷贝。",
            clone_warnings
        ));
    }
    if tips.is_empty() {
        tips.push("代码库高度符合 zk 函数式组合与 AI 友好最佳实践！".into());
    }

    if as_json {
        let tips_j: Vec<String> = tips.iter().map(|t| json_str(t)).collect();
        return Ok(format!(
            "{{\"score\":{},\"files\":{},\"functions\":{},\"pure_functions\":{},\"pure_ratio_pct\":{:.1},\"intent_coverage_pct\":{:.1},\"contract_coverage_pct\":{:.1},\"traits\":{},\"impls\":{},\"tests\":{},\"implicit_clone_hotspots\":{},\"recommendations\":[{}]}}",
            score,
            files.len(),
            total_fns,
            pure_fns,
            pure_pct,
            intent_pct,
            contract_pct,
            total_traits,
            total_impls,
            total_tests,
            clone_warnings,
            tips_j.join(",")
        ));
    }

    let mut out = String::new();
    out.push_str("=== zk AI 友好度与代码工程审计报告 ===\n");
    out.push_str(&format!("  综合评分:       {}/100\n", score));
    out.push_str(&format!("  扫描文件数:     {}\n", files.len()));
    out.push_str(&format!("  函数总数:       {}（其中 pure fn: {}, 占比 {:.1}%）\n", total_fns, pure_fns, pure_pct));
    out.push_str(&format!("  @intent 覆盖率: {:.1}% ({}/{})\n", intent_pct, intent_fns, total_fns));
    out.push_str(&format!("  契约覆盖率:     {:.1}% ({}/{})\n", contract_pct, contract_fns, total_fns));
    out.push_str(&format!("  Trait / Impl:   {} / {}\n", total_traits, total_impls));
    out.push_str(&format!("  单元测试数:     {}\n", total_tests));
    out.push_str(&format!("  隐式拷贝热点:   {}\n", clone_warnings));
    out.push_str("改进建议:\n");
    for (i, t) in tips.iter().enumerate() {
        out.push_str(&format!("  {}. {}\n", i + 1, t));
    }
    Ok(out)
}
