#ifndef ZK_CONCURRENCY_H
#define ZK_CONCURRENCY_H

#include "zk_runtime.h"

/* ==================== Cross-Platform Threads, Mutexes & Condvars ==================== */

#ifdef _WIN32
typedef HANDLE zk_thread_t;
typedef CRITICAL_SECTION zk_raw_mutex_t;
typedef CONDITION_VARIABLE zk_cond_t;

static inline void zk_raw_mutex_init(zk_raw_mutex_t* m) { InitializeCriticalSection(m); }
static inline void zk_raw_mutex_lock(zk_raw_mutex_t* m) { EnterCriticalSection(m); }
static inline void zk_raw_mutex_unlock(zk_raw_mutex_t* m) { LeaveCriticalSection(m); }
static inline void zk_cond_init(zk_cond_t* c) { InitializeConditionVariable(c); }
static inline void zk_cond_wait(zk_cond_t* c, zk_raw_mutex_t* m) { SleepConditionVariableCS(c, m, INFINITE); }
static inline void zk_cond_signal(zk_cond_t* c) { WakeConditionVariable(c); }
static inline void zk_cond_broadcast(zk_cond_t* c) { WakeAllConditionVariable(c); }

static inline int zk_cpu_count(void) {
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    return si.dwNumberOfProcessors > 0 ? (int)si.dwNumberOfProcessors : 4;
}
#else
typedef pthread_t zk_thread_t;
typedef pthread_mutex_t zk_raw_mutex_t;
typedef pthread_cond_t zk_cond_t;

static inline void zk_raw_mutex_init(zk_raw_mutex_t* m) { pthread_mutex_init(m, NULL); }
static inline void zk_raw_mutex_lock(zk_raw_mutex_t* m) { pthread_mutex_lock(m); }
static inline void zk_raw_mutex_unlock(zk_raw_mutex_t* m) { pthread_mutex_unlock(m); }
static inline void zk_cond_init(zk_cond_t* c) { pthread_cond_init(c, NULL); }
static inline void zk_cond_wait(zk_cond_t* c, zk_raw_mutex_t* m) { pthread_cond_wait(c, m); }
static inline void zk_cond_signal(zk_cond_t* c) { pthread_cond_signal(c); }
static inline void zk_cond_broadcast(zk_cond_t* c) { pthread_cond_broadcast(c); }

static inline int zk_cpu_count(void) {
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    return n > 0 ? (int)n : 4;
}
#endif

/* ==================== Spawned OS Thread Task ==================== */

typedef struct zk_task {
    zk_thread_t handle;
    void* (*fn)(void*);
    void* arg;
    void* result;
    bool joined;
} zk_task;

#ifdef _WIN32
static DWORD WINAPI zk_task_trampoline(LPVOID p) {
    zk_task* t = (zk_task*)p;
    t->result = t->fn(t->arg);
    return 0;
}
#else
static void* zk_task_trampoline(void* p) {
    zk_task* t = (zk_task*)p;
    t->result = t->fn(t->arg);
    return NULL;
}
#endif

static inline zk_task* zk_spawn_task(void* (*fn)(void*), void* arg) {
    zk_task* t = (zk_task*)calloc(1, sizeof(zk_task));
    t->fn = fn;
    t->arg = arg;
#ifdef _WIN32
    t->handle = CreateThread(NULL, 0, zk_task_trampoline, t, 0, NULL);
#else
    pthread_create(&t->handle, NULL, zk_task_trampoline, t);
#endif
    return t;
}

static inline void* zk_task_await(zk_task* t) {
    if (!t) return NULL;
    if (!t->joined) {
#ifdef _WIN32
        WaitForSingleObject(t->handle, INFINITE);
        CloseHandle(t->handle);
#else
        pthread_join(t->handle, NULL);
#endif
        t->joined = true;
    }
    return t->result;
}

/* ==================== Multi-Core Parallel-For (`||>` Parallel Pipeline) ==================== */

typedef void (*zk_par_range_fn)(int64_t start, int64_t end, void* ctx);

typedef struct zk_par_slice {
    int64_t start;
    int64_t end;
    zk_par_range_fn fn;
    void* ctx;
} zk_par_slice;

static void* zk_par_worker(void* arg) {
    zk_par_slice* sl = (zk_par_slice*)arg;
    sl->fn(sl->start, sl->end, sl->ctx);
    return NULL;
}

