<p align="center">
  <img src="assets/zk-logo.svg" alt="zk 编程语言 Logo" width="540" />
</p>

<h1 align="center">zk 编程语言</h1>

<p align="center">
  <strong>JS/TS 的优雅语法与函数式组合 + Rust 的零开销编译与强类型安全 + AI 原生工程工具链，做这个只是因为我的token太多了</strong> 
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-v0.4.0-5433EE?style=flat-square" alt="version" />
  <img src="https://img.shields.io/badge/compiler-Pure%20Rust%20%7C%200%20Crates-9A7CFF?style=flat-square" alt="pure rust" />
  <img src="https://img.shields.io/badge/backends-C11%20Native%20%2B%20WASM%201.0-6846F5?style=flat-square" alt="backends" />
  <img src="https://img.shields.io/badge/tests-38%2F38%20E2E%20passing-83DED1?style=flat-square&labelColor=5433EE" alt="tests" />
  <img src="https://img.shields.io/badge/purpose-Burn%20Surplus%20Tokens-FFE092?style=flat-square&labelColor=5433EE" alt="burn tokens" />
</p>

---

## 项目缘起
> **手头多余的 AI Token 实在用不完，放着过期也是浪费，干脆拿来从零手搓一门编程语言，看看把 Token 烧满能整出什么花活。**

最初只是在无聊的午后随口列了一份“梦中情语”许愿清单——想要 JS/TS 的顺手语法、超多函数式语法糖、Rust 级别的原生编译性能与简化版借用检查、全链路编译期执行、开箱即用的 HTTP / WebSocket / SQLite 全家桶、以及专门给 AI 读写的诊断与工具链。

结果 Token 越烧越上头，雪球一路滚成了现在这个**真能编译、真能跑、零外部依赖、甚至带全栈博客与 VS Code LSP 插件**的完整工程：

- **零外部 Rust crate 依赖**：整个 `zk` 编译器（Lexer / Parser / Type Checker / Borrow Checker / Comptime / C11 Backend / WebAssembly 1.0 Backend / Formatter / REPL / Package Manager / JSON-RPC 2.0 LSP）仅用 Rust 标准库从零实现；
- **真能产出单文件原生可执行程序**：后端发射纯标准 C11 并静态链接出零外部 DLL 依赖的 `.exe` / 原生二进制，也支持无需外部工具链直出 `.wasm`；
- **自证能跑复杂业务**：内附全栈旗舰示例 `examples/zk_blog`（前台 SPA + 管理后台 CMS + SQLite + JWT + WebSocket 实时广播 + RSS/Sitemap），可一键打包为单个零 DLL 原生二进制；
- **38 项端到端集成测试全部绿灯**，外加配套的 VS Code 语法高亮与多文件 LSP 扩展。

> **免责声明**：本项目本质上是一次**用于消耗过剩 Token、探索 AI 协同构建编译器与全栈工具链边界的实验性作品**。它非常适合用来把玩语言特性、研究编译器全链路实现，或作为 AI 辅助工程压力测试样本——但请勿直接拿去扛核心生产交易系统（虽然内置的博客程序确实已经跑得相当欢实）。

---

## 视觉与 Logo

`zk` 拥有两套采用星轨贴纸风（粗白刀版描边 + 柔和薰衣草偏移投影 + 电光紫/粉紫撞色 + 薄荷绿终端窗与星轨点缀）设计的透明背景矢量 Logo，天然适配 GitHub 浅色与深色模式：

| 资产 | 预览 | 用途 |
| :--- | :---: | :--- |
| [assets/zk-logo.svg](assets/zk-logo.svg) | <img src="assets/zk-logo.svg" alt="zk-logo" width="220" /> | README / 文档横版主视觉 Logo (`760×380`) |
| [assets/zk-icon.svg](assets/zk-icon.svg) | <img src="assets/zk-icon.svg" alt="zk-icon" width="76" /> | 图标 / Favicon / 编辑器徽章 (`256×256`) |

---

## 一段代码感受 `zk`

