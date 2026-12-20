[📚 文档目录](README.md) · [← 第 10 章：C/JS 生态互操作与 WebAssembly](10-interop-and-wasm.md) · **第 11 章：AI 原生工作流、IDE 工具链与实战指南** · [下一章：编译诊断与错误码速查手册 →](12-diagnostics-reference.md)

---

# 第 11 章：AI 原生工作流、IDE 工具链与实战指南

`zk` 从第一天起就将 **“AI 友好”** 作为一级架构目标：不仅让人类写着爽，更让 Coding Agent 以**极低 Token 成本、零 API 幻觉、确定性修复闭环与安全沙盒**高效读写大型项目。

---

## 11.1 一等意图与契约：`@intent`、`requires`、`ensures`

把自然语言意图与可执行的前后置不变量直接写进函数签名（[examples/10_ai_contracts.zk](../examples/10_ai_contracts.zk)）：

```zk
@intent("按单价与数量计算订单折后总价，保证非负且单价与数量均为正")
export pure fn calcOrderTotal(unitPrice: i64, qty: i64, discountPct: i64 = 100): i64
  requires unitPrice > 0
  requires qty > 0
  requires discountPct >= 0 && discountPct <= 100
  ensures  result >= 0
{
  (unitPrice * qty * discountPct) / 100
}
```

这些注解并非普通注释，而是**编译器一等 AST 节点**：
- `requires` / `ensures` 必须在编译期通过 `bool` 类型校验（否则报 `E0302`），并在运行期自动插入断言守卫；
- `@intent` 会被 `zk map --ai` 提取到极简语义骨架中，同时显示在 VS Code LSP 的 Hover 悬浮卡片里；
- `zk audit` 会自动统计全项目的 `@intent` 与契约覆盖率。

---

## 11.2 AI 原生工程闭环工具箱

| 命令 | 核心价值 | 推荐用法 |
| :--- | :--- | :--- |
| **`zk map <目录> --ai`** | 极省 Token 的项目语义索引（仅输出类型、Trait、函数签名、`@intent` 与契约，跳过实现体） | Agent 接手陌生项目时第一步执行；支持 `--json` |
| **`zk doc [关键词] --json`** | 实时检索内置标准库精确签名，彻底消除 AI 编造不存在 API 的幻觉 | `zk doc sqlite --json`、`zk doc http --json` |
| **`zk check --diagnostics=json`** | 输出结构化机读诊断（文件、行号、列号、错误码、中文解释、FixIt 精确补丁） | 驱动自动改错循环 |
| **`zk fix <路径>`** | 一键应用确定性 AST 补丁（如 `--release` 克隆补丁），支持 `--dry-run` 预览 | 无需让 AI 手工微调机械性报错 |
| **`zk audit <路径>`** | 对项目进行 0–100 分工程健康度评估（纯函数占比、`@intent`/契约覆盖、测试数量、`--dev` 克隆热点） | 合并代码前质量把关；支持 `--json` |
| **`zk check --desugar`** | 打印所有管道、占位符、推导展开后的规范源码视图 | 消除复杂语法糖歧义 |
| **`zk fmt <路径>`** | 唯一无争议的规范代码格式化器（支持单文件与递归目录，支持 `--check`） | 消除格式噪音与无意义 diff |

### 推荐的 AI Agent 自动化协作闭环

```mermaid
flowchart LR
  Map["1. zk map --ai\n低 Token 掌握全局骨架"] --> Doc["2. zk doc --json\n确认精准标准库签名"]
  Doc --> Edit["3. 编写/修改 .zk 源码"]
  Edit --> Check["4. zk check --release --diagnostics=json"]
  Check -->|"有可自动修复补丁"| Fix["5. zk fix --release"]
  Fix --> Check
  Check -->|"零报错"| Test["6. zk test & zk audit"]
```

---

## 11.3 三档能力沙盒（`--sandbox`）

运行由 AI 自动生成或来自外部的不可信代码时，可以通过 `--sandbox` 在**编译期静态拦截**危险能力：

| 沙盒档位 | 允许能力 | 禁止能力（编译期报错） |
| :--- | :--- | :--- |
| `--sandbox=pure` | 纯内存计算、数据结构、数学/字符串/集合算法 | 禁止导入 `fs` / `http` / `sqlite` / `js` / `io` / `time` / `env` 及任何 `import c` / `extern c`（`E0701`） |
| `--sandbox=readonly` | 纯计算 + 只读 `fs.read`/`exists`/`listDir` + `http.get` | 禁止 `fs.write`/`remove`/`mkdir`、`http.server`/`post`、`std:js`（`E0702`）及 `import c`（`E0701`） |
| `--sandbox=full`（默认） | 全部系统、网络、C 互操作与文件读写能力 | 无限制 |

```bash
zk run --sandbox=pure examples/10_ai_contracts.zk
```

---

## 11.4 内置单元测试与原生微基准测试

### 单元测试 `test "..."`

```zk
test "正常折扣计算" {
  assertEq(calcOrderTotal(100, 2, 90), 180)
}
```

运行测试（支持单文件或整个项目目录）：

