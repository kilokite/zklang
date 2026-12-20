#ifndef ZK_STD_SQLITE_H
#define ZK_STD_SQLITE_H

#include "zk_runtime.h"
#include "zk_std_json_yaml.h"
#include "zk_concurrency.h"

/* ==================== Zero-Dependency Embedded Relational SQL Engine ==================== */
/* Supports CREATE TABLE, INSERT, SELECT [WHERE ... ORDER BY ... LIMIT ...], UPDATE, DELETE,
   SQL-injection-safe parameterized `?` queries (`sql` tagged template!), and disk persistence! */

typedef struct zk_sql_query {
    zk_str sql;
    zk_arr_str params;
    zk_arr_bool param_is_num;
} zk_sql_query;

static inline zk_sql_query zk_sql_query_new(zk_str sql) {
    zk_sql_query q;
    q.sql = sql;
    q.params = zk_arr_str_new();
    q.param_is_num = zk_arr_bool_new();
    return q;
}

static inline void zk_sql_query_bind_str(zk_sql_query* q, zk_str s) {
    zk_arr_str_push(&q->params, s);
    zk_arr_bool_push(&q->param_is_num, false);
}

static inline void zk_sql_query_bind_i64(zk_sql_query* q, int64_t v) {
    zk_arr_str_push(&q->params, zk_str_from_i64(v));
    zk_arr_bool_push(&q->param_is_num, true);
}

static inline void zk_sql_query_bind_f64(zk_sql_query* q, double v) {
    zk_arr_str_push(&q->params, zk_str_from_f64(v));
    zk_arr_bool_push(&q->param_is_num, true);
}

typedef struct zk_sql_row {
    zk_arr_str cells;
    zk_arr_bool is_num;
} zk_sql_row;

typedef struct zk_sql_table {
    zk_str name;
    zk_arr_str cols;
    zk_sql_row* rows;
    int64_t row_count;
    int64_t row_cap;
} zk_sql_table;

typedef struct zk_sql_db_inner {
    zk_str path;
    bool is_memory;
    zk_sql_table* tables;
    int64_t table_count;
    int64_t table_cap;
    zk_raw_mutex_t mu;
} zk_sql_db_inner;

typedef zk_sql_db_inner* zk_sqldb;

ZK_DEFINE_RESULT(zk_res_sqldb_str, zk_sqldb, zk_str)

static inline zk_sql_table* zk_sql_find_table(zk_sqldb db, zk_str name) {
    for (int64_t i = 0; i < db->table_count; i++) {
        if (zk_str_eq(zk_str_lower(db->tables[i].name), zk_str_lower(name))) {
            return &db->tables[i];
        }
    }
    return NULL;
}

static inline void zk_sql_persist(zk_sqldb db) {
    if (db->is_memory || db->path.len == 0) return;
    zk_str tmp_path = zk_str_concat(db->path, zk_str_lit(".tmp", 4));
    FILE* f = fopen(zk_str_cstr(tmp_path), "wb");
    if (!f) f = fopen(zk_str_cstr(db->path), "wb");
    if (!f) return;
    bool used_tmp = true;
    fprintf(f, "%lld\n", (long long)db->table_count);
    for (int64_t t = 0; t < db->table_count; t++) {
        zk_sql_table* tb = &db->tables[t];
        fprintf(f, "T %.*s %lld %lld\n", (int)tb->name.len, tb->name.ptr, (long long)tb->cols.len, (long long)tb->row_count);
        for (int64_t c = 0; c < tb->cols.len; c++) {
            fprintf(f, "C %.*s\n", (int)tb->cols.data[c].len, tb->cols.data[c].ptr);
        }
        for (int64_t r = 0; r < tb->row_count; r++) {
            for (int64_t c = 0; c < tb->rows[r].cells.len; c++) {
                zk_str cell = tb->rows[r].cells.data[c];
                fprintf(f, "V %d %lld ", tb->rows[r].is_num.data[c] ? 1 : 0, (long long)cell.len);
                if (cell.len > 0) fwrite(cell.ptr, 1, (size_t)cell.len, f);
                fputc('\n', f);
            }
        }
    }
    fclose(f);
    if (used_tmp && zk_fs_exists(tmp_path)) {
        const char* src = zk_str_cstr(tmp_path);
        const char* dst = zk_str_cstr(db->path);
#ifdef _WIN32
        MoveFileExA(src, dst, MOVEFILE_REPLACE_EXISTING);
#else
        rename(src, dst);
#endif
    }
}

