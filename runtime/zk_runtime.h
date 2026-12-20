#ifndef ZK_RUNTIME_H
#define ZK_RUNTIME_H

#ifndef _CRT_SECURE_NO_WARNINGS
#define _CRT_SECURE_NO_WARNINGS
#endif

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <direct.h>
#include <io.h>
#ifdef _MSC_VER
#pragma comment(lib, "ws2_32.lib")
#pragma comment(lib, "bcrypt.lib")
#endif
#else
#include <unistd.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <pthread.h>
#endif

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <math.h>
#include <time.h>

/* ==================== Core String Type ==================== */

typedef struct zk_str {
    const char* ptr;
    int64_t len;
} zk_str;

static inline zk_str zk_str_lit(const char* s, int64_t len) {
    zk_str r;
    r.ptr = s ? s : "";
    r.len = len;
    return r;
}

static inline zk_str zk_str_from_cstr(const char* s) {
    if (!s) return zk_str_lit("", 0);
    return zk_str_lit(s, (int64_t)strlen(s));
}

static inline zk_str zk_str_copy_buf(const char* s, int64_t len) {
    char* buf = (char*)malloc((size_t)(len + 1));
    if (len > 0 && s) memcpy(buf, s, (size_t)len);
    buf[len] = '\0';
    return zk_str_lit(buf, len);
}

static inline zk_str zk_str_clone(zk_str s) {
    return zk_str_copy_buf(s.ptr, s.len);
}

static inline const char* zk_str_cstr(zk_str s) {
    if (!s.ptr) return "";
    if (s.ptr[s.len] == '\0') return s.ptr;
    return zk_str_copy_buf(s.ptr, s.len).ptr;
}

static inline zk_str zk_str_concat(zk_str a, zk_str b) {
    int64_t total = a.len + b.len;
    char* buf = (char*)malloc((size_t)(total + 1));
    if (a.len > 0) memcpy(buf, a.ptr, (size_t)a.len);
    if (b.len > 0) memcpy(buf + a.len, b.ptr, (size_t)b.len);
    buf[total] = '\0';
    return zk_str_lit(buf, total);
}

static inline bool zk_str_eq(zk_str a, zk_str b) {
    if (a.len != b.len) return false;
    if (a.len == 0) return true;
    return memcmp(a.ptr, b.ptr, (size_t)a.len) == 0;
}

static inline bool zk_str_contains(zk_str s, zk_str sub) {
    if (sub.len == 0) return true;
    if (sub.len > s.len) return false;
    for (int64_t i = 0; i <= s.len - sub.len; i++) {
        if (memcmp(s.ptr + i, sub.ptr, (size_t)sub.len) == 0) return true;
    }
    return false;
}

static inline int64_t zk_str_index_of(zk_str s, zk_str sub) {
    if (sub.len == 0) return 0;
    if (sub.len > s.len) return -1;
    for (int64_t i = 0; i <= s.len - sub.len; i++) {
        if (memcmp(s.ptr + i, sub.ptr, (size_t)sub.len) == 0) return i;
    }
    return -1;
}