```zk
pure fn multiply(a: i64, b: i64): i64 => a * b
pure fn addTen(x: i64): i64 => x + 10
pure fn formatPrice(p: i64): string => `¥${p}`

fn checkPositive(n: i64): i64 ! string {
  if n <= 0 { return Err("数值必须大于 0") }
  Ok(n)
}

fn applyDiscount(n: i64): i64 ! string => Ok((n * 80) / 100)

fn main() {
  // 占位符偏应用 `_` + 函数合成 `>>` + 数据管道 `|>`
  const pipeline = multiply(_, 3) >> addTen >> formatPrice
  print(10 |> pipeline) // ¥40

  // 铁路错误管道 `|?>` + `catch` 优雅兜底
  const finalPrice = "250"
    |> parseInt
    |?> checkPositive
    |?> applyDiscount
    catch (err) => -1

  print(`折后价: ¥${finalPrice}`) // 折后价: ¥200
}
```

---

## 核心特性一览

### 1. JS/TS 风格与高密度语法糖
- `const` / `let`、箭头函数、模板字符串与精度格式化（`${ms:.2}`）、多行去缩进 `"""..."""`
- 对象简写与展开 `{ ...u, age: 20 }`、解构、负索引切片 `arr[1..-1]`、列表推导 `[x * 2 for x in xs if x > 0]`
- Map 字面量 `#{ ... }`、空安全 `?.` / `??` / `??=` / `if (const x = ...)`、命名与默认参数、尾随闭包、`defer`

### 2. 把函数化与组合发扬光大
- 彻底摒弃臃肿 OOP 类继承，改用 **结构化形状组合 `A & B`** + **四条数据流管道**：
  - `|>` 数据管道（支持 `_` 精准插槽）
  - `>>` 函数合成运算符（`f >> g >> h`）
  - `|?>` 铁路错误管道（`Result` 成功继续流动，失败自动短路）
  - `||>` 多核并行管道（真 OS 线程池多核计算，编译期防数据竞争）
- 显式 `_` 占位符偏应用（`multiply(_, 3)`、`_.paid && _.amount > 100`）+ UFCS 统一函数调用
- **完整集合组合子 + 零开销短路循环融合**：`.filter()` / `.map()` / `.take()` / `.sum()` / `.any()` / `.all()` / `.find()` / `.count()` / `.first()` / `.last()` / `.sort()` / `.unique()` / `.flatMap()` / `.zip()`，链式终端自动融合成单个栈上 C `for` 循环，零中间数组分配
- **不可变更新糖 `with`（支持深层路径校验）+ FBIP 原地复用**：唯一所有权值在更新时由编译器自动复用内存原地修改

### 3. 真泛型 + Trait 约束 + 偏 TS 的结构化与联合类型
- 强类型零隐式转换（禁止 `"a" + 1`）
- **Trait / Impl 静态能力系统**：`trait Name { ... }`（含默认实现）、`impl Trait for Type`、`impl Type` 固有方法块、泛型约束 `fn f<T: Trait>(x: T)`；编译期全静态单态化（零虚表开销），静态校验缺失方法（`E0313`）与不满足约束（`E0314`）
- **真泛型单态化**：`fn identity<T>(x: T): T`、`fn swap<A, B>(a: A, b: B): (B, A)`、`struct Box<T>`
- **结构化多态**：`fn show(x: { name: string })` 编译期按调用形状单态化 + 具名结构体默认值填充与必填字段校验（`E0312`）
- **联合类型 `A | B`**（紧凑 C Tagged Union）+ `if (x is T)` 自动控制流收窄 + ADT 枚举与穷尽 `match` + `loop` + `Option`/`Result` 方法糖
- 显式 `Result`（`T ! E`）+ `?` / `catch` / `or return` + 快速原型开关 `--draft`

### 4. 简化版 Borrow Checker + 双模式内存策略
- 无需手写 `'a` 生命周期标注；支持转移后使用检测（`E0401`）、循环内转移外部变量检测（`E0404`）、`const` 不可变校验（`E0402`）、双重可变别名借用拦截（`E0403`）与结构体深拷贝生成
- **`--dev` 开发模式**：转移/循环移动冲突自动插入 `.clone()` 兜底并输出中文优化建议（`W0401` / `W0402`）
- **`--release` 发布模式**：严格零开销检查，输出带 `FixIt` 补丁的硬报错，运行 **`zk fix`** 一键自动修复

