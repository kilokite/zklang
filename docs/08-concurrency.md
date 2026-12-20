[📚 文档目录](README.md) · [← 第 7 章：全链路编译期执行 (comptime)](07-comptime-and-macros.md) · **第 8 章：真多线程并发与编译期防数据竞争** · [下一章：标准库与内置类型完整参考 →](09-stdlib-reference.md)

---

# 第 8 章：真多线程并发与编译期防数据竞争

JavaScript 的 `async/await` 写起来很顺手，但受限于单线程事件循环无法吃满多核 CPU；传统 C/C++ 多线程虽然快，却极易写出数据竞争与内存踩踏。`zk` 的并发模型把两者的优势合二为一：**写起来像 JS 一样清爽，跑起来是真 OS 多核线程池，数据竞争全部在编译期拦死（`E0501`）**。

---

## 8.1 多核并行管道 `||>`

对数组执行 CPU 密集型映射时，只需把普通管道或 `.map()` 换成 **`||>`**，编译器验证目标函数无数据竞争后，运行时自动将任务分发到原生 OS 线程池并行跑满多核并按原顺序收集结果：

```zk
pure fn heavyWork(x: i64): i64 {
  let acc = 0
  for i in 0..5000 {
    acc += (x * 31 + i) % 97
  }
  acc
}

fn main() {
  const inputs = [1, 2, 3, 4, 5, 6, 7, 8]
  const parResults = inputs ||> heavyWork
  print(`多核并行求和 = ${parResults.sum()}`)
}
```

---

## 8.2 结构化并发：`spawn` 与 `await`

在 `async fn` 中可以使用 `spawn { ... }` 在后台 OS 线程启动并发任务，并用 `await` 或批量并发 `await [t1, t2]` 等待结果：

```zk
async fn main() {
  const t1 = spawn { heavyWork(10) }
  const t2 = spawn { heavyWork(20) }

  // 同时等待多个并发任务，直接元组解构结果
  const (r1, r2) = await [t1, t2]
  print(`r1=${r1}, r2=${r2}`)
}
```

也可以单独等待单个任务句柄：

```zk
const task = spawn { computeHash("payload") }
const hash = await task
```

---

## 8.3 线程安全通信：`channel()` 与 `mutex()`

当多个并发任务确实需要协作或共享可变状态时，不要裸改外层 `let` 变量，而是使用内置的线程安全原语 `channel()` 与 `mutex()`：

### 消息通道 `channel()`

```zk
const ch = channel()

const producer = spawn {
  ch.send(100)
  ch.send(200)
  1
}

const a = ch.recv()
const b = ch.recv()
await producer
assertEq(a + b, 300)
```

### 互斥保护容器 `mutex(init)`

`mutex(init)` 提供 `.get()`、`.set(v)` 与原子闭环修改 `.update(v => ...)`：

```zk
const counter = mutex(0)

const w1 = spawn {
  for i in 0..100 {
    counter.update(v => v + 1)
  }
  1
}

const w2 = spawn {
  for i in 0..100 {
    counter.update(v => v + 1)
  }
  1
}

await [w1, w2]
assertEq(counter.get(), 200)
```

---

## 8.4 编译期数据竞争拦截（`E0501`）

`BorrowChecker` 与 `TypeChecker` 会对所有并发边界做静态检查：

1. **禁止在 `spawn { ... }` 中捕获或修改外层可变 `let` 变量**：一旦检测到并发块引用了外层非线程安全的可变绑定，立即报 **`E0501`**，提示改用 `mutex(...)` 或 `channel()`；
2. **禁止在 `||>` 并行管道中传入含可变共享捕获的闭包**：保证并行映射无隐藏竞争；
3. **只读 `const`、纯函数与线程安全句柄（`Channel` / `Mutex`）可自由跨线程共享**。

```zk
let badCounter = 0
// 编译期直接报错 [E0501]：禁止在并发 spawn 块中捕获可变变量 `badCounter`
const t = spawn {
  badCounter += 1
  badCounter
}
```

---

## 8.5 底层实现概览

多线程运行时位于 [`runtime/zk_concurrency.h`](../runtime/zk_concurrency.h)，纯 C11 实现、零第三方依赖：
- Windows：原生 Win32 Threads (`CreateThread` / `CRITICAL_SECTION` / `CONDITION_VARIABLE`)；
- Linux / macOS：原生 POSIX `pthread` (`pthread_create` / `pthread_mutex_t` / `pthread_cond_t`)；
- 多线程 HTTP 服务（`std:http`）同样基于该层，为每个并发 TCP/WebSocket 连接提供真实并行处理。

---

[📚 文档目录](README.md) · [← 第 7 章：全链路编译期执行 (comptime)](07-comptime-and-macros.md) · [下一章：标准库与内置类型完整参考 →](09-stdlib-reference.md)
