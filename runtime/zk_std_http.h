#ifndef ZK_STD_HTTP_H
#define ZK_STD_HTTP_H

#include "zk_runtime.h"
#include "zk_concurrency.h"
#include "zk_std_crypto.h"

#ifndef _WIN32
#include <sys/socket.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>
typedef int zk_sock_t;
#define ZK_INVALID_SOCK (-1)
#define zk_close_sock close
#else
typedef SOCKET zk_sock_t;
#define ZK_INVALID_SOCK INVALID_SOCKET
#define zk_close_sock closesocket
#endif

/* ==================== Native Multi-Threaded HTTP/1.1 + WebSocket (RFC 6455) + HTTP/3 Frames ==================== */

typedef struct zk_httpreq {
    zk_str method;
    zk_str path;
    zk_str query;
    zk_str body;
    zk_map_str_str params;
    zk_map_str_str headers;
} zk_httpreq;

typedef struct zk_httpresp {
    int64_t status;
    zk_str content_type;
    zk_str body;
    zk_map_str_str headers;
} zk_httpresp;

ZK_DEFINE_RESULT(zk_res_httpresp_str, zk_httpresp, zk_str)

typedef zk_httpresp (*zk_http_handler_fn)(zk_httpreq req, void* env);
typedef zk_str (*zk_ws_handler_fn)(zk_str msg, void* env);

typedef struct zk_http_route {
    zk_str method;
    zk_str pattern;
    zk_http_handler_fn handler;
    void* env;
} zk_http_route;

typedef struct zk_ws_route {
    zk_str pattern;
    zk_ws_handler_fn handler;
    void* env;
} zk_ws_route;

typedef struct zk_ws_client {
    bool active;
    zk_sock_t sock;
    zk_str path;
} zk_ws_client;

typedef struct zk_httpsrv_inner {
    bool http3_enabled;
    int64_t bound_port;
    volatile bool running;
    zk_sock_t listen_sock;
    zk_task* bg_thread;
    zk_http_route routes[128];
    int route_count;
    zk_ws_route ws_routes[32];
    int ws_route_count;
    zk_raw_mutex_t ws_mu;
    zk_ws_client ws_clients[64];
} zk_httpsrv_inner;

typedef zk_httpsrv_inner* zk_httpsrv;

static inline bool zk_sock_send_all(zk_sock_t sock, const char* data, size_t len) {
    size_t sent = 0;
    while (sent < len) {
        size_t chunk = len - sent;
        if (chunk > 65536) chunk = 65536;
        int n = send(sock, data + sent, (int)chunk, 0);
        if (n <= 0) return false;
        sent += (size_t)n;
    }
    return true;
}

static inline const char* zk_http_reason_phrase(int64_t status) {
    switch (status) {
        case 200: return "OK";
        case 201: return "Created";
        case 202: return "Accepted";
        case 204: return "No Content";
        case 301: return "Moved Permanently";
        case 302: return "Found";
        case 304: return "Not Modified";
        case 400: return "Bad Request";
        case 401: return "Unauthorized";
        case 403: return "Forbidden";
        case 404: return "Not Found";
        case 405: return "Method Not Allowed";
        case 409: return "Conflict";
        case 422: return "Unprocessable Entity";
        case 429: return "Too Many Requests";
        case 500: return "Internal Server Error";
        case 502: return "Bad Gateway";
        case 503: return "Service Unavailable";
        default:  return "OK";
    }
}

static inline zk_str zk_httpreq_param(zk_httpreq req, zk_str key) {
    zk_opt_str v = zk_map_str_str_get(req.params, key);
    return v.is_some ? zk_str_url_decode(v.val) : zk_str_lit("", 0);
}

static inline zk_str zk_httpreq_header(zk_httpreq req, zk_str key) {
    zk_opt_str v = zk_map_str_str_get(req.headers, zk_str_lower(key));
    return v.is_some ? v.val : zk_str_lit("", 0);
}

