#ifndef MATH_NATIVE_H
#define MATH_NATIVE_H

#include <stdint.h>

static inline int64_t c_fast_fib(int64_t n) {
    if (n <= 1) return n;
    int64_t a = 0, b = 1;
    for (int64_t i = 2; i <= n; i++) {
        int64_t c = a + b;
        a = b;
        b = c;
    }
    return b;
}

static inline int64_t c_add_triple(int64_t a, int64_t b, int64_t c) {
    return a + b + c;
}

#endif
