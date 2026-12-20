[📚 文档目录](README.md) · [← 第 1 章：快速入门](01-getting-started.md) · **第 2 章：基础语法与高密度语法糖** · [下一章：函数式编程与组合 →](03-functional-and-composition.md)

---

# 第 2 章：基础语法与高密度语法糖

`zk` 的表层语法刻意贴近现代 TypeScript / JavaScript，让你几乎零门槛上手，同时内置大量高表现力语法糖，显著减少样板代码。

---

## 2.1 注释、语句与分号

- 单行注释：`// ...`
- 多行注释：`/* ... */`（未闭合会报 `E0104`）
- **分号可选**：换行通常即可结束语句，同一行写多条语句时可用 `;` 分隔。
- **表达式优先**：`if`、`match`、代码块 `{ ... }` 均可作为表达式返回值，最后一条不带 `;` 的表达式即为块的返回值（也支持显式 `return`）。

---

## 2.2 变量绑定：`const` 与 `let`

`zk` 遵循“默认不可变”原则：

```zk
const PI = 3.14159             // 不可变绑定，类型自动推导为 f64
const host: string = "0.0.0.0" // 显式类型标注
let count: i64 = 0             // 可变绑定
count += 1
```

尝试修改 `const` 绑定会在编译期触发 `E0402`。

### 基础原始类型

| 类型 | 说明 | 示例字面量 |
| :--- | :--- | :--- |
| `i64` | 64 位有符号整数（默认整数字面量类型，支持十进制、`0x` 十六进制、`0b` 二进制及 `_` 分隔） | `42`, `0xFF`, `0b1010`, `1_000_000` |
| `f64` | 64 位 IEEE-754 浮点数 | `3.14`, `1e-5` |
| `bool` | 布尔值 | `true`, `false` |
| `string` | UTF-8 字符串 | `"hello"`, `` `id=${id}` `` |
| `void` | 无返回值 / 单元值 | `()` |

> **强类型铁律**：`zk` 彻底禁止隐式类型转换（例如 `"a" + 1` 会报 `E0306`）。需要拼接字符串请使用模板字符串 `` `a${1}` `` 或 `toString(1)`。

---

## 2.3 字符串、模板插值与多行去缩进

### 普通字符串与模板字符串

```zk
const name = "Alice"
const score = 98.456

// 模板字符串支持任意表达式插值与格式化精度说明符
print(`用户: ${name}, 分数: ${score:.2}`) // 用户: Alice, 分数: 98.46
```

### 多行自动去缩进字符串 `"""..."""`

类似 Kotlin / Python `dedent`，编译器自动剥离公共前导缩进，写内嵌 SQL、YAML、HTML 模板非常清爽：

```zk
const yml = """
  server:
    host: 127.0.0.1
    port: 8080
"""
```

---

## 2.4 函数定义、箭头函数与调用语法糖

### 标准函数与单表达式简写 `=>`

```zk
pure fn add(a: i64, b: i64): i64 => a + b

fn greet(name: string = "zk", times: i64 = 1): string {
  `你好 ${name} x${times}`
}
```

### 命名参数与默认参数

调用时可按位置传参，也可使用 `参数名: 值` 跳过前面的默认参数：

```zk
greet()                          // "你好 zk x1"
greet(times: 3)                  // "你好 zk x3"
greet(name: "Rust+JS", times: 2) // "你好 Rust+JS x2"
```

### 匿名箭头函数与尾随闭包

当函数最后一个参数是回调闭包时，可以将其提取到括号外面写成**尾随闭包**（常用于 HTTP 路由、WebSocket 处理器与自定义 DSL）：

```zk
// 箭头函数
const double = (x: i64) => x * 2
const inc = x => x + 1

// 尾随闭包（等价于 app.get("/user/:id", (req) => { ... })）
app.get("/user/:id") { (req) =>
  const id = req.param("id")
  http.json(`{"id":"${id}"}`, status: 200)
}
```

### 可变与所有权参数修饰符

函数参数默认按**不可变借用**传入；若需修改调用方变量或接管所有权，使用显式修饰符：

```zk
fn increment(mut n: i64) { n += 1 }
fn consumeList(move items: i64[]): i64 => items.sum()
```

---

## 2.5 控制流与超级 `match`

### `if` / `else` 表达式

`if` 条件既支持无括号（Rust 风格）也支持带括号（JS 风格），且必须是 `bool`（否则报 `E0302`）：

```zk
const label = if score >= 60 { "及格" } else { "不及格" }
```

### 循环：`for`、`while`、`loop`

