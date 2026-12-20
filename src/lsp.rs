use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use crate::ai_tools::stdlib_docs;
use crate::ast::{Item, Program};
use crate::borrow::BorrowChecker;
use crate::checker::TypeChecker;
use crate::comptime::ComptimeEvaluator;
use crate::desugar::Desugarer;
use crate::diagnostic::{json_str, Diagnostic, Severity};
use crate::formatter::{fmt_expr, fmt_type, format_program};
use crate::parser::Parser;
use crate::pkg::{load_with_modules_and_overrides, normalize_path_key, resolve_module_path};
use crate::span::{SourceFile, SourceMap, Span};
use crate::types::{BuildMode, SandboxMode};

struct DocState {
    uri: String,
    path: PathBuf,
    path_key: String,
    text: String,
    sm: SourceMap,
    entry_file_id: usize,
    prog: Program,
    diags: Vec<Diagnostic>,
    loaded_path_keys: HashSet<String>,
}

/// Zero-dependency stdio JSON-RPC 2.0 Language Server Protocol implementation (`zk lsp`).
/// Supports multi-file module resolution with live unsaved buffers, UTF-16 exact ranges,
/// Chinese diagnostics, Quick Fix Code Actions, cross-file Hover & Go-to-Definition,
/// context-aware Completion, Document Formatting, and Document Symbols.
pub fn run_lsp_server() -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    let mut docs: HashMap<String, DocState> = HashMap::new();
    let mut open_buffers: HashMap<String, String> = HashMap::new();
    let mut check_mode = BuildMode::Release;
    let mut shutdown_requested = false;

    while let Some(raw_msg) = read_lsp_message(&mut reader) {
        let Some(msg) = parse_json(&raw_msg) else {
            continue;
        };
        let method = msg.get_str("method").unwrap_or("").to_string();
        let id_raw = msg.get("id").map(json_id_literal);

        match method.as_str() {
            "initialize" => {
                if let Some(mode_str) = msg
                    .get("params")
                    .and_then(|p| p.get("initializationOptions"))
                    .and_then(|o| o.get_str("checkMode"))
                {
                    check_mode = parse_check_mode(mode_str);
                }
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"capabilities\":{{\"textDocumentSync\":{{\"openClose\":true,\"change\":1,\"save\":{{\"includeText\":true}}}},\"hoverProvider\":true,\"definitionProvider\":true,\"documentFormattingProvider\":true,\"documentSymbolProvider\":true,\"codeActionProvider\":true,\"completionProvider\":{{\"triggerCharacters\":[\".\",\":\"]}}}},\"serverInfo\":{{\"name\":\"zk-lsp\",\"version\":\"0.4.0\"}}}}}}",
                    id_raw.unwrap_or_else(|| "null".into())
                );
                write_lsp_message(&mut writer, &resp);
            }
            "initialized" => {}
            "workspace/didChangeConfiguration" => {
                if let Some(mode_str) = msg
                    .get("params")
                    .and_then(|p| p.get("settings"))
                    .and_then(|s| s.get("zk").or(Some(s)))
                    .and_then(|z| z.get_str("checkMode"))
                {
                    check_mode = parse_check_mode(mode_str);
                    let uris: Vec<(String, String)> =
                        docs.values().map(|d| (d.uri.clone(), d.text.clone())).collect();
                    for (u, t) in uris {
                        let st = analyze_doc(&u, &t, &open_buffers, check_mode);
                        write_lsp_message(&mut writer, &build_publish_diagnostics(&st));
                        docs.insert(u, st);
                    }
                }
            }
            "shutdown" => {
                shutdown_requested = true;
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":null}}",
                    id_raw.unwrap_or_else(|| "null".into())
                );
                write_lsp_message(&mut writer, &resp);
            }
            "exit" => {
                return if shutdown_requested { 0 } else { 1 };
            }
            "textDocument/didOpen" => {
                let td = msg.get("params").and_then(|p| p.get("textDocument"));
                if let (Some(uri), Some(text)) = (
                    td.and_then(|t| t.get_str("uri")),
                    td.and_then(|t| t.get_str("text")),
                ) {
                    let path = uri_to_path(uri);
                    let pkey = normalize_path_key(&path);
                    open_buffers.insert(pkey.clone(), text.to_string());
                    let st = analyze_doc(uri, text, &open_buffers, check_mode);
                    write_lsp_message(&mut writer, &build_publish_diagnostics(&st));
                    docs.insert(uri.to_string(), st);
                    recheck_dependents(&pkey, uri, &mut docs, &open_buffers, check_mode, &mut writer);
                }
            }
            "textDocument/didChange" => {
                let params = msg.get("params");
                let uri = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"));
                let text = params
                    .and_then(|p| p.get("contentChanges"))
                    .and_then(|c| c.as_array())
                    .and_then(|arr| arr.last())
                    .and_then(|item| item.get_str("text"));
                if let (Some(uri), Some(text)) = (uri, text) {
                    let path = uri_to_path(uri);
                    let pkey = normalize_path_key(&path);
                    open_buffers.insert(pkey.clone(), text.to_string());
                    let st = analyze_doc(uri, text, &open_buffers, check_mode);
                    write_lsp_message(&mut writer, &build_publish_diagnostics(&st));
                    docs.insert(uri.to_string(), st);
                    recheck_dependents(&pkey, uri, &mut docs, &open_buffers, check_mode, &mut writer);
                }
            }
            "textDocument/didSave" => {
                let params = msg.get("params");
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                {
                    let new_text = params
                        .and_then(|p| p.get_str("text"))
                        .map(|s| s.to_string())
                        .or_else(|| docs.get(uri).map(|d| d.text.clone()));
                    if let Some(text) = new_text {
                        let path = uri_to_path(uri);
                        let pkey = normalize_path_key(&path);
                        open_buffers.insert(pkey.clone(), text.clone());
                        let st = analyze_doc(uri, &text, &open_buffers, check_mode);
                        write_lsp_message(&mut writer, &build_publish_diagnostics(&st));
                        docs.insert(uri.to_string(), st);
                        recheck_dependents(&pkey, uri, &mut docs, &open_buffers, check_mode, &mut writer);
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = msg
                    .get("params")
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                {
                    if let Some(removed) = docs.remove(uri) {
                        open_buffers.remove(&removed.path_key);
                    }
                    // Clear diagnostics for closed tab
                    let clear = format!(
                        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":{},\"diagnostics\":[]}}}}",
                        json_str(uri)
                    );
                    write_lsp_message(&mut writer, &clear);
                }
            }
            "textDocument/hover" => {
                let params = msg.get("params");
                let uri = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                    .unwrap_or("");
                let line = params
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get_i64("line"))
                    .unwrap_or(0) as usize;
                let ch = params
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get_i64("character"))
                    .unwrap_or(0) as usize;
                let hover_md = docs.get(uri).and_then(|st| compute_hover(st, line, ch));
                let result = match hover_md {
                    Some(md) => format!(
                        "{{\"contents\":{{\"kind\":\"markdown\",\"value\":{}}}}}",
                        json_str(&md)
                    ),
                    None => "null".into(),
                };
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id_raw.unwrap_or_else(|| "null".into()),
                    result
                );
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/definition" => {
                let params = msg.get("params");
                let uri = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                    .unwrap_or("");
                let line = params
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get_i64("line"))
                    .unwrap_or(0) as usize;
                let ch = params
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get_i64("character"))
                    .unwrap_or(0) as usize;
                let loc = docs.get(uri).and_then(|st| compute_definition(st, line, ch));
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                    id_raw.unwrap_or_else(|| "null".into()),
                    loc.unwrap_or_else(|| "null".into())
                );
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/completion" => {
                let params = msg.get("params");
                let uri = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                    .unwrap_or("");
                let line = params
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get_i64("line"))
                    .unwrap_or(0) as usize;
                let ch = params
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get_i64("character"))
                    .unwrap_or(0) as usize;
                let items = docs
                    .get(uri)
                    .map(|st| compute_completions(st, line, ch))
                    .unwrap_or_default();
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":[{}]}}",
                    id_raw.unwrap_or_else(|| "null".into()),
                    items.join(",")
                );
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/codeAction" => {
                let uri = msg
                    .get("params")
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                    .unwrap_or("");
                let actions = docs
                    .get(uri)
                    .map(compute_code_actions)
                    .unwrap_or_default();
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":[{}]}}",
                    id_raw.unwrap_or_else(|| "null".into()),
                    actions.join(",")
                );
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/formatting" => {
                let uri = msg
                    .get("params")
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                    .unwrap_or("");
                let edits = docs
                    .get(uri)
                    .and_then(compute_formatting_edit)
                    .map(|e| vec![e])
                    .unwrap_or_default();
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":[{}]}}",
                    id_raw.unwrap_or_else(|| "null".into()),
                    edits.join(",")
                );
                write_lsp_message(&mut writer, &resp);
            }
            "textDocument/documentSymbol" => {
                let uri = msg
                    .get("params")
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|t| t.get_str("uri"))
                    .unwrap_or("");
                let syms = docs
                    .get(uri)
                    .map(compute_document_symbols)
                    .unwrap_or_default();
                let resp = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":[{}]}}",
                    id_raw.unwrap_or_else(|| "null".into()),
                    syms.join(",")
                );
                write_lsp_message(&mut writer, &resp);
            }
            _ => {
                if let Some(req_id) = id_raw {
                    let resp = format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":null}}", req_id);
                    write_lsp_message(&mut writer, &resp);
                }
            }
        }
    }
    0
}