static inline int zk_hex_nibble(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

static inline zk_str zk_str_url_decode(zk_str s) {
    char* buf = (char*)malloc((size_t)(s.len + 1));
    int64_t out = 0;
    for (int64_t i = 0; i < s.len; i++) {
        if (s.ptr[i] == '+') {
            buf[out++] = ' ';
        } else if (s.ptr[i] == '%' && i + 2 < s.len) {
            int hi = zk_hex_nibble(s.ptr[i + 1]);
            int lo = zk_hex_nibble(s.ptr[i + 2]);
            if (hi >= 0 && lo >= 0) {
                buf[out++] = (char)((hi << 4) | lo);
                i += 2;
            } else {
                buf[out++] = s.ptr[i];
            }
        } else {
            buf[out++] = s.ptr[i];
        }
    }
    buf[out] = '\0';
    return zk_str_lit(buf, out);
}

static inline zk_str zk_str_html_escape(zk_str s) {
    size_t cap = (size_t)(s.len * 6 + 16);
    char* buf = (char*)malloc(cap);
    size_t out = 0;
    for (int64_t i = 0; i < s.len; i++) {
        const char* rep = NULL;
        switch (s.ptr[i]) {
            case '&': rep = "&amp;"; break;
            case '<': rep = "&lt;"; break;
            case '>': rep = "&gt;"; break;
            case '"': rep = "&quot;"; break;
            case '\'': rep = "&#39;"; break;
            default: break;
        }
        if (rep) {
            size_t rl = strlen(rep);
            memcpy(buf + out, rep, rl);
            out += rl;
        } else {
            buf[out++] = s.ptr[i];
        }
    }
    buf[out] = '\0';
    return zk_str_lit(buf, (int64_t)out);
}

static inline bool zk_str_starts_with(zk_str s, zk_str pre) {
    if (pre.len > s.len) return false;
    return memcmp(s.ptr, pre.ptr, (size_t)pre.len) == 0;
}

static inline bool zk_str_ends_with(zk_str s, zk_str suf) {
    if (suf.len > s.len) return false;
    return memcmp(s.ptr + s.len - suf.len, suf.ptr, (size_t)suf.len) == 0;
}

static inline zk_str zk_str_upper(zk_str s) {
    char* buf = (char*)malloc((size_t)(s.len + 1));
    for (int64_t i = 0; i < s.len; i++) {
        buf[i] = (char)toupper((unsigned char)s.ptr[i]);
    }
    buf[s.len] = '\0';
    return zk_str_lit(buf, s.len);
}

static inline zk_str zk_str_lower(zk_str s) {
    char* buf = (char*)malloc((size_t)(s.len + 1));
    for (int64_t i = 0; i < s.len; i++) {
        buf[i] = (char)tolower((unsigned char)s.ptr[i]);
    }
    buf[s.len] = '\0';
    return zk_str_lit(buf, s.len);
}

static inline zk_str zk_str_trim(zk_str s) {
    int64_t st = 0, en = s.len;
    while (st < en && isspace((unsigned char)s.ptr[st])) st++;
    while (en > st && isspace((unsigned char)s.ptr[en - 1])) en--;
    return zk_str_copy_buf(s.ptr + st, en - st);
}

static inline zk_str zk_str_slice(zk_str s, int64_t start, int64_t end, bool has_end, bool inclusive) {
    if (start < 0) start = s.len + start;
    if (start < 0) start = 0;
    if (start > s.len) start = s.len;
    int64_t e = has_end ? end : s.len;
    if (e < 0) e = s.len + e;
    if (inclusive && has_end) e += 1;
    if (e < start) e = start;
    if (e > s.len) e = s.len;
    return zk_str_copy_buf(s.ptr + start, e - start);
}

static inline zk_str zk_str_replace(zk_str s, zk_str from, zk_str to) {
    if (from.len == 0) return zk_str_clone(s);
    size_t cap = (size_t)(s.len + 32);
    char* buf = (char*)malloc(cap);
    size_t out = 0;
    int64_t i = 0;
    while (i < s.len) {
        if (i <= s.len - from.len && memcmp(s.ptr + i, from.ptr, (size_t)from.len) == 0) {
            if (out + (size_t)to.len + 1 > cap) {
                cap = (out + (size_t)to.len + 32) * 2;
                buf = (char*)realloc(buf, cap);
            }
            if (to.len > 0) memcpy(buf + out, to.ptr, (size_t)to.len);
            out += (size_t)to.len;
            i += from.len;
        } else {
            if (out + 2 > cap) {
                cap = (out + 32) * 2;
                buf = (char*)realloc(buf, cap);
            }
            buf[out++] = s.ptr[i++];
        }
    }
    buf[out] = '\0';
    return zk_str_lit(buf, (int64_t)out);
}

static inline zk_str zk_str_from_i64(int64_t v) {
    char tmp[64];
    int n = snprintf(tmp, sizeof(tmp), "%lld", (long long)v);
    return zk_str_copy_buf(tmp, n);
}

static inline zk_str zk_str_from_f64(double v) {
    char tmp[64];
    int n = snprintf(tmp, sizeof(tmp), "%g", v);
    return zk_str_copy_buf(tmp, n);
}

static inline zk_str zk_str_from_f64_prec(double v, int prec) {
    char tmp[64];
    int n = snprintf(tmp, sizeof(tmp), "%.*f", prec, v);
    return zk_str_copy_buf(tmp, n);
}

static inline zk_str zk_str_from_bool(bool v) {
    return v ? zk_str_lit("true", 4) : zk_str_lit("false", 5);
}

static inline zk_str zk_str_at(zk_str s, int64_t idx) {
    if (idx < 0) idx = s.len + idx;
    if (idx < 0 || idx >= s.len) return zk_str_lit("", 0);
    return zk_str_copy_buf(s.ptr + idx, 1);
}

/* ==================== Source-Mapped Runtime Stack Trace & Panic ==================== */

#ifdef _MSC_VER
#define ZK_TLS __declspec(thread)
#else
#define ZK_TLS _Thread_local
#endif

typedef struct zk_trace_frame {
    const char* fn_name;
    const char* file;
    int line;
} zk_trace_frame;

static ZK_TLS zk_trace_frame zk_g_trace_stack[128];
static ZK_TLS int zk_g_trace_depth = 0;

static inline void zk_trace_push(const char* fn_name, const char* file, int line) {
    if (zk_g_trace_depth < 128) {
        zk_g_trace_stack[zk_g_trace_depth].fn_name = fn_name;
        zk_g_trace_stack[zk_g_trace_depth].file = file;
        zk_g_trace_stack[zk_g_trace_depth].line = line;
    }
    zk_g_trace_depth++;
}

static inline void zk_trace_pop(void) {
    if (zk_g_trace_depth > 0) zk_g_trace_depth--;
}

static inline void zk_print_stack_trace(void) {
    if (zk_g_trace_depth > 0) {
        fprintf(stderr, "调用栈 (Stack Trace):\n");
        int top = zk_g_trace_depth < 128 ? zk_g_trace_depth : 128;
        for (int i = top - 1; i >= 0; i--) {
            fprintf(stderr, "  at %s (%s:%d)\n",
                    zk_g_trace_stack[i].fn_name,
                    zk_g_trace_stack[i].file,
                    zk_g_trace_stack[i].line);
        }
    }
}

static inline void zk_panic_msg(const char* msg, const char* file, int line) {
    fprintf(stderr, "\n[zk 运行时中止] %s\n  位置: %s:%d\n", msg, file, line);
    zk_print_stack_trace();
    exit(1);
}

static inline void zk_assert_cond(bool cond, const char* msg, const char* file, int line) {
    if (!cond) {
        fprintf(stderr, "\n[zk 断言失败] %s\n  位置: %s:%d\n", msg, file, line);
        zk_print_stack_trace();
        exit(1);
    }
}

/* ==================== Generic Contiguous Dynamic Array Macro ==================== */

#define ZK_DEFINE_ARRAY(NAME, T) \
typedef struct NAME { \
    T* data; \
    int64_t len; \
    int64_t cap; \
} NAME; \
static inline NAME NAME##_new(void) { \
    NAME a; a.data = NULL; a.len = 0; a.cap = 0; return a; \
} \
static inline NAME NAME##_with_cap(int64_t cap) { \
    NAME a; a.len = 0; a.cap = cap > 0 ? cap : 4; \
    a.data = (T*)malloc(sizeof(T) * (size_t)a.cap); \
    return a; \
} \
static inline void NAME##_push(NAME* a, T val) { \
    if (a->len >= a->cap) { \
        a->cap = a->cap == 0 ? 8 : a->cap * 2; \
        a->data = (T*)realloc(a->data, sizeof(T) * (size_t)a->cap); \
    } \
    a->data[a->len++] = val; \
} \
static inline T NAME##_get(NAME a, int64_t idx) { \
    if (idx < 0) idx = a.len + idx; \
    if (idx < 0 || idx >= a.len) zk_panic_msg("数组索引越界", __FILE__, __LINE__); \
    return a.data[idx]; \
} \
static inline NAME NAME##_clone(NAME a) { \
    NAME b = NAME##_with_cap(a.len > 0 ? a.len : 1); \
    if (a.len > 0) memcpy(b.data, a.data, sizeof(T) * (size_t)a.len); \
    b.len = a.len; \
    return b; \
} \
static inline NAME NAME##_slice(NAME a, int64_t start, int64_t end, bool has_end, bool inclusive) { \
    if (start < 0) start = a.len + start; \
    if (start < 0) start = 0; \
    if (start > a.len) start = a.len; \
    int64_t e = has_end ? end : a.len; \
    if (e < 0) e = a.len + e; \
    if (inclusive && has_end) e += 1; \
    if (e < start) e = start; \
    if (e > a.len) e = a.len; \
    NAME out = NAME##_with_cap(e - start > 0 ? e - start : 1); \
    for (int64_t i = start; i < e; i++) NAME##_push(&out, a.data[i]); \
    return out; \
} \
static inline NAME NAME##_take(NAME a, int64_t n) { \
    if (n < 0) n = 0; \
    if (n > a.len) n = a.len; \
    return NAME##_slice(a, 0, n, true, false); \
} \
static inline NAME NAME##_skip(NAME a, int64_t n) { \
    if (n < 0) n = 0; \
    if (n > a.len) n = a.len; \
    return NAME##_slice(a, n, a.len, true, false); \
} \
static inline NAME NAME##_reverse(NAME a) { \
    NAME out = NAME##_with_cap(a.len > 0 ? a.len : 1); \
    for (int64_t i = a.len - 1; i >= 0; i--) NAME##_push(&out, a.data[i]); \
    return out; \
}

