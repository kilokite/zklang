<p align="center">
  <img src="../assets/zk-logo.svg" alt="zk 编程语言 Logo" width="420" />
</p>

<h1 align="center">zk 编程语言官方文档</h1>

<p align="center">
  <em>面向人类与 AI 的系统化指南 · 覆盖语言语法、函数式组合、类型与内存模型、全栈标准库、WebAssembly 与工程工具链</em>
</p>

---

## 文档目录（共 12 章）

| 章节 | 标题 | 核心内容 |
| :---: | :--- | :--- |
| **01** | [快速入门与环境搭建](01-getting-started.md) | 构建编译器、第一个原生程序、三档构建模式、`zk init`/`zk.toml`、`repl`/`watch`、VS Code 插件 |
| **02** | [基础语法与高密度语法糖](02-basics-and-sugar.md) | `const`/`let`、强类型、模板精度格式化、`"""` 多行字符串、命名/默认参数、尾随闭包、超级 `match`、切片、推导、`#{}`、解构与展开、空安全、`defer` |
| **03** | [函数式编程与数据流组合](03-functional-and-composition.md) | `pure fn`、四条核心管道（`\|>` / `>>` / `\|?>` / `\|\|>`）、`_` 偏应用、UFCS、集合组合子与零开销短路循环融合、`with` 深层更新与 FBIP 原地复用 |
| **04** | [类型系统：结构化、联合类型、真泛型与 Trait](04-types-generics-traits.md) | 结构化多态单态化、`A & B` 交叉组合、`struct` 默认值校验、`A \| B` 联合与 `is` 收窄、ADT `enum`、真泛型 `<T>`、`trait`/`impl` 静态约束 |
| **05** | [错误处理与空安全哲学](05-errors-and-null-safety.md) | `Option<T>` (`T?`) 方法糖、`Result` (`T ! E`)、`?` / `catch` / `or return` / `\|?>`、`--draft` 草稿模式、源码级 `.zk` 中文调用栈 |
| **06** | [简化版 Borrow Checker 与双模式内存策略](06-memory-and-borrowing.md) | 零 `'a` 标注设计、借用与 `mut`/`move`、四大借用规则、`--dev` 自动克隆兜底 vs `--release` 严格零开销 + `zk fix`、深拷贝与 FBIP |
| **07** | [全链路编译期执行（`comptime`）与静态校验](07-comptime-and-macros.md) | `comptime const`、编译期调用 `pure fn`、`comptime { assert(...) }`、`embed()`/`embedJson()` 大资源字节数组打包、`` sql`...` `` / `` re`...` `` / `` json`...` `` |
| **08** | [真多线程并发与编译期防数据竞争](08-concurrency.md) | 多核并行管道 `\|\|>`、结构化并发 `spawn` + `await [t1, t2]`、`channel()`、`mutex()`、编译期数据竞争拦截 `E0501` |
| **09** | [标准库与内置类型完整参考](09-stdlib-reference.md) | 全局内置函数、基础类型方法，以及 `std:fs`/`path`/`json`/`yaml`/`regex`/`crypto`/`sqlite`/`http`(WS/H3)/`time`/`math`/`sync`/`env`/`js`/`test` 全 API 手册 |
| **10** | [C / JS 双边生态互操作与 WebAssembly 后端](10-interop-and-wasm.md) | 零胶水 `import c "header.h"` 自动扫描、`extern c fn`、多文件模块、`std:js` 与 `zk dts`、零依赖纯 Rust `--target wasm32` 实战 |
| **11** | [AI 原生工作流、IDE 工具链与实战指南](11-ai-and-tooling.md) | `@intent`/`requires`/`ensures`、`zk map`/`doc`/`audit`/`fix`/`fmt`/`bench`、三档沙盒、`zk lsp` + VS Code、全栈博客 `zk_blog` 与编译器流水线 |
| **12** | [编译诊断与错误码速查手册](12-diagnostics-reference.md) | 词法 `E01xx`、语法 `E02xx`、类型/Trait `E03xx`、借用 `E04xx`/`W04xx`、并发 `E05xx`、编译期 `E06xx`、沙盒 `E07xx` 全量速查 |

> 如果你偏好单页浓缩版技术规格，也可查阅 [SPEC.md — zk 语言规格书与编译器架构](SPEC.md)。

---

## 推荐阅读路线

### 如果你来自 JavaScript / TypeScript
1. 先看 [第 1 章：快速入门](01-getting-started.md) 和 [第 2 章：基础语法与语法糖](02-basics-and-sugar.md)（你会觉得极其眼熟）；
2. 重点阅读 [第 3 章：函数式组合](03-functional-and-composition.md) 与 [第 5 章：错误处理](05-errors-and-null-safety.md)，适应管道与 `Result`；
3. 再看 [第 6 章：双模式内存策略](06-memory-and-borrowing.md)（从 `--dev` 无痛过渡到 `--release`）和 [第 9 章：标准库](09-stdlib-reference.md)。

### 如果你来自 Rust / C++ / Go
1. 直接浏览 [第 4 章：结构化、联合类型、真泛型与 Trait](04-types-generics-traits.md) 与 [第 6 章：简化版 Borrow Checker 与 FBIP](06-memory-and-borrowing.md)；
2. 体验 [第 7 章：全链路 `comptime`](07-comptime-and-macros.md)、[第 8 章：真多线程并发](08-concurrency.md) 和 [第 10 章：零胶水 C 与 WASM 后端](10-interop-and-wasm.md)。

### 如果你是 Coding Agent / AI 工作流集成者
1. 直接从 [第 11 章：AI 原生工作流与 IDE 工具链](11-ai-and-tooling.md) 入手，掌握 `zk map --ai` → `zk doc --json` → `zk check --diagnostics=json` → `zk fix` → `zk audit` 标准闭环；
2. 将 [第 9 章：标准库参考](09-stdlib-reference.md) 与 [第 12 章：错误码速查](12-diagnostics-reference.md) 作为查阅基线。

---

## 配套示例索引

文档中的所有特性均可在仓库 [`examples/`](../examples) 目录找到端到端可运行源码：

- **语言特性（01–17）**：[`01_hello_sugar.zk`](../examples/01_hello_sugar.zk) 到 [`17_stacktrace_and_audit.zk`](../examples/17_stacktrace_and_audit.zk)
- **全栈博客旗舰项目**：[`examples/zk_blog`](../examples/zk_blog/README.md)
- **VS Code 扩展与 LSP**：[`editors/vscode-zk`](../editors/vscode-zk/README.md)