static inline void zk_parallel_for(int64_t count, zk_par_range_fn fn, void* ctx) {
    if (count <= 0) return;
    int workers = zk_cpu_count();
    if (workers > 16) workers = 16;
    if (count < workers) workers = (int)count;
    if (workers <= 1) {
        fn(0, count, ctx);
        return;
    }
    zk_par_slice slices[16];
    zk_task* tasks[16];
    int64_t chunk = (count + workers - 1) / workers;
    int launched = 0;
    for (int w = 0; w < workers; w++) {
        int64_t st = (int64_t)w * chunk;
        if (st >= count) break;
        int64_t en = st + chunk;
        if (en > count) en = count;
        slices[launched].start = st;
        slices[launched].end = en;
        slices[launched].fn = fn;
        slices[launched].ctx = ctx;
        tasks[launched] = zk_spawn_task(zk_par_worker, &slices[launched]);
        launched++;
    }
    for (int i = 0; i < launched; i++) {
        zk_task_await(tasks[i]);
        free(tasks[i]);
    }
}

/* ==================== Thread-Safe Channel<i64> & Mutex<T> ==================== */

typedef struct zk_chan_i64_inner {
    int64_t* buf;
    int64_t cap;
    int64_t head;
    int64_t tail;
    int64_t count;
    zk_raw_mutex_t mu;
    zk_cond_t not_empty;
} zk_chan_i64_inner;

typedef zk_chan_i64_inner* zk_chan_i64;

static inline zk_chan_i64 zk_chan_i64_new(void) {
    zk_chan_i64 c = (zk_chan_i64)calloc(1, sizeof(zk_chan_i64_inner));
    c->cap = 64;
    c->buf = (int64_t*)malloc(sizeof(int64_t) * (size_t)c->cap);
    zk_raw_mutex_init(&c->mu);
    zk_cond_init(&c->not_empty);
    return c;
}

static inline void zk_chan_i64_send(zk_chan_i64 c, int64_t val) {
    zk_raw_mutex_lock(&c->mu);
    if (c->count >= c->cap) {
        int64_t new_cap = c->cap * 2;
        int64_t* nb = (int64_t*)malloc(sizeof(int64_t) * (size_t)new_cap);
        for (int64_t i = 0; i < c->count; i++) {
            nb[i] = c->buf[(c->head + i) % c->cap];
        }
        free(c->buf);
        c->buf = nb;
        c->head = 0;
        c->tail = c->count;
        c->cap = new_cap;
    }
    c->buf[c->tail] = val;
    c->tail = (c->tail + 1) % c->cap;
    c->count++;
    zk_cond_signal(&c->not_empty);
    zk_raw_mutex_unlock(&c->mu);
}

static inline int64_t zk_chan_i64_recv(zk_chan_i64 c) {
    zk_raw_mutex_lock(&c->mu);
    while (c->count == 0) {
        zk_cond_wait(&c->not_empty, &c->mu);
    }
    int64_t v = c->buf[c->head];
    c->head = (c->head + 1) % c->cap;
    c->count--;
    zk_raw_mutex_unlock(&c->mu);
    return v;
}

typedef struct zk_mtx_i64_inner {
    int64_t val;
    zk_raw_mutex_t mu;
} zk_mtx_i64_inner;

typedef zk_mtx_i64_inner* zk_mtx_i64;

static inline zk_mtx_i64 zk_mtx_i64_new(int64_t init) {
    zk_mtx_i64 m = (zk_mtx_i64)calloc(1, sizeof(zk_mtx_i64_inner));
    m->val = init;
    zk_raw_mutex_init(&m->mu);
    return m;
}

static inline int64_t zk_mtx_i64_get(zk_mtx_i64 m) {
    zk_raw_mutex_lock(&m->mu);
    int64_t v = m->val;
    zk_raw_mutex_unlock(&m->mu);
    return v;
}

static inline void zk_mtx_i64_set(zk_mtx_i64 m, int64_t v) {
    zk_raw_mutex_lock(&m->mu);
    m->val = v;
    zk_raw_mutex_unlock(&m->mu);
}

typedef int64_t (*zk_mtx_update_i64_fn)(int64_t cur, void* env);

static inline int64_t zk_mtx_i64_update(zk_mtx_i64 m, zk_mtx_update_i64_fn fn, void* env) {
    zk_raw_mutex_lock(&m->mu);
    m->val = fn(m->val, env);
    int64_t res = m->val;
    zk_raw_mutex_unlock(&m->mu);
    return res;
}

#endif
