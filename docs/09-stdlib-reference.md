[📚 文档目录](README.md) · [← 第 8 章：真多线程并发与无数据竞争](08-concurrency.md) · **第 9 章：标准库与内置类型完整参考** · [下一章：C/JS 生态互操作与 WebAssembly →](10-interop-and-wasm.md)

---

# 第 9 章：标准库与内置类型完整参考

`zk` 内置类似 Node.js 的“开箱即用全家桶”——所有模块均以纯 C11 头文件（[`runtime/`](../runtime)）静态链接进目标程序，**零外部 DLL 依赖**。你也可以随时运行 `zk doc [关键词] [--json]` 在命令行实时查询 API 签名。

---

## 9.1 模块导入方式

标准库支持批量具名导入与单模块默认导入两种写法：

```zk
// 方式 1：从 "std" 一次性导入多个模块（推荐）
import { fs, path, json, yaml, regex, crypto, sqlite, http, time } from "std"

// 方式 2：按 "std:<模块>" 单独导入并自定义别名
import fs from "std:fs"
import dbMod from "std:sqlite"
```

---

## 9.2 全局内置函数（无需导入）

| 签名 | 纯函数 | 说明 |
| :--- | :---: | :--- |
| `print(val)` / `println(val)` | 否 | 向标准输出打印任意基础值/结构体/数组并换行 |
| `eprintln(val)` | 否 | 向标准错误流打印并换行 |
| `assert(cond: bool)` | 是 | 条件为 `false` 时触发带 `.zk` 调用栈的运行时崩溃 |
| `assertEq(a, b)` | 是 | 断言两者相等 |
| `panic(msg: string): never` | 否 | 立即中止并打印源码级中文调用栈 |
| `len(x): i64` | 是 | 获取字符串、数组或 Map 长度 |
| `toString(x): string` | 是 | 将任意值转换为字符串 |
| `parseInt(s: string): i64 ! string` | 是 | 解析 64 位整数 |
| `parseFloat(s: string): f64 ! string` | 是 | 解析 64 位浮点数 |
| `abs(x: i64): i64`、`min(a, b): i64`、`max(a, b): i64` | 是 | 整数绝对值、最小/最大值 |
| `clamp(v: f64, min: f64, max: f64): f64` | 是 | 浮点区间夹紧 |
| `sleepMs(ms: i64): void`、`nowMs(): i64` | 否 | 休眠毫秒 / 当前 Unix 毫秒时间戳 |
| `envGet(key: string): string?` | 否 | 读取环境变量（返回 `Option<string>`） |
| `args(): string[]` | 否 | 获取命令行参数数组 |
| `channel(): Channel<i64>`、`mutex(init: T): Mutex<T>` | 否 | 创建并发通道 / 互斥锁容器 |

---

## 9.3 内置类型方法一览

### `string` 方法与属性
- 属性：`.len`（或 `.length`）
- 大小写与修剪：`.toUpper()`、`.toLower()`、`.trim()`
- 查找与判断：`.contains(sub)`、`.startsWith(prefix)`、`.endsWith(suffix)`、`.indexOf(sub)`（未找到返回 `-1`）
- 切分与替换：`.split(sep): string[]`、`.replace(from, to): string`
- 编码与安全：`.urlDecode(): string`、`.htmlEscape(): string`
- 解析与转换：`.parse<i64>(): i64 ! string`、`.parse<f64>(): f64 ! string`、`.clone()`、`.toString()`

### `T[]` 数组方法与属性
- 属性：`.len`（或 `.length`）
- 变更：`.push(elem)`
- 函数式组合子：`.filter(pred)`、`.map(fn)`、`.take(n)`、`.skip(n)`、`.sum()`、`.reduce(init, fn)` / `.fold(init, fn)`、`.any(pred)`、`.all(pred)`、`.find(pred): T?`、`.count(pred): i64`、`.flatMap(fn)`、`.zip(other)`、`.collect()`
- 排序/查询/工具：`.first(): T?`、`.last(): T?`、`.sort()`、`.unique()`、`.reverse()`、`.contains(x): bool`、`.join(sep): string`、`.clone()`

### `Map<K, V>`（`#{ ... }`）方法与属性
- `.len`、`.get(k): V?`、`.set(k, v)`、`.has(k): bool` / `.contains(k): bool`、`.remove(k): bool` / `.delete(k): bool`、`.keys(): string[]`

### `Option<T>`（`T?`）与 `Result`（`T ! E`）方法
- `Option<T>`：`.isSome(): bool`、`.isNone(): bool`、`.unwrapOr(fallback: T): T`
- `Result`：`.isOk(): bool`、`.isErr(): bool`、`.unwrapOr(fallback: T): T`