ZK_DEFINE_ARRAY(zk_arr_i64, int64_t)
ZK_DEFINE_ARRAY(zk_arr_f64, double)
ZK_DEFINE_ARRAY(zk_arr_bool, bool)
ZK_DEFINE_ARRAY(zk_arr_str, zk_str)

static inline zk_arr_i64 zk_range_i64(int64_t start, int64_t end, bool inclusive) {
    int64_t stop = inclusive ? end + 1 : end;
    int64_t n = stop > start ? stop - start : 0;
    zk_arr_i64 a = zk_arr_i64_with_cap(n > 0 ? n : 1);
    for (int64_t i = start; i < stop; i++) zk_arr_i64_push(&a, i);
    return a;
}

static inline int64_t zk_arr_i64_sum(zk_arr_i64 a) {
    int64_t s = 0;
    for (int64_t i = 0; i < a.len; i++) s += a.data[i];
    return s;
}

static inline double zk_arr_f64_sum(zk_arr_f64 a) {
    double s = 0.0;
    for (int64_t i = 0; i < a.len; i++) s += a.data[i];
    return s;
}

static inline bool zk_arr_i64_contains(zk_arr_i64 a, int64_t v) {
    for (int64_t i = 0; i < a.len; i++) if (a.data[i] == v) return true;
    return false;
}