```zk
// 1. 区间循环（半开 0..10 与闭区间 1..=10）
for i in 0..5 {
  print(i) // 0, 1, 2, 3, 4
}
for i in 1..=3 {
  print(i) // 1, 2, 3
}

// 2. 遍历数组元素
for item in ["a", "b", "c"] {
  print(item)
}

// 3. while 循环
let n = 3
while n > 0 {
  n -= 1
}

// 4. loop 无限循环 + break / continue
let acc = 0
let k = 1
loop {
  acc += k
  k += 1
  if k > 10 { break }
}
```

### 超级 `match` 模式匹配

`match` 是表达式，且编译器会对枚举、字面量联合、`Option`、`Result` 做**穷尽性检查**（遗漏分支会报 `E0309`）：

```zk
fn classifyHttp(code: i64): string {
  match code {
    200 | 201 | 204 => "成功",
    300..=399 => "重定向",
    400..=499 => "客户端错误",
    500..=599 => "服务端错误",
    _ => "未知",
  }
}
```

`match` 支持的全部模式类型：

- 字面量（整数、浮点、字符串、布尔）
- 或模式（`200 | 201 | 204`）
- 区间模式（`1..=100`、`3..`）
- 枚举变体解构（`Role.Editor(lv)`、`Ok(v)`、`Err(e)`、`Some(x)`、`None`）
- 结构体字段模式（`{ name, age }`）
- 类型匹配（`is string`）
- 守卫条件（`Role.Editor(lv) if lv >= 5 => ...`）
- 通配符 `_` 与标识符绑定

---

## 2.6 数组、切片、列表推导与 Map

### 数组与负索引切片

```zk
const nums = [10, 20, 30, 40, 50]
const middle = nums[1..-1]   // [20, 30, 40]，负索引表示从末尾倒数
const head = nums[0..2]      // [10, 20]
print(nums.len)              // 5
```

### 列表推导（List Comprehension）

```zk
const nums = [1, 2, 3, 4, 5, 6]
const evensDoubled = [x * 2 for x in nums if x % 2 == 0] // [4, 8, 12]
```

### Map 字典字面量 `#{ ... }`

```zk
let cfg = #{ "host": "127.0.0.1", "port": "8080" }
cfg.set("env", "prod")
const host = cfg.get("host") ?? "localhost"
const exists = cfg.has("env")
```

### 元组（Tuple）

```zk
const pair = ("Alice", 25)
const (name, age) = pair
print(`${pair.0}: ${pair.1}`)
```

---

## 2.7 解构、对象简写与展开运算符

```zk
type Profile = { id: i64, name: string, score: f64 }

const base = Profile { id: 1, name: "Alice", score: 98.5 }

// 对象展开（构造修改后的新副本）
const upgraded = Profile { ...base, score: 99.5 }

// 对象解构
const { id, name } = upgraded

// 对象属性简写（变量名与字段名相同时可省略 `: 值`）
const summary = { id, name, active: true }

// 数组解构
const [first, second] = [10, 20, 30]
```

解构不存在的字段会在编译期直接报错（`E0304`）。

---

## 2.8 空安全语法糖

`zk` 没有裸空指针 `undefined`/`null` 崩盘问题，可空值必须显式标记为 `T?`（`Option<T>`）：

```zk
fn findNickname(ok: bool): string? {
  if ok { Some("极客") } else { null }
}

// 1. 空合并 `??` 与空合并赋值 `??=`
let label: string? = findNickname(false)
label ??= "默认昵称"
const text = findNickname(false) ?? "游客"

// 2. 条件解包 `if (const x = ...)`
if (const real = findNickname(true)) {
  print(`昵称: ${real}`) // real 已自动解包为 string
}

// 3. 可选链 `?.` 与方法糖
const len = maybeStr?.len ?? 0
const ok = findNickname(true).isSome()
const v = findNickname(false).unwrapOr("备选")
```

---

## 2.9 作用域资源清理 `defer`

类似 Go / Zig 的 `defer`，保证在离开当前函数作用域前自动执行清理逻辑（无论是正常返回还是 `?` 提前返回错误）：

```zk
fn work(): void ! string {
  const db = sqlite.open("app.db")?
  defer db.close()

  // 后续任意位置发生 `?` 错误返回，db.close() 仍会可靠执行
  db.exec(sql`CREATE TABLE IF NOT EXISTS kv (k TEXT, v TEXT)`)?
  Ok(())
}
```

---

[📚 文档目录](README.md) · [← 第 1 章：快速入门](01-getting-started.md) · [下一章：函数式编程与组合 →](03-functional-and-composition.md)