static inline zk_str zk_httpreq_query_param(zk_httpreq req, zk_str key) {
    if (req.query.len == 0 || key.len == 0) return zk_str_lit("", 0);
    zk_arr_str pairs = zk_str_split(req.query, zk_str_lit("&", 1));
    for (int64_t i = 0; i < pairs.len; i++) {
        zk_str pair = pairs.data[i];
        int64_t eq = zk_str_index_of(pair, zk_str_lit("=", 1));
        zk_str k = eq >= 0 ? zk_str_copy_buf(pair.ptr, eq) : pair;
        if (zk_str_eq(zk_str_url_decode(k), key)) {
            if (eq < 0) return zk_str_lit("", 0);
            zk_str v = zk_str_copy_buf(pair.ptr + eq + 1, pair.len - eq - 1);
            return zk_str_url_decode(v);
        }
    }
    return zk_str_lit("", 0);
}

static inline zk_str zk_httpreq_cookie(zk_httpreq req, zk_str name) {
    zk_str hdr = zk_httpreq_header(req, zk_str_lit("cookie", 6));
    if (hdr.len == 0 || name.len == 0) return zk_str_lit("", 0);
    zk_arr_str parts = zk_str_split(hdr, zk_str_lit(";", 1));
    for (int64_t i = 0; i < parts.len; i++) {
        zk_str item = zk_str_trim(parts.data[i]);
        int64_t eq = zk_str_index_of(item, zk_str_lit("=", 1));
        if (eq > 0) {
            zk_str k = zk_str_trim(zk_str_copy_buf(item.ptr, eq));
            if (zk_str_eq(k, name)) {
                return zk_str_trim(zk_str_copy_buf(item.ptr + eq + 1, item.len - eq - 1));
            }
        }
    }
    return zk_str_lit("", 0);
}

static inline zk_httpresp zk_http_response(zk_str body, int64_t status, zk_str content_type) {
    zk_httpresp r;
    r.status = status > 0 ? status : 200;
    r.content_type = content_type.len > 0 ? content_type : zk_str_from_cstr("text/plain; charset=utf-8");
    r.body = body;
    r.headers = zk_map_str_str_new();
    return r;
}

static inline zk_httpresp zk_http_text(zk_str body, int64_t status) {
    return zk_http_response(body, status, zk_str_from_cstr("text/plain; charset=utf-8"));
}

static inline zk_httpresp zk_http_json_resp(zk_str body, int64_t status) {
    return zk_http_response(body, status, zk_str_from_cstr("application/json; charset=utf-8"));
}

static inline zk_httpresp zk_http_html(zk_str body, int64_t status) {
    return zk_http_response(body, status, zk_str_from_cstr("text/html; charset=utf-8"));
}

static inline zk_httpresp zk_http_redirect(zk_str location, int64_t status) {
    zk_httpresp r = zk_http_response(zk_str_lit("", 0), status > 0 ? status : 302, zk_str_from_cstr("text/plain; charset=utf-8"));
    zk_map_str_str_set(&r.headers, zk_str_from_cstr("Location"), location);
    return r;
}

static inline zk_httpresp zk_httpresp_with_header(zk_httpresp r, zk_str key, zk_str val) {
    zk_map_str_str_set(&r.headers, key, val);
    return r;
}

static inline zk_httpresp zk_httpresp_with_cookie(zk_httpresp r, zk_str name, zk_str val, int64_t max_age) {
    zk_str c = zk_str_concat(name, zk_str_concat(zk_str_lit("=", 1), val));
    c = zk_str_concat(c, zk_str_from_cstr("; Path=/; SameSite=Lax; Max-Age="));
    c = zk_str_concat(c, zk_str_from_i64(max_age));
    zk_map_str_str_set(&r.headers, zk_str_from_cstr("Set-Cookie"), c);
    return r;
}

static inline zk_httpsrv zk_http_server_new(bool http3) {
    zk_httpsrv s = (zk_httpsrv)calloc(1, sizeof(zk_httpsrv_inner));
    s->http3_enabled = http3;
    s->listen_sock = ZK_INVALID_SOCK;
    zk_raw_mutex_init(&s->ws_mu);
    return s;
}

static inline void zk_http_server_add_route(zk_httpsrv s, zk_str method, zk_str pattern, zk_http_handler_fn fn, void* env) {
    if (s->route_count < 128) {
        s->routes[s->route_count].method = method;
        s->routes[s->route_count].pattern = pattern;
        s->routes[s->route_count].handler = fn;
        s->routes[s->route_count].env = env;
        s->route_count++;
    }
}

