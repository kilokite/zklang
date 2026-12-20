#ifndef ZK_STD_CRYPTO_H
#define ZK_STD_CRYPTO_H

#include "zk_runtime.h"

#ifdef _WIN32
#include <bcrypt.h>
#endif

/* ==================== FIPS 180-4 SHA-256 ==================== */

static const uint32_t zk_sha256_k[64] = {
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2
};

static inline uint32_t zk_rotr32(uint32_t x, uint32_t n) { return (x >> n) | (x << (32 - n)); }
static inline uint32_t zk_rotl32(uint32_t x, uint32_t n) { return (x << n) | (x >> (32 - n)); }

static inline void zk_sha256_raw(const uint8_t* data, size_t len, uint8_t out[32]) {
    uint32_t h[8] = {
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19
    };
    size_t bit_len = len * 8;
    size_t padded_len = ((len + 9 + 63) / 64) * 64;
    uint8_t* buf = (uint8_t*)calloc(1, padded_len);
    if (len > 0) memcpy(buf, data, len);
    buf[len] = 0x80;
    for (int i = 0; i < 8; i++) {
        buf[padded_len - 1 - i] = (uint8_t)((uint64_t)bit_len >> (i * 8));
    }
    for (size_t off = 0; off < padded_len; off += 64) {
        uint32_t w[64];
        for (int i = 0; i < 16; i++) {
            w[i] = ((uint32_t)buf[off + i*4] << 24) |
                   ((uint32_t)buf[off + i*4 + 1] << 16) |
                   ((uint32_t)buf[off + i*4 + 2] << 8) |
                   ((uint32_t)buf[off + i*4 + 3]);
        }
        for (int i = 16; i < 64; i++) {
            uint32_t s0 = zk_rotr32(w[i-15], 7) ^ zk_rotr32(w[i-15], 18) ^ (w[i-15] >> 3);
            uint32_t s1 = zk_rotr32(w[i-2], 17) ^ zk_rotr32(w[i-2], 19) ^ (w[i-2] >> 10);
            w[i] = w[i-16] + s0 + w[i-7] + s1;
        }
        uint32_t a=h[0], b=h[1], c=h[2], d=h[3], e=h[4], f=h[5], g=h[6], hh=h[7];
        for (int i = 0; i < 64; i++) {
            uint32_t S1 = zk_rotr32(e, 6) ^ zk_rotr32(e, 11) ^ zk_rotr32(e, 25);
            uint32_t ch = (e & f) ^ ((~e) & g);
            uint32_t t1 = hh + S1 + ch + zk_sha256_k[i] + w[i];
            uint32_t S0 = zk_rotr32(a, 2) ^ zk_rotr32(a, 13) ^ zk_rotr32(a, 22);
            uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
            uint32_t t2 = S0 + maj;
            hh = g; g = f; f = e; e = d + t1;
            d = c; c = b; b = a; a = t1 + t2;
        }
        h[0]+=a; h[1]+=b; h[2]+=c; h[3]+=d; h[4]+=e; h[5]+=f; h[6]+=g; h[7]+=hh;
    }
    free(buf);
    for (int i = 0; i < 8; i++) {
        out[i*4]   = (uint8_t)(h[i] >> 24);
        out[i*4+1] = (uint8_t)(h[i] >> 16);
        out[i*4+2] = (uint8_t)(h[i] >> 8);
        out[i*4+3] = (uint8_t)(h[i]);
    }
}

