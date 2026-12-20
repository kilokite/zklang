# zk 语言规格书与编译器架构（v0.4）

**zk** 是一门面向现代工程与 AI 协作的**编译型强类型语言**：
- **语法手感偏 JS/TS**：`const`/`let`、箭头函数、模板字符串、结构化类型、联合类型 `A | B`、`if (x is T)` 收窄、丰富语法糖。
- **函数式与组合为核心**：摒弃臃肿的 OOP 继承，以**纯函数、Trait 能力组合、形状组合 (`&`)、四条数据流管道 (`|>` / `>>` / `|?>` / `||>`)、偏应用 `_`、不可变更新 `with`、零开销短路循环融合**为核心抽象。
- **双编译后端，性能与安全对标 Rust**：
  - **原生 C11 后端**：编译为纯标准 C11 并通过 MSVC / Clang / GCC / Zig CC 静态链接成**单文件零依赖原生二进制**，附带**源码级 `.zk` 运行时调用栈**（彻底隐藏底层 `.c` 细节）；
  - **零依赖 WebAssembly 1.0 后端 (`--target wasm32`)**：纯 Rust 直接发射合规 `.wasm` 二进制与 `.wat` 文本；
  - 内置**简化版 Borrow Checker + 双模式内存策略**与**编译期多线程无数据竞争检查**。
- **AI 原生友好**：强局部性、确定性脱糖、中文自然语言 + 机器可读 JSON 诊断、AST 级一键自动修复（`zk fix`）、内置 JSON-RPC 2.0 `zk lsp`、一等 `@intent` / `requires` / `ensures` 契约、`zk map --ai`、`zk doc --json`、`zk audit`（0–100 工程健康度评分）、以及原生能力沙盒（`--sandbox`）。

---

## 1. 词法与核心语法糖

### 1.1 变量与函数
```zk
const PI = 3.14159              // 不可变绑定
let count: i64 = 0              // 可变绑定

pure fn add(a: i64, b: i64): i64 => a + b
fn greet(name: string = "世界", excited: bool = true): string {
  const suffix = if excited { "!" } else { "." }
  `你好, ${name}${suffix}`
}
```

### 1.2 函数式组合与四条管道
| 运算符 | 名称 | 语义 |
| :--- | :--- | :--- |
| `x \|> f(a)` | 数据管道 | 脱糖为 `f(x, a)`；若含 `_` 占位则精准填入占位处 `x \|> f(a, _)` -> `f(a, x)` |
| `f >> g` | 函数合成 | 生成组合函数 `(x) => g(f(x))`，编译期静态内联 |
| `x \|?> f` | 铁路错误管道 | `x` 为 `Ok(v)` 时调用 `f(v)`，为 `Err(e)` 时直接短路透传 `Err(e)` |
| `arr \|\|> f` | 多核并行管道 | 编译期校验 `f` 无数据竞争后，分发至原生线程池多核并行执行并收集结果 |

### 1.3 占位符偏应用与 UFCS
- `multiply(_, 2)` 脱糖为 `(__p0) => multiply(__p0, 2)`
- `_.amount > 100` 脱糖为 `(__p0) => __p0.amount > 100`
- `_ * 2` 脱糖为 `(__p0) => __p0 * 2`
- **UFCS**：`x.fnName(a, b)` 若不是内置方法或结构体字段，自动解析为 `fnName(x, a, b)`
- **零开销短路循环融合**：`arr.filter(p).map(f).take(n).sum()` / `.collect()` / `.any()` / `.all()` / `.find()` / `.count()` 编译期融合成单个栈上 C `for` 循环，支持短路提前跳出，零中间数组分配。同时提供 `.first()`/`.last()`/`.sort()`/`.unique()`/`.flatMap()`/`.zip()`。

### 1.4 真泛型、Trait / Impl 与结构化/联合类型
```zk
// Trait 静态能力系统（支持默认实现与静态泛型约束，编译期单态化零虚表开销）
trait Describable {
  fn label(self): string
  fn banner(self): string { `[${self.label()}]` }
}

struct User {
  name: string,
  age: i64 = 18,
}

impl Describable for User {
  fn label(self): string => `${self.name}(${self.age})`
}

// 泛型函数 + Trait 约束（编译期检查 E0313/E0314 并单态化）
pure fn renderBanner<T: Describable>(item: T): string => item.banner()

type Named = { name: string }
type Aged  = { age: i64 }
type Account = Named & Aged & { tag: "vip" | "normal" }
type Resp    = Account | { error: string, code: i64 } | string

// 结构化多态函数：编译期按具体传入形状单态化，零虚表开销
fn display(x: { name: string }): string => `名称: ${x.name}`

fn handle(r: Resp): string {
  if (r is string) {
    return `纯文本: ${r}`
  }
  if (r is { error: string, code: i64 }) {
    return `失败(${r.code}): ${r.error}`
  }
  display(r)
}
```

