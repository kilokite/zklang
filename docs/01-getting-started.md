[📚 文档目录](README.md) · **第 1 章：快速入门与环境搭建** · [下一章：基础语法与语法糖 →](02-basics-and-sugar.md)

---

# 第 1 章：快速入门与环境搭建

本章带你从零构建 `zk` 编译器、运行第一个原生可执行程序、创建标准项目脚手架，并配置 VS Code 开发环境。

---

## 1.1 前置环境

| 组件 | 用途 | 要求 |
| :--- | :--- | :--- |
| **Rust 工具链** | 构建 `zk` 编译器本身 | `rustc` / `cargo`（Edition 2021，**零外部 crate 依赖**） |
| **系统 C11 编译器** | 原生后端静态链接为单文件二进制 | 任选其一：MSVC (`cl.exe`)、Zig (`zig cc`)、Clang、GCC |
| **WebAssembly 后端** | `zk build --target wasm32` | **无需任何外部工具链**（纯 Rust 直出 `.wasm` 与 `.wat`） |
| **Node.js（可选）** | 仅在使用 `std:js` 桥接 JS 表达式时需要 | Node.js 16+ |

> **提示**：在 Windows 上，如果你安装了 Visual Studio Build Tools（MSVC），`zk` 会自动探测 `cl.exe` 与 Windows SDK 路径；若同时安装了 `zig`、`clang` 或 `gcc`，编译器也会按可用性自动回退。

---

## 1.2 构建 `zk` 编译器

在仓库根目录执行：

```bash
cargo build --release
```

编译完成后会得到单文件独立的编译器可执行程序：

- Windows：`target/release/zk.exe`
- Linux / macOS：`target/release/zk`

验证版本与帮助信息：

```bash
./target/release/zk --version
./target/release/zk --help
```

建议将 `target/release` 加入系统 `PATH`，后续文档中的命令均默认可直接执行 `zk`。

---

## 1.3 第一个 `zk` 程序

新建文件 `hello.zk`：

```zk
pure fn greet(name: string = "zk"): string => `你好，${name}！`

fn main() {
  const msg = "世界" |> greet
  print(msg)
}

test "问候函数测试" {
  assertEq(greet(), "你好，zk！")
  assertEq(greet("编译器"), "你好，编译器！")
}
```

运行、测试与静态编译：

```bash
# 1. 编译并立即运行（默认 --dev 模式）
zk run hello.zk

# 2. 运行内置单元测试
zk test hello.zk

# 3. 以 --release 严格零开销模式打包为单文件零 DLL 可执行程序
zk build --release hello.zk -o hello.exe
./hello.exe
```

如果你想查看 `zk` 生成的标准 C11 代码，可以加上 `--emit-c`：

```bash
zk build --emit-c hello.zk
```

生成的中间 C 文件与二进制缓存默认放在 `.zk-build/` 目录中。

---

## 1.4 三种构建模式速览

`zk` 通过同一个编译开关在“极速原型”、“日常开发”与“零开销发布”之间自由切换：

| 模式 | CLI 开关 | Borrow Checker 行为 | 未处理 `Result` 行为 | 适用场景 |
| :--- | :--- | :--- | :--- | :--- |
| **草稿模式** | `--draft` | 自动插入 `.clone()` 兜底 | 自动注入带源码位置的快速兜底，不拦截 | 5 分钟写原型、脚本、验证思路 |
| **开发模式（默认）** | `--dev` | 转移冲突时自动插入 `.clone()` 并报黄色优化提示（`W0401`/`W0402`） | 严格要求显式处理（`E0308`） | 日常迭代开发，兼顾流畅与安全 |
| **发布模式** | `--release` | 严格零开销检查（`E0401`/`E0404` 硬报错 + `FixIt` 补丁），开启最高 C 优化 | 严格要求显式处理（`E0308`） | 生产构建、性能压测与最终交付 |

当 `--release` 报告可自动修复的借用或克隆冲突时，直接运行一键修复即可：

```bash
zk fix --release hello.zk
```

---

## 1.5 使用项目脚手架与包管理

### 初始化标准项目

```bash
zk init my_app
cd my_app
zk run .
```

### 初始化全栈 Web 脚手架（HTTP + SQLite + 前端）

```bash
zk init my_web_app --template web
cd my_web_app
zk run .
```

### 项目清单 `zk.toml`

`zk` 原生使用 `zk.toml` 与 `zk.lock` 管理项目入口、构建模式与依赖：

```toml
[package]
name = "my_web_app"
version = "0.1.0"
entry = "src/main.zk"
mode = "dev"

[dependencies]
# 支持本地路径依赖：
# utils = { path = "../my_utils" }
```

常用包管理命令：

```bash
zk add my_utils --path ../my_utils   # 添加本地模块依赖并写入 zk.toml
zk install                           # 安装 zk.toml 中全部依赖并生成/更新 zk.lock
zk pkg list                          # 查看当前项目依赖列表
```

当目标路径是一个目录时（例如 `zk run examples/zk_blog`），编译器会自动读取目录下的 `zk.toml` 中的 `entry` 字段，或回退到 `src/main.zk`。

---

## 1.6 交互式 REPL 与热重载

### 交互式 REPL

```bash
zk repl
```

REPL 会将你输入的表达式或声明即时原生编译并执行，非常适合随手测试语法糖、管道表达式或标准库函数。

### 递归热重载（Watch）

```bash
zk watch examples/zk_blog
```

`zk watch` 会递归监听项目目录下的 `.zk` 源码及内嵌前端资源（如 `.html`/`.css`/`.js`），保存后自动重新编译并平滑重启进程。

---

## 1.7 配置 VS Code 扩展（语法高亮 + 实时 LSP）

仓库内置了完整的 VS Code 插件 [`editors/vscode-zk`](../editors/vscode-zk/README.md)，通过 `zk lsp` 提供跨文件诊断、Hover 悬浮提示、补全、文档大纲、一键 Quick Fix 与保存格式化。

在 Windows PowerShell 中执行一键安装脚本：

```powershell
.\editors\vscode-zk\build-and-install.ps1
```

安装完成后重启 VS Code（或执行 `Developer: Reload Window`），打开任意 `.zk` 文件即可启用。详见 [第 11 章：AI 原生工作流与 IDE 工具链](11-ai-and-tooling.md)。

---

[📚 文档目录](README.md) · [下一章：基础语法与语法糖 →](02-basics-and-sugar.md)