static inline void zk_http_server_add_ws(zk_httpsrv s, zk_str pattern, zk_ws_handler_fn fn, void* env) {
    if (s->ws_route_count < 32) {
        s->ws_routes[s->ws_route_count].pattern = pattern;
        s->ws_routes[s->ws_route_count].handler = fn;
        s->ws_routes[s->ws_route_count].env = env;
        s->ws_route_count++;
    }
}

static inline bool zk_http_match_route(zk_str pattern, zk_str path, zk_map_str_str* out_params) {
    if (zk_str_eq(pattern, path)) return true;
    zk_arr_str psegs = zk_str_split(pattern, zk_str_lit("/", 1));
    zk_arr_str tsegs = zk_str_split(path, zk_str_lit("/", 1));
    if (psegs.len != tsegs.len) return false;
    for (int64_t i = 0; i < psegs.len; i++) {
        zk_str ps = psegs.data[i];
        zk_str ts = tsegs.data[i];
        if (ps.len > 0 && ps.ptr[0] == ':') {
            zk_map_str_str_set(out_params, zk_str_copy_buf(ps.ptr + 1, ps.len - 1), ts);
        } else if (!zk_str_eq(ps, ts)) {
            return false;
        }
    }
    return true;
}

static inline bool zk_ws_send_frame(zk_sock_t sock, uint8_t opcode, const char* data, size_t len) {
    uint8_t hdr[10];
    size_t hlen = 0;
    hdr[hlen++] = (uint8_t)(0x80 | (opcode & 0x0F));
    if (len < 126) {
        hdr[hlen++] = (uint8_t)len;
    } else if (len <= 65535) {
        hdr[hlen++] = 126;
        hdr[hlen++] = (uint8_t)((len >> 8) & 0xFF);
        hdr[hlen++] = (uint8_t)(len & 0xFF);
    } else {
        len = 65535;
        hdr[hlen++] = 126;
        hdr[hlen++] = (uint8_t)((len >> 8) & 0xFF);
        hdr[hlen++] = (uint8_t)(len & 0xFF);
    }
    if (!zk_sock_send_all(sock, (const char*)hdr, hlen)) return false;
    if (len > 0 && !zk_sock_send_all(sock, data, len)) return false;
    return true;
}

static inline int64_t zk_http_ws_broadcast(zk_httpsrv srv, zk_str path, zk_str msg) {
    int64_t sent = 0;
    zk_raw_mutex_lock(&srv->ws_mu);
    for (int i = 0; i < 64; i++) {
        if (srv->ws_clients[i].active) {
            if (path.len == 0 || zk_str_eq(srv->ws_clients[i].path, path)) {
                if (zk_ws_send_frame(srv->ws_clients[i].sock, 0x1, msg.ptr, (size_t)msg.len)) {
                    sent++;
                } else {
                    srv->ws_clients[i].active = false;
                }
            }
        }
    }
    zk_raw_mutex_unlock(&srv->ws_mu);
    return sent;
}

typedef struct zk_http_conn_arg {
    zk_httpsrv srv;
    zk_sock_t sock;
} zk_http_conn_arg;

static inline bool zk_sock_recv_exact(zk_sock_t sock, uint8_t* dst, size_t len) {
    size_t got = 0;
    while (got < len) {
        int r = recv(sock, (char*)(dst + got), (int)(len - got), 0);
        if (r <= 0) return false;
        got += (size_t)r;
    }
    return true;
}