static inline bool zk_arr_str_contains(zk_arr_str a, zk_str v) {
    for (int64_t i = 0; i < a.len; i++) if (zk_str_eq(a.data[i], v)) return true;
    return false;
}

static inline zk_str zk_arr_str_join(zk_arr_str a, zk_str sep) {
    if (a.len == 0) return zk_str_lit("", 0);
    int64_t total = sep.len * (a.len - 1);
    for (int64_t i = 0; i < a.len; i++) total += a.data[i].len;
    char* buf = (char*)malloc((size_t)(total + 1));
    int64_t pos = 0;
    for (int64_t i = 0; i < a.len; i++) {
        if (i > 0 && sep.len > 0) {
            memcpy(buf + pos, sep.ptr, (size_t)sep.len);
            pos += sep.len;
        }
        if (a.data[i].len > 0) {
            memcpy(buf + pos, a.data[i].ptr, (size_t)a.data[i].len);
            pos += a.data[i].len;
        }
    }
    buf[pos] = '\0';
    return zk_str_lit(buf, pos);
}

static inline zk_str zk_arr_i64_to_str(zk_arr_i64 a) {
    zk_arr_str parts = zk_arr_str_with_cap(a.len > 0 ? a.len : 1);
    for (int64_t i = 0; i < a.len; i++) zk_arr_str_push(&parts, zk_str_from_i64(a.data[i]));
    zk_str inner = zk_arr_str_join(parts, zk_str_lit(", ", 2));
    return zk_str_concat(zk_str_lit("[", 1), zk_str_concat(inner, zk_str_lit("]", 1)));
}

static inline zk_str zk_arr_f64_to_str(zk_arr_f64 a) {
    zk_arr_str parts = zk_arr_str_with_cap(a.len > 0 ? a.len : 1);
    for (int64_t i = 0; i < a.len; i++) zk_arr_str_push(&parts, zk_str_from_f64(a.data[i]));
    zk_str inner = zk_arr_str_join(parts, zk_str_lit(", ", 2));
    return zk_str_concat(zk_str_lit("[", 1), zk_str_concat(inner, zk_str_lit("]", 1)));
}

static inline zk_str zk_arr_str_to_str(zk_arr_str a) {
    zk_str inner = zk_arr_str_join(a, zk_str_lit(", ", 2));
    return zk_str_concat(zk_str_lit("[", 1), zk_str_concat(inner, zk_str_lit("]", 1)));
}

static inline zk_arr_str zk_str_split(zk_str s, zk_str sep) {
    zk_arr_str out = zk_arr_str_new();
    if (sep.len == 0) {
        zk_arr_str_push(&out, zk_str_clone(s));
        return out;
    }
    int64_t start = 0;
    int64_t i = 0;
    while (i <= s.len - sep.len) {
        if (memcmp(s.ptr + i, sep.ptr, (size_t)sep.len) == 0) {
            zk_arr_str_push(&out, zk_str_copy_buf(s.ptr + start, i - start));
            i += sep.len;
            start = i;
        } else {
            i++;
        }
    }
    zk_arr_str_push(&out, zk_str_copy_buf(s.ptr + start, s.len - start));
    return out;
}