---

## 9.4 `std:fs` 与 `std:path` — 文件系统与路径

```zk
import { fs, path } from "std"
```

| API | 签名 | 说明 |
| :--- | :--- | :--- |
| `fs.read` | `fs.read(path: string): string ! string` | 读取 UTF-8 文本文件 |
| `fs.write` | `fs.write(path: string, content: string): void ! string` | 写入文件（`--sandbox=readonly` 禁用） |
| `fs.exists` | `fs.exists(path: string): bool` | 判断文件/目录是否存在 |
| `fs.remove` | `fs.remove(path: string): void ! string` | 删除文件（只读沙盒禁用） |
| `fs.mkdir` | `fs.mkdir(path: string): void ! string` | 创建目录（只读沙盒禁用） |
| `fs.listDir` | `fs.listDir(dir: string): string[]` | 列出目录下全部文件名 |
| `path.join` | `path.join(a: string, b: string): string` | 跨平台安全拼接路径 |
| `path.basename` | `path.basename(p: string): string` | 提取文件名 |
| `path.dirname` | `path.dirname(p: string): string` | 提取父目录 |
| `path.ext` | `path.ext(p: string): string` | 提取扩展名（含 `.`） |

---

## 9.5 `std:json` 与 `std:yaml` — 结构化数据解析

```zk
import { json, yaml } from "std"
```

### `json` 模块与 `Json` 值对象
- `json.parse(input: string): Json ! string` — 原生高速解析（支持 `\uXXXX` 解码）
- `json.stringify(val: T): string` — 支持基础值、结构体、`Array`、`Option` 序列化
- `json.escape(s: string): string` — 返回 RFC 8259 转义且带双引号的 JSON 字符串字面量
- `Json` 实例方法：
  - `.getStr(key): string`、`.getInt(key): i64`、`.getBool(key): bool`
  - `.has(key): bool`、`.getRaw(key): string`、`.getVal(key): Json`
  - 数组遍历：`.len(): i64`、`.at(index: i64): Json`
  - `.stringify(): string`

### `yaml` 模块
- `yaml.get(yml: string, dotKey: string): string` — 按点路径读取字段（如 `"server.port"`）
- `yaml.parse(yml: string): string` — 将 YAML 转换为 JSON 字符串
- `yaml.stringify(val)` — 序列化为 YAML 文本

---

## 9.6 `std:regex` — 正则表达式引擎

```zk
import { regex } from "std"
```

支持分组 `(...)`、选择 `|`、字符类 `[a-z0-9]`、锚点 `^`/`$`、量词 `*`/`+`/`?`/`{m,n}` 及 `\d`/`\w`/`\s`：

- 模块函数：`regex.compile(pattern): Regex ! string`、`regex.isMatch(pat, text): bool`、`regex.find(pat, text): string`、`regex.findAll(pat, text): string[]`、`regex.replace(pat, text, repl): string`、`regex.replaceAll(pat, text, repl): string`
- `Regex` 对象（含 `` re`...` `` 字面量）方法：`.isMatch(text)` / `.test(text)`、`.find(text)`、`.findAll(text)`、`.replace(text, repl)`、`.replaceAll(text, repl)`

---

## 9.7 `std:crypto` — 密码学与随机标识

```zk
import { crypto } from "std"
```

全部纯 C11 原生实现，通过 NIST 标准测试向量校验：

| API | 签名 | 说明 |
| :--- | :--- | :--- |
| `crypto.sha256` | `crypto.sha256(data: string): string` | FIPS 180-4 SHA-256 十六进制摘要 |
| `crypto.hmacSha256` | `crypto.hmacSha256(key: string, msg: string): string` | RFC 2104 HMAC-SHA256 |
| `crypto.base64Encode` | `crypto.base64Encode(data: string): string` | Base64 编码 |
| `crypto.base64Decode` | `crypto.base64Decode(data: string): string` | Base64 解码 |
| `crypto.hexEncode` | `crypto.hexEncode(data: string): string` | 十六进制编码 |
| `crypto.randomHex` | `crypto.randomHex(bytes: i64): string` | OS CSPRNG 安全随机十六进制串 |
| `crypto.uuid` | `crypto.uuid(): string` | RFC 4122 v4 随机 UUID |

---

## 9.8 `std:sqlite` — 嵌入式关系型 SQL 数据库

```zk
import { sqlite } from "std"
```

零外部 DLL 嵌入式关系型数据库引擎（支持 `:memory:` 内存库及原子持久化文件库）：