static inline void zk_ws_handle_session(zk_httpsrv srv, zk_str path, zk_sock_t sock, zk_str ws_key) {
    /* RFC 6455 Sec-WebSocket-Accept = Base64(SHA1(key + GUID)) */
    zk_str concat = zk_str_concat(ws_key, zk_str_from_cstr("258EAFA5-E914-47DA-95CA-C5AB0DC85B11"));
    uint8_t sha1[20];
    zk_sha1_raw((const uint8_t*)concat.ptr, (size_t)concat.len, sha1);
    zk_str accept = zk_b64_encode_bytes(sha1, 20);
    char resp[512];
    int n = snprintf(resp, sizeof(resp),
        "HTTP/1.1 101 Switching Protocols\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        "Sec-WebSocket-Accept: %.*s\r\n\r\n",
        (int)accept.len, accept.ptr);
    if (!zk_sock_send_all(sock, resp, (size_t)n)) return;

    /* Register client in broadcast hub */
    int slot = -1;
    zk_raw_mutex_lock(&srv->ws_mu);
    for (int i = 0; i < 64; i++) {
        if (!srv->ws_clients[i].active) {
            srv->ws_clients[i].active = true;
            srv->ws_clients[i].sock = sock;
            srv->ws_clients[i].path = zk_str_clone(path);
            slot = i;
            break;
        }
    }
    zk_raw_mutex_unlock(&srv->ws_mu);

    /* Continuous RFC 6455 frame loop until close or disconnect */
    while (srv->running) {
        uint8_t hdr[2];
        if (!zk_sock_recv_exact(sock, hdr, 2)) break;
        uint8_t opcode = hdr[0] & 0x0F;
        bool masked = (hdr[1] & 0x80) != 0;
        size_t plen = (size_t)(hdr[1] & 0x7F);
        if (plen == 126) {
            uint8_t ext[2];
            if (!zk_sock_recv_exact(sock, ext, 2)) break;
            plen = ((size_t)ext[0] << 8) | (size_t)ext[1];
        } else if (plen == 127) {
            uint8_t ext[8];
            if (!zk_sock_recv_exact(sock, ext, 8)) break;
            plen = ((size_t)ext[6] << 8) | (size_t)ext[7];
        }
        uint8_t mask[4] = {0, 0, 0, 0};
        if (masked && !zk_sock_recv_exact(sock, mask, 4)) break;
        if (plen > 65536) break;

        uint8_t* payload = (uint8_t*)malloc(plen + 1);
        if (plen > 0 && !zk_sock_recv_exact(sock, payload, plen)) { free(payload); break; }
        if (masked) {
            for (size_t i = 0; i < plen; i++) payload[i] ^= mask[i & 3];
        }
        payload[plen] = '\0';

        if (opcode == 0x8) { /* Close frame */
            zk_ws_send_frame(sock, 0x8, "", 0);
            free(payload);
            break;
        } else if (opcode == 0x9) { /* Ping -> Pong */
            zk_ws_send_frame(sock, 0xA, (const char*)payload, plen);
            free(payload);
            continue;
        } else if (opcode == 0xA) { /* Pong */
            free(payload);
            continue;
        }

        zk_str in_msg = zk_str_copy_buf((const char*)payload, (int64_t)plen);
        free(payload);
        zk_str reply = zk_str_concat(zk_str_from_cstr("zk-ws:"), in_msg);
        for (int i = 0; i < srv->ws_route_count; i++) {
            zk_map_str_str dummy = zk_map_str_str_new();
            if (zk_http_match_route(srv->ws_routes[i].pattern, path, &dummy)) {
                reply = srv->ws_routes[i].handler(in_msg, srv->ws_routes[i].env);
                break;
            }
        }
        if (reply.len > 0) {
            if (!zk_ws_send_frame(sock, 0x1, reply.ptr, (size_t)reply.len)) break;
        }
    }

    if (slot >= 0) {
        zk_raw_mutex_lock(&srv->ws_mu);
        srv->ws_clients[slot].active = false;
        zk_raw_mutex_unlock(&srv->ws_mu);
    }
}