fn parse_check_mode(s: &str) -> BuildMode {
    match s.trim().to_lowercase().as_str() {
        "dev" => BuildMode::Dev,
        "draft" => BuildMode::Draft,
        _ => BuildMode::Release,
    }
}

/// Re-analyze other open tabs that depend on `changed_key` so cross-file edits clear errors live!
fn recheck_dependents(
    changed_key: &str,
    changed_uri: &str,
    docs: &mut HashMap<String, DocState>,
    open_buffers: &HashMap<String, String>,
    mode: BuildMode,
    writer: &mut impl Write,
) {
    let to_refresh: Vec<(String, String)> = docs
        .values()
        .filter(|d| d.uri != changed_uri && d.loaded_path_keys.contains(changed_key))
        .map(|d| (d.uri.clone(), d.text.clone()))
        .collect();
    for (u, t) in to_refresh {
        let st = analyze_doc(&u, &t, open_buffers, mode);
        write_lsp_message(writer, &build_publish_diagnostics(&st));
        docs.insert(u, st);
    }
}

fn analyze_doc(
    uri: &str,
    text: &str,
    open_buffers: &HashMap<String, String>,
    mode: BuildMode,
) -> DocState {
    let mut sm = SourceMap::new();
    let path = uri_to_path(uri);
    let path_key = normalize_path_key(&path);

    let (mut prog, mut diags, entry_file_id) =
        match load_with_modules_and_overrides(&path, Some(text), &mut sm, open_buffers) {
            Ok(res) => res,
            Err(_) => {
                let fid = sm.add_file(path.clone(), text.to_string());
                let (p, d) = Parser::parse_source(text, fid);
                (p, d, fid)
            }
        };

    // Snapshot pre-desugar merged AST for Hover / Go-to-Definition / Completions / Symbols
    let nav_prog = prog.clone();

    let loaded_path_keys: HashSet<String> = sm
        .files
        .iter()
        .map(|f| normalize_path_key(&f.path))
        .collect();

    Desugarer::new().desugar_program(&mut prog);

    let base_dir = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut ct = ComptimeEvaluator::new(&base_dir);
    ct.evaluate_program(&mut prog);
    diags.extend(ct.diagnostics);

    let chk = TypeChecker::with_base_dir(mode, SandboxMode::Full, base_dir).check_program(&prog);
    diags.extend(chk.diagnostics.clone());

    let mut bc = BorrowChecker::new(mode, &chk);
    bc.analyze_program(&mut prog);
    diags.extend(bc.diagnostics);

    // Only keep diagnostics originating in THIS file (avoid painting imported files' spans on this tab!)
    let own_diags: Vec<Diagnostic> = diags
        .into_iter()
        .filter(|d| d.primary_span().file_id == entry_file_id)
        .collect();

    DocState {
        uri: uri.to_string(),
        path,
        path_key,
        text: text.to_string(),
        sm,
        entry_file_id,
        prog: nav_prog,
        diags: own_diags,
        loaded_path_keys,
    }
}