### 1.5 空安全、错误传播与草稿模式
- 可空类型 `T?`：`a?.b`、`a ?? fallback`、`a ??= default`、`if (const v = maybe) { ... }`、`Some(v)`/`None` 以及 `.isSome()`/`.isNone()`/`.unwrapOr(fallback)` 方法糖
- 显式结果 `T ! E`：`Ok(v)` / `Err(e)`、`.isOk()`/`.isErr()`/`.unwrapOr(fallback)`、`expr?` 传播、`expr catch fallback`、`expr catch (e) => ...`、`expr or return Err(...)`
- **草稿模式 (`--draft`)**：未处理的 `Result` 自动注入带源码位置追踪的快速兜底，便于原型期秒跑；`--dev`/`--release` 严格要求显式处理。

### 1.6 超级 `match`、循环 `loop`、解构、不可变 `with`、推导与标记模板
- 无限循环 `loop { ... if cond { break } }` 与 `while` / `for x in iter` / `for i in 0..n`
- `match` 支持字面量、多值 `200 | 201`、范围 `1..=100` / `3..`、`is Type`、`Ok(v)`/`Err(e)`、`Some(v)`/`None`、枚举变体、结构体模式与 `if` 守卫，并做穷尽性检查。
- 不可变更新糖：`const u2 = user with { age: user.age + 1, name: "新名字" }`（结合所有权分析触发 **FBIP 原地复用**）。
- 列表推导：`[x * 2 for x in nums if x > 0]`
- 切片与负索引：`arr[1..-1]`、`0..10`、`0..=10`
- Map 字面量：`#{ "host": "127.0.0.1", "port": "8080" }`
- 对象简写与展开：`{ id, ...user, active: true }`
- 模板字符串与精度格式化：`` `耗时 ${ms:.2}ms` ``、多行去缩进 `"""..."""`
- 编译期标记模板：`` sql`SELECT * FROM t WHERE id = ${id}` ``、`` re`^\d+$` ``、`` json`{"ok":true}` ``
- 尾随闭包与资源清理：`defer file.close()`、`test "名称" { ... }`

---

## 2. 简化版 Borrow Checker 与双模式内存策略

- **无需手写 `'a` 生命周期标注**：函数参数默认自动不可变借用，可变修改需显式 `mut`，所有权转移由 `move`、结构体构造或跨线程 `spawn`/`||>` 触发。
- **编译期安全检查**：
  - `E0401`：值转移后继续使用（Use-after-move）
  - `E0402`：尝试修改 `const` 不可变绑定
  - `E0403`：借用冲突（同时存在可变与不可变/双重可变借用）
  - `E0404`：循环体内转移外部变量所有权（Move inside loop）
  - `E0501`：多线程数据竞争（跨 `spawn` / `||>` 捕获可变 `let` 状态）
  - `E0312` / `E0313` / `E0314`：具名结构体缺失必填字段、Trait 实现缺失方法、泛型参数不满足 Trait 约束
- **双模式开关**：
  - **`--dev`（开发模式）**：遇到可兜底的转移冲突时自动插入 `.clone()`，不打断运行并输出中文黄色优化提示。
  - **`--release`（严格零开销模式）**：禁止静默拷贝，输出带 `FixIt` 补丁的硬报错，可通过 `zk fix` 一键修复。
- **FBIP 原地复用**：若不可变更新 `x with { ... }` 消费的是最后一次使用的自有值，后端直接原地复用内存，零额外拷贝。

---

## 3. 全链路编译期执行（`comptime`）

- `comptime const VAL = expr`：在编译期求值纯 zk 表达式并直接烘焙为 C 常量。
- `comptime { assert(...); ... }`：编译期断言与静态校验。
- `embed("path")` / `embedJson("path")`：编译期读取磁盘文件（校验 JSON），编码为 C 静态字节数组焊死进单文件二进制。
- `sql\`...\`` / `re\`...\`` / `json\`...\``：编译期静态语法校验与 SQL 自动参数化防注入。