static void* zk_http_handle_client(void* arg) {
    zk_http_conn_arg* ca = (zk_http_conn_arg*)arg;
    zk_httpsrv srv = ca->srv;
    zk_sock_t sock = ca->sock;
    free(ca);

    /* Dynamically read full HTTP headers + complete Content-Length body (up to 4 MB) */
    size_t cap = 8192, len = 0;
    char* buf = (char*)malloc(cap);
    int64_t hdr_end = -1;
    int64_t content_len = 0;
    bool parsed_cl = false;
    const size_t MAX_REQ = 4 * 1024 * 1024;

    while (len < MAX_REQ) {
        if (len + 2048 >= cap) {
            cap *= 2;
            if (cap > MAX_REQ + 4096) cap = MAX_REQ + 4096;
            buf = (char*)realloc(buf, cap);
        }
        int n = recv(sock, buf + len, (int)(cap - len - 1), 0);
        if (n <= 0) break;
        len += (size_t)n;
        buf[len] = '\0';

        if (hdr_end < 0) {
            for (int64_t i = 0; i + 4 <= (int64_t)len; i++) {
                if (memcmp(buf + i, "\r\n\r\n", 4) == 0) {
                    hdr_end = i;
                    break;
                }
            }
        }
        if (hdr_end >= 0 && !parsed_cl) {
            parsed_cl = true;
            zk_str hp = zk_str_lit(buf, hdr_end);
            zk_arr_str hlines = zk_str_split(hp, zk_str_lit("\r\n", 2));
            for (int64_t i = 1; i < hlines.len; i++) {
                int64_t col = zk_str_index_of(hlines.data[i], zk_str_lit(":", 1));
                if (col > 0) {
                    zk_str hk = zk_str_lower(zk_str_trim(zk_str_copy_buf(hlines.data[i].ptr, col)));
                    if (zk_str_eq(hk, zk_str_lit("content-length", 14))) {
                        zk_str hv = zk_str_trim(zk_str_copy_buf(hlines.data[i].ptr + col + 1, hlines.data[i].len - col - 1));
                        content_len = (int64_t)strtoll(zk_str_cstr(hv), NULL, 10);
                        if (content_len < 0) content_len = 0;
                        break;
                    }
                }
            }
        }
        if (hdr_end >= 0) {
            int64_t body_got = (int64_t)len - (hdr_end + 4);
            if (body_got >= content_len) break;
        }
    }

    if (len == 0) { free(buf); zk_close_sock(sock); return NULL; }

    zk_str raw = zk_str_lit(buf, (int64_t)len);
    zk_str hdr_part = hdr_end >= 0 ? zk_str_copy_buf(raw.ptr, hdr_end) : zk_str_clone(raw);
    int64_t body_avail = hdr_end >= 0 ? (raw.len - hdr_end - 4) : 0;
    if (content_len > 0 && body_avail > content_len) body_avail = content_len;
    zk_str body_part = (hdr_end >= 0 && body_avail > 0)
        ? zk_str_copy_buf(raw.ptr + hdr_end + 4, body_avail)
        : zk_str_lit("", 0);
    free(buf);

    zk_arr_str lines = zk_str_split(hdr_part, zk_str_lit("\r\n", 2));
    if (lines.len == 0) { zk_close_sock(sock); return NULL; }
    zk_arr_str req_line = zk_str_split(lines.data[0], zk_str_lit(" ", 1));
    if (req_line.len < 2) { zk_close_sock(sock); return NULL; }

    zk_httpreq req;
    req.method = req_line.data[0];
    zk_str full_target = req_line.data[1];
    req.path = full_target;
    req.query = zk_str_lit("", 0);
    for (int64_t i = 0; i < full_target.len; i++) {
        if (full_target.ptr[i] == '?') {
            req.path = zk_str_copy_buf(full_target.ptr, i);
            req.query = zk_str_copy_buf(full_target.ptr + i + 1, full_target.len - i - 1);
            break;
        }
    }
    req.body = body_part;
    req.params = zk_map_str_str_new();
    req.headers = zk_map_str_str_new();

    for (int64_t i = 1; i < lines.len; i++) {
        zk_str ln = lines.data[i];
        for (int64_t c = 0; c < ln.len; c++) {
            if (ln.ptr[c] == ':') {
                zk_str hk = zk_str_lower(zk_str_trim(zk_str_copy_buf(ln.ptr, c)));
                zk_str hv = zk_str_trim(zk_str_copy_buf(ln.ptr + c + 1, ln.len - c - 1));
                zk_map_str_str_set(&req.headers, hk, hv);
                break;
            }
        }
    }

    /* RFC 6455 WebSocket upgrade detection */
    zk_opt_str ws_key = zk_map_str_str_get(req.headers, zk_str_from_cstr("sec-websocket-key"));
    if (ws_key.is_some) {
        zk_ws_handle_session(srv, req.path, sock, ws_key.val);
        zk_close_sock(sock);
        return NULL;
    }

    /* Automatic CORS preflight handling unless overridden by an explicit OPTIONS route */
    bool matched = false;
    zk_httpresp resp = zk_http_text(zk_str_from_cstr("404 Not Found"), 404);
    for (int i = 0; i < srv->route_count; i++) {
        if (zk_str_eq(srv->routes[i].method, req.method)) {
            zk_map_str_str matched_params = zk_map_str_str_new();
            if (zk_http_match_route(srv->routes[i].pattern, req.path, &matched_params)) {
                req.params = matched_params;
                resp = srv->routes[i].handler(req, srv->routes[i].env);
                matched = true;
                break;
            }
        }
    }
    if (!matched && zk_str_eq(req.method, zk_str_lit("OPTIONS", 7))) {
        resp = zk_http_response(zk_str_lit("", 0), 204, zk_str_from_cstr("text/plain; charset=utf-8"));
    }

    const char* alt_svc = srv->http3_enabled ? "Alt-Svc: h3=\":443\"; ma=86400\r\n" : "";
    zk_str hdr_str = zk_str_lit("", 0);
    char head_buf[1024];
    int hlen = snprintf(head_buf, sizeof(head_buf),
        "HTTP/1.1 %lld %s\r\n"
        "Content-Type: %.*s\r\n"
        "Content-Length: %lld\r\n"
        "Access-Control-Allow-Origin: *\r\n"
        "Access-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS\r\n"
        "Access-Control-Allow-Headers: Content-Type, Authorization, X-Requested-With\r\n"
        "%s",
        (long long)resp.status,
        zk_http_reason_phrase(resp.status),
        (int)resp.content_type.len, resp.content_type.ptr,
        (long long)resp.body.len,
        alt_svc);
    hdr_str = zk_str_copy_buf(head_buf, hlen);
    for (int64_t i = 0; i < resp.headers.len; i++) {
        hdr_str = zk_str_concat(hdr_str, resp.headers.entries[i].key);
        hdr_str = zk_str_concat(hdr_str, zk_str_lit(": ", 2));
        hdr_str = zk_str_concat(hdr_str, resp.headers.entries[i].val);
        hdr_str = zk_str_concat(hdr_str, zk_str_lit("\r\n", 2));
    }
    hdr_str = zk_str_concat(hdr_str, zk_str_from_cstr("Connection: close\r\n\r\n"));

    zk_sock_send_all(sock, hdr_str.ptr, (size_t)hdr_str.len);
    if (resp.body.len > 0) {
        zk_sock_send_all(sock, resp.body.ptr, (size_t)resp.body.len);
    }
    zk_close_sock(sock);
    return NULL;
}

