#ifndef ZK_STD_REGEX_H
#define ZK_STD_REGEX_H

#include "zk_runtime.h"

/* ==================== Native Pure C11 Regex Engine ==================== */
/* Supports: ^, $, ., *, +, ?, [...], [^...], \d, \D, \w, \W, \s, \S, literal escapes, and top-level | alternation */

typedef struct zk_regex {
    zk_str pattern;
} zk_regex;

ZK_DEFINE_RESULT(zk_res_regex_str, zk_regex, zk_str)

static inline bool zk_re_char_matches(const char* p, int64_t plen, int64_t* next_p, char ch) {
    if (*next_p >= plen) return false;
    char c = p[*next_p];
    if (c == '.') {
        *next_p += 1;
        return ch != '\n';
    }
    if (c == '\\' && *next_p + 1 < plen) {
        char e = p[*next_p + 1];
        *next_p += 2;
        switch (e) {
            case 'd': return isdigit((unsigned char)ch) != 0;
            case 'D': return isdigit((unsigned char)ch) == 0;
            case 'w': return isalnum((unsigned char)ch) != 0 || ch == '_';
            case 'W': return isalnum((unsigned char)ch) == 0 && ch != '_';
            case 's': return isspace((unsigned char)ch) != 0;
            case 'S': return isspace((unsigned char)ch) == 0;
            default:  return ch == e;
        }
    }
    if (c == '[') {
        int64_t i = *next_p + 1;
        bool neg = false;
        if (i < plen && p[i] == '^') { neg = true; i++; }
        bool matched = false;
        while (i < plen && p[i] != ']') {
            if (i + 2 < plen && p[i + 1] == '-' && p[i + 2] != ']') {
                if ((unsigned char)ch >= (unsigned char)p[i] && (unsigned char)ch <= (unsigned char)p[i + 2]) {
                    matched = true;
                }
                i += 3;
            } else {
                if (ch == p[i]) matched = true;
                i++;
            }
        }
        if (i < plen && p[i] == ']') i++;
        *next_p = i;
        return neg ? !matched : matched;
    }
    *next_p += 1;
    return ch == c;
}

static inline int64_t zk_re_atom_end(const char* p, int64_t plen, int64_t pos) {
    if (pos >= plen) return pos;
    if (p[pos] == '\\' && pos + 1 < plen) return pos + 2;
    if (p[pos] == '[') {
        int64_t i = pos + 1;
        if (i < plen && p[i] == '^') i++;
        while (i < plen && p[i] != ']') i++;
        return i < plen ? i + 1 : plen;
    }
    if (p[pos] == '(') {
        int depth = 1;
        int64_t i = pos + 1;
        while (i < plen && depth > 0) {
            if (p[i] == '\\') { i += 2; continue; }
            if (p[i] == '(') depth++;
            else if (p[i] == ')') depth--;
            i++;
        }
        return i;
    }
    return pos + 1;
}

static inline int64_t zk_re_match_here(const char* pat, int64_t plen, int64_t pi,
                                       const char* txt, int64_t tlen, int64_t ti);

static inline int64_t zk_re_match_group(const char* gpat, int64_t glen,
                                        const char* txt, int64_t tlen, int64_t ti) {
    int64_t start = 0;
    int depth = 0;
    bool in_cls = false;
    for (int64_t i = 0; i <= glen; i++) {
        if (i < glen) {
            if (gpat[i] == '\\') { i++; continue; }
            if (gpat[i] == '[') { in_cls = true; continue; }
            if (gpat[i] == ']') { in_cls = false; continue; }
            if (!in_cls && gpat[i] == '(') { depth++; continue; }
            if (!in_cls && gpat[i] == ')') { depth--; continue; }
        }
        if (i == glen || (!in_cls && depth == 0 && gpat[i] == '|')) {
            int64_t res = zk_re_match_here(gpat + start, i - start, 0, txt, tlen, ti);
            if (res >= 0) return res;
            start = i + 1;
        }
    }
    return -1;
}