### 5. 双编译后端：单文件原生二进制 + 零依赖 WebAssembly
- **原生 C11 后端**：自动探测 MSVC / Zig CC / Clang / GCC，静态链接出零外部 DLL 依赖单文件可执行程序，并附带**源码级 `.zk` 中文运行时调用栈**（彻底隐藏底层 `.c` 细节）
- **纯 Rust WebAssembly 1.0 后端**：`zk build --target wasm32 --emit-wat` 无需任何外部工具链直接产出合规 `.wasm` 与 `.wat`，可在浏览器或 Node.js `WebAssembly.instantiate` 中直接运行

### 6. 全链路编译期执行（`comptime`）
- 编译期执行用户 `pure fn`、`comptime { assert(...) }`、`embed()` / `embedJson()` 静态资源打包
- 对大体积静态资源自动发射静态字节数组，彻底绕过 MSVC 16KB 字符串字面量限制，可将完整前端/后台 SPA 焊死进单文件二进制
- 编译期静态校验 `sql\`...\``（自动 `?` 参数化防 SQL 注入）、`re\`...\``、`json\`...\``

### 7. 真多线程 + 开箱即用全家桶 + C / JS 双边生态
- 原生多线程 `||>`、`spawn`、`await [t1, t2]`、`channel()`、`mutex()`，编译期拦截数据竞争（`E0501`）
- 内置零 DLL 依赖标准库：
  - `std:fs`（含 `listDir`）、`std:path`、`std:time`（`nowIso()` / `formatIso()`）
  - `std:json`（`Array`/`Option` 序列化、`json.escape`、数组遍历与 `\uXXXX` 解码）、`std:yaml`
  - `std:regex`（支持 `(...)` 分组、`findAll` / `replaceAll`）
  - `std:crypto`（FIPS SHA-256 / HMAC-SHA256 / Base64 / CSPRNG / RFC 4122 v4 `uuid()`）
  - `std:sqlite`（内存 + 原子持久化、多列 `UPDATE`、`col = col + 1`、带括号 `AND`/`OR`/`LIKE`、多列 `ORDER BY`、`LIMIT`/`OFFSET`、聚合 `COUNT`/`SUM`/`AVG`/`MAX`）
  - `std:http`（完整 REST `get`/`post`/`put`/`patch`/`delete`/`options` + 自动 CORS + 4MB 动态请求体 + URL 百分号解码 + Cookie/自定义响应头 + RFC 6455 WebSocket 实时广播 + RFC 9114 HTTP/3 帧）
  - `std:js` + `zk dts foo.d.ts` 自动生成强类型 `.zk` 绑定并桥接 JS 模块
- **真零胶水 C 头文件自动解析**：`import c "math_native.h"` 自动扫描 C 原型，免手写 `extern c fn`
- 原生包管理与项目脚手架：`zk init [--template web]` / `zk add` / `zk install` / `zk pkg list`（`zk.toml` + `zk.lock`）

### 8. AI 原生与现代 IDE 工具链闭环
- 中文自然语言报错 + `--diagnostics=json` 机读诊断 + `zk fix` 确定性 AST 一键修复
- 一等 `@intent("...")` / `requires` / `ensures` 契约 + `test "..."` 单元测试
- `zk map --ai`（极省 Token 项目语义骨架）+ `zk doc --json`（标准库 API 检索消除幻觉）+ `zk audit`（0–100 AI 工程健康度与安全评分审计）
- `zk check --desugar`（规范脱糖视图）+ `zk fmt`（唯一无争议风格格式化）+ `zk run --sandbox=pure|readonly|full`
- 交互式 `zk repl`、原生微基准 `zk bench`、递归热重载 `zk watch`、内置 JSON-RPC 2.0 语言服务器 `zk lsp`

---

## 旗舰实战示例：`ZK Pulse` 全栈博客系统

位于 [examples/zk_blog](examples/zk_blog) 的完整全栈项目，全部后端业务用 `zk` 编写，前端与管理后台静态页面通过 `comptime embed(...)` 内嵌进单个零 DLL 原生二进制：