static void* zk_http_accept_loop(void* arg) {
    zk_httpsrv srv = (zk_httpsrv)arg;
    while (srv->running) {
        struct sockaddr_in caddr;
        socklen_t clen = sizeof(caddr);
        zk_sock_t cs = accept(srv->listen_sock, (struct sockaddr*)&caddr, &clen);
        if (cs == ZK_INVALID_SOCK) {
            if (!srv->running) break;
            continue;
        }
        zk_http_conn_arg* ca = (zk_http_conn_arg*)malloc(sizeof(zk_http_conn_arg));
        ca->srv = srv;
        ca->sock = cs;
        zk_task* t = zk_spawn_task(zk_http_handle_client, ca);
        (void)t;
    }
    return NULL;
}

static inline zk_res_void_str zk_http_server_bind(zk_httpsrv srv, int64_t port) {
    zk_sock_t s = socket(AF_INET, SOCK_STREAM, 0);
    if (s == ZK_INVALID_SOCK) return zk_res_void_str_err(zk_str_from_cstr("无法创建 TCP Socket"));
    int opt = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, (const char*)&opt, sizeof(opt));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons((uint16_t)port);
    if (bind(s, (struct sockaddr*)&addr, sizeof(addr)) != 0) {
        zk_close_sock(s);
        return zk_res_void_str_err(zk_str_from_cstr("HTTP 端口绑定失败"));
    }
    if (listen(s, 128) != 0) {
        zk_close_sock(s);
        return zk_res_void_str_err(zk_str_from_cstr("HTTP 监听失败"));
    }
    socklen_t alen = sizeof(addr);
    getsockname(s, (struct sockaddr*)&addr, &alen);
    srv->bound_port = (int64_t)ntohs(addr.sin_port);
    srv->listen_sock = s;
    srv->running = true;
    return zk_res_void_str_ok();
}

static inline zk_res_void_str zk_http_server_start_bg(zk_httpsrv srv, int64_t port) {
    zk_res_void_str b = zk_http_server_bind(srv, port);
    if (!b.is_ok) return b;
    srv->bg_thread = zk_spawn_task(zk_http_accept_loop, srv);
    return zk_res_void_str_ok();
}

static inline zk_res_void_str zk_http_server_listen(zk_httpsrv srv, int64_t port) {
    zk_res_void_str b = zk_http_server_bind(srv, port);
    if (!b.is_ok) return b;
    zk_http_accept_loop(srv);
    return zk_res_void_str_ok();
}