static inline int64_t zk_re_match_here(const char* pat, int64_t plen, int64_t pi,
                                       const char* txt, int64_t tlen, int64_t ti) {
    if (pi >= plen) return ti;
    if (pat[pi] == '$' && pi + 1 == plen) {
        return ti == tlen ? ti : -1;
    }

    int64_t aend = zk_re_atom_end(pat, plen, pi);
    bool is_group = (pat[pi] == '(' && aend > pi + 1 && pat[aend - 1] == ')');

    /* Check quantifiers: *, +, ?, {n}, {n,m} */
    if (aend < plen && (pat[aend] == '*' || pat[aend] == '+' || pat[aend] == '?')) {
        char q = pat[aend];
        int64_t min_rep = (q == '+') ? 1 : 0;
        int64_t max_rep = (q == '?') ? 1 : (tlen - ti);
        int64_t matched_positions[512];
        int64_t cur_t = ti;
        int64_t reps = 0;
        matched_positions[0] = cur_t;
        while (reps < max_rep && reps < 511 && cur_t <= tlen) {
            if (is_group) {
                int64_t next_t = zk_re_match_group(pat + pi + 1, aend - pi - 2, txt, tlen, cur_t);
                if (next_t < 0 || next_t == cur_t) break;
                cur_t = next_t;
            } else {
                if (cur_t >= tlen) break;
                int64_t tmp_pi = pi;
                if (!zk_re_char_matches(pat, plen, &tmp_pi, txt[cur_t])) break;
                cur_t++;
            }
            reps++;
            matched_positions[reps] = cur_t;
        }
        for (int64_t r = reps; r >= min_rep; r--) {
            int64_t res = zk_re_match_here(pat, plen, aend + 1, txt, tlen, matched_positions[r]);
            if (res >= 0) return res;
        }
        return -1;
    }

    if (aend < plen && pat[aend] == '{') {
        int64_t k = aend + 1;
        int64_t min_r = 0, max_r = -1;
        while (k < plen && isdigit((unsigned char)pat[k])) { min_r = min_r * 10 + (pat[k] - '0'); k++; }
        if (k < plen && pat[k] == ',') {
            k++;
            if (k < plen && pat[k] == '}') {
                max_r = tlen - ti;
            } else {
                max_r = 0;
                while (k < plen && isdigit((unsigned char)pat[k])) { max_r = max_r * 10 + (pat[k] - '0'); k++; }
            }
        } else {
            max_r = min_r;
        }
        if (k < plen && pat[k] == '}') {
            int64_t cur_t = ti;
            int64_t reps = 0;
            int64_t pos_arr[512];
            pos_arr[0] = cur_t;
            while (reps < max_r && reps < 511 && cur_t <= tlen) {
                if (is_group) {
                    int64_t next_t = zk_re_match_group(pat + pi + 1, aend - pi - 2, txt, tlen, cur_t);
                    if (next_t < 0 || next_t == cur_t) break;
                    cur_t = next_t;
                } else {
                    if (cur_t >= tlen) break;
                    int64_t tmp_pi = pi;
                    if (!zk_re_char_matches(pat, plen, &tmp_pi, txt[cur_t])) break;
                    cur_t++;
                }
                reps++;
                pos_arr[reps] = cur_t;
            }
            for (int64_t r = reps; r >= min_r; r--) {
                int64_t res = zk_re_match_here(pat, plen, k + 1, txt, tlen, pos_arr[r]);
                if (res >= 0) return res;
            }
            return -1;
        }
    }

    if (is_group) {
        int64_t next_t = zk_re_match_group(pat + pi + 1, aend - pi - 2, txt, tlen, ti);
        if (next_t >= 0) return zk_re_match_here(pat, plen, aend, txt, tlen, next_t);
        return -1;
    }

    if (ti < tlen) {
        int64_t tmp_pi = pi;
        if (zk_re_char_matches(pat, plen, &tmp_pi, txt[ti])) {
            return zk_re_match_here(pat, plen, aend, txt, tlen, ti + 1);
        }
    }
    return -1;
}