static inline void zk_sql_load_file(zk_sqldb db) {
    if (db->is_memory || !zk_fs_exists(db->path)) return;
    FILE* f = fopen(zk_str_cstr(db->path), "rb");
    if (!f) return;
    long long tcount = 0;
    if (fscanf(f, "%lld\n", &tcount) != 1) { fclose(f); return; }
    for (long long t = 0; t < tcount; t++) {
        char tname[128];
        long long ccount = 0, rcount = 0;
        if (fscanf(f, "T %127s %lld %lld\n", tname, &ccount, &rcount) != 3) break;
        if (db->table_count >= db->table_cap) {
            db->table_cap = db->table_cap == 0 ? 4 : db->table_cap * 2;
            db->tables = (zk_sql_table*)realloc(db->tables, sizeof(zk_sql_table) * (size_t)db->table_cap);
        }
        zk_sql_table* tb = &db->tables[db->table_count++];
        memset(tb, 0, sizeof(*tb));
        tb->name = zk_str_clone(zk_str_from_cstr(tname));
        tb->cols = zk_arr_str_new();
        for (long long c = 0; c < ccount; c++) {
            char cname[128];
            if (fscanf(f, "C %127s\n", cname) == 1) zk_arr_str_push(&tb->cols, zk_str_clone(zk_str_from_cstr(cname)));
        }
        tb->row_cap = rcount > 4 ? rcount : 4;
        tb->rows = (zk_sql_row*)calloc((size_t)tb->row_cap, sizeof(zk_sql_row));
        for (long long r = 0; r < rcount; r++) {
            zk_sql_row row;
            row.cells = zk_arr_str_new();
            row.is_num = zk_arr_bool_new();
            for (long long c = 0; c < ccount; c++) {
                int is_n = 0;
                long long vlen = 0;
                if (fscanf(f, "V %d %lld", &is_n, &vlen) == 2) {
                    int spc = fgetc(f); (void)spc; /* consume exact single space delimiter */
                    char* vbuf = (char*)malloc((size_t)(vlen + 1));
                    if (vlen > 0) { size_t rd = fread(vbuf, 1, (size_t)vlen, f); (void)rd; }
                    vbuf[vlen] = '\0';
                    int nl = fgetc(f); (void)nl;
                    zk_arr_str_push(&row.cells, zk_str_lit(vbuf, (int64_t)vlen));
                    zk_arr_bool_push(&row.is_num, is_n != 0);
                }
            }
            tb->rows[tb->row_count++] = row;
        }
    }
    fclose(f);
}

static inline zk_res_sqldb_str zk_sqlite_open(zk_str path) {
    zk_sqldb db = (zk_sqldb)calloc(1, sizeof(zk_sql_db_inner));
    db->path = zk_str_clone(path);
    db->is_memory = zk_str_eq(path, zk_str_lit(":memory:", 8));
    zk_raw_mutex_init(&db->mu);
    zk_sql_load_file(db);
    return zk_res_sqldb_str_ok(db);
}

static inline void zk_sqlite_close(zk_sqldb db) {
    if (!db) return;
    zk_sql_persist(db);
}

static inline bool zk_sql_is_number_str(zk_str s) {
    if (s.len == 0) return false;
    int64_t i = (s.ptr[0] == '-') ? 1 : 0;
    if (i == s.len) return false;
    bool dot = false;
    for (; i < s.len; i++) {
        if (s.ptr[i] == '.' && !dot) { dot = true; continue; }
        if (!isdigit((unsigned char)s.ptr[i])) return false;
    }
    return true;
}

static inline zk_str zk_sql_strip_quotes(zk_str s, bool* out_is_num) {
    zk_str t = zk_str_trim(s);
    if (t.len >= 2 && ((t.ptr[0] == '\'' && t.ptr[t.len - 1] == '\'') ||
                       (t.ptr[0] == '"' && t.ptr[t.len - 1] == '"'))) {
        if (out_is_num) *out_is_num = false;
        return zk_str_copy_buf(t.ptr + 1, t.len - 2);
    }
    if (out_is_num) *out_is_num = zk_sql_is_number_str(t);
    return t;
}

static inline int64_t zk_sql_col_idx(zk_sql_table* tb, zk_str col) {
    zk_str lc = zk_str_lower(zk_str_trim(col));
    for (int64_t i = 0; i < tb->cols.len; i++) {
        if (zk_str_eq(zk_str_lower(tb->cols.data[i]), lc)) return i;
    }
    return -1;
}

/* Split comma-separated list respecting single/double quotes */
static inline zk_arr_str zk_sql_split_csv(zk_str s) {
    zk_arr_str out = zk_arr_str_new();
    int64_t start = 0;
    char q = 0;
    for (int64_t i = 0; i <= s.len; i++) {
        if (i < s.len) {
            char c = s.ptr[i];
            if (q) { if (c == q) q = 0; continue; }
            if (c == '\'' || c == '"') { q = c; continue; }
        }
        if (i == s.len || s.ptr[i] == ',') {
            zk_arr_str_push(&out, zk_str_trim(zk_str_copy_buf(s.ptr + start, i - start)));
            start = i + 1;
        }
    }
    return out;
}

static inline zk_str zk_sql_resolve_val(zk_str tok, const zk_sql_query* q, int64_t* pidx, bool* is_num) {
    zk_str t = zk_str_trim(tok);
    if (zk_str_eq(t, zk_str_lit("?", 1)) && q && *pidx < q->params.len) {
        int64_t idx = (*pidx)++;
        if (is_num) *is_num = q->param_is_num.data[idx];
        return q->params.data[idx];
    }
    return zk_sql_strip_quotes(t, is_num);
}

static inline bool zk_sql_like_match(const char* pat, const char* s) {
    while (*pat) {
        if (*pat == '%') {
            pat++;
            if (!*pat) return true;
            while (*s) {
                if (zk_sql_like_match(pat, s)) return true;
                s++;
            }
            return false;
        } else if (*pat == '_') {
            if (!*s) return false;
            pat++; s++;
        } else {
            if (tolower((unsigned char)*pat) != tolower((unsigned char)*s)) return false;
            pat++; s++;
        }
    }
    return *s == '\0';
}

static inline int64_t zk_sql_count_qmarks(zk_str s) {
    int64_t n = 0;
    char q = 0;
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        if (q) { if (c == q) q = 0; continue; }
        if (c == '\'' || c == '"') { q = c; continue; }
        if (c == '?') n++;
    }
    return n;
}