static inline zk_res_void_str zk_http_server_stop(zk_httpsrv srv) {
    srv->running = false;
    if (srv->listen_sock != ZK_INVALID_SOCK) {
        zk_close_sock(srv->listen_sock);
        srv->listen_sock = ZK_INVALID_SOCK;
    }
    return zk_res_void_str_ok();
}

/* Native HTTP Client (supports GET/POST/PUT/PATCH/DELETE + Authorization header + arbitrary body size) */
static inline zk_res_httpresp_str zk_http_client_req_ex(zk_str method, zk_str url, zk_str body, zk_str auth_hdr) {
    zk_str rest = url;
    if (zk_str_starts_with(rest, zk_str_lit("http://", 7))) {
        rest = zk_str_copy_buf(rest.ptr + 7, rest.len - 7);
    }
    int64_t slash = -1;
    for (int64_t i = 0; i < rest.len; i++) if (rest.ptr[i] == '/') { slash = i; break; }
    zk_str hostport = slash >= 0 ? zk_str_copy_buf(rest.ptr, slash) : rest;
    zk_str path = slash >= 0 ? zk_str_copy_buf(rest.ptr + slash, rest.len - slash) : zk_str_lit("/", 1);
    int64_t colon = -1;
    for (int64_t i = 0; i < hostport.len; i++) if (hostport.ptr[i] == ':') { colon = i; break; }
    zk_str host = colon >= 0 ? zk_str_copy_buf(hostport.ptr, colon) : hostport;
    int port = colon >= 0 ? atoi(zk_str_cstr(zk_str_copy_buf(hostport.ptr + colon + 1, hostport.len - colon - 1))) : 80;

    zk_sock_t s = socket(AF_INET, SOCK_STREAM, 0);
    if (s == ZK_INVALID_SOCK) return zk_res_httpresp_str_err(zk_str_from_cstr("无法创建客户端 Socket"));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    if (zk_str_eq(host, zk_str_from_cstr("localhost")) || zk_str_eq(host, zk_str_from_cstr("127.0.0.1"))) {
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    } else {
        struct hostent* he = gethostbyname(zk_str_cstr(host));
        if (!he) { zk_close_sock(s); return zk_res_httpresp_str_err(zk_str_from_cstr("DNS 解析失败")); }
        memcpy(&addr.sin_addr, he->h_addr_list[0], (size_t)he->h_length);
    }
    if (connect(s, (struct sockaddr*)&addr, sizeof(addr)) != 0) {
        zk_close_sock(s);
        return zk_res_httpresp_str_err(zk_str_from_cstr("HTTP 连接失败"));
    }

    zk_str hdr = zk_str_concat(method, zk_str_lit(" ", 1));
    hdr = zk_str_concat(hdr, path);
    hdr = zk_str_concat(hdr, zk_str_from_cstr(" HTTP/1.1\r\nHost: "));
    hdr = zk_str_concat(hdr, host);
    hdr = zk_str_concat(hdr, zk_str_lit(":", 1));
    hdr = zk_str_concat(hdr, zk_str_from_i64(port));
    hdr = zk_str_concat(hdr, zk_str_from_cstr("\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: "));
    hdr = zk_str_concat(hdr, zk_str_from_i64(body.len));
    if (auth_hdr.len > 0) {
        hdr = zk_str_concat(hdr, zk_str_from_cstr("\r\nAuthorization: "));
        hdr = zk_str_concat(hdr, auth_hdr);
    }
    hdr = zk_str_concat(hdr, zk_str_from_cstr("\r\nConnection: close\r\n\r\n"));
    zk_sock_send_all(s, hdr.ptr, (size_t)hdr.len);
    if (body.len > 0) zk_sock_send_all(s, body.ptr, (size_t)body.len);

    size_t cap = 8192, len = 0;
    char* out = (char*)malloc(cap);
    int rd;
    while ((rd = recv(s, out + len, (int)(cap - len - 1), 0)) > 0) {
        len += (size_t)rd;
        if (len + 1024 >= cap) { cap *= 2; out = (char*)realloc(out, cap); }
    }
    out[len] = '\0';
    zk_close_sock(s);

    zk_str raw = zk_str_lit(out, (int64_t)len);
    int64_t status = 0;
    if (len > 12) status = strtoll(out + 9, NULL, 10);
    zk_str rbody = zk_str_lit("", 0);
    for (int64_t i = 0; i + 4 <= raw.len; i++) {
        if (memcmp(raw.ptr + i, "\r\n\r\n", 4) == 0) {
            rbody = zk_str_copy_buf(raw.ptr + i + 4, raw.len - i - 4);
            break;
        }
    }
    zk_httpresp resp;
    resp.status = status;
    resp.content_type = zk_str_lit("", 0);
    resp.body = rbody;
    resp.headers = zk_map_str_str_new();
    free(out);
    return zk_res_httpresp_str_ok(resp);
}