- **前台阅读端**（`/`）：文章列表、分类与标签筛选、全文搜索、Markdown 渲染、点赞互动、嵌套评论与点赞、RSS 2.0（`/rss.xml`）与 Sitemap（`/sitemap.xml`）、WebSocket 实时推送通知
- **管理后台 CMS**（`/admin`）：JWT 登录与多角色权限（`admin` / `editor`）、仪表盘统计、文章草稿/发布/置顶全周期 CRUD、分类/标签管理、评论审核与垃圾拦截、站点设置、JSON 全量备份与导出
- **演示账号**：管理员 `admin / admin123`，编辑 `editor / editor123`

```bash
# 运行博客单元测试与端到端 HTTP/SQLite 自测
./target/release/zk test examples/zk_blog
./target/release/zk run --release examples/zk_blog -- --self-test

# 启动本地博客服务（默认 http://127.0.0.1:8080 与 /admin）
./target/release/zk run --release examples/zk_blog -- --port 8080 --db zk_blog.db

# 一键静态打包为单文件零 DLL 原生可执行程序
./target/release/zk build --release examples/zk_blog -o zk_blog.exe
```

详见 [examples/zk_blog/README.md](examples/zk_blog/README.md)。

---

## VS Code 扩展与实时 LSP

[editors/vscode-zk](editors/vscode-zk) 提供了面向 `zk` 的语法高亮、代码片段与实时多文件 LSP 客户端，基于 `zk lsp` 提供：

- 跨文件模块解析与无误报实时中文诊断（自动沿 `zk.toml` / `src/main.zk` 解析项目上下文）
- Hover 文档悬浮提示（`@intent` / 签名 / 标准库 API）、自动补全、文档符号大纲
- 一键 Quick Fix（借用克隆补丁等）与保存自动格式化

```powershell
# Windows 一键安装到本地 VS Code 扩展目录
.\editors\vscode-zk\build-and-install.ps1
```

详见 [editors/vscode-zk/README.md](editors/vscode-zk/README.md)。

---

## 仓库目录结构

```text
.
├── assets/                 # zk 编程语言星轨贴纸风 SVG Logo 与图标
│   ├── zk-logo.svg
│   └── zk-icon.svg
├── docs/
│   ├── README.md           # 完整分章节语言文档总目录（01 ~ 12 章）
│   ├── 01-getting-started.md .. 12-diagnostics-reference.md
│   └── SPEC.md             # 单页浓缩语言规格书与编译器架构
├── editors/
│   └── vscode-zk/          # VS Code 语法高亮、Snippets 与 zk-lsp 客户端扩展
├── examples/
│   ├── 01_hello_sugar.zk   # 01 ~ 17 覆盖全部语言特性、WASM、C/JS 互操作与审计示例
│   ├── ...
│   ├── 17_stacktrace_and_audit.zk
│   └── zk_blog/            # 旗舰全栈博客示例（前台 SPA + 后台 CMS + SQLite + WS）
├── runtime/                # 纯 C11 零外部依赖运行时与标准库头文件
│   ├── zk_runtime.h        # 核心内存/字符串/数组/Map/FS/Path/Time/源码调用栈
│   ├── zk_concurrency.h    # 真 OS 线程池、spawn/await、channel、mutex
│   ├── zk_std_http.h       # 多线程 HTTP/REST、CORS、RFC 6455 WS、HTTP/3 帧
│   ├── zk_std_sqlite.h     # 嵌入式 SQLite 引擎（内存 + 原子持久化）
│   ├── zk_std_json_yaml.h  # 高速 JSON / YAML 解析与序列化
│   ├── zk_std_regex.h      # 分组正则引擎
│   └── zk_std_crypto.h     # SHA-256 / HMAC / Base64 / CSPRNG / UUID v4
├── src/                    # 纯 Rust（零外部 crate）编译器与工具链源码
│   ├── lexer.rs / parser.rs / ast.rs / token.rs / span.rs
│   ├── types.rs / checker.rs / borrow.rs / comptime.rs / desugar.rs
│   ├── codegen_c.rs / codegen_wasm.rs / cc.rs / c_header.rs / dts.rs
│   ├── diagnostic.rs / formatter.rs / ai_tools.rs / pkg.rs / repl.rs / lsp.rs
│   └── main.rs
├── tests/
│   └── integration.rs      # 38 项端到端编译/运行/WASM/LSP/博客集成测试
└── Cargo.toml
```