fn build_publish_diagnostics(st: &DocState) -> String {
    let mut items = Vec::new();
    for d in &st.diags {
        let sp = d.primary_span();
        let (l1, c1, l2, c2) = span_to_lsp_range(&st.sm, sp);
        let sev = match d.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
            Severity::Hint => 4,
        };
        let mut full_msg = d.message.clone();
        if !d.explanation.is_empty() {
            full_msg.push_str(&format!("\n原因：{}", d.explanation));
        }
        if let Some(sug) = d.suggestions.first() {
            full_msg.push_str(&format!("\n建议：{}", sug));
        }
        items.push(format!(
            "{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"severity\":{},\"code\":{},\"source\":\"zk\",\"message\":{}}}",
            l1, c1, l2, c2, sev, json_str(&d.code), json_str(&full_msg)
        ));
    }
    format!(
        "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":{},\"diagnostics\":[{}]}}}}",
        json_str(&st.uri),
        items.join(",")
    )
}

fn compute_code_actions(st: &DocState) -> Vec<String> {
    let mut out = Vec::new();
    for d in &st.diags {
        for fx in &d.fixes {
            if fx.span.file_id != st.entry_file_id {
                continue;
            }
            let (l1, c1, l2, c2) = span_to_lsp_range(&st.sm, fx.span);
            let title = format!("[zk 自动修复] {}", fx.title);
            out.push(format!(
                "{{\"title\":{},\"kind\":\"quickfix\",\"edit\":{{\"changes\":{{{}:[{{\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"newText\":{}}}]}}}}}}",
                json_str(&title),
                json_str(&st.uri),
                l1, c1, l2, c2,
                json_str(&fx.replacement)
            ));
        }
    }
    out
}

