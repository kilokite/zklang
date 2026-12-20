[📚 文档目录](README.md) · [← 第 6 章：简化版 Borrow Checker 与双模式内存](06-memory-and-borrowing.md) · **第 7 章：全链路编译期执行（`comptime`）与静态校验** · [下一章：真多线程并发与无数据竞争 →](08-concurrency.md)

---

# 第 7 章：全链路编译期执行（`comptime`）与静态校验

`zk` 不要求开发者学习另一套晦涩的宏元语言——直接用同一门 `zk` 语法，在编译期完成常量求值、前置静态断言、外部资源打包与 DSL 静态校验。

---

## 7.1 编译期常量与纯函数求值

所有声明为 `pure fn`（或 `comptime fn`）的函数都可以在 `comptime const` 或 `comptime { ... }` 中直接执行，求值结果在编译期直接烘焙为最终 C 常量或 WASM 常量，运行期**零计算开销**：

```zk
pure fn factorial(n: i64): i64 {
  if n <= 1 { return 1 }
  n * factorial(n - 1)
}

comptime const FACT_6 = factorial(6) // 编译期求值为字面量 720
```

> 若尝试在 `comptime` 中调用未声明为 `pure fn` / `comptime fn` 的函数，或使用了运行期才能确定的值，编译器会报 **`E0601`**。

---

## 7.2 编译期断言块 `comptime { ... }`

用于在不运行程序的情况下，在编译阶段直接校验不变量、算法边界或配置合法性：

```zk
comptime const MAX_WORKERS = 16

comptime {
  assert(FACT_6 == 720, "6! 必须等于 720")
  assert(MAX_WORKERS > 0 && MAX_WORKERS <= 64, "线程数超出合理范围")
}
```

若编译期断言不成立，编译立即中止并报 **`E0606`**。

---

## 7.3 静态资源打包：`embed()` 与 `embedJson()`

单文件可执行程序的一大痛点是“分发 `.exe` 时还得顺带拷一堆前端 HTML、CSS、JSON 配置”。`zk` 内置两个编译期资源嵌入原语：

| 原语 | 功能 | 编译期校验 |
| :--- | :--- | :--- |
| `embed("相对路径")` | 编译期读取 UTF-8 文件内容并直接焊死进二进制 | 文件不存在时报 `E0605` |
| `embedJson("相对路径")` | 读取文件并在编译期校验其 JSON 语法合法性 | 文件不存在报 `E0605`，JSON 语法错误报 `E0604` |

```zk
comptime const INDEX_HTML = embed("../web/index.html")
comptime const ADMIN_HTML = embed("../web/admin.html")
comptime const CONFIG_RAW = embedJson("./sample_config.json")
```

### 大体积资源自动字节数组打包

Windows MSVC 对单个 C 字符串字面量有 16 KB 上限。`zk` 的 C11 代码生成器会自动检测字符串长度：超过阈值的大体积 `embed(...)` 静态资源（例如完整的单页应用 HTML/CSS/JS）会自动发射为 `static const unsigned char[]` 字节数组，**彻底绕过 16 KB 限制**。

这也是旗舰示例 [`examples/zk_blog`](../examples/zk_blog) 能将前台 SPA 与后台 CMS 完整焊进单个零 DLL `zk_blog.exe` 的关键机制。

---

## 7.4 编译期标记模板（Tagged Templates）

`zk` 提供三种内置标记模板，在**编译期**即完成语法检查与安全转换：

### 1. `` sql`...` `` — 静态 SQL 校验 + 自动 `?` 参数化防注入

```zk
const evilName = "Alice' OR '1'='1"
db.exec(sql`INSERT INTO users (id, name, score) VALUES (1, ${evilName}, ${95})`)?
const row = db.queryOne(sql`SELECT id, name FROM users WHERE name = ${evilName}`)?
```

- 编译期检查 SQL 语句基本合法性（例如 `SELECT` 缺少 `FROM` 等会直接报 **`E0602`**）；
- 所有 `${expr}` 插值**绝不会做字符串拼接**，而是自动改写为 `?` 参数占位符与绑定参数数组，从语法层面杜绝 SQL 注入。

### 2. `` re`...` `` — 编译期正则校验

```zk
const dateRe = re`^\d{4}-\d{2}-\d{2}$`
assert(dateRe.isMatch("2026-12-20"))
```

正则表达式语法不合法（如括号未闭合）在编译期直接报 **`E0603`**，无需等到运行期才踩坑。

### 3. `` json`...` `` — 编译期 JSON 校验

```zk
const meta = json`{"lang":"zk","comptime":true}`
assertEq(meta.getStr("lang"), "zk")
```

字面量不是合法 JSON 时，编译期立即报 **`E0604`**；也可配合 `validateJson(str)` 在 `comptime` 块中校验动态拼接的编译期字符串。

---

## 7.5 编译期错误码速查

| 错误码 | 含义 |
| :--- | :--- |
| `E0601` | 表达式或非纯函数无法在编译期求值 |
| `E0602` | 编译期 `` sql`...` `` 语法校验失败 |
| `E0603` | 编译期 `` re`...` `` 正则校验失败 |
| `E0604` | 编译期 `` json`...` `` / `embedJson` / `validateJson` 校验失败 |
| `E0605` | `embed` / `embedJson` 找不到目标文件或读取失败 |
| `E0606` | `comptime { assert(...) }` 编译期断言失败 |

---

[📚 文档目录](README.md) · [← 第 6 章：简化版 Borrow Checker 与双模式内存](06-memory-and-borrowing.md) · [下一章：真多线程并发与无数据竞争 →](08-concurrency.md)