---

## 4. AI 原生能力与 CLI 工具链

| 命令 | 功能 |
| :--- | :--- |
| `zk build <path> [--dev\|--release\|--draft] [--target native\|wasm32] [-o <out>] [--emit-c\|--emit-wat]` | 编译生成单文件零依赖原生二进制，或零依赖 WebAssembly 1.0 (`.wasm` / `.wat`) |
| `zk run <path> [--sandbox=pure\|readonly\|full] [-- args...]` | 编译并运行（附带源码级 `.zk` 运行时调用栈，支持静态+运行期沙盒能力隔离） |
| `zk check <path> [--diagnostics=json] [--desugar]` | 类型、借用、契约检查；支持 AI 机读 JSON 诊断与脱糖视图 |
| `zk fix <path> [--dry-run]` | 一键应用编译器生成的确定性 AST 修复补丁 |
| `zk fmt <path> [--check]` | 唯一规范代码格式化器（支持单文件或递归整个目录） |
| `zk test <path>` | 编译并运行 `test "..." { ... }` 与 `@test` 单元测试套件 |
| `zk bench <path> [--iters N]` | `--release` 优化编译并执行微基准测试，输出 `ns/op` 与 `ops/s` |
| `zk repl` | 原生编译执行的交互式命令行 |
| `zk watch <path>` | 递归监听项目 `.zk` 与前端资源变更，自动热编译并重启进程 |
| `zk lsp` | 内置标准 JSON-RPC 2.0 语言服务器（诊断、Quick Fix、Hover、补全、大纲、格式化） |
| `zk map [dir] [--ai] [--json]` | 生成极省 Token 的项目语义骨架（类型/Trait/函数/@intent/契约/调用关系） |
| `zk doc [query] [--json]` | 查询内置标准库与项目符号签名，消除 AI 幻觉 |
| `zk audit <path> [--json]` | 生成 0–100 分 AI 工程健康度、纯度、契约覆盖率、Trait 与内存克隆热点报告 |
| `zk init [name] [--template web] / add / install / pkg` | 原生包管理与全栈 Web 脚手架（`zk.toml` + `zk.lock` + 多模块解析） |
| `zk dts <file.d.ts> [-o out.zk]` | 将 TypeScript `.d.ts` 自动转换为强类型 `.zk` 绑定 |

---

## 5. 开箱即用内置标准库（原生 C11 零外部 DLL 依赖）

- `std:io` / `std:fs` / `std:path` — 文件读写、目录遍历（`listDir`）、路径拼接与扩展名解析、控制台 IO
- `std:json` / `std:yaml` — 高速原生 JSON（支持数组/对象/Option 序列化、`.has`/`.len`/`.at`/`.getVal`、`\uXXXX` 解码、`json.escape`）& YAML 解析
- `std:regex` — 原生正则匹配、`(...)` 分组捕获、`findAll`、`replaceAll`
- `std:crypto` — 原生 FIPS SHA-256、HMAC-SHA256、Base64、Hex、CSPRNG、RFC 4122 v4 `uuid()`
- `std:sqlite` — 零依赖嵌入式关系型 SQL 数据库引擎（内存+原子持久化、多列 `UPDATE` 与 `col = col + 1`、括号 `AND`/`OR`/`LIKE`、多列 `ORDER BY`、`LIMIT`/`OFFSET`、聚合 `COUNT`/`SUM`/`AVG`/`MAX`、参数化防注入）
- `std:http` — 多线程原生 HTTP/1.1（`get`/`post`/`put`/`patch`/`delete`/`options`、自动 CORS、4MB 动态体、URL 解码 `req.queryParam`、Cookie/响应头、`http.response`/`http.redirect`/`http.request`）+ RFC 6455 WebSocket 路由与实时广播（`app.wsBroadcast`）+ HTTP/3 (RFC 9114) 帧
- `std:sync` — `channel<T>`、`mutex<T>`、多线程 `spawn` / `||>` 运行时
- `std:math` / `std:time`（`nowMs`/`nowUs`/`nowIso`/`formatIso`）/ `std:env` / `std:test` / `std:js`（Node/JS 桥接）
- `import c "header.h"` — 零胶水自动扫描解析任意 C 头文件原型与静态库