static inline int64_t zk_sql_find_top_kw(zk_str s, const char* kw) {
    zk_str up = zk_str_upper(s);
    int64_t klen = (int64_t)strlen(kw);
    int depth = 0;
    char q = 0;
    for (int64_t i = 0; i + klen <= up.len; i++) {
        char c = s.ptr[i];
        if (q) { if (c == q) q = 0; continue; }
        if (c == '\'' || c == '"') { q = c; continue; }
        if (c == '(') { depth++; continue; }
        if (c == ')') { if (depth > 0) depth--; continue; }
        if (depth == 0 && memcmp(up.ptr + i, kw, (size_t)klen) == 0) return i;
    }
    return -1;
}

static inline bool zk_sql_wrapped_in_parens(zk_str s) {
    if (s.len < 2 || s.ptr[0] != '(' || s.ptr[s.len - 1] != ')') return false;
    int depth = 0;
    char q = 0;
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        if (q) { if (c == q) q = 0; continue; }
        if (c == '\'' || c == '"') { q = c; continue; }
        if (c == '(') depth++;
        else if (c == ')') {
            depth--;
            if (depth == 0 && i < s.len - 1) return false;
        }
    }
    return depth == 0;
}

static inline bool zk_sql_eval_where_rec(zk_sql_table* tb, zk_sql_row* row, zk_str expr, const zk_sql_query* q, int64_t base_pidx);

static inline bool zk_sql_eval_atom(zk_sql_table* tb, zk_sql_row* row, zk_str cond, const zk_sql_query* q, int64_t base_pidx) {
    cond = zk_str_trim(cond);
    if (cond.len == 0) return true;
    if (zk_sql_wrapped_in_parens(cond)) {
        return zk_sql_eval_where_rec(tb, row, zk_str_copy_buf(cond.ptr + 1, cond.len - 2), q, base_pidx);
    }
    int64_t pidx = base_pidx;
    /* Check `col LIKE pat` */
    int64_t like_pos = zk_sql_find_top_kw(cond, " LIKE ");
    if (like_pos >= 0) {
        zk_str col = zk_str_trim(zk_str_copy_buf(cond.ptr, like_pos));
        zk_str rhs_raw = zk_str_trim(zk_str_copy_buf(cond.ptr + like_pos + 6, cond.len - like_pos - 6));
        bool rhs_num = false;
        zk_str rhs = zk_sql_resolve_val(rhs_raw, q, &pidx, &rhs_num);
        int64_t ci = zk_sql_col_idx(tb, col);
        if (ci < 0 || ci >= row->cells.len) return false;
        return zk_sql_like_match(zk_str_cstr(rhs), zk_str_cstr(row->cells.data[ci]));
    }

    const char* ops[6] = { ">=", "<=", "!=", "=", ">", "<" };
    int op_len[6] = { 2, 2, 2, 1, 1, 1 };
    int found_op = -1;
    int64_t op_pos = -1;
    for (int o = 0; o < 6; o++) {
        char qc = 0;
        for (int64_t i = 0; i + op_len[o] <= cond.len; i++) {
            char c = cond.ptr[i];
            if (qc) { if (c == qc) qc = 0; continue; }
            if (c == '\'' || c == '"') { qc = c; continue; }
            if (memcmp(cond.ptr + i, ops[o], (size_t)op_len[o]) == 0) {
                found_op = o;
                op_pos = i;
                break;
            }
        }
        if (found_op >= 0) break;
    }
    if (found_op < 0) return true;
    zk_str col = zk_str_trim(zk_str_copy_buf(cond.ptr, op_pos));
    zk_str rhs_raw = zk_str_trim(zk_str_copy_buf(cond.ptr + op_pos + op_len[found_op], cond.len - op_pos - op_len[found_op]));
    bool rhs_num = false;
    zk_str rhs = zk_sql_resolve_val(rhs_raw, q, &pidx, &rhs_num);
    int64_t ci = zk_sql_col_idx(tb, col);
    if (ci < 0 || ci >= row->cells.len) return false;
    zk_str lhs = row->cells.data[ci];
    bool cmp_num = row->is_num.data[ci] || rhs_num;
    if (cmp_num) {
        double lv = strtod(zk_str_cstr(lhs), NULL);
        double rv = strtod(zk_str_cstr(rhs), NULL);
        switch (found_op) {
            case 0: return lv >= rv;
            case 1: return lv <= rv;
            case 2: return lv != rv;
            case 3: return lv == rv;
            case 4: return lv > rv;
            case 5: return lv < rv;
        }
    } else {
        int c = strcmp(zk_str_cstr(lhs), zk_str_cstr(rhs));
        switch (found_op) {
            case 0: return c >= 0;
            case 1: return c <= 0;
            case 2: return c != 0;
            case 3: return c == 0;
            case 4: return c > 0;
            case 5: return c < 0;
        }
    }
    return false;
}

