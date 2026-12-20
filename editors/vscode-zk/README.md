# zk VS Code 官方扩展 (`editors/vscode-zk`)

为 **zk 编程语言 v0.4.0** 提供完整的 IDE 开发体验，零外部 npm 依赖，直接驱动内置 `zk lsp` 语言服务器。

## 功能特性

- **跨文件实时诊断**：完整解析多模块 `import ... from "./..."` 与 `zk_modules/`，编辑未保存的缓冲区即可联动刷新依赖文件，支持中文自然语言诊断与 UTF-16 精确高亮定位。
- **跨文件跳转定义 (`F12` / `Ctrl+Click`)**：支持函数、结构体、枚举、Trait、类型别名、常量跨模块跳转，以及点击 `import` 路径直接打开目标文件。
- **跨文件悬浮提示 (Hover)**：展示标准库 API 签名、跨文件用户函数签名、`@intent` 意图及 `requires` / `ensures` 契约。
- **上下文智能补全**：支持 `http.` / `sqlite.` / `json.` / `crypto.` / `time.` 等点号成员补全，以及当前文件与导入模块的全部符号。
- **一键 Quick Fix / 格式化 / 大纲**：支持 `[zk 自动修复]`、`Format Document`、文档符号大纲与编辑器右上角一键 **运行 (`▶`) / 测试 (`🧪`)** 按钮。
- **状态栏快捷菜单**：右下角 `⚡ zk (release)` 实时显示错误计数，点击可一键运行、测试、打包、`zk fix`、`zk audit`、切换 `release`/`dev` 检查模式或重启 LSP。

## 安装与重载方式

1. 确保先编译最新编译器：`cargo build --release`（生成 `target/release/zk.exe`）。
2. 将本目录 `editors/vscode-zk` 复制或软链接到 `%USERPROFILE%\.vscode\extensions\zk-lang-0.4.0`（或使用 VS Code 扩展开发宿主 `F5` 打开）。
3. 更新扩展或重新编译 `zk.exe` 后，在 VS Code 按 `Ctrl+Shift+P` 执行 **`Developer: Reload Window`**（或 **`zk: 重启语言服务器`**）即可立即生效。