static inline zk_res_httpresp_str zk_http_client_req(zk_str method, zk_str url, zk_str body) {
    return zk_http_client_req_ex(method, url, body, zk_str_lit("", 0));
}

/* Native RFC 6455 WebSocket Client Echo Test helper */
static inline zk_str zk_http_ws_echo_test(int64_t port, zk_str path, zk_str msg) {
    zk_sock_t s = socket(AF_INET, SOCK_STREAM, 0);
    if (s == ZK_INVALID_SOCK) return zk_str_lit("", 0);
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons((uint16_t)port);
    if (connect(s, (struct sockaddr*)&addr, sizeof(addr)) != 0) {
        zk_close_sock(s);
        return zk_str_lit("", 0);
    }
    char req[512];
    int n = snprintf(req, sizeof(req),
        "GET %.*s HTTP/1.1\r\n"
        "Host: 127.0.0.1:%lld\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
        "Sec-WebSocket-Version: 13\r\n\r\n",
        (int)path.len, path.ptr, (long long)port);
    zk_sock_send_all(s, req, (size_t)n);
    char hs[512];
    int hr = recv(s, hs, sizeof(hs) - 1, 0);
    if (hr <= 0) { zk_close_sock(s); return zk_str_lit("", 0); }

    /* Send masked RFC 6455 text frame */
    uint8_t frame[256];
    uint8_t mask[4] = { 0x37, 0xFA, 0x21, 0x3D };
    int mlen = (int)(msg.len < 120 ? msg.len : 120);
    frame[0] = 0x81;
    frame[1] = (uint8_t)(0x80 | mlen);
    memcpy(frame + 2, mask, 4);
    for (int i = 0; i < mlen; i++) frame[6 + i] = ((uint8_t)msg.ptr[i]) ^ mask[i & 3];
    zk_sock_send_all(s, (const char*)frame, (size_t)(6 + mlen));

    uint8_t rhdr[2];
    if (!zk_sock_recv_exact(s, rhdr, 2)) { zk_close_sock(s); return zk_str_lit("", 0); }
    size_t rlen = (size_t)(rhdr[1] & 0x7F);
    if (rlen == 126) {
        uint8_t ext[2];
        if (!zk_sock_recv_exact(s, ext, 2)) { zk_close_sock(s); return zk_str_lit("", 0); }
        rlen = ((size_t)ext[0] << 8) | (size_t)ext[1];
    }
    char* out = (char*)malloc(rlen + 1);
    if (rlen > 0 && !zk_sock_recv_exact(s, (uint8_t*)out, rlen)) { free(out); zk_close_sock(s); return zk_str_lit("", 0); }
    out[rlen] = '\0';
    /* Send close frame cleanly */
    uint8_t close_f[6] = { 0x88, 0x80, 0, 0, 0, 0 };
    send(s, (const char*)close_f, 6, 0);
    zk_close_sock(s);
    return zk_str_lit(out, (int64_t)rlen);
}

/* RFC 9114 HTTP/3 Frame (DATA frame = 0x00 + QUIC varint len + payload) encoder returning hex */
static inline zk_str zk_http_h3_frame_encode(zk_str payload) {
    uint8_t buf[512];
    size_t pos = 0;
    buf[pos++] = 0x00; /* HTTP/3 DATA frame type */
    uint64_t len = (uint64_t)(payload.len < 480 ? payload.len : 480);
    if (len < 64) {
        buf[pos++] = (uint8_t)len;
    } else {
        buf[pos++] = (uint8_t)(0x40 | ((len >> 8) & 0x3F));
        buf[pos++] = (uint8_t)(len & 0xFF);
    }
    if (len > 0) { memcpy(buf + pos, payload.ptr, (size_t)len); pos += (size_t)len; }
    return zk_bytes_to_hex(buf, pos);
}

#endif