static inline bool zk_sql_eval_where_rec(zk_sql_table* tb, zk_sql_row* row, zk_str expr, const zk_sql_query* q, int64_t base_pidx) {
    zk_str cur = zk_str_trim(expr);
    if (cur.len == 0) return true;
    while (zk_sql_wrapped_in_parens(cur)) {
        cur = zk_str_trim(zk_str_copy_buf(cur.ptr + 1, cur.len - 2));
    }
    /* Lowest precedence: top-level OR */
    int64_t or_pos = zk_sql_find_top_kw(cur, " OR ");
    if (or_pos >= 0) {
        zk_str lhs = zk_str_trim(zk_str_copy_buf(cur.ptr, or_pos));
        zk_str rhs = zk_str_trim(zk_str_copy_buf(cur.ptr + or_pos + 4, cur.len - or_pos - 4));
        int64_t rhs_pidx = base_pidx + zk_sql_count_qmarks(lhs);
        if (zk_sql_eval_where_rec(tb, row, lhs, q, base_pidx)) return true;
        return zk_sql_eval_where_rec(tb, row, rhs, q, rhs_pidx);
    }
    /* Next precedence: top-level AND */
    int64_t and_pos = zk_sql_find_top_kw(cur, " AND ");
    if (and_pos >= 0) {
        zk_str lhs = zk_str_trim(zk_str_copy_buf(cur.ptr, and_pos));
        zk_str rhs = zk_str_trim(zk_str_copy_buf(cur.ptr + and_pos + 5, cur.len - and_pos - 5));
        int64_t rhs_pidx = base_pidx + zk_sql_count_qmarks(lhs);
        if (!zk_sql_eval_where_rec(tb, row, lhs, q, base_pidx)) return false;
        return zk_sql_eval_where_rec(tb, row, rhs, q, rhs_pidx);
    }
    return zk_sql_eval_atom(tb, row, cur, q, base_pidx);
}

static inline bool zk_sql_eval_where(zk_sql_table* tb, zk_sql_row* row, zk_str where_clause, const zk_sql_query* q, int64_t base_pidx) {
    return zk_sql_eval_where_rec(tb, row, where_clause, q, base_pidx);
}

static inline int64_t zk_sql_find_kw(zk_str upper, const char* kw) {
    int64_t klen = (int64_t)strlen(kw);
    for (int64_t i = 0; i + klen <= upper.len; i++) {
        if (memcmp(upper.ptr + i, kw, (size_t)klen) == 0) return i;
    }
    return -1;
}

