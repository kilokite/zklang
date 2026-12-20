/// TypeScript `.d.ts` -> Strongly-Typed `zk` Binding Generator (`zk dts <file.d.ts>`).
/// Translates TS interfaces, type aliases, and declared functions into idiomatic `.zk`
/// structural types and typed `std:js` bridge wrappers.
pub fn generate_zk_bindings_from_dts(dts_src: &str, module_spec: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "// 自动由 `zk dts` 从 TypeScript `.d.ts` 生成（目标 JS 模块: {}）\n",
        module_spec
    ));
    out.push_str("import { js, json } from \"std\"\n\n");

    let lines: Vec<&str> = dts_src.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with("/*") || line.starts_with('*') {
            i += 1;
            continue;
        }

        // `export interface Foo { ... }` or `interface Foo { ... }`
        let rest_iface = line
            .strip_prefix("export ")
            .unwrap_or(line)
            .strip_prefix("interface ");
        if let Some(after) = rest_iface {
            let name = after
                .split(|c: char| c.is_whitespace() || c == '{' || c == '<')
                .next()
                .unwrap_or("Unknown");
            let mut fields = Vec::new();
            i += 1;
            while i < lines.len() {
                let fl = lines[i].trim();
                if fl.starts_with('}') {
                    i += 1;
                    break;
                }
                let cleaned = fl.trim_end_matches(';').trim_end_matches(',');
                if let Some((k, v)) = cleaned.split_once(':') {
                    let key = k.trim().trim_end_matches('?');
                    let opt = k.trim().ends_with('?');
                    let zk_ty = map_ts_type(v.trim());
                    if opt {
                        fields.push(format!("  {}: {}?,", key, zk_ty));
                    } else {
                        fields.push(format!("  {}: {},", key, zk_ty));
                    }
                }
                i += 1;
            }
            out.push_str(&format!("export type {} = {{\n{}\n}}\n\n", name, fields.join("\n")));
            continue;
        }

        // `export type Foo = ...;`
        let rest_type = line
            .strip_prefix("export ")
            .unwrap_or(line)
            .strip_prefix("type ");
        if let Some(after) = rest_type {
            if let Some((lhs, rhs)) = after.trim_end_matches(';').split_once('=') {
                out.push_str(&format!(
                    "export type {} = {}\n\n",
                    lhs.trim(),
                    map_ts_type(rhs.trim())
                ));
            }
            i += 1;
            continue;
        }

        // `export declare function foo(a: string, b: number): string;`
        let mut fn_line = line;
        for pre in ["export ", "declare "] {
            if let Some(s) = fn_line.strip_prefix(pre) {
                fn_line = s.trim_start();
            }
        }
        if let Some(after_fn) = fn_line.strip_prefix("function ") {
            if let Some(lp) = after_fn.find('(') {
                let fname = after_fn[..lp].trim();
                if let Some(rp) = after_fn.rfind(')') {
                    let params_raw = &after_fn[lp + 1..rp];
                    let ret_raw = after_fn[rp + 1..]
                        .trim()
                        .trim_start_matches(':')
                        .trim_end_matches(';')
                        .trim();
                    let ret_zk = if ret_raw.is_empty() {
                        "string".into()
                    } else {
                        map_ts_type(ret_raw)
                    };

                    let mut zk_params = Vec::new();
                    let mut js_arg_parts = Vec::new();
                    for p in params_raw.split(',') {
                        let pt = p.trim();
                        if pt.is_empty() {
                            continue;
                        }
                        if let Some((pn, pty)) = pt.split_once(':') {
                            let pname = pn.trim().trim_end_matches('?');
                            let zty = map_ts_type(pty.trim());
                            zk_params.push(format!("{}: {}", pname, zty));
                            if zty == "string" {
                                js_arg_parts.push(format!("${{json.stringify({})}}", pname));
                            } else {
                                js_arg_parts.push(format!("${{{}}}", pname));
                            }
                        }
                    }

                    out.push_str(&format!(
                        "@intent(\"自动绑定 JS 函数 `{}.{}`\")\nexport fn {}({}): string ! string {{\n  const args = `[{}]`\n  js.eval(`const m = require('{}'); return m.{}(...${{args}});`)\n}}\n\n",
                        module_spec,
                        fname,
                        fname,
                        zk_params.join(", "),
                        js_arg_parts.join(", "),
                        module_spec,
                        fname
                    ));
                    let _ = ret_zk;
                }
            }
        }

        i += 1;
    }

    out
}

fn map_ts_type(ts: &str) -> String {
    let t = ts.trim();
    if let Some(inner) = t.strip_prefix("Promise<").and_then(|s| s.strip_suffix('>')) {
        return map_ts_type(inner);
    }
    if let Some(inner) = t.strip_prefix("Array<").and_then(|s| s.strip_suffix('>')) {
        return format!("{}[]", map_ts_type(inner));
    }
    if let Some(inner) = t.strip_suffix("[]") {
        return format!("{}[]", map_ts_type(inner));
    }
    if t.contains('|') {
        let parts: Vec<String> = t.split('|').map(|p| map_ts_type(p.trim())).collect();
        return parts.join(" | ");
    }
    if t.contains('&') {
        let parts: Vec<String> = t.split('&').map(|p| map_ts_type(p.trim())).collect();
        return parts.join(" & ");
    }
    match t {
        "number" => "f64".into(),
        "bigint" => "i64".into(),
        "string" => "string".into(),
        "boolean" => "bool".into(),
        "void" | "undefined" => "void".into(),
        "null" => "null".into(),
        other => other.to_string(),
    }
}