- `sqlite.open(path: string): SqliteDb ! string`
- `db.exec(sql: SqlQuery | string): i64 ! string` — 执行 `CREATE TABLE` / `INSERT` / `UPDATE`（支持多列更新与 `col = col + 1` 自增）/ `DELETE`
- `db.query(sql: SqlQuery | string): string ! string` — 执行 `SELECT` 并返回 JSON 数组字符串
- `db.queryOne(sql: SqlQuery | string): string ! string` — 执行 `SELECT` 并返回首条 JSON 对象字符串
- `db.close(): void` — 关闭并确保刷盘

支持的 SQL 查询子句：`WHERE`（带括号 `AND` / `OR` / `LIKE` / 比较运算符）、多列 `ORDER BY ... ASC|DESC`、`LIMIT` / `OFFSET`、聚合函数 `COUNT(*)` / `SUM(col)` / `AVG(col)` / `MAX(col)`。强烈建议始终配合 `` sql`...` `` 模板传参以彻底防 SQL 注入。

---

## 9.9 `std:http` — 多线程 HTTP + WebSocket + HTTP/3

```zk
import { http } from "std"
```

### 服务端 `HttpServer`
- 创建：`http.server(http3: bool = false): HttpServer`
- 路由注册（支持 `:id` 动态路径参数、自动 CORS、最高 4 MB 动态请求体）：
  - `app.get(pattern, handler)` / `app.post(...)` / `app.put(...)` / `app.patch(...)` / `app.delete(...)` / `app.options(...)` / `app.route(...)`
- WebSocket（RFC 6455）：
  - `app.ws(pattern) { (msg) => reply }` — 注册自定义 WebSocket 消息处理器
  - `app.wsBroadcast(msg: string): i64` — 向所有在线 WebSocket 客户端实时广播消息，返回发送连接数
- 生命周期：
  - `app.listen(port: i64): void ! string` — 前台阻塞监听
  - `app.startBackground(port: i64): void ! string` — 后台线程监听（传入 `0` 自动分配空闲端口）
  - `app.port(): i64` — 获取实际绑定的端口号
  - `app.stop(): void ! string` — 优雅停止服务端

### 请求 `HttpRequest` 与响应 `HttpResponse`
- `req` 字段：`req.method`、`req.path`、`req.body`、`req.query`
- `req` 方法：`req.param(name)`、`req.header(name)`、`req.queryParam(name)`（自动 URL 百分号解码）、`req.cookie(name)`
- 构造响应：
  - `http.json(body, status: i64 = 200)`
  - `http.text(body: string, status: i64 = 200)`
  - `http.html(body: string, status: i64 = 200)`
  - `http.response(body: string, status: i64, contentType: string)`（用于 RSS XML / Sitemap / CSS / JS 等）
  - `http.redirect(url: string, status: i64 = 302)`
- 响应链式修饰：`resp.withHeader(k, v)`、`resp.withCookie(name, val)`

### 原生 HTTP 客户端与协议工具
- `http.get(url)` / `http.post(url, body)` / `http.put(url, body)` / `http.delete(url)` / `http.patch(url, body)`
- `http.request(method, url, body, auth: string = ""): HttpResponse ! string`（支持自定义 `Authorization` 头）
- `http.urlDecode(s)`、`http.htmlEscape(s)`
- `http.wsEchoTest(port, path, msg): string`（RFC 6455 握手与帧往返测试）
- `http.h3FrameEncode(payload): string`（RFC 9114 HTTP/3 DATA 帧编码）

---

## 9.10 `std:time`、`std:math`、`std:env`、`std:sync`、`std:js`、`std:test`

| 模块 | API | 说明 |
| :--- | :--- | :--- |
| `std:time` | `time.nowMs()`、`time.nowUs()`、`time.nowIso()`、`time.formatIso(ms)`、`time.sleepMs(ms)` | 毫秒/微秒时间戳、`YYYY-MM-DD HH:MM:SS` 格式化、休眠 |
| `std:math` | `math.sqrt(x)`、`math.sin(x)`、`math.cos(x)`、`math.pow(a, b)`、`math.floor(x)`、`math.ceil(x)` | 浮点数学库（`f64`） |
| `std:env` | `env.get(key): string?` | 读取环境变量 |
| `std:sync` | `sync.channel()`、`sync.mutex(init)` | 多线程同步原语 |
| `std:js` | `js.eval(code): string ! string`、`js.call(module, fn, args): string ! string` | JS / npm 桥接执行 |
| `std:test` | `test.assert(cond)`、`test.assertEq(a, b)` | 断言工具 |

---

[📚 文档目录](README.md) · [← 第 8 章：真多线程并发与无数据竞争](08-concurrency.md) · [下一章：C/JS 生态互操作与 WebAssembly →](10-interop-and-wasm.md)
