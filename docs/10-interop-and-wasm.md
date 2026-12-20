[📚 文档目录](README.md) · [← 第 9 章：标准库与内置类型完整参考](09-stdlib-reference.md) · **第 10 章：C / JS 双边生态互操作与 WebAssembly 后端** · [下一章：AI 原生工作流与 IDE 工具链 →](11-ai-and-tooling.md)

---

# 第 10 章：C / JS 双边生态互操作与 WebAssembly 后端

一门新语言最怕孤立无援。`zk` 设计了三条直连现有生态的高速通道：**零胶水 C 头文件直连**、**JS/TS 桥接与 `.d.ts` 自动绑定生成**、以及**零外部依赖的纯 Rust WebAssembly 1.0 后端**。

---

## 10.1 真零胶水 C 生态互操作（`import c`）

由于 `zk` 原生后端直接输出标准 C11，调用 C 函数不存在任何 FFI 封送开销。更进一步，`zk` 内置了 C 头文件原型解析器（[`src/c_header.rs`](../src/c_header.rs)）：

### 自动解析 C 头文件（无需手写 `extern c fn`！）

假设同目录下存在 `math_native.h`：

```c
#pragma once
#include <stdint.h>

static inline int64_t c_fast_fib(int64_t n) {
  int64_t a = 0, b = 1;
  for (int64_t i = 0; i < n; i++) { int64_t t = a + b; a = b; b = t; }
  return a;
}

static inline int64_t c_add_triple(int64_t a, int64_t b, int64_t c) {
  return a + b + c;
}
```

在 `zk` 中只需一行 `import c`，即可直接强类型调用其中的函数（[examples/14_zero_glue_c_and_bench.zk](../examples/14_zero_glue_c_and_bench.zk)）：

```zk
import c "math_native.h"

fn main() {
  const f12 = c_fast_fib(12)
  const s3  = c_add_triple(100, 200, 300)
  assertEq(f12, 144)
  assertEq(s3, 600)
}
```

### 显式 `extern c fn`（适用于宏封装或系统外部库）

对于复杂宏定义或外部链接库函数，也可以显式声明签名：

```zk
import c "math_native.h"
extern c fn c_fast_fib(n: i64): i64
```

> **安全边界**：在 `--sandbox=pure` 或 `--sandbox=readonly` 沙盒模式下，导入 C 头文件或声明 `extern c fn` 会被静态拦截并报错 **`E0701`**。

---

## 10.2 多文件 `.zk` 模块组织

使用类似 ES Module 的语法导入本地相对路径模块或 `zk.toml` 中声明的依赖包：

```zk
// 导入同目录 ./utils.zk 中的导出符号
import { banner } from "./utils"

// 在 utils.zk 中使用 export 公开函数或类型
export pure fn banner(title: string): string => `=== ${title} ===`
```

若导入的模块路径不存在，编译器报 **`E0311`**。在多文件项目（如 [`examples/zk_blog`](../examples/zk_blog)）中，编译器与 `zk lsp` 均支持从 `zk.toml` / `src/main.zk` 递归加载全部本地模块。

---

## 10.3 JS / TypeScript 桥接与 `.d.ts` 自动绑定

### 运行期桥接 `std:js`

需要临时复用现有 Node.js / npm 能力时，可以通过 `std:js` 执行 JS 表达式并拿回结果：

```zk
import { js } from "std"

fn main(): void ! string {
  const out = js.eval("return [1, 2, 3, 4].map(x => x * 10).reduce((a, b) => a + b, 0);")?
  assertEq(out, "100")
  Ok(())
}
```

### 从 `.d.ts` 自动生成强类型 `.zk` 绑定

`zk` 内置 TypeScript 声明文件转换器（[`src/dts.rs`](../src/dts.rs)）：

```bash
zk dts examples/sample_lib.d.ts -o bindings.zk
```

它会自动解析 `.d.ts` 中的 `interface`、`type` 与导出函数签名，生成对应的强类型 `zk` 结构体与 `js.call` 包装函数。

---

## 10.4 零依赖纯 Rust WebAssembly 1.0 后端（`--target wasm32`）

除了原生 C11 后端，`zk` 还在编译器内部用纯 Rust 从零实现了 **WebAssembly 1.0 二进制与 WAT 文本编码器**（[`src/codegen_wasm.rs`](../src/codegen_wasm.rs)）——**不依赖 LLVM、Binaryen、Emscripten 或任何外部工具链**！

### 编写导出到 WASM 的纯计算模块

示例（[examples/16_wasm_module.zk](../examples/16_wasm_module.zk)）：

```zk
comptime const MAGIC_OFFSET = 100

export pure fn fib(n: i64): i64 {
  if n <= 1 { return n }
  fib(n - 1) + fib(n - 2)
}

export pure fn sumWithOffset(n: i64): i64 {
  let s = MAGIC_OFFSET
  for i in 1..=n { s += i }
  s
}

export pure fn poly(x: f64): f64 => x * x * 2.0 + x * 3.0 + 1.0
```

### 编译生成 `.wasm` 与 `.wat`

```bash
zk build --target wasm32 --emit-wat examples/16_wasm_module.zk
```

命令会直接产出：
- `.wasm`：符合 WebAssembly 1.0 规范（Magic `\0asm`、Version `1`、Type / Function / Export / Code 段完整）的二进制模块；
- `.wat`（传入 `--emit-wat` 时）：人类可读的 S-expression 文本格式，便于学习与审查。

### 在 Node.js / 浏览器中直接调用

```js
import fs from "node:fs";

const bytes = fs.readFileSync(".zk-build/16_wasm_module.wasm");
const { instance } = await WebAssembly.instantiate(bytes);

console.log(instance.exports.fib(10n));           // 55n
console.log(instance.exports.sumWithOffset(10n)); // 155n
console.log(instance.exports.poly(3.0));          // 28
```

> **提示**：由于 `zk` 的整数类型为 `i64`，在 JavaScript 中调用导出函数时传入 `BigInt`（如 `10n`），浮点 `f64` 直接传普通 JS `number`。

---

[📚 文档目录](README.md) · [← 第 9 章：标准库与内置类型完整参考](09-stdlib-reference.md) · [下一章：AI 原生工作流与 IDE 工具链 →](11-ai-and-tooling.md)