static inline zk_res_i64_str zk_sqlite_exec_query(zk_sqldb db, zk_sql_query q) {
    zk_raw_mutex_lock(&db->mu);
    zk_str sql = zk_str_trim(q.sql);
    if (sql.len > 0 && sql.ptr[sql.len - 1] == ';') sql = zk_str_trim(zk_str_copy_buf(sql.ptr, sql.len - 1));
    zk_str up = zk_str_upper(sql);

    if (zk_str_starts_with(up, zk_str_lit("BEGIN", 5)) ||
        zk_str_starts_with(up, zk_str_lit("COMMIT", 6)) ||
        zk_str_starts_with(up, zk_str_lit("ROLLBACK", 8))) {
        zk_sql_persist(db);
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_i64_str_ok(0);
    }

    if (zk_str_starts_with(up, zk_str_lit("CREATE TABLE", 12))) {
        int64_t lp = -1, rp = -1;
        for (int64_t i = 0; i < sql.len; i++) {
            if (sql.ptr[i] == '(' && lp < 0) lp = i;
            if (sql.ptr[i] == ')') rp = i;
        }
        if (lp < 0 || rp < lp) {
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_i64_str_err(zk_str_from_cstr("CREATE TABLE 语法错误"));
        }
        zk_str head = zk_str_trim(zk_str_copy_buf(sql.ptr + 12, lp - 12));
        zk_str hup = zk_str_upper(head);
        if (zk_str_starts_with(hup, zk_str_lit("IF NOT EXISTS", 13))) {
            head = zk_str_trim(zk_str_copy_buf(head.ptr + 13, head.len - 13));
        }
        if (zk_sql_find_table(db, head)) {
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_i64_str_ok(0);
        }
        if (db->table_count >= db->table_cap) {
            db->table_cap = db->table_cap == 0 ? 4 : db->table_cap * 2;
            db->tables = (zk_sql_table*)realloc(db->tables, sizeof(zk_sql_table) * (size_t)db->table_cap);
        }
        zk_sql_table* tb = &db->tables[db->table_count++];
        memset(tb, 0, sizeof(*tb));
        tb->name = zk_str_clone(head);
        tb->cols = zk_arr_str_new();
        zk_arr_str defs = zk_sql_split_csv(zk_str_copy_buf(sql.ptr + lp + 1, rp - lp - 1));
        for (int64_t i = 0; i < defs.len; i++) {
            zk_arr_str parts = zk_str_split(zk_str_trim(defs.data[i]), zk_str_lit(" ", 1));
            if (parts.len > 0 && parts.data[0].len > 0) zk_arr_str_push(&tb->cols, parts.data[0]);
        }
        zk_sql_persist(db);
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_i64_str_ok(0);
    }

    if (zk_str_starts_with(up, zk_str_lit("INSERT INTO", 11))) {
        int64_t val_kw = zk_sql_find_kw(up, "VALUES");
        if (val_kw < 0) {
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_i64_str_err(zk_str_from_cstr("INSERT 缺少 VALUES"));
        }
        zk_str head = zk_str_trim(zk_str_copy_buf(sql.ptr + 11, val_kw - 11));
        int64_t lp = -1, rp = -1;
        for (int64_t i = 0; i < head.len; i++) {
            if (head.ptr[i] == '(' && lp < 0) lp = i;
            if (head.ptr[i] == ')') rp = i;
        }
        zk_str tname = lp >= 0 ? zk_str_trim(zk_str_copy_buf(head.ptr, lp)) : head;
        zk_sql_table* tb = zk_sql_find_table(db, tname);
        if (!tb) {
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_i64_str_err(zk_str_concat(zk_str_from_cstr("数据表不存在: "), tname));
        }
        int64_t vlp = -1, vrp = -1;
        for (int64_t i = val_kw; i < sql.len; i++) {
            if (sql.ptr[i] == '(' && vlp < 0) vlp = i;
            if (sql.ptr[i] == ')') vrp = i;
        }
        zk_arr_str vtoks = zk_sql_split_csv(zk_str_copy_buf(sql.ptr + vlp + 1, vrp - vlp - 1));
        zk_sql_row row;
        row.cells = zk_arr_str_new();
        row.is_num = zk_arr_bool_new();
        if (lp >= 0 && rp > lp) {
            /* Column-mapped INSERT INTO tbl (col1, col2, ...) VALUES (...) */
            for (int64_t c = 0; c < tb->cols.len; c++) {
                zk_arr_str_push(&row.cells, zk_str_lit("", 0));
                zk_arr_bool_push(&row.is_num, false);
            }
            zk_arr_str col_list = zk_sql_split_csv(zk_str_copy_buf(head.ptr + lp + 1, rp - lp - 1));
            int64_t pidx = 0;
            for (int64_t i = 0; i < vtoks.len && i < col_list.len; i++) {
                bool is_n = false;
                zk_str v = zk_str_clone(zk_sql_resolve_val(vtoks.data[i], &q, &pidx, &is_n));
                int64_t ci = zk_sql_col_idx(tb, col_list.data[i]);
                if (ci >= 0 && ci < row.cells.len) {
                    row.cells.data[ci] = v;
                    row.is_num.data[ci] = is_n;
                }
            }
        } else {
            int64_t pidx = 0;
            for (int64_t i = 0; i < vtoks.len; i++) {
                bool is_n = false;
                zk_str v = zk_str_clone(zk_sql_resolve_val(vtoks.data[i], &q, &pidx, &is_n));
                zk_arr_str_push(&row.cells, v);
                zk_arr_bool_push(&row.is_num, is_n);
            }
        }
        if (tb->row_count >= tb->row_cap) {
            tb->row_cap = tb->row_cap == 0 ? 8 : tb->row_cap * 2;
            tb->rows = (zk_sql_row*)realloc(tb->rows, sizeof(zk_sql_row) * (size_t)tb->row_cap);
        }
        tb->rows[tb->row_count++] = row;
        zk_sql_persist(db);
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_i64_str_ok(1);
    }

    if (zk_str_starts_with(up, zk_str_lit("DELETE FROM", 11))) {
        int64_t wh = zk_sql_find_kw(up, " WHERE ");
        zk_str tname = wh >= 0 ? zk_str_trim(zk_str_copy_buf(sql.ptr + 11, wh - 11))
                               : zk_str_trim(zk_str_copy_buf(sql.ptr + 11, sql.len - 11));
        zk_str wclause = wh >= 0 ? zk_str_trim(zk_str_copy_buf(sql.ptr + wh + 7, sql.len - wh - 7))
                                 : zk_str_lit("", 0);
        zk_sql_table* tb = zk_sql_find_table(db, tname);
        if (!tb) {
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_i64_str_err(zk_str_concat(zk_str_from_cstr("数据表不存在: "), tname));
        }
        int64_t deleted = 0, write_i = 0;
        for (int64_t r = 0; r < tb->row_count; r++) {
            if (zk_sql_eval_where(tb, &tb->rows[r], wclause, &q, 0)) {
                deleted++;
            } else {
                tb->rows[write_i++] = tb->rows[r];
            }
        }
        tb->row_count = write_i;
        zk_sql_persist(db);
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_i64_str_ok(deleted);
    }

    if (zk_str_starts_with(up, zk_str_lit("UPDATE ", 7))) {
        int64_t set_kw = zk_sql_find_kw(up, " SET ");
        if (set_kw < 0) { zk_raw_mutex_unlock(&db->mu); return zk_res_i64_str_err(zk_str_from_cstr("UPDATE 缺少 SET")); }
        zk_str tname = zk_str_trim(zk_str_copy_buf(sql.ptr + 7, set_kw - 7));
        int64_t wh = zk_sql_find_kw(up, " WHERE ");
        zk_str set_part = wh >= 0 ? zk_str_trim(zk_str_copy_buf(sql.ptr + set_kw + 5, wh - set_kw - 5))
                                  : zk_str_trim(zk_str_copy_buf(sql.ptr + set_kw + 5, sql.len - set_kw - 5));
        zk_str wclause = wh >= 0 ? zk_str_trim(zk_str_copy_buf(sql.ptr + wh + 7, sql.len - wh - 7))
                                 : zk_str_lit("", 0);
        zk_sql_table* tb = zk_sql_find_table(db, tname);
        if (!tb) { zk_raw_mutex_unlock(&db->mu); return zk_res_i64_str_err(zk_str_from_cstr("数据表不存在")); }

        /* Parse multi-column SET assignments: `col1 = ?, col2 = ?, views = views + 1` */
        zk_arr_str assigns = zk_sql_split_csv(set_part);
        int64_t set_cols[32];
        zk_str set_vals[32];
        bool set_is_num[32];
        int set_delta_op[32]; /* 0 = direct assign, 1 = +delta, -1 = -delta */
        int64_t set_delta_val[32];
        int set_count = 0;
        int64_t pidx = 0;

        for (int64_t a = 0; a < assigns.len && set_count < 32; a++) {
            zk_str item = zk_str_trim(assigns.data[a]);
            int64_t eq = -1;
            for (int64_t i = 0; i < item.len; i++) if (item.ptr[i] == '=') { eq = i; break; }
            if (eq <= 0) continue;
            zk_str scol = zk_str_trim(zk_str_copy_buf(item.ptr, eq));
            zk_str sval_raw = zk_str_trim(zk_str_copy_buf(item.ptr + eq + 1, item.len - eq - 1));
            int64_t ci = zk_sql_col_idx(tb, scol);

            /* Check arithmetic `col + N` or `col - N` */
            int dop = 0;
            int64_t dval = 0;
            int64_t plus_pos = zk_str_index_of(sval_raw, zk_str_lit("+", 1));
            int64_t minus_pos = zk_str_index_of(sval_raw, zk_str_lit("-", 1));
            if (plus_pos > 0 && sval_raw.ptr[0] != '\'' && sval_raw.ptr[0] != '"') {
                zk_str lhs_c = zk_str_trim(zk_str_copy_buf(sval_raw.ptr, plus_pos));
                if (zk_sql_col_idx(tb, lhs_c) == ci && ci >= 0) {
                    zk_str rhs_d = zk_str_trim(zk_str_copy_buf(sval_raw.ptr + plus_pos + 1, sval_raw.len - plus_pos - 1));
                    bool dn = false;
                    zk_str dv = zk_sql_resolve_val(rhs_d, &q, &pidx, &dn);
                    dop = 1;
                    dval = (int64_t)strtoll(zk_str_cstr(dv), NULL, 10);
                }
            } else if (minus_pos > 0 && sval_raw.ptr[0] != '\'' && sval_raw.ptr[0] != '"') {
                zk_str lhs_c = zk_str_trim(zk_str_copy_buf(sval_raw.ptr, minus_pos));
                if (zk_sql_col_idx(tb, lhs_c) == ci && ci >= 0) {
                    zk_str rhs_d = zk_str_trim(zk_str_copy_buf(sval_raw.ptr + minus_pos + 1, sval_raw.len - minus_pos - 1));
                    bool dn = false;
                    zk_str dv = zk_sql_resolve_val(rhs_d, &q, &pidx, &dn);
                    dop = -1;
                    dval = (int64_t)strtoll(zk_str_cstr(dv), NULL, 10);
                }
            }

            if (dop != 0) {
                set_cols[set_count] = ci;
                set_vals[set_count] = zk_str_lit("", 0);
                set_is_num[set_count] = true;
                set_delta_op[set_count] = dop;
                set_delta_val[set_count] = dval;
                set_count++;
            } else {
                bool is_n = false;
                zk_str sval = zk_str_clone(zk_sql_resolve_val(sval_raw, &q, &pidx, &is_n));
                if (ci >= 0) {
                    set_cols[set_count] = ci;
                    set_vals[set_count] = sval;
                    set_is_num[set_count] = is_n;
                    set_delta_op[set_count] = 0;
                    set_delta_val[set_count] = 0;
                    set_count++;
                }
            }
        }

        int64_t updated = 0;
        for (int64_t r = 0; r < tb->row_count; r++) {
            if (zk_sql_eval_where(tb, &tb->rows[r], wclause, &q, pidx)) {
                for (int s = 0; s < set_count; s++) {
                    int64_t ci = set_cols[s];
                    if (ci < 0 || ci >= tb->rows[r].cells.len) continue;
                    if (set_delta_op[s] != 0) {
                        int64_t cur_v = (int64_t)strtoll(zk_str_cstr(tb->rows[r].cells.data[ci]), NULL, 10);
                        int64_t next_v = set_delta_op[s] > 0 ? (cur_v + set_delta_val[s]) : (cur_v - set_delta_val[s]);
                        tb->rows[r].cells.data[ci] = zk_str_from_i64(next_v);
                        tb->rows[r].is_num.data[ci] = true;
                    } else {
                        tb->rows[r].cells.data[ci] = zk_str_clone(set_vals[s]);
                        tb->rows[r].is_num.data[ci] = set_is_num[s];
                    }
                }
                updated++;
            }
        }
        zk_sql_persist(db);
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_i64_str_ok(updated);
    }

    zk_raw_mutex_unlock(&db->mu);
    return zk_res_i64_str_ok(0);
}