fn word_at_position(text: &str, line0: usize, utf16_col: usize, include_dot: bool) -> Option<String> {
    let line_str = text.lines().nth(line0)?.trim_end_matches('\r');
    let chars: Vec<char> = line_str.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let char_col = SourceFile::utf16_col_to_char_idx(line_str, utf16_col);
    let is_w = |c: char| c.is_alphanumeric() || c == '_' || (include_dot && c == '.');
    let idx = if char_col < chars.len() && is_w(chars[char_col]) {
        char_col
    } else if char_col > 0 && is_w(chars[char_col - 1]) {
        char_col - 1
    } else {
        return None;
    };
    let mut st = idx;
    while st > 0 && is_w(chars[st - 1]) {
        st -= 1;
    }
    let mut en = idx;
    while en < chars.len() && is_w(chars[en]) {
        en += 1;
    }
    let w: String = chars[st..en].iter().collect();
    if w.is_empty() { None } else { Some(w) }
}

fn compute_hover(st: &DocState, line0: usize, utf16_col: usize) -> Option<String> {
    let dotted = word_at_position(&st.text, line0, utf16_col, true);
    let ident = word_at_position(&st.text, line0, utf16_col, false)?;

    // 1. Check stdlib docs (prefer exact dotted match like `http.json` / `time.nowIso`)
    if let Some(ref dw) = dotted {
        for doc in stdlib_docs() {
            if doc.symbol == dw {
                return Some(format!(
                    "```zk\n{}\n```\n**{}** — {}",
                    doc.signature, doc.module, doc.description
                ));
            }
        }
    }
    for doc in stdlib_docs() {
        if doc.symbol == ident || doc.symbol.ends_with(&format!(".{}", ident)) {
            return Some(format!(
                "```zk\n{}\n```\n**{}** — {}",
                doc.signature, doc.module, doc.description
            ));
        }
    }

    // 2. Check current file + ALL imported modules in `st.prog`!
    for item in &st.prog.items {
        let origin_note = |sp: Span| -> String {
            if sp.file_id != st.entry_file_id {
                if let Some(sf) = st.sm.get(sp.file_id) {
                    let fname = sf
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&sf.name);
                    return format!("\n\n*定义于 `{}`*", fname);
                }
            }
            String::new()
        };

        match item {
            Item::Function(f) if f.name == ident => {
                let mut sig = String::new();
                if f.is_pure {
                    sig.push_str("pure ");
                }
                if f.is_async {
                    sig.push_str("async ");
                }
                sig.push_str(&format!("fn {}(", f.name));
                for (i, p) in f.params.iter().enumerate() {
                    if i > 0 {
                        sig.push_str(", ");
                    }
                    if p.is_mut {
                        sig.push_str("mut ");
                    }
                    sig.push_str(&p.name);
                    if let Some(t) = &p.ty {
                        sig.push_str(": ");
                        fmt_type(t, &mut sig);
                    }
                }
                sig.push(')');
                if let Some(rt) = &f.ret_type {
                    sig.push_str(": ");
                    fmt_type(rt, &mut sig);
                }
                let mut extra = String::new();
                if let Some(intent) = f
                    .attrs
                    .iter()
                    .find(|a| a.name == "intent")
                    .and_then(|a| a.args.first())
                {
                    extra.push_str(&format!("\n\n**@intent**: {}", intent));
                }
                for r in &f.requires {
                    let mut rs = String::new();
                    fmt_expr(r, 0, &mut rs);
                    extra.push_str(&format!("\n- `requires {}`", rs));
                }
                for e in &f.ensures {
                    let mut es = String::new();
                    fmt_expr(e, 0, &mut es);
                    extra.push_str(&format!("\n- `ensures {}`", es));
                }
                extra.push_str(&origin_note(f.span));
                return Some(format!("```zk\n{}\n```{}", sig, extra));
            }
            Item::Struct(s) if s.name == ident => {
                let fs: Vec<String> = s
                    .fields
                    .iter()
                    .map(|fl| {
                        let mut ts = String::new();
                        fmt_type(&fl.ty, &mut ts);
                        format!("  {}: {}", fl.name, ts)
                    })
                    .collect();
                return Some(format!(
                    "```zk\nstruct {} {{\n{}\n}}\n```{}",
                    s.name,
                    fs.join(",\n"),
                    origin_note(s.span)
                ));
            }
            Item::Enum(e) if e.name == ident => {
                let vs: Vec<String> = e.variants.iter().map(|v| format!("  {}", v.name)).collect();
                return Some(format!(
                    "```zk\nenum {} {{\n{}\n}}\n```{}",
                    e.name,
                    vs.join(",\n"),
                    origin_note(e.span)
                ));
            }
            Item::Trait(tr) if tr.name == ident => {
                let ms: Vec<String> = tr.methods.iter().map(|m| format!("  fn {}(...)", m.name)).collect();
                return Some(format!(
                    "```zk\ntrait {} {{\n{}\n}}\n```{}",
                    tr.name,
                    ms.join("\n"),
                    origin_note(tr.span)
                ));
            }
            Item::TypeAlias(ta) if ta.name == ident => {
                let mut ts = String::new();
                fmt_type(&ta.ty, &mut ts);
                return Some(format!(
                    "```zk\ntype {} = {}\n```{}",
                    ta.name,
                    ts,
                    origin_note(ta.span)
                ));
            }
            Item::Const(c) if c.name == ident => {
                let mut ts = String::new();
                if let Some(t) = &c.ty {
                    ts.push_str(": ");
                    fmt_type(t, &mut ts);
                }
                return Some(format!(
                    "```zk\n{}const {}{}\n```{}",
                    if c.is_comptime { "comptime " } else { "" },
                    c.name,
                    ts,
                    origin_note(c.span)
                ));
            }
            _ => {}
        }
    }
    None
}