/* SHA-1 (for RFC 6455 WebSocket Sec-WebSocket-Accept) */
static inline void zk_sha1_raw(const uint8_t* data, size_t len, uint8_t out[20]) {
    uint32_t h[5] = { 0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0 };
    uint64_t bit_len = (uint64_t)len * 8;
    size_t padded_len = ((len + 9 + 63) / 64) * 64;
    uint8_t* buf = (uint8_t*)calloc(1, padded_len);
    if (len > 0) memcpy(buf, data, len);
    buf[len] = 0x80;
    for (int i = 0; i < 8; i++) buf[padded_len - 1 - i] = (uint8_t)(bit_len >> (i * 8));
    for (size_t off = 0; off < padded_len; off += 64) {
        uint32_t w[80];
        for (int i = 0; i < 16; i++) {
            w[i] = ((uint32_t)buf[off + i*4] << 24) | ((uint32_t)buf[off + i*4 + 1] << 16) |
                   ((uint32_t)buf[off + i*4 + 2] << 8) | ((uint32_t)buf[off + i*4 + 3]);
        }
        for (int i = 16; i < 80; i++) w[i] = zk_rotl32(w[i-3] ^ w[i-8] ^ w[i-14] ^ w[i-16], 1);
        uint32_t a=h[0], b=h[1], c=h[2], d=h[3], e=h[4];
        for (int i = 0; i < 80; i++) {
            uint32_t f, k;
            if (i < 20)      { f = (b & c) | ((~b) & d); k = 0x5A827999; }
            else if (i < 40) { f = b ^ c ^ d;            k = 0x6ED9EBA1; }
            else if (i < 60) { f = (b & c) | (b & d) | (c & d); k = 0x8F1BBCDC; }
            else             { f = b ^ c ^ d;            k = 0xCA62C1D6; }
            uint32_t tmp = zk_rotl32(a, 5) + f + e + k + w[i];
            e = d; d = c; c = zk_rotl32(b, 30); b = a; a = tmp;
        }
        h[0]+=a; h[1]+=b; h[2]+=c; h[3]+=d; h[4]+=e;
    }
    free(buf);
    for (int i = 0; i < 5; i++) {
        out[i*4]   = (uint8_t)(h[i] >> 24);
        out[i*4+1] = (uint8_t)(h[i] >> 16);
        out[i*4+2] = (uint8_t)(h[i] >> 8);
        out[i*4+3] = (uint8_t)(h[i]);
    }
}

static inline zk_str zk_bytes_to_hex(const uint8_t* bytes, size_t n) {
    static const char hex[] = "0123456789abcdef";
    char* buf = (char*)malloc(n * 2 + 1);
    for (size_t i = 0; i < n; i++) {
        buf[i * 2] = hex[(bytes[i] >> 4) & 0xF];
        buf[i * 2 + 1] = hex[bytes[i] & 0xF];
    }
    buf[n * 2] = '\0';
    return zk_str_lit(buf, (int64_t)(n * 2));
}

static inline zk_str zk_crypto_sha256(zk_str input) {
    uint8_t digest[32];
    zk_sha256_raw((const uint8_t*)input.ptr, (size_t)input.len, digest);
    return zk_bytes_to_hex(digest, 32);
}

static inline zk_str zk_crypto_hmac_sha256(zk_str key, zk_str msg) {
    uint8_t kblock[64];
    memset(kblock, 0, 64);
    if (key.len > 64) {
        zk_sha256_raw((const uint8_t*)key.ptr, (size_t)key.len, kblock);
    } else if (key.len > 0) {
        memcpy(kblock, key.ptr, (size_t)key.len);
    }
    uint8_t ipad[64], opad[64];
    for (int i = 0; i < 64; i++) {
        ipad[i] = kblock[i] ^ 0x36;
        opad[i] = kblock[i] ^ 0x5c;
    }
    uint8_t* inner = (uint8_t*)malloc(64 + (size_t)msg.len);
    memcpy(inner, ipad, 64);
    if (msg.len > 0) memcpy(inner + 64, msg.ptr, (size_t)msg.len);
    uint8_t inner_hash[32];
    zk_sha256_raw(inner, 64 + (size_t)msg.len, inner_hash);
    free(inner);

    uint8_t outer[96];
    memcpy(outer, opad, 64);
    memcpy(outer + 64, inner_hash, 32);
    uint8_t out_hash[32];
    zk_sha256_raw(outer, 96, out_hash);
    return zk_bytes_to_hex(out_hash, 32);
}

static inline zk_str zk_crypto_hex_encode(zk_str input) {
    return zk_bytes_to_hex((const uint8_t*)input.ptr, (size_t)input.len);
}