/* ==================== Standard Option & Result Macros ==================== */

#define ZK_DEFINE_OPTION(NAME, T) \
typedef struct NAME { \
    bool is_some; \
    T val; \
} NAME; \
static inline NAME NAME##_some(T v) { NAME o; o.is_some = true; o.val = v; return o; } \
static inline NAME NAME##_none(void) { NAME o; memset(&o, 0, sizeof(o)); o.is_some = false; return o; }

#define ZK_DEFINE_RESULT(NAME, OK_T, ERR_T) \
typedef struct NAME { \
    bool is_ok; \
    union { OK_T ok; ERR_T err; } data; \
} NAME; \
static inline NAME NAME##_ok(OK_T v) { NAME r; r.is_ok = true; r.data.ok = v; return r; } \
static inline NAME NAME##_err(ERR_T e) { NAME r; r.is_ok = false; r.data.err = e; return r; }

#define ZK_DEFINE_VOID_RESULT(NAME, ERR_T) \
typedef struct NAME { \
    bool is_ok; \
    ERR_T err; \
} NAME; \
static inline NAME NAME##_ok(void) { NAME r; memset(&r, 0, sizeof(r)); r.is_ok = true; return r; } \
static inline NAME NAME##_err(ERR_T e) { NAME r; r.is_ok = false; r.err = e; return r; }

ZK_DEFINE_OPTION(zk_opt_i64, int64_t)
ZK_DEFINE_OPTION(zk_opt_f64, double)
ZK_DEFINE_OPTION(zk_opt_bool, bool)
ZK_DEFINE_OPTION(zk_opt_str, zk_str)

ZK_DEFINE_RESULT(zk_res_i64_str, int64_t, zk_str)
ZK_DEFINE_RESULT(zk_res_f64_str, double, zk_str)
ZK_DEFINE_RESULT(zk_res_bool_str, bool, zk_str)
ZK_DEFINE_RESULT(zk_res_str_str, zk_str, zk_str)
ZK_DEFINE_VOID_RESULT(zk_res_void_str, zk_str)

static inline zk_res_i64_str zk_parse_i64(zk_str s) {
    zk_str t = zk_str_trim(s);
    if (t.len == 0) return zk_res_i64_str_err(zk_str_from_cstr("无法将空字符串解析为整数"));
    char* endp = NULL;
    long long v = strtoll(zk_str_cstr(t), &endp, 10);
    if (!endp || *endp != '\0') return zk_res_i64_str_err(zk_str_concat(zk_str_from_cstr("无效的整数格式: "), t));
    return zk_res_i64_str_ok((int64_t)v);
}

static inline zk_res_f64_str zk_parse_f64(zk_str s) {
    zk_str t = zk_str_trim(s);
    if (t.len == 0) return zk_res_f64_str_err(zk_str_from_cstr("无法将空字符串解析为浮点数"));
    char* endp = NULL;
    double v = strtod(zk_str_cstr(t), &endp);
    if (!endp || *endp != '\0') return zk_res_f64_str_err(zk_str_concat(zk_str_from_cstr("无效的浮点数格式: "), t));
    return zk_res_f64_str_ok(v);
}

/* ==================== String-Keyed Map Macro ==================== */