fn compute_definition(st: &DocState, line0: usize, utf16_col: usize) -> Option<String> {
    // 1. If cursor is specifically inside the quoted module path of `... from "./mod"`, jump to that file!
    if let Some(line_str) = st.text.lines().nth(line0) {
        if line_str.contains("from \"") || line_str.contains("import ") {
            let char_col = SourceFile::utf16_col_to_char_idx(line_str, utf16_col);
            if let Some(q1_byte) = line_str.find('"') {
                if let Some(q2_rel) = line_str[q1_byte + 1..].find('"') {
                    let q1_char = line_str[..q1_byte].chars().count();
                    let q2_char = line_str[..q1_byte + 1 + q2_rel].chars().count();
                    if char_col >= q1_char && char_col <= q2_char {
                        let spec = &line_str[q1_byte + 1..q1_byte + 1 + q2_rel];
                        if spec.starts_with("./") || spec.starts_with("../") {
                            let cur_dir = st.path.parent().unwrap_or_else(|| Path::new("."));
                            if let Some(target_file) = resolve_module_path(spec, cur_dir, cur_dir) {
                                let target_uri = path_to_uri(&target_file);
                                return Some(format!(
                                    "{{\"uri\":{},\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":0,\"character\":0}}}}}}",
                                    json_str(&target_uri)
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    let ident = word_at_position(&st.text, line0, utf16_col, false)?;
    for item in &st.prog.items {
        let target_span = match item {
            Item::Function(f) if f.name == ident => Some(f.span),
            Item::Struct(s) if s.name == ident => Some(s.span),
            Item::Enum(e) if e.name == ident => Some(e.span),
            Item::Trait(tr) if tr.name == ident => Some(tr.span),
            Item::TypeAlias(ta) if ta.name == ident => Some(ta.span),
            Item::Const(c) if c.name == ident => Some(c.span),
            _ => None,
        };
        if let Some(sp) = target_span {
            let target_uri = if sp.file_id == st.entry_file_id {
                st.uri.clone()
            } else if let Some(sf) = st.sm.get(sp.file_id) {
                path_to_uri(&sf.path)
            } else {
                st.uri.clone()
            };
            let (l1, c1, l2, c2) = span_to_lsp_range(&st.sm, sp);
            return Some(format!(
                "{{\"uri\":{},\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
                json_str(&target_uri), l1, c1, l2, c2
            ));
        }
    }
    None
}

fn compute_completions(st: &DocState, line0: usize, utf16_col: usize) -> Vec<String> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();

    // Detect member completion after `<module>.` (e.g., `http.`, `sqlite.`, `json.`, `time.`)
    if let Some(line_str) = st.text.lines().nth(line0) {
        let char_col = SourceFile::utf16_col_to_char_idx(line_str, utf16_col);
        let prefix: String = line_str.chars().take(char_col).collect();
        if let Some(dot_idx) = prefix.rfind('.') {
            let before = &prefix[..dot_idx];
            let mod_name: String = before
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if !mod_name.is_empty() {
                let prefix_dot = format!("{}.", mod_name);
                let mut matched_mod = Vec::new();
                for doc in stdlib_docs() {
                    if let Some(member) = doc.symbol.strip_prefix(&prefix_dot) {
                        matched_mod.push(format!(
                            "{{\"label\":{},\"kind\":2,\"detail\":{},\"documentation\":{}}}",
                            json_str(member),
                            json_str(doc.signature),
                            json_str(doc.description)
                        ));
                    }
                }
                if !matched_mod.is_empty() {
                    return matched_mod;
                }
            }
        }
    }

    for kw in [
        "const", "let", "fn", "pure fn", "async fn", "comptime", "struct", "enum", "type",
        "trait", "impl", "match", "if", "else", "for", "while", "loop", "defer", "spawn",
        "await", "with", "catch", "requires", "ensures", "test", "import", "export",
    ] {
        seen.insert(kw.to_string());
        items.push(format!(
            "{{\"label\":{},\"kind\":14,\"detail\":\"zk 关键字\"}}",
            json_str(kw)
        ));
    }
    for doc in stdlib_docs() {
        if seen.insert(doc.symbol.to_string()) {
            items.push(format!(
                "{{\"label\":{},\"kind\":3,\"detail\":{},\"documentation\":{}}}",
                json_str(doc.symbol),
                json_str(doc.signature),
                json_str(doc.description)
            ));
        }
    }
    // Include symbols from current file AND all imported modules!
    for item in &st.prog.items {
        match item {
            Item::Function(f) if seen.insert(f.name.clone()) => {
                let intent = f
                    .attrs
                    .iter()
                    .find(|a| a.name == "intent")
                    .and_then(|a| a.args.first())
                    .cloned()
                    .unwrap_or_default();
                items.push(format!(
                    "{{\"label\":{},\"kind\":3,\"detail\":\"函数\",\"documentation\":{}}}",
                    json_str(&f.name),
                    json_str(&intent)
                ));
            }
            Item::Struct(s) if seen.insert(s.name.clone()) => items.push(format!(
                "{{\"label\":{},\"kind\":22,\"detail\":\"结构体\"}}",
                json_str(&s.name)
            )),
            Item::TypeAlias(t) if seen.insert(t.name.clone()) => items.push(format!(
                "{{\"label\":{},\"kind\":7,\"detail\":\"类型别名\"}}",
                json_str(&t.name)
            )),
            Item::Enum(e) if seen.insert(e.name.clone()) => items.push(format!(
                "{{\"label\":{},\"kind\":13,\"detail\":\"枚举\"}}",
                json_str(&e.name)
            )),
            Item::Trait(tr) if seen.insert(tr.name.clone()) => items.push(format!(
                "{{\"label\":{},\"kind\":7,\"detail\":\"Trait 接口\"}}",
                json_str(&tr.name)
            )),
            Item::Const(c) if seen.insert(c.name.clone()) => items.push(format!(
                "{{\"label\":{},\"kind\":21,\"detail\":\"常量\"}}",
                json_str(&c.name)
            )),
            _ => {}
        }
    }
    items
}

fn compute_formatting_edit(st: &DocState) -> Option<String> {
    let (prog, diags) = Parser::parse_source(&st.text, st.entry_file_id);
    if crate::diagnostic::has_errors(&diags) {
        return None;
    }
    let formatted = format_program(&prog);
    let end_line = st.text.lines().count() + 1;
    Some(format!(
        "{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{{\"line\":{},\"character\":0}}}},\"newText\":{}}}",
        end_line,
        json_str(&formatted)
    ))
}

fn compute_document_symbols(st: &DocState) -> Vec<String> {
    let mut syms = Vec::new();
    for item in &st.prog.items {
        let (name, kind, sp) = match item {
            Item::Function(f) if f.span.file_id == st.entry_file_id => (f.name.clone(), 12, f.span),
            Item::Struct(s) if s.span.file_id == st.entry_file_id => (s.name.clone(), 23, s.span),
            Item::Enum(e) if e.span.file_id == st.entry_file_id => (e.name.clone(), 10, e.span),
            Item::Trait(tr) if tr.span.file_id == st.entry_file_id => (tr.name.clone(), 11, tr.span),
            Item::Impl(im) if im.span.file_id == st.entry_file_id => (
                match &im.trait_name {
                    Some(t) => format!("impl {} for {}", t, im.target_type),
                    None => format!("impl {}", im.target_type),
                },
                11,
                im.span,
            ),
            Item::TypeAlias(t) if t.span.file_id == st.entry_file_id => (t.name.clone(), 5, t.span),
            Item::Const(c) if c.span.file_id == st.entry_file_id => (c.name.clone(), 14, c.span),
            Item::Test(t) if t.span.file_id == st.entry_file_id => (format!("test \"{}\"", t.name), 12, t.span),
            _ => continue,
        };
        let (l1, c1, l2, c2) = span_to_lsp_range(&st.sm, sp);
        syms.push(format!(
            "{{\"name\":{},\"kind\":{},\"range\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}},\"selectionRange\":{{\"start\":{{\"line\":{},\"character\":{}}},\"end\":{{\"line\":{},\"character\":{}}}}}}}",
            json_str(&name), kind, l1, c1, l2, c2, l1, c1, l2, c2
        ));
    }
    syms
}

fn span_to_lsp_range(sm: &SourceMap, sp: Span) -> (usize, usize, usize, usize) {
    if let Some(f) = sm.get(sp.file_id) {
        let (l1, c1) = f.line_col_utf16(sp.start);
        let (l2, c2) = f.line_col_utf16(sp.end.max(sp.start));
        (l1, c1, l2, c2)
    } else {
        (0, 0, 0, 1)
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn uri_to_path(uri: &str) -> PathBuf {
    let raw = uri
        .strip_prefix("file:///")
        .or_else(|| uri.strip_prefix("file://"))
        .unwrap_or(uri);
    let mut decoded = percent_decode(raw);
    if cfg!(windows) {
        // Handle `/d:/path` or `d:/path` cleanly
        if decoded.starts_with('/') && decoded.as_bytes().get(2) == Some(&b':') {
            decoded.remove(0);
        }
        PathBuf::from(decoded.replace('/', "\\"))
    } else {
        if uri.starts_with("file:///") && !decoded.starts_with('/') {
            decoded.insert(0, '/');
        }
        PathBuf::from(decoded)
    }
}

fn path_to_uri(p: &Path) -> String {
    let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut s = canon.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    let mut enc = String::with_capacity(s.len() + 16);
    for b in s.bytes() {
        match b {
            b' ' => enc.push_str("%20"),
            b'#' => enc.push_str("%23"),
            b'%' => enc.push_str("%25"),
            b'?' => enc.push_str("%3F"),
            _ => enc.push(b as char),
        }
    }
    if enc.starts_with('/') {
        format!("file://{}", enc)
    } else {
        format!("file:///{}", enc)
    }
}

fn read_lsp_message(reader: &mut impl BufRead) -> Option<String> {
    let mut content_len: usize = 0;
    loop {
        let mut header = String::new();
        let n = reader.read_line(&mut header).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(v) = trimmed
            .strip_prefix("Content-Length:")
            .or_else(|| trimmed.strip_prefix("content-length:"))
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    if content_len == 0 {
        return None;
    }
    let mut buf = vec![0u8; content_len];
    reader.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

fn write_lsp_message(writer: &mut impl Write, json: &str) {
    let _ = write!(writer, "Content-Length: {}\r\n\r\n{}", json.len(), json);
    let _ = writer.flush();
}

// ==================== Spec-Compliant Zero-Dependency Recursive JSON Parser ====================

#[derive(Debug, Clone)]
enum LspJson {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Array(Vec<LspJson>),
    Object(Vec<(String, LspJson)>),
}

impl LspJson {
    fn get(&self, key: &str) -> Option<&LspJson> {
        if let LspJson::Object(entries) = self {
            for (k, v) in entries {
                if k == key {
                    return Some(v);
                }
            }
        }
        None
    }

    fn get_str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            LspJson::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn get_i64(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            LspJson::Num(n) => n.parse::<i64>().ok(),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[LspJson]> {
        match self {
            LspJson::Array(v) => Some(v.as_slice()),
            _ => None,
        }
    }
}

fn json_id_literal(v: &LspJson) -> String {
    match v {
        LspJson::Num(n) => n.clone(),
        LspJson::Str(s) => json_str(s),
        _ => "null".into(),
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn parse_val(&mut self) -> Option<LspJson> {
        self.skip_ws();
        let b = *self.bytes.get(self.pos)?;
        match b {
            b'"' => self.parse_str().map(LspJson::Str),
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b't' => {
                if self.bytes[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Some(LspJson::Bool(true))
                } else {
                    None
                }
            }
            b'f' => {
                if self.bytes[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Some(LspJson::Bool(false))
                } else {
                    None
                }
            }
            b'n' => {
                if self.bytes[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Some(LspJson::Null)
                } else {
                    None
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = self.pos;
                if self.bytes[self.pos] == b'-' {
                    self.pos += 1;
                }
                while self.pos < self.bytes.len()
                    && matches!(self.bytes[self.pos], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    self.pos += 1;
                }
                let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                Some(LspJson::Num(s.to_string()))
            }
            _ => None,
        }
    }

    fn parse_str(&mut self) -> Option<String> {
        if *self.bytes.get(self.pos)? != b'"' {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Some(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            if let Some(low) = self.parse_hex4() {
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let cp = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(cp) {
                                        out.push(ch);
                                    }
                                    continue;
                                }
                            }
                        }
                        if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other as char),
                }
            } else {
                // Fast-copy UTF-8 slice up to next `"` or `\`
                let start = self.pos;
                while self.pos < self.bytes.len()
                    && self.bytes[self.pos] != b'"'
                    && self.bytes[self.pos] != b'\\'
                {
                    self.pos += 1;
                }
                let seg = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
                out.push_str(seg);
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        if self.pos + 4 > self.bytes.len() {
            return None;
        }
        let mut val = 0u16;
        for i in 0..4 {
            let d = hex_val(self.bytes[self.pos + i])? as u16;
            val = (val << 4) | d;
        }
        self.pos += 4;
        Some(val)
    }

    fn parse_obj(&mut self) -> Option<LspJson> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Some(LspJson::Object(entries));
        }
        loop {
            self.skip_ws();
            let k = self.parse_str()?;
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return None;
            }
            self.pos += 1;
            let v = self.parse_val()?;
            entries.push((k, v));
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b'}') => {
                    self.pos += 1;
                    return Some(LspJson::Object(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_arr(&mut self) -> Option<LspJson> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Some(LspJson::Array(items));
        }
        loop {
            let v = self.parse_val()?;
            items.push(v);
            self.skip_ws();
            match self.bytes.get(self.pos) {
                Some(&b',') => self.pos += 1,
                Some(&b']') => {
                    self.pos += 1;
                    return Some(LspJson::Array(items));
                }
                _ => return None,
            }
        }
    }
}

fn parse_json(s: &str) -> Option<LspJson> {
    let mut p = JsonParser {
        bytes: s.as_bytes(),
        pos: 0,
    };
    p.parse_val()
}