```bash
zk test examples/10_ai_contracts.zk
zk test examples/zk_blog
```

### 原生微基准测试 `@bench`

用 `@bench` 标记需要压测的函数：

```zk
@bench
fn benchFusedPipeline() {
  const xs = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
  const s = xs.filter(_ % 2 == 0).map(_ * 3).sum()
  assertEq(s, 90)
}
```

`zk bench` 自动以 `--release` 最高优化级别编译运行，并打印单次耗时（`ns/op`）与吞吐量（`ops/s`）：

```bash
zk bench examples/14_zero_glue_c_and_bench.zk --iters 1000
```

---

## 11.5 内置 LSP 语言服务器与 VS Code 扩展

`zk lsp` 内置完整的标准 JSON-RPC 2.0 语言服务器（[`src/lsp.rs`](../src/lsp.rs)），无需任何外部运行时依赖，直接支持 VS Code、Neovim 等编辑器：

- **多文件项目感知**：编辑 `examples/zk_blog/src/routes_admin.zk` 等子模块时，自动沿 `zk.toml` / `src/main.zk` 装载完整项目依赖图，彻底消除跨文件误报；
- **实时中文诊断 + Quick Fix**：波浪线直接提示中文原因，支持 `Ctrl+.` 一键应用编译器 `FixIt` 补丁；
- **Hover 悬浮提示**：展示函数签名、`@intent` 说明、内置标准库文档；
- **自动补全、文档符号大纲（Outline）与保存格式化**。

VS Code 扩展源码位于 [`editors/vscode-zk/`](../editors/vscode-zk/README.md)，Windows 一键安装：

```powershell
.\editors\vscode-zk\build-and-install.ps1
```

---

## 11.6 旗舰全栈实战：`ZK Pulse` 博客系统（`examples/zk_blog`）

为了在真实业务复杂度下验证整套语言与工具链，仓库自带了一个完整的多文件全栈博客项目 [`examples/zk_blog`](../examples/zk_blog/README.md)：

```text
examples/zk_blog/
├── zk.toml                 # 项目清单（entry = "src/main.zk"）
├── src/
│   ├── main.zk             # 启动入口、CLI 参数解析、comptime 内嵌前端 SPA 与路由装配
│   ├── models.zk           # 核心数据结构体与 JSON 序列化模型
│   ├── db.zk               # SQLite 建表、种子数据初始化与备份/导出
│   ├── auth.zk             # HMAC-SHA256 JWT 签发校验与多角色权限守卫
│   ├── routes_public.zk    # 前台文章/搜索/标签/点赞/评论/RSS/Sitemap/WebSocket
│   └── routes_admin.zk     # 后台 CMS CRUD、评论审核、站点配置、全量备份
└── web/
    ├── index.html          # 前台阅读 SPA（编译期 embed 内嵌）
    └── admin.html          # 管理后台 CMS SPA（编译期 embed 内嵌）
```

运行与单文件打包：

```bash
zk test examples/zk_blog
zk run --release examples/zk_blog -- --self-test
zk run --release examples/zk_blog -- --port 8080 --db zk_blog.db
zk build --release examples/zk_blog -o zk_blog.exe
```

---

## 11.7 编译器全链路流水线概览

如果你对 `zk` 编译器自身的实现感兴趣，整个编译流程由纯 Rust（零外部 crate）按以下阶段顺序驱动（见 [`src/main.rs`](../src/main.rs)）：

```mermaid
flowchart TD
  Src[".zk 多文件源码 + zk.toml"] --> Lex["Lexer (src/lexer.rs)\n词法扫描与模板字符串切分"]
  Lex --> Parse["Parser (src/parser.rs)\n递归下降 + 表达式优先级解析 -> AST"]
  Parse --> Desugar["Desugarer (src/desugar.rs)\n|> / >> / _ / 推导 / 展开等规范脱糖"]
  Desugar --> Comptime["ComptimeEvaluator (src/comptime.rs)\n纯函数求值、embed 打包、sql/re/json 校验"]
  Comptime --> Check["TypeChecker (src/checker.rs)\n结构化/联合/收窄/泛型/Trait 单态化 + C 头文件扫描"]
  Check --> Borrow["BorrowChecker (src/borrow.rs)\n双模式所有权、FBIP 复用、多线程数据竞争拦截"]
  Borrow -->|"默认 native"| CodegenC["CCodegen (src/codegen_c.rs)\n发射标准 C11 + 融合循环 + runtime/*.h"]
  Borrow -->|"--target wasm32"| CodegenWasm["WasmCodegen (src/codegen_wasm.rs)\n纯 Rust 直接编码 .wasm + .wat"]
  CodegenC --> CC["CC Driver (src/cc.rs)\n自动探测 MSVC / Zig / Clang / GCC 静态链接"]
  CC --> Bin["单文件零 DLL 原生二进制"]
```

---

[📚 文档目录](README.md) · [← 第 10 章：C/JS 生态互操作与 WebAssembly](10-interop-and-wasm.md) · [下一章：编译诊断与错误码速查手册 →](12-diagnostics-reference.md)