static inline zk_str zk_b64_encode_bytes(const uint8_t* src, size_t len) {
    static const char tbl[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t out_len = ((len + 2) / 3) * 4;
    char* out = (char*)malloc(out_len + 1);
    size_t i = 0, j = 0;
    while (i < len) {
        uint32_t a = i < len ? src[i++] : 0;
        uint32_t b = i < len ? src[i++] : 0;
        uint32_t c = i < len ? src[i++] : 0;
        uint32_t triple = (a << 16) | (b << 8) | c;
        out[j++] = tbl[(triple >> 18) & 0x3F];
        out[j++] = tbl[(triple >> 12) & 0x3F];
        out[j++] = tbl[(triple >> 6) & 0x3F];
        out[j++] = tbl[triple & 0x3F];
    }
    if (len % 3 == 1) { out[out_len - 1] = '='; out[out_len - 2] = '='; }
    else if (len % 3 == 2) { out[out_len - 1] = '='; }
    out[out_len] = '\0';
    return zk_str_lit(out, (int64_t)out_len);
}

static inline zk_str zk_crypto_base64_encode(zk_str input) {
    return zk_b64_encode_bytes((const uint8_t*)input.ptr, (size_t)input.len);
}

static inline int zk_b64_val(char c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}

static inline zk_str zk_crypto_base64_decode(zk_str input) {
    char* out = (char*)malloc((size_t)(input.len + 4));
    int64_t o = 0;
    uint32_t buf = 0;
    int bits = 0;
    for (int64_t i = 0; i < input.len; i++) {
        if (input.ptr[i] == '=') break;
        int v = zk_b64_val(input.ptr[i]);
        if (v < 0) continue;
        buf = (buf << 6) | (uint32_t)v;
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            out[o++] = (char)((buf >> bits) & 0xFF);
        }
    }
    out[o] = '\0';
    return zk_str_lit(out, o);
}

static inline zk_str zk_crypto_random_hex(int64_t num_bytes) {
    if (num_bytes <= 0) return zk_str_lit("", 0);
    if (num_bytes > 1024) num_bytes = 1024;
    uint8_t* buf = (uint8_t*)malloc((size_t)num_bytes);
#ifdef _WIN32
    if (BCryptGenRandom(NULL, buf, (ULONG)num_bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) {
        srand((unsigned int)zk_time_now_us());
        for (int64_t i = 0; i < num_bytes; i++) buf[i] = (uint8_t)(rand() & 0xFF);
    }
#else
    FILE* f = fopen("/dev/urandom", "rb");
    if (f) {
        size_t r = fread(buf, 1, (size_t)num_bytes, f);
        (void)r;
        fclose(f);
    } else {
        srand((unsigned int)zk_time_now_us());
        for (int64_t i = 0; i < num_bytes; i++) buf[i] = (uint8_t)(rand() & 0xFF);
    }
#endif
    zk_str res = zk_bytes_to_hex(buf, (size_t)num_bytes);
    free(buf);
    return res;
}

/* RFC 4122 Version 4 UUID */
static inline zk_str zk_crypto_uuid(void) {
    uint8_t b[16];
#ifdef _WIN32
    if (BCryptGenRandom(NULL, b, 16, BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) {
        srand((unsigned int)zk_time_now_us());
        for (int i = 0; i < 16; i++) b[i] = (uint8_t)(rand() & 0xFF);
    }
#else
    FILE* f = fopen("/dev/urandom", "rb");
    if (f) { size_t r = fread(b, 1, 16, f); (void)r; fclose(f); }
    else { srand((unsigned int)zk_time_now_us()); for (int i = 0; i < 16; i++) b[i] = (uint8_t)(rand() & 0xFF); }
#endif
    b[6] = (uint8_t)((b[6] & 0x0F) | 0x40);
    b[8] = (uint8_t)((b[8] & 0x3F) | 0x80);
    char out[40];
    int n = snprintf(out, sizeof(out),
        "%02x%02x%02x%02x-%02x%02x-%02x%02x-%02x%02x-%02x%02x%02x%02x%02x%02x",
        b[0],b[1],b[2],b[3], b[4],b[5], b[6],b[7], b[8],b[9], b[10],b[11],b[12],b[13],b[14],b[15]);
    return zk_str_copy_buf(out, n);
}

#endif