#define ZK_DEFINE_STR_MAP(NAME, V, OPT_V) \
typedef struct NAME##_entry { zk_str key; V val; } NAME##_entry; \
typedef struct NAME { \
    NAME##_entry* entries; \
    int64_t len; \
    int64_t cap; \
} NAME; \
static inline NAME NAME##_new(void) { NAME m; m.entries = NULL; m.len = 0; m.cap = 0; return m; } \
static inline void NAME##_set(NAME* m, zk_str k, V v) { \
    for (int64_t i = 0; i < m->len; i++) { \
        if (zk_str_eq(m->entries[i].key, k)) { m->entries[i].val = v; return; } \
    } \
    if (m->len >= m->cap) { \
        m->cap = m->cap == 0 ? 8 : m->cap * 2; \
        m->entries = (NAME##_entry*)realloc(m->entries, sizeof(NAME##_entry) * (size_t)m->cap); \
    } \
    m->entries[m->len].key = zk_str_clone(k); \
    m->entries[m->len].val = v; \
    m->len++; \
} \
static inline OPT_V NAME##_get(NAME m, zk_str k) { \
    for (int64_t i = 0; i < m.len; i++) { \
        if (zk_str_eq(m.entries[i].key, k)) return OPT_V##_some(m.entries[i].val); \
    } \
    return OPT_V##_none(); \
} \
static inline V NAME##_index(NAME m, zk_str k) { \
    for (int64_t i = 0; i < m.len; i++) { \
        if (zk_str_eq(m.entries[i].key, k)) return m.entries[i].val; \
    } \
    zk_panic_msg("Map 中不存在指定的键", __FILE__, __LINE__); \
    V zero; memset(&zero, 0, sizeof(zero)); return zero; \
} \
static inline bool NAME##_has(NAME m, zk_str k) { \
    for (int64_t i = 0; i < m.len; i++) { \
        if (zk_str_eq(m.entries[i].key, k)) return true; \
    } \
    return false; \
} \
static inline zk_arr_str NAME##_keys(NAME m) { \
    zk_arr_str out = zk_arr_str_with_cap(m.len > 0 ? m.len : 1); \
    for (int64_t i = 0; i < m.len; i++) zk_arr_str_push(&out, m.entries[i].key); \
    return out; \
} \
static inline bool NAME##_remove(NAME* m, zk_str k) { \
    for (int64_t i = 0; i < m->len; i++) { \
        if (zk_str_eq(m->entries[i].key, k)) { \
            for (int64_t j = i; j + 1 < m->len; j++) m->entries[j] = m->entries[j + 1]; \
            m->len--; \
            return true; \
        } \
    } \
    return false; \
}

ZK_DEFINE_STR_MAP(zk_map_str_i64, int64_t, zk_opt_i64)
ZK_DEFINE_STR_MAP(zk_map_str_str, zk_str, zk_opt_str)
ZK_DEFINE_STR_MAP(zk_map_str_f64, double, zk_opt_f64)

/* ==================== Console, File System, Time, Env, JS Bridge ==================== */

static int zk_g_argc = 0;
static char** zk_g_argv = NULL;

static inline void zk_runtime_init(int argc, char** argv) {
    zk_g_argc = argc;
    zk_g_argv = argv;
#ifdef _WIN32
    SetConsoleOutputCP(65001);
    SetConsoleCP(65001);
    WSADATA wsa;
    WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
}

static inline void zk_print_str(zk_str s) {
    fwrite(s.ptr, 1, (size_t)s.len, stdout);
    fputc('\n', stdout);
    fflush(stdout);
}
static inline void zk_print_i64(int64_t v) { printf("%lld\n", (long long)v); fflush(stdout); }
static inline void zk_print_f64(double v) { printf("%g\n", v); fflush(stdout); }
static inline void zk_print_bool(bool v) { printf("%s\n", v ? "true" : "false"); fflush(stdout); }

static inline zk_arr_str zk_args(void) {
    zk_arr_str a = zk_arr_str_with_cap(zk_g_argc > 0 ? zk_g_argc : 1);
    for (int i = 0; i < zk_g_argc; i++) {
        zk_arr_str_push(&a, zk_str_from_cstr(zk_g_argv[i]));
    }
    return a;
}

static inline zk_opt_str zk_env_get(zk_str key) {
    const char* v = getenv(zk_str_cstr(key));
    if (!v) return zk_opt_str_none();
    return zk_opt_str_some(zk_str_from_cstr(v));
}

static inline int64_t zk_time_now_ms(void) {
#ifdef _WIN32
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    uint64_t t = ((uint64_t)ft.dwHighDateTime << 32) | ft.dwLowDateTime;
    return (int64_t)((t - 116444736000000000ULL) / 10000ULL);
#else
    struct timeval tv;
    gettimeofday(&tv, NULL);
    return (int64_t)tv.tv_sec * 1000 + (int64_t)tv.tv_usec / 1000;
#endif
}

static inline int64_t zk_time_now_us(void) {
#ifdef _WIN32
    LARGE_INTEGER freq, counter;
    QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&counter);
    return (int64_t)((counter.QuadPart * 1000000LL) / freq.QuadPart);
#else
    struct timeval tv;
    gettimeofday(&tv, NULL);
    return (int64_t)tv.tv_sec * 1000000 + (int64_t)tv.tv_usec;
#endif
}

static inline void zk_time_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
#ifdef _WIN32
    Sleep((DWORD)ms);
#else
    usleep((useconds_t)(ms * 1000));
#endif
}

