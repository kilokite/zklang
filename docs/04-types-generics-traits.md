[📚 文档目录](README.md) · [← 第 3 章：函数式编程与组合](03-functional-and-composition.md) · **第 4 章：类型系统：结构化、联合类型、真泛型与 Trait** · [下一章：错误处理与空安全 →](05-errors-and-null-safety.md)

---

# 第 4 章：类型系统：结构化、联合类型、真泛型与 Trait

`zk` 的类型系统融合了 **TypeScript 的业务建模自由度** 与 **Rust 的编译期零开销单态化**：
- 写业务时可以用结构化形状、交叉类型 `A & B`、联合类型 `A | B` 与 `if (x is T)` 轻松建模；
- 写基础库和高性能抽象时可以用具名 `struct`、真泛型 `<T>`、ADT `enum` 与静态 `trait`/`impl` 约束；
- 无论哪一种，编译期全部静态单态化为紧凑 C 类型，**零运行时反射、零虚表开销**。

---

## 4.1 结构化类型与交叉组合 `A & B`

使用 `type` 定义结构化形状，并通过 `&` 扁平组合多个形状（彻底替代类继承）：

```zk
type Named  = { name: string }
type Aged   = { age: i64 }
type Member = Named & Aged & { tag: "vip" | "normal" }
```

### 结构化多态函数（零虚表编译期单态化）

任何包含所需字段的结构体（无论是具名 `struct`、`type` 还是匿名对象字面量）都可以直接传给结构化多态函数：

```zk
pure fn showName(x: { name: string }): string => `对象名=${x.name}`

const m = Member { name: "小林", age: 26, tag: "vip" }
const extra = { name: "匿名形状", score: 100 }

showName(m)     // 编译期按 Member 形状生成特化 C 函数
showName(extra) // 编译期按 { name, score } 形状生成特化 C 函数
```

每个调用点都会在编译期生成专属的原生 C 结构体函数版本，不存在任何动态字典查找或虚函数表跳转。

---

## 4.2 具名结构体 `struct`、默认值与必填校验

具名 `struct` 支持字段默认值与泛型参数：

```zk
struct NetCfg {
  host: string = "127.0.0.1",
  port: i64 = 8080,
}

// 省略带默认值的 `host`，编译器自动补齐 "127.0.0.1"
const cfg = NetCfg { port: 9000 }
```

若构造具名结构体时遗漏了**未提供默认值的必填字段**，编译器会立即报 **`E0312`** 并列出缺失字段名。

---

## 4.3 联合类型 `A | B` 与 `if (x is T)` 自动收窄

你可以用 `|` 自由组合任意基础类型、结构体形状与字符串字面量类型：

```zk
type ApiError = { error: string, code: i64 }
type ApiResp  = Member | ApiError | string
```

在底层 C11 中，联合类型会被编译为紧凑的 **Tagged Union**（带整数判别 tag 的 C `struct { int tag; union { ... }; }`）。

配合控制流中的 `if (x is T)`，类型检查器会自动完成**控制流类型收窄（Control-Flow Narrowing）**：

```zk
fn describeResp(r: ApiResp): string {
  if (r is string) {
    return `文本:${r}`                 // 此分支中 r 收窄为 string
  }
  if (r is ApiError) {
    return `错误(${r.code}):${r.error}` // 此分支中 r 收窄为 ApiError
  }
  // 排除 string 和 ApiError 后，r 自动收窄为 Member！
  const badge = match r.tag {
    "vip" => "VIP",
    "normal" => "普通",
  }
  `${badge}-${r.name}(${r.age})`
}
```

---

## 4.4 代数数据类型 `enum`（ADT）

`enum` 支持无载荷变体和带命名字段载荷的变体，搭配 `match` 穷尽检查非常安全：

```zk
enum Role {
  Admin,
  Editor(level: i64),
  Guest,
}

fn describeRole(role: Role): string {
  match role {
    Role.Admin => "超级管理员",
    Role.Editor(lv) if lv >= 5 => `高级编辑(Lv.${lv})`,
    Role.Editor(lv) => `普通编辑(Lv.${lv})`,
    Role.Guest => "访客",
  }
}
```

如果漏写了某个变体且没有 `_` 兜底，编译器报 `E0309`。

---

## 4.5 真泛型单态化（`fn<T>` / `struct<T>`）

`zk` 支持泛型函数与泛型结构体，编译期根据实参类型自动推导类型参数并单态化：

```zk
struct Box<T> {
  value: T,
  label: string,
}

pure fn identity<T>(x: T): T => x
pure fn swap<A, B>(a: A, b: B): (B, A) => (b, a)
pure fn firstOr<T>(xs: T[], fallback: T): T => xs.first() ?? fallback

fn main() {
  const n = identity(42)                    // 推导 T = i64
  const s = identity("zk-generics")         // 推导 T = string
  const (a, b) = swap(100, "hello")         // (string, i64)

  const intBox: Box<i64> = { value: 99, label: "score" }
  const strBox: Box<string> = { value: "ok", label: "status" }
}
```

---

## 4.6 Trait / Impl 静态能力系统

当你希望抽象“一组共享行为能力”而非数据结构时，使用 `trait` 与 `impl`：

- `trait Name { ... }`：定义必须实现的方法签名，以及可选的**默认实现方法**；
- `impl Trait for Type { ... }`：为目标类型实现某个 Trait（缺失必须方法会报 **`E0313`**）；
- `impl Type { ... }`：为类型添加固有方法（Inherent Methods）；
- `fn foo<T: Trait>(x: T)`：静态泛型 Trait 约束（调用方传入未实现该 Trait 的类型时报 **`E0314`**）。

```zk
trait Describable {
  pure fn describe(self): string
  pure fn tag(self): string => "ENTITY"   // 默认实现，可按需覆写
}

struct Dog { name: string, age: i64 }
struct Robot { serial: i64, model: string }

impl Describable for Dog {
  pure fn describe(self): string => `小狗 ${self.name} (${self.age}岁)`
}

impl Describable for Robot {
  pure fn describe(self): string => `机器人 ${self.model}#${self.serial}`
  pure fn tag(self): string => "BOT"      // 覆写默认方法
}

// 固有方法块
impl Dog {
  pure fn humanYears(self): i64 => self.age * 7
}

// 泛型 Trait 约束：编译期静态单态化，零虚表开销
pure fn makeCard<T: Describable>(item: T): string => `[${item.tag()}] ${item.describe()}`
```

---

[📚 文档目录](README.md) · [← 第 3 章：函数式编程与组合](03-functional-and-composition.md) · [下一章：错误处理与空安全 →](05-errors-and-null-safety.md)
