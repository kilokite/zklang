use std::fs;
use std::path::Path;

use crate::types::Type;

#[derive(Debug, Clone)]
pub struct CProto {
    pub name: String,
    pub params: Vec<(String, Type)>,
    pub ret: Type,
}

/// Lightweight zero-dependency C header prototype parser.
/// Powers true zero-glue `import c "my_header.h"` without manual `extern c fn` boilerplate!
pub fn parse_c_header_protos(header_path: &Path) -> Vec<CProto> {
    let Ok(src) = fs::read_to_string(header_path) else {
        return Vec::new();
    };
    let mut protos = Vec::new();

    // Strip /* ... */ and // comments
    let cleaned = strip_c_comments(&src);

    for raw_line in cleaned.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("typedef") || line.starts_with("struct") {
            continue;
        }
        // Look for function header pattern: `[static] [inline] [extern] <ret> <name>(<params>)`
        let Some(lp) = line.find('(') else { continue };
        let Some(rp) = line[lp..].find(')') else { continue };
        let rp = lp + rp;
        let after_rp = line[rp + 1..].trim();
        if !(after_rp.starts_with('{') || after_rp.starts_with(';')) {
            continue;
        }

        let prefix = line[..lp].trim();
        let tokens: Vec<&str> = prefix
            .split_whitespace()
            .filter(|t| !matches!(*t, "static" | "inline" | "__inline" | "extern" | "const" | "unsigned" | "signed"))
            .collect();
        if tokens.len() < 2 {
            continue;
        }
        let mut fn_name = tokens.last().unwrap().to_string();
        let mut ret_str = tokens[..tokens.len() - 1].join(" ");
        while fn_name.starts_with('*') {
            ret_str.push('*');
            fn_name.remove(0);
        }
        if fn_name.is_empty() || !fn_name.chars().next().unwrap().is_alphabetic() && !fn_name.starts_with('_') {
            continue;
        }
        if matches!(fn_name.as_str(), "if" | "while" | "for" | "switch" | "return" | "sizeof") {
            continue;
        }

        let Some(ret_ty) = map_c_type(&ret_str, prefix.contains("char*")) else {
            continue;
        };

        let params_raw = line[lp + 1..rp].trim();
        let mut params = Vec::new();
        let mut ok = true;
        if !params_raw.is_empty() && params_raw != "void" {
            for (idx, p) in params_raw.split(',').enumerate() {
                let pt = p.trim();
                if pt.is_empty() || pt == "..." {
                    ok = false;
                    break;
                }
                let ptoks: Vec<&str> = pt
                    .split_whitespace()
                    .filter(|t| !matches!(*t, "const" | "unsigned" | "signed" | "register"))
                    .collect();
                if ptoks.is_empty() {
                    ok = false;
                    break;
                }
                let (pty_s, pname) = if ptoks.len() == 1 {
                    (ptoks[0].to_string(), format!("arg{}", idx))
                } else {
                    let mut nm = ptoks.last().unwrap().to_string();
                    let mut ts = ptoks[..ptoks.len() - 1].join(" ");
                    while nm.starts_with('*') {
                        ts.push('*');
                        nm.remove(0);
                    }
                    (ts, nm)
                };
                if let Some(zk_t) = map_c_type(&pty_s, pt.contains("char*") || pt.contains("char *")) {
                    params.push((pname, zk_t));
                } else {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            protos.push(CProto {
                name: fn_name,
                params,
                ret: ret_ty,
            });
        }
    }

    protos
}

fn map_c_type(raw: &str, is_char_ptr: bool) -> Option<Type> {
    if is_char_ptr || raw.contains("char*") || raw.contains("char *") {
        return Some(Type::Str);
    }
    let norm = raw.replace(' ', "");
    match norm.as_str() {
        "void" => Some(Type::Void),
        "bool" | "_Bool" => Some(Type::Bool),
        "int" | "int32_t" | "int64_t" | "uint32_t" | "uint64_t" | "long" | "longlong" | "size_t" | "ssize_t" | "short" => {
            Some(Type::Int)
        }
        "float" | "double" => Some(Type::Float),
        _ => None,
    }
}

fn strip_c_comments(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}