static inline zk_str zk_time_format_iso(int64_t ms) {
    time_t sec = (time_t)(ms / 1000);
    struct tm tmv;
    memset(&tmv, 0, sizeof(tmv));
#ifdef _WIN32
    localtime_s(&tmv, &sec);
#else
    localtime_r(&sec, &tmv);
#endif
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%04d-%02d-%02d %02d:%02d:%02d",
        tmv.tm_year + 1900, tmv.tm_mon + 1, tmv.tm_mday,
        tmv.tm_hour, tmv.tm_min, tmv.tm_sec);
    return zk_str_copy_buf(buf, n);
}

static inline zk_str zk_time_now_iso(void) {
    return zk_time_format_iso(zk_time_now_ms());
}

static inline zk_res_str_str zk_fs_read(zk_str path) {
    FILE* f = fopen(zk_str_cstr(path), "rb");
    if (!f) return zk_res_str_str_err(zk_str_concat(zk_str_from_cstr("无法打开文件: "), path));
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    char* buf = (char*)malloc((size_t)(sz + 1));
    size_t n = sz > 0 ? fread(buf, 1, (size_t)sz, f) : 0;
    buf[n] = '\0';
    fclose(f);
    return zk_res_str_str_ok(zk_str_lit(buf, (int64_t)n));
}

static inline zk_res_void_str zk_fs_write(zk_str path, zk_str content) {
    FILE* f = fopen(zk_str_cstr(path), "wb");
    if (!f) return zk_res_void_str_err(zk_str_concat(zk_str_from_cstr("无法写入文件: "), path));
    if (content.len > 0) fwrite(content.ptr, 1, (size_t)content.len, f);
    fclose(f);
    return zk_res_void_str_ok();
}

static inline bool zk_fs_exists(zk_str path) {
#ifdef _WIN32
    return _access(zk_str_cstr(path), 0) == 0;
#else
    return access(zk_str_cstr(path), F_OK) == 0;
#endif
}

static inline zk_res_void_str zk_fs_remove(zk_str path) {
    if (remove(zk_str_cstr(path)) != 0) {
        return zk_res_void_str_err(zk_str_concat(zk_str_from_cstr("无法删除文件: "), path));
    }
    return zk_res_void_str_ok();
}

static inline zk_res_void_str zk_fs_mkdir(zk_str path) {
#ifdef _WIN32
    int r = _mkdir(zk_str_cstr(path));
#else
    int r = mkdir(zk_str_cstr(path), 0755);
#endif
    if (r != 0 && !zk_fs_exists(path)) {
        return zk_res_void_str_err(zk_str_concat(zk_str_from_cstr("无法创建目录: "), path));
    }
    return zk_res_void_str_ok();
}

static inline zk_arr_str zk_fs_list_dir(zk_str dir) {
    zk_arr_str out = zk_arr_str_new();
#ifdef _WIN32
    zk_str pat = zk_str_concat(dir, zk_str_lit("\\*", 2));
    WIN32_FIND_DATAA ffd;
    HANDLE h = FindFirstFileA(zk_str_cstr(pat), &ffd);
    if (h != INVALID_HANDLE_VALUE) {
        do {
            if (strcmp(ffd.cFileName, ".") != 0 && strcmp(ffd.cFileName, "..") != 0) {
                zk_arr_str_push(&out, zk_str_clone(zk_str_from_cstr(ffd.cFileName)));
            }
        } while (FindNextFileA(h, &ffd));
        FindClose(h);
    }
#else
    /* POSIX directory listing fallback */
    (void)dir;
#endif
    return out;
}

static inline zk_str zk_path_join(zk_str a, zk_str b) {
    if (a.len == 0) return zk_str_clone(b);
    if (b.len == 0) return zk_str_clone(a);
    char last = a.ptr[a.len - 1];
    if (last == '/' || last == '\\') return zk_str_concat(a, b);
    return zk_str_concat(zk_str_concat(a, zk_str_lit("/", 1)), b);
}

static inline zk_str zk_path_basename(zk_str p) {
    int64_t slash = -1;
    for (int64_t i = p.len - 1; i >= 0; i--) {
        if (p.ptr[i] == '/' || p.ptr[i] == '\\') { slash = i; break; }
    }
    return slash >= 0 ? zk_str_copy_buf(p.ptr + slash + 1, p.len - slash - 1) : zk_str_clone(p);
}

static inline zk_str zk_path_dirname(zk_str p) {
    int64_t slash = -1;
    for (int64_t i = p.len - 1; i >= 0; i--) {
        if (p.ptr[i] == '/' || p.ptr[i] == '\\') { slash = i; break; }
    }
    return slash > 0 ? zk_str_copy_buf(p.ptr, slash) : zk_str_lit(".", 1);
}

