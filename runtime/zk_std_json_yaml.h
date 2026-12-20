#ifndef ZK_STD_JSON_YAML_H
#define ZK_STD_JSON_YAML_H

#include "zk_runtime.h"

/* ==================== Native Fast JSON Engine ==================== */

typedef struct zk_json {
    zk_str raw;
} zk_json;

ZK_DEFINE_RESULT(zk_res_json_str, zk_json, zk_str)

static inline const char* zk_json_skip_ws(const char* p, const char* end) {
    while (p < end && (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n')) p++;
    return p;
}

static inline const char* zk_json_skip_val(const char* p, const char* end);

static inline const char* zk_json_skip_str(const char* p, const char* end) {
    if (p >= end || *p != '"') return NULL;
    p++;
    while (p < end) {
        if (*p == '\\') { p += 2; continue; }
        if (*p == '"') return p + 1;
        p++;
    }
    return NULL;
}

static inline const char* zk_json_skip_val(const char* p, const char* end) {
    p = zk_json_skip_ws(p, end);
    if (p >= end) return NULL;
    if (*p == '"') return zk_json_skip_str(p, end);
    if (*p == '{') {
        p++;
        p = zk_json_skip_ws(p, end);
        if (p < end && *p == '}') return p + 1;
        while (p < end) {
            p = zk_json_skip_ws(p, end);
            p = zk_json_skip_str(p, end);
            if (!p) return NULL;
            p = zk_json_skip_ws(p, end);
            if (p >= end || *p != ':') return NULL;
            p = zk_json_skip_val(p + 1, end);
            if (!p) return NULL;
            p = zk_json_skip_ws(p, end);
            if (p < end && *p == ',') { p++; continue; }
            if (p < end && *p == '}') return p + 1;
            return NULL;
        }
        return NULL;
    }
    if (*p == '[') {
        p++;
        p = zk_json_skip_ws(p, end);
        if (p < end && *p == ']') return p + 1;
        while (p < end) {
            p = zk_json_skip_val(p, end);
            if (!p) return NULL;
            p = zk_json_skip_ws(p, end);
            if (p < end && *p == ',') { p++; continue; }
            if (p < end && *p == ']') return p + 1;
            return NULL;
        }
        return NULL;
    }
    if (end - p >= 4 && memcmp(p, "true", 4) == 0) return p + 4;
    if (end - p >= 5 && memcmp(p, "false", 5) == 0) return p + 5;
    if (end - p >= 4 && memcmp(p, "null", 4) == 0) return p + 4;
    if (*p == '-' || isdigit((unsigned char)*p)) {
        if (*p == '-') p++;
        const char* st = p;
        while (p < end && isdigit((unsigned char)*p)) p++;
        if (p == st) return NULL;
        if (p < end && *p == '.') { p++; while (p < end && isdigit((unsigned char)*p)) p++; }
        if (p < end && (*p == 'e' || *p == 'E')) {
            p++;
            if (p < end && (*p == '+' || *p == '-')) p++;
            while (p < end && isdigit((unsigned char)*p)) p++;
        }
        return p;
    }
    return NULL;
}

static inline zk_res_json_str zk_json_parse(zk_str input) {
    const char* end = input.ptr + input.len;
    const char* after = zk_json_skip_val(input.ptr, end);
    if (!after) return zk_res_json_str_err(zk_str_from_cstr("JSON 语法解析失败"));
    after = zk_json_skip_ws(after, end);
    if (after != end) return zk_res_json_str_err(zk_str_from_cstr("JSON 末尾存在多余内容"));
    zk_json j;
    j.raw = zk_str_clone(input);
    return zk_res_json_str_ok(j);
}

static inline zk_json zk_json_literal(zk_str raw) {
    zk_json j;
    j.raw = zk_str_clone(raw);
    return j;
}

static inline zk_str zk_json_find_raw_field(zk_str raw, zk_str key) {
    const char* p = raw.ptr;
    const char* end = raw.ptr + raw.len;
    p = zk_json_skip_ws(p, end);
    if (p >= end || *p != '{') return zk_str_lit("", 0);
    p++;
    while (p < end) {
        p = zk_json_skip_ws(p, end);
        if (p >= end || *p == '}') break;
        const char* kstart = p + 1;
        const char* kend = zk_json_skip_str(p, end);
        if (!kend) break;
        zk_str kstr = zk_str_lit(kstart, (int64_t)((kend - 1) - kstart));
        p = zk_json_skip_ws(kend, end);
        if (p >= end || *p != ':') break;
        p = zk_json_skip_ws(p + 1, end);
        const char* vstart = p;
        const char* vend = zk_json_skip_val(p, end);
        if (!vend) break;
        if (zk_str_eq(kstr, key)) {
            return zk_str_copy_buf(vstart, (int64_t)(vend - vstart));
        }
        p = zk_json_skip_ws(vend, end);
        if (p < end && *p == ',') p++;
    }
    return zk_str_lit("", 0);
}

static inline zk_str zk_json_unescape(zk_str v) {
    if (v.len >= 2 && v.ptr[0] == '"' && v.ptr[v.len - 1] == '"') {
        char* buf = (char*)malloc((size_t)(v.len * 3 + 4));
        int64_t out = 0;
        for (int64_t i = 1; i < v.len - 1; i++) {
            if (v.ptr[i] == '\\' && i + 1 < v.len - 1) {
                i++;
                switch (v.ptr[i]) {
                    case 'n': buf[out++] = '\n'; break;
                    case 'r': buf[out++] = '\r'; break;
                    case 't': buf[out++] = '\t'; break;
                    case 'b': buf[out++] = '\b'; break;
                    case 'f': buf[out++] = '\f'; break;
                    case '"': buf[out++] = '"'; break;
                    case '\\': buf[out++] = '\\'; break;
                    case '/': buf[out++] = '/'; break;
                    case 'u': {
                        if (i + 4 < v.len - 1) {
                            unsigned int cp = 0;
                            bool ok = true;
                            for (int k = 1; k <= 4; k++) {
                                int nb = zk_hex_nibble(v.ptr[i + k]);
                                if (nb < 0) { ok = false; break; }
                                cp = (cp << 4) | (unsigned int)nb;
                            }
                            if (ok) {
                                i += 4;
                                if (cp < 0x80) {
                                    buf[out++] = (char)cp;
                                } else if (cp < 0x800) {
                                    buf[out++] = (char)(0xC0 | (cp >> 6));
                                    buf[out++] = (char)(0x80 | (cp & 0x3F));
                                } else {
                                    buf[out++] = (char)(0xE0 | (cp >> 12));
                                    buf[out++] = (char)(0x80 | ((cp >> 6) & 0x3F));
                                    buf[out++] = (char)(0x80 | (cp & 0x3F));
                                }
                                break;
                            }
                        }
                        buf[out++] = 'u';
                        break;
                    }
                    default: buf[out++] = v.ptr[i]; break;
                }
            } else {
                buf[out++] = v.ptr[i];
            }
        }
        buf[out] = '\0';
        return zk_str_lit(buf, out);
    }
    return v;
}

static inline bool zk_json_has(zk_json j, zk_str key) {
    return zk_json_find_raw_field(j.raw, key).len > 0;
}

static inline zk_str zk_json_get_raw(zk_json j, zk_str key) {
    return zk_json_find_raw_field(j.raw, key);
}

static inline zk_json zk_json_get_val(zk_json j, zk_str key) {
    zk_str r = zk_json_find_raw_field(j.raw, key);
    return zk_json_literal(r.len > 0 ? r : zk_str_lit("null", 4));
}

static inline int64_t zk_json_array_len(zk_json j) {
    const char* p = j.raw.ptr;
    const char* end = j.raw.ptr + j.raw.len;
    p = zk_json_skip_ws(p, end);
    if (p >= end || *p != '[') return 0;
    p = zk_json_skip_ws(p + 1, end);
    if (p < end && *p == ']') return 0;
    int64_t cnt = 0;
    while (p < end) {
        p = zk_json_skip_val(p, end);
        if (!p) break;
        cnt++;
        p = zk_json_skip_ws(p, end);
        if (p < end && *p == ',') { p++; continue; }
        break;
    }
    return cnt;
}

static inline zk_json zk_json_array_at(zk_json j, int64_t idx) {
    const char* p = j.raw.ptr;
    const char* end = j.raw.ptr + j.raw.len;
    p = zk_json_skip_ws(p, end);
    if (p >= end || *p != '[' || idx < 0) return zk_json_literal(zk_str_lit("null", 4));
    p = zk_json_skip_ws(p + 1, end);
    if (p < end && *p == ']') return zk_json_literal(zk_str_lit("null", 4));
    int64_t cur = 0;
    while (p < end) {
        p = zk_json_skip_ws(p, end);
        const char* vstart = p;
        const char* vend = zk_json_skip_val(p, end);
        if (!vend) break;
        if (cur == idx) {
            return zk_json_literal(zk_str_copy_buf(vstart, (int64_t)(vend - vstart)));
        }
        cur++;
        p = zk_json_skip_ws(vend, end);
        if (p < end && *p == ',') { p++; continue; }
        break;
    }
    return zk_json_literal(zk_str_lit("null", 4));
}

static inline zk_str zk_json_get_str(zk_json j, zk_str key) {
    zk_str raw = zk_json_find_raw_field(j.raw, key);
    if (raw.len == 0 || zk_str_eq(raw, zk_str_lit("null", 4))) return zk_str_lit("", 0);
    return zk_json_unescape(raw);
}

static inline int64_t zk_json_get_int(zk_json j, zk_str key) {
    zk_str v = zk_json_find_raw_field(j.raw, key);
    if (v.len == 0 || zk_str_eq(v, zk_str_lit("null", 4))) return 0;
    return (int64_t)strtoll(zk_str_cstr(v), NULL, 10);
}

static inline bool zk_json_get_bool(zk_json j, zk_str key) {
    zk_str v = zk_json_find_raw_field(j.raw, key);
    return zk_str_eq(v, zk_str_lit("true", 4));
}

static inline zk_str zk_json_escape_str(zk_str s) {
    size_t cap = (size_t)(s.len * 6 + 8);
    char* buf = (char*)malloc(cap);
    size_t out = 0;
    buf[out++] = '"';
    for (int64_t i = 0; i < s.len; i++) {
        unsigned char c = (unsigned char)s.ptr[i];
        switch (c) {
            case '"': buf[out++] = '\\'; buf[out++] = '"'; break;
            case '\\': buf[out++] = '\\'; buf[out++] = '\\'; break;
            case '\n': buf[out++] = '\\'; buf[out++] = 'n'; break;
            case '\r': buf[out++] = '\\'; buf[out++] = 'r'; break;
            case '\t': buf[out++] = '\\'; buf[out++] = 't'; break;
            case '\b': buf[out++] = '\\'; buf[out++] = 'b'; break;
            case '\f': buf[out++] = '\\'; buf[out++] = 'f'; break;
            default:
                if (c < 0x20) {
                    int n = snprintf(buf + out, 8, "\\u%04x", (unsigned int)c);
                    out += (size_t)n;
                } else {
                    buf[out++] = (char)c;
                }
                break;
        }
    }
    buf[out++] = '"';
    buf[out] = '\0';
    return zk_str_lit(buf, (int64_t)out);
}

static inline zk_str zk_json_stringify_val(zk_json j) {
    return zk_str_clone(j.raw);
}

/* ==================== Native YAML Parser & Lookup ==================== */

static inline zk_str zk_yaml_get(zk_str yaml_text, zk_str dot_key) {
    /* Supports flat keys (`name`) and nested dot-paths (`server.port`) with 2-space/4-space indentation */
    zk_arr_str lines = zk_str_split(yaml_text, zk_str_lit("\n", 1));
    char prefix_stack[8][64];
    int indent_stack[8];
    int depth = 0;

    for (int64_t i = 0; i < lines.len; i++) {
        zk_str line = lines.data[i];
        int ind = 0;
        while (ind < line.len && (line.ptr[ind] == ' ' || line.ptr[ind] == '\t')) ind++;
        zk_str trimmed = zk_str_trim(line);
        if (trimmed.len == 0 || trimmed.ptr[0] == '#') continue;

        /* Find ':' separator */
        int64_t colon = -1;
        for (int64_t c = 0; c < trimmed.len; c++) {
            if (trimmed.ptr[c] == ':') { colon = c; break; }
        }
        if (colon <= 0) continue;

        while (depth > 0 && indent_stack[depth - 1] >= ind) depth--;

        zk_str k = zk_str_trim(zk_str_copy_buf(trimmed.ptr, colon));
        zk_str v = zk_str_trim(zk_str_copy_buf(trimmed.ptr + colon + 1, trimmed.len - colon - 1));
        /* Strip inline comments unless quoted */
        if (v.len > 0 && v.ptr[0] != '"' && v.ptr[0] != '\'') {
            for (int64_t c = 0; c < v.len; c++) {
                if (v.ptr[c] == '#') {
                    v = zk_str_trim(zk_str_copy_buf(v.ptr, c));
                    break;
                }
            }
        }
        if (v.len >= 2 && ((v.ptr[0] == '"' && v.ptr[v.len - 1] == '"') ||
                           (v.ptr[0] == '\'' && v.ptr[v.len - 1] == '\''))) {
            v = zk_str_copy_buf(v.ptr + 1, v.len - 2);
        }

        char full_key[512];
        full_key[0] = '\0';
        for (int d = 0; d < depth; d++) {
            strcat(full_key, prefix_stack[d]);
            strcat(full_key, ".");
        }
        strncat(full_key, k.ptr, (size_t)(k.len < 60 ? k.len : 60));

        if (v.len == 0) {
            if (depth < 8) {
                int64_t clen = k.len < 63 ? k.len : 63;
                memcpy(prefix_stack[depth], k.ptr, (size_t)clen);
                prefix_stack[depth][clen] = '\0';
                indent_stack[depth] = ind;
                depth++;
            }
        } else {
            if (zk_str_eq(zk_str_from_cstr(full_key), dot_key)) {
                return v;
            }
        }
    }
    return zk_str_lit("", 0);
}

static inline zk_str zk_yaml_parse_to_json(zk_str yaml_text) {
    zk_arr_str lines = zk_str_split(yaml_text, zk_str_lit("\n", 1));
    zk_str out = zk_str_lit("{", 1);
    bool first = true;
    for (int64_t i = 0; i < lines.len; i++) {
        zk_str trimmed = zk_str_trim(lines.data[i]);
        if (trimmed.len == 0 || trimmed.ptr[0] == '#') continue;
        int64_t colon = -1;
        for (int64_t c = 0; c < trimmed.len; c++) {
            if (trimmed.ptr[c] == ':') { colon = c; break; }
        }
        if (colon <= 0) continue;
        zk_str k = zk_str_trim(zk_str_copy_buf(trimmed.ptr, colon));
        zk_str v = zk_str_trim(zk_str_copy_buf(trimmed.ptr + colon + 1, trimmed.len - colon - 1));
        if (v.len == 0) continue;
        if (v.len >= 2 && (v.ptr[0] == '"' || v.ptr[0] == '\'')) {
            v = zk_str_copy_buf(v.ptr + 1, v.len - 2);
        }
        if (!first) out = zk_str_concat(out, zk_str_lit(",", 1));
        first = false;
        out = zk_str_concat(out, zk_json_escape_str(k));
        out = zk_str_concat(out, zk_str_lit(":", 1));
        out = zk_str_concat(out, zk_json_escape_str(v));
    }
    return zk_str_concat(out, zk_str_lit("}", 1));
}

#endif