static inline zk_res_i64_str zk_sqlite_exec_str(zk_sqldb db, zk_str sql) {
    return zk_sqlite_exec_query(db, zk_sql_query_new(sql));
}

static inline zk_str zk_sql_row_to_json(zk_sql_table* tb, zk_sql_row* row, zk_arr_str sel_cols) {
    zk_str out = zk_str_lit("{", 1);
    bool all = sel_cols.len == 1 && zk_str_eq(sel_cols.data[0], zk_str_lit("*", 1));
    int64_t n = all ? tb->cols.len : sel_cols.len;
    bool first = true;
    for (int64_t i = 0; i < n; i++) {
        int64_t ci = all ? i : zk_sql_col_idx(tb, sel_cols.data[i]);
        if (ci < 0 || ci >= row->cells.len) continue;
        if (!first) out = zk_str_concat(out, zk_str_lit(",", 1));
        first = false;
        out = zk_str_concat(out, zk_json_escape_str(tb->cols.data[ci]));
        out = zk_str_concat(out, zk_str_lit(":", 1));
        if (row->is_num.data[ci]) {
            out = zk_str_concat(out, row->cells.data[ci]);
        } else {
            out = zk_str_concat(out, zk_json_escape_str(row->cells.data[ci]));
        }
    }
    return zk_str_concat(out, zk_str_lit("}", 1));
}