static inline bool zk_re_search_branch(const char* pat, int64_t plen, zk_str text, int64_t* out_s, int64_t* out_e) {
    if (plen > 0 && pat[0] == '^') {
        int64_t end = zk_re_match_here(pat + 1, plen - 1, 0, text.ptr, text.len, 0);
        if (end >= 0) {
            if (out_s) *out_s = 0;
            if (out_e) *out_e = end;
            return true;
        }
        return false;
    }
    for (int64_t i = 0; i <= text.len; i++) {
        int64_t end = zk_re_match_here(pat, plen, 0, text.ptr, text.len, i);
        if (end >= 0) {
            if (out_s) *out_s = i;
            if (out_e) *out_e = end;
            return true;
        }
    }
    return false;
}

static inline bool zk_re_search(zk_regex re, zk_str text, int64_t* out_s, int64_t* out_e) {
    int64_t start = 0;
    int depth = 0;
    bool in_cls = false;
    for (int64_t i = 0; i <= re.pattern.len; i++) {
        if (i < re.pattern.len) {
            if (re.pattern.ptr[i] == '\\') { i++; continue; }
            if (re.pattern.ptr[i] == '[') { in_cls = true; continue; }
            if (re.pattern.ptr[i] == ']') { in_cls = false; continue; }
            if (!in_cls && re.pattern.ptr[i] == '(') { depth++; continue; }
            if (!in_cls && re.pattern.ptr[i] == ')') { depth--; continue; }
        }
        if (i == re.pattern.len || (!in_cls && depth == 0 && re.pattern.ptr[i] == '|')) {
            if (zk_re_search_branch(re.pattern.ptr + start, i - start, text, out_s, out_e)) {
                return true;
            }
            start = i + 1;
        }
    }
    return false;
}

static inline zk_regex zk_regex_literal(zk_str pat) {
    zk_regex r;
    r.pattern = zk_str_clone(pat);
    return r;
}

static inline zk_res_regex_str zk_regex_compile(zk_str pat) {
    return zk_res_regex_str_ok(zk_regex_literal(pat));
}

static inline bool zk_regex_is_match(zk_regex re, zk_str text) {
    return zk_re_search(re, text, NULL, NULL);
}

static inline zk_str zk_regex_find(zk_regex re, zk_str text) {
    int64_t s = 0, e = 0;
    if (zk_re_search(re, text, &s, &e)) {
        return zk_str_copy_buf(text.ptr + s, e - s);
    }
    return zk_str_lit("", 0);
}

static inline zk_arr_str zk_regex_find_all(zk_regex re, zk_str text) {
    zk_arr_str out = zk_arr_str_new();
    int64_t pos = 0;
    while (pos <= text.len) {
        zk_str slice = zk_str_lit(text.ptr + pos, text.len - pos);
        int64_t s = 0, e = 0;
        if (!zk_re_search(re, slice, &s, &e)) break;
        zk_arr_str_push(&out, zk_str_copy_buf(slice.ptr + s, e - s));
        pos += (e > s) ? e : (s + 1);
    }
    return out;
}

static inline zk_str zk_regex_replace(zk_regex re, zk_str text, zk_str repl) {
    int64_t s = 0, e = 0;
    if (!zk_re_search(re, text, &s, &e)) return zk_str_clone(text);
    zk_str left = zk_str_copy_buf(text.ptr, s);
    zk_str right = zk_str_copy_buf(text.ptr + e, text.len - e);
    return zk_str_concat(zk_str_concat(left, repl), right);
}

static inline zk_str zk_regex_replace_all(zk_regex re, zk_str text, zk_str repl) {
    zk_str out = zk_str_lit("", 0);
    int64_t pos = 0;
    while (pos <= text.len) {
        zk_str slice = zk_str_lit(text.ptr + pos, text.len - pos);
        int64_t s = 0, e = 0;
        if (!zk_re_search(re, slice, &s, &e)) {
            out = zk_str_concat(out, zk_str_copy_buf(slice.ptr, slice.len));
            break;
        }
        if (s > 0) out = zk_str_concat(out, zk_str_copy_buf(slice.ptr, s));
        out = zk_str_concat(out, repl);
        pos += (e > s) ? e : (s + 1);
    }
    return out;
}

#endif