static inline zk_str zk_path_ext(zk_str p) {
    zk_str base = zk_path_basename(p);
    for (int64_t i = base.len - 1; i >= 0; i--) {
        if (base.ptr[i] == '.') return zk_str_copy_buf(base.ptr + i, base.len - i);
    }
    return zk_str_lit("", 0);
}

static inline int zk_cmp_i64_asc(const void* a, const void* b) {
    int64_t x = *(const int64_t*)a, y = *(const int64_t*)b;
    return (x > y) - (x < y);
}

static inline int zk_cmp_f64_asc(const void* a, const void* b) {
    double x = *(const double*)a, y = *(const double*)b;
    return (x > y) - (x < y);
}

static inline int zk_cmp_str_asc(const void* a, const void* b) {
    const zk_str* x = (const zk_str*)a;
    const zk_str* y = (const zk_str*)b;
    return strcmp(zk_str_cstr(*x), zk_str_cstr(*y));
}

static inline zk_arr_i64 zk_arr_i64_sort(zk_arr_i64 a) {
    zk_arr_i64 out = zk_arr_i64_clone(a);
    if (out.len > 1) qsort(out.data, (size_t)out.len, sizeof(int64_t), zk_cmp_i64_asc);
    return out;
}

static inline zk_arr_f64 zk_arr_f64_sort(zk_arr_f64 a) {
    zk_arr_f64 out = zk_arr_f64_clone(a);
    if (out.len > 1) qsort(out.data, (size_t)out.len, sizeof(double), zk_cmp_f64_asc);
    return out;
}

static inline zk_arr_str zk_arr_str_sort(zk_arr_str a) {
    zk_arr_str out = zk_arr_str_clone(a);
    if (out.len > 1) qsort(out.data, (size_t)out.len, sizeof(zk_str), zk_cmp_str_asc);
    return out;
}

static inline zk_arr_i64 zk_arr_i64_unique(zk_arr_i64 a) {
    zk_arr_i64 out = zk_arr_i64_new();
    for (int64_t i = 0; i < a.len; i++) {
        if (!zk_arr_i64_contains(out, a.data[i])) zk_arr_i64_push(&out, a.data[i]);
    }
    return out;
}

static inline zk_arr_str zk_arr_str_unique(zk_arr_str a) {
    zk_arr_str out = zk_arr_str_new();
    for (int64_t i = 0; i < a.len; i++) {
        if (!zk_arr_str_contains(out, a.data[i])) zk_arr_str_push(&out, a.data[i]);
    }
    return out;
}

/* JS/TS Interop Bridge via local Node.js runtime */
static inline zk_res_str_str zk_js_eval(zk_str js_code) {
    char tmp_path[256];
    snprintf(tmp_path, sizeof(tmp_path), "zk_js_bridge_%lld.cjs", (long long)zk_time_now_us());
    FILE* f = fopen(tmp_path, "wb");
    if (!f) return zk_res_str_str_err(zk_str_from_cstr("无法创建 JS 桥接临时脚本"));
    fprintf(f, "const __r = (() => { %.*s })();\nif (__r !== undefined) process.stdout.write(typeof __r === 'object' ? JSON.stringify(__r) : String(__r));\n",
            (int)js_code.len, js_code.ptr);
    fclose(f);

    char cmd[512];
    snprintf(cmd, sizeof(cmd), "node \"%s\"", tmp_path);
#ifdef _WIN32
    FILE* p = _popen(cmd, "r");
#else
    FILE* p = popen(cmd, "r");
#endif
    if (!p) {
        remove(tmp_path);
        return zk_res_str_str_err(zk_str_from_cstr("无法启动 Node.js 桥接进程"));
    }
    size_t cap = 1024, len = 0;
    char* out = (char*)malloc(cap);
    size_t n;
    while ((n = fread(out + len, 1, cap - len - 1, p)) > 0) {
        len += n;
        if (len + 128 >= cap) {
            cap *= 2;
            out = (char*)realloc(out, cap);
        }
    }
    out[len] = '\0';
#ifdef _WIN32
    int rc = _pclose(p);
#else
    int rc = pclose(p);
#endif
    remove(tmp_path);
    if (rc != 0) {
        return zk_res_str_str_err(zk_str_from_cstr("JS 桥接脚本执行失败"));
    }
    return zk_res_str_str_ok(zk_str_lit(out, (int64_t)len));
}

#endif