static inline zk_res_str_str zk_sqlite_query_impl(zk_sqldb db, zk_sql_query q, bool single) {
    zk_raw_mutex_lock(&db->mu);
    zk_str sql = zk_str_trim(q.sql);
    if (sql.len > 0 && sql.ptr[sql.len - 1] == ';') sql = zk_str_trim(zk_str_copy_buf(sql.ptr, sql.len - 1));
    zk_str up = zk_str_upper(sql);
    int64_t from_kw = zk_sql_find_kw(up, " FROM ");
    if (!zk_str_starts_with(up, zk_str_lit("SELECT ", 7)) || from_kw < 0) {
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_str_str_err(zk_str_from_cstr("SELECT 语句语法错误"));
    }
    zk_arr_str sel_cols = zk_sql_split_csv(zk_str_copy_buf(sql.ptr + 7, from_kw - 7));
    zk_str rest = zk_str_trim(zk_str_copy_buf(sql.ptr + from_kw + 6, sql.len - from_kw - 6));
    zk_str rup = zk_str_upper(rest);

    int64_t wh = zk_sql_find_kw(rup, " WHERE ");
    int64_t ord = zk_sql_find_kw(rup, " ORDER BY ");
    int64_t lim = zk_sql_find_kw(rup, " LIMIT ");
    int64_t off = zk_sql_find_kw(rup, " OFFSET ");

    int64_t t_end = rest.len;
    if (wh >= 0 && wh < t_end) t_end = wh;
    if (ord >= 0 && ord < t_end) t_end = ord;
    if (lim >= 0 && lim < t_end) t_end = lim;
    if (off >= 0 && off < t_end) t_end = off;

    zk_str tname = zk_str_trim(zk_str_copy_buf(rest.ptr, t_end));
    zk_sql_table* tb = zk_sql_find_table(db, tname);
    if (!tb) {
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_str_str_err(zk_str_concat(zk_str_from_cstr("数据表不存在: "), tname));
    }

    zk_str wclause = zk_str_lit("", 0);
    if (wh >= 0) {
        int64_t w_end = rest.len;
        if (ord > wh && ord < w_end) w_end = ord;
        if (lim > wh && lim < w_end) w_end = lim;
        if (off > wh && off < w_end) w_end = off;
        wclause = zk_str_trim(zk_str_copy_buf(rest.ptr + wh + 7, w_end - wh - 7));
    }

    int64_t post_w_pidx = zk_sql_count_qmarks(wclause);
    int64_t limit_n = -1;
    if (lim >= 0) {
        int64_t l_end = (off > lim) ? off : rest.len;
        zk_str lstr = zk_str_trim(zk_str_copy_buf(rest.ptr + lim + 7, l_end - lim - 7));
        bool ln = false;
        zk_str lval = zk_sql_resolve_val(lstr, &q, &post_w_pidx, &ln);
        limit_n = (int64_t)strtoll(zk_str_cstr(lval), NULL, 10);
    }
    int64_t offset_n = 0;
    if (off >= 0) {
        zk_str ostr = zk_str_trim(zk_str_copy_buf(rest.ptr + off + 8, rest.len - off - 8));
        bool on = false;
        zk_str oval = zk_sql_resolve_val(ostr, &q, &post_w_pidx, &on);
        offset_n = (int64_t)strtoll(zk_str_cstr(oval), NULL, 10);
        if (offset_n < 0) offset_n = 0;
    }

    int64_t* matched = (int64_t*)malloc(sizeof(int64_t) * (size_t)(tb->row_count + 1));
    int64_t mcount = 0;
    for (int64_t r = 0; r < tb->row_count; r++) {
        if (zk_sql_eval_where(tb, &tb->rows[r], wclause, &q, 0)) {
            matched[mcount++] = r;
        }
    }

    /* Multi-column ORDER BY (`ORDER BY pinned DESC, id DESC`) */
    if (ord >= 0 && mcount > 1) {
        int64_t o_end = rest.len;
        if (lim > ord && lim < o_end) o_end = lim;
        if (off > ord && off < o_end) o_end = off;
        zk_str opart = zk_str_trim(zk_str_copy_buf(rest.ptr + ord + 10, o_end - ord - 10));
        zk_arr_str okeys = zk_sql_split_csv(opart);
        int64_t o_cols[8];
        bool o_desc[8];
        int o_cnt = 0;
        for (int64_t k = 0; k < okeys.len && o_cnt < 8; k++) {
            zk_arr_str otoks = zk_str_split(zk_str_trim(okeys.data[k]), zk_str_lit(" ", 1));
            int64_t oci = otoks.len > 0 ? zk_sql_col_idx(tb, otoks.data[0]) : -1;
            if (oci >= 0) {
                bool desc = false;
                for (int64_t t = 1; t < otoks.len; t++) {
                    if (zk_str_eq(zk_str_upper(otoks.data[t]), zk_str_lit("DESC", 4))) desc = true;
                }
                o_cols[o_cnt] = oci;
                o_desc[o_cnt] = desc;
                o_cnt++;
            }
        }
        if (o_cnt > 0) {
            for (int64_t i = 0; i < mcount; i++) {
                for (int64_t j = i + 1; j < mcount; j++) {
                    zk_sql_row* a = &tb->rows[matched[i]];
                    zk_sql_row* b = &tb->rows[matched[j]];
                    bool swap = false;
                    for (int k = 0; k < o_cnt; k++) {
                        int64_t oci = o_cols[k];
                        int cmp = 0;
                        if (a->is_num.data[oci] || b->is_num.data[oci]) {
                            double da = strtod(zk_str_cstr(a->cells.data[oci]), NULL);
                            double dbv = strtod(zk_str_cstr(b->cells.data[oci]), NULL);
                            cmp = (da > dbv) ? 1 : ((da < dbv) ? -1 : 0);
                        } else {
                            cmp = strcmp(zk_str_cstr(a->cells.data[oci]), zk_str_cstr(b->cells.data[oci]));
                        }
                        if (cmp != 0) {
                            swap = (o_desc[k] && cmp < 0) || (!o_desc[k] && cmp > 0);
                            break;
                        }
                    }
                    if (swap) {
                        int64_t tmp = matched[i]; matched[i] = matched[j]; matched[j] = tmp;
                    }
                }
            }
        }
    }

    /* Aggregate functions: COUNT(*), SUM(col), AVG(col), MAX(col) */
    if (sel_cols.len == 1) {
        zk_str s0 = zk_str_trim(sel_cols.data[0]);
        zk_str s0u = zk_str_upper(s0);
        if (zk_str_starts_with(s0u, zk_str_lit("COUNT(", 6))) {
            char buf[128];
            int n = snprintf(buf, sizeof(buf), single ? "{\"count\":%lld}" : "[{\"count\":%lld}]", (long long)mcount);
            free(matched);
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_str_str_ok(zk_str_copy_buf(buf, n));
        }
        if (zk_str_starts_with(s0u, zk_str_lit("MAX(", 4))) {
            int64_t rp = s0.len - 1;
            while (rp > 4 && s0.ptr[rp] != ')') rp--;
            zk_str col = zk_str_trim(zk_str_copy_buf(s0.ptr + 4, rp - 4));
            int64_t ci = zk_sql_col_idx(tb, col);
            int64_t mx = 0;
            if (ci >= 0) {
                for (int64_t i = 0; i < mcount; i++) {
                    int64_t v = (int64_t)strtoll(zk_str_cstr(tb->rows[matched[i]].cells.data[ci]), NULL, 10);
                    if (i == 0 || v > mx) mx = v;
                }
            }
            char buf[128];
            int n = snprintf(buf, sizeof(buf), single ? "{\"max\":%lld}" : "[{\"max\":%lld}]", (long long)mx);
            free(matched);
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_str_str_ok(zk_str_copy_buf(buf, n));
        }
        if (zk_str_starts_with(s0u, zk_str_lit("SUM(", 4)) || zk_str_starts_with(s0u, zk_str_lit("AVG(", 4))) {
            bool is_avg = zk_str_starts_with(s0u, zk_str_lit("AVG(", 4));
            int64_t rp = s0.len - 1;
            while (rp > 4 && s0.ptr[rp] != ')') rp--;
            zk_str col = zk_str_trim(zk_str_copy_buf(s0.ptr + 4, rp - 4));
            int64_t ci = zk_sql_col_idx(tb, col);
            double total = 0.0;
            if (ci >= 0) {
                for (int64_t i = 0; i < mcount; i++) {
                    total += strtod(zk_str_cstr(tb->rows[matched[i]].cells.data[ci]), NULL);
                }
            }
            double val = (is_avg && mcount > 0) ? (total / (double)mcount) : total;
            char buf[128];
            const char* key = is_avg ? "avg" : "sum";
            int n = snprintf(buf, sizeof(buf), single ? "{\"%s\":%g}" : "[{\"%s\":%g}]", key, val);
            free(matched);
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_str_str_ok(zk_str_copy_buf(buf, n));
        }
    }

    int64_t start_i = offset_n < mcount ? offset_n : mcount;
    int64_t end_i = mcount;
    if (limit_n >= 0 && start_i + limit_n < end_i) end_i = start_i + limit_n;

    if (single) {
        if (start_i >= end_i) {
            free(matched);
            zk_raw_mutex_unlock(&db->mu);
            return zk_res_str_str_err(zk_str_from_cstr("未找到匹配记录"));
        }
        zk_str rjson = zk_sql_row_to_json(tb, &tb->rows[matched[start_i]], sel_cols);
        free(matched);
        zk_raw_mutex_unlock(&db->mu);
        return zk_res_str_str_ok(rjson);
    }

    zk_str out = zk_str_lit("[", 1);
    for (int64_t i = start_i; i < end_i; i++) {
        if (i > start_i) out = zk_str_concat(out, zk_str_lit(",", 1));
        out = zk_str_concat(out, zk_sql_row_to_json(tb, &tb->rows[matched[i]], sel_cols));
    }
    out = zk_str_concat(out, zk_str_lit("]", 1));
    free(matched);
    zk_raw_mutex_unlock(&db->mu);
    return zk_res_str_str_ok(out);
}

static inline zk_res_str_str zk_sqlite_query(zk_sqldb db, zk_sql_query q) {
    return zk_sqlite_query_impl(db, q, false);
}
static inline zk_res_str_str zk_sqlite_query_str(zk_sqldb db, zk_str s) {
    return zk_sqlite_query_impl(db, zk_sql_query_new(s), false);
}
static inline zk_res_str_str zk_sqlite_query_one(zk_sqldb db, zk_sql_query q) {
    return zk_sqlite_query_impl(db, q, true);
}
static inline zk_res_str_str zk_sqlite_query_one_str(zk_sqldb db, zk_str s) {
    return zk_sqlite_query_impl(db, zk_sql_query_new(s), true);
}

#endif