---

## 快速上手

### 1. 构建 `zk` 编译器

需要已安装 Rust 工具链（`cargo`）以及系统任意一个 C11 编译器（MSVC `cl.exe` / Zig CC / Clang / GCC，用于原生后端链接；WASM 后端无需 C 编译器）：

```bash
cargo build --release
# 产物：target/release/zk.exe（或 Linux/macOS 下的 target/release/zk）
```

### 2. 体验语言示例

```bash
# 语法糖全家桶
./target/release/zk run examples/01_hello_sugar.zk

# 函数式组合、铁路管道、FBIP 原地复用与零开销循环融合
./target/release/zk run --release examples/02_functional_pipes.zk

# 结构化单态化、A & B、A | B 与 if (x is T) 收窄
./target/release/zk run examples/03_structural_union.zk

# 简化版 Borrow Checker（--dev 自动兜底 vs --release 严格报错 + zk fix）
./target/release/zk run --dev examples/04_borrow_modes.zk
./target/release/zk check --release --diagnostics=json examples/04_borrow_modes.zk

# comptime 编译期求值与静态资源内嵌
./target/release/zk run examples/05_comptime_embed.zk

# 真多线程 ||> 并行管道、spawn、channel、mutex
./target/release/zk run examples/06_multicore_async.zk

# 内置 FS / JSON / YAML / Regex / Crypto / SQLite 全家桶
./target/release/zk run examples/07_stdlib_suite.zk

# 原生多线程 HTTP + WebSocket (RFC 6455) + HTTP/3 帧
./target/release/zk run examples/08_http_ws_server.zk

# C 头文件零胶水直连 + 多文件模块 + JS 桥接
./target/release/zk run examples/09_c_and_js_interop.zk

# AI 契约、单元测试、纯计算沙盒与极省 Token 语义地图
./target/release/zk test examples/10_ai_contracts.zk
./target/release/zk run --sandbox=pure examples/10_ai_contracts.zk
./target/release/zk map examples --ai

# 真泛型单态化、结构体默认值与深拷贝
./target/release/zk run examples/11_generics_and_defaults.zk

# 集合组合子与短路循环融合
./target/release/zk run --release examples/12_functional_collections.zk

# 进阶标准库（自定义 WS、SQLite 聚合/LIKE/OR、正则分组、UUID、path）
./target/release/zk run examples/13_advanced_stdlib_and_ws.zk

# 真零胶水 C 头文件自动解析 + 原生微基准测试
./target/release/zk run examples/14_zero_glue_c_and_bench.zk
./target/release/zk bench examples/14_zero_glue_c_and_bench.zk --iters 1000

# Trait / Impl 静态约束、默认方法、loop 与 Option/Result 方法糖
./target/release/zk run --release examples/15_traits_and_impls.zk

# 纯 Rust 零依赖 WebAssembly 1.0 编译（直接输出 .wasm + .wat）
./target/release/zk build --target wasm32 --emit-wat examples/16_wasm_module.zk

# 源码级中文调用栈与 AI 工程健康度审计
./target/release/zk run examples/17_stacktrace_and_audit.zk
./target/release/zk audit examples
```

### 3. 日常开发 CLI 工具箱

```bash
./target/release/zk init my_web_app --template web  # 初始化全栈 Web 项目脚手架
./target/release/zk repl                            # 交互式 REPL
./target/release/zk watch examples/zk_blog          # 递归文件热重载
./target/release/zk fmt examples/zk_blog            # 递归统一格式化
./target/release/zk doc --json                      # 机读标准库 API 文档
./target/release/zk lsp                             # 启动 JSON-RPC 2.0 LSP 服务
```

### 4. 运行全量端到端集成测试

```bash
cargo test -- --test-threads=1
```

---

## 语言文档

完整的分章节 Markdown 语言文档位于 [docs/README.md](docs/README.md)（共 12 章，涵盖快速入门、语法糖、函数式组合、类型/泛型/Trait、错误处理、双模式 Borrow Checker、`comptime`、多线程并发、标准库参考、C/JS/WASM 互操作、AI 工具链与全量错误码速查）；单页浓缩规格书见 [docs/SPEC.md](docs/SPEC.md)。
