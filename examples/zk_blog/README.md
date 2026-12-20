# ZK Pulse · 全栈原生博客系统 (`examples/zk_blog`)

使用 **`zk` 编程语言 v0.4.0** 编写的完整前后端一体化博客系统（前端展示 + 管理后台 CMS + REST API + 嵌入式 SQLite 持久化 + HMAC-SHA256 JWT 认证 + RFC 6455 WebSocket 实时推送 + RSS 2.0 / Sitemap XML），可一键静态编译为**零外部运行时、零 DLL 依赖的单文件原生可执行程序**。

## 核心功能一览

- **博客前台 (`/`)**：
  - 暗色/亮色主题切换、顶部公告横幅、阅读进度条、`/` 或 `Ctrl+K` 全文实时检索弹窗
  - 分类筛选、标签云聚合、精选专栏、排序（最新/最热/点赞）、分页、置顶文章优先展示
  - 原生客户端 Markdown 渲染（代码块语言标注 + 一键复制 + 自动生成悬浮 TOC 目录）
  - 文章点赞、关联文章推荐、嵌套回复评论区、评论点赞、周刊邮箱订阅、时间线归档
  - 标准 **RSS 2.0 (`/rss.xml`)**、**SEO Sitemap (`/sitemap.xml`)** 与 **WebSocket 实时事件通知 (`/ws/live`)**
- **管理后台 (`/admin`)**：
  - 加盐 SHA-256 密码校验 + HMAC-SHA256 签名会话令牌登录（默认站长 `admin / admin123`，编辑 `editor / editor123`）
  - **仪表盘概览**：KPI 统计卡片、原生 SVG 分类阅读分布图、热门文章 TOP 5、待审评论快捷操作、审计日志速览
  - **文章完整 CRUD**：新建/编辑（分屏 Markdown 实时预览 + 工具栏 + 字数/阅读时间统计）、草稿箱、回收站软删除/恢复/永久删除、置顶/精选切换、多选批量操作
  - **评论审核**：全部/待审核/已通过/垃圾评论筛选、一键通过/标垃圾/删除、站长官方嵌套回复
  - **分类 CRUD / 订阅者管理 / 站点设置 / 密码修改 / 审计日志 / 全量 JSON 备份导出与批量导入**

## 快速运行与打包

```bash
# 1. 运行内置单元测试
zk test examples/zk_blog

# 2. 严格发布模式类型 + 借用检查
zk check --release examples/zk_blog

# 3. 运行全栈端到端自检（内存 SQLite + 真实 HTTP + WebSocket）
zk run --release examples/zk_blog -- --self-test

# 4. 启动本地持久化博客服务（默认端口 8080，数据库 zk_blog.db）
zk run --release examples/zk_blog -- --port 8080 --db zk_blog.db

# 5. 编译为单文件独立可执行程序（前端 & 后台 HTML 已由 comptime embed 静态打包在内）
zk build --release examples/zk_blog -o zk_blog.exe

# 6. 运行 AI 工程健康度评分审计与语义骨架生成
zk audit examples/zk_blog
zk map examples/zk_blog --ai
```
