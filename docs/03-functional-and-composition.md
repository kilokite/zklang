[📚 文档目录](README.md) · [← 第 2 章：基础语法与语法糖](02-basics-and-sugar.md) · **第 3 章：函数式编程与数据流组合** · [下一章：类型系统、泛型与 Trait →](04-types-generics-traits.md)

---

# 第 3 章：函数式编程与数据流组合

`zk` 的设计核心之一是把**函数式编程与组合**发扬光大：彻底抛弃深层继承的 OOP 类层次（没有 `class`、`extends`、`this` 绑定陷阱），转而以**纯函数 + 数据形状组合 + 四条管道 + 零开销循环融合 + 不可变原地复用**作为日常开发的主力范式。

---

## 3.1 纯函数 `pure fn`

使用 `pure fn` 声明一个**无外部副作用**的纯函数：

```zk
pure fn multiply(a: i64, b: i64): i64 => a * b
pure fn addTen(x: i64): i64 => x + 10
```

编译器会对 `pure fn` 强制静态校验：
1. 禁止调用 `fs`、`http`、`sqlite`、`js`、`io`、`time`、`env` 等 I/O 模块（违者报 `E0310`）；
2. 纯函数可以在 **`comptime`** 编译期直接求值（见 [第 7 章](07-comptime-and-macros.md)）；
3. 纯函数天然满足多线程并行管道 `||>` 的数据安全要求，并可提升 `zk audit` 工程健康度评分。

---

## 3.2 四条数据流管道

`zk` 内置四条一等公民管道运算符，分别对应**串行转换、函数合成、错误处理、多核并行**：

| 运算符 | 名称 | 脱糖/执行语义 | 典型场景 |
| :--- | :--- | :--- | :--- |
| `x \|> f(a)` | **数据管道** | 传入首位 `f(x, a)`；若含 `_` 占位符，则精准填入占位处 `x \|> f(a, _)` → `f(a, x)` | 消除多层嵌套调用，让数据从左到右自然流动 |
| `f >> g` | **函数合成** | 构造组合函数 `(x) => g(f(x))`，编译期脱糖静态内联 | 用小纯函数拼装可复用的业务流水线 |
| `x \|?> f` | **铁路错误管道** | `x` 为 `Ok(v)` 时执行 `f(v)`；为 `Err(e)` 时直接短路透传错误 | 连续可能失败的解析、校验、转换步骤 |
| `arr \|\|> f` | **多核并行管道** | 编译期防数据竞争校验后，分发到真 OS 线程池并行计算 | CPU 密集型批量映射处理 |

### 综合示例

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
  // 1. 占位符偏应用 `_` + 函数合成 `>>` + 数据管道 `|>`
  const triple = multiply(_, 3)
  const pipeline = triple >> addTen >> formatPrice
  const price = 10 |> pipeline            // "¥40"

  // 2. 数据管道精准插槽 `_`
  const val = 7 |> multiply(6, _) |> addTen // multiply(6, 7) + 10 = 52

  // 3. 铁路错误管道 `|?>` + `catch` 兜底
  const okVal = "250"
    |> parseInt
    |?> checkPositive
    |?> applyDiscount
    catch (err) => -1                     // 200

  const errVal = "-5"
    |> parseInt
    |?> checkPositive
    |?> applyDiscount
    catch (err) => -1                     // -1（在 checkPositive 处短路）
}
```

---

## 3.3 显式占位符偏应用 `_` 与 UFCS

### 占位符 `_` 脱糖规则

在调用参数或表达式中使用 `_`，编译器在 `Desugarer` 阶段将其确定性地展开为匿名箭头函数：

| 简写 | 规范脱糖结果 |
| :--- | :--- |
| `multiply(_, 3)` | `(__p0) => multiply(__p0, 3)` |
| `_.amount > 100` | `(__p0) => __p0.amount > 100` |
| `_.paid && _.amount > 100` | `(__p0) => __p0.paid && __p0.amount > 100` |
| `_ * 2` | `(__p0) => __p0 * 2` |

> 你可以随时执行 `zk check --desugar file.zk` 查看编译器展开后的规范 AST 源码，没有任何“黑魔法”。

### UFCS（统一函数调用语法）

若 `x.foo(a, b)` 中的 `foo` 既不是内置方法、也不是结构体字段或 `impl` 方法，编译器会自动解析为顶层函数调用 `foo(x, a, b)`。这使得扩展第三方或内置类型的行为完全不需要猴子补丁（Monkey Patching）。

---

## 3.4 集合组合子与零开销短路循环融合

数组类型 `T[]` 内置完整的函数式组合子：

| 分类 | 方法 | 说明 |
| :--- | :--- | :--- |
| 惰性/流式变换 | `.filter(pred)`、`.map(fn)`、`.take(n)`、`.skip(n)` | 过滤、映射、截断、跳过 |
| 融合终端（短路/聚合） | `.sum()`、`.collect()`、`.any(pred)`、`.all(pred)`、`.find(pred)`、`.count(pred)` | 与前序 `.filter`/`.map`/`.take` 自动融合 |
| 归约与展平 | `.reduce(init, fn)` / `.fold(init, fn)`、`.flatMap(fn)`、`.zip(other)` | 归约、展平映射、二元配对 |
| 查询与重排 | `.first()`、`.last()`、`.sort()`、`.unique()`、`.reverse()`、`.contains(x)`、`.join(sep)` | 首尾（返回 `T?`）、排序、去重、拼接 |

### 零开销短路循环融合（Loop Fusion）

在 JS/Python 中写 `nums.filter(...).map(...).any(...)` 会分配多份中间数组并遍历多次。在 `zk` 中，C 后端会识别链式组合子并将其**融合成单个栈上 C `for` 循环**：

```zk
const nums = [5, 1, 9, 2, 5, 3, 9, 4]

// 编译为单个 C for 循环，命中 >= 40 立即 break 短路，零中间数组分配！
const hasBigEven = nums.filter(_ % 2 == 0).map(_ * 10).any(_ >= 40)
const allPos     = nums.filter(_ > 0).all(_ < 100)
const firstOver5 = nums.map(_ * 2).find(_ > 10) ?? -1
const countHigh  = nums.map(_ * 2).count(_ >= 10)
```

---

## 3.5 不可变更新 `with` 与 FBIP 原地复用

函数式编程提倡不可变数据，但频繁拷贝大结构体既繁琐又影响性能。`zk` 提供**不可变更新语法 `with`**（支持深层路径静态类型检查）：

```zk
struct NetCfg { host: string = "127.0.0.1", port: i64 = 8080 }
struct AppCfg { name: string, net: NetCfg }

const app = AppCfg { name: "zk-web", net: NetCfg { port: 9000 } }

// 支持嵌套路径更新，编译期检查每个中间字段是否存在（错误报 E0304）
const prod = app with { net.host: "0.0.0.0", net.port: 443 }
```

### FBIP（Functional But In-Place）原地复用

在 `BorrowChecker` 分析阶段，如果编译器发现 `x with { ... }` 消费的是拥有唯一所有权且后续不再被读取的变量 `x`，后端会自动将其优化为**原地复用内存修改**（Functional But In-Place），让你享受纯不可变代码的清晰语义与原地修改的零拷贝性能。

---

[📚 文档目录](README.md) · [← 第 2 章：基础语法与语法糖](02-basics-and-sugar.md) · [下一章：类型系统、泛型与 Trait →](04-types-generics-traits.md)
