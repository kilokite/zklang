[📚 文档目录](README.md) · [← 第 4 章：类型系统、泛型与 Trait](04-types-generics-traits.md) · **第 5 章：错误处理与空安全哲学** · [下一章：简化版 Borrow Checker 与双模式内存 →](06-memory-and-borrowing.md)

---

# 第 5 章：错误处理与空安全哲学

`zk` 没有不可预测的隐式异常抛出（无 `throw/try-catch` 隐藏控制流），也没有裸空指针解引用。所有“可能缺失的值”和“可能失败的操作”都显式体现在类型系统中，同时配以足够顺手的语法糖，不让安全变成繁琐负担。

---

## 5.1 空安全：`Option<T>`（`T?`）

可空类型写作 `T?`，其合法值只有 `Some(v)` 或 `None`（也接受 JS 风格的 `null` 字面量）：

```zk
fn maybePositive(n: i64): i64? {
  if n > 0 { Some(n) } else { null }
}
```

### 全部空安全操作速查

| 语法 | 含义 | 示例 |
| :--- | :--- | :--- |
| `a ?? fallback` | 若为 `Some(v)` 返回 `v`，否则返回 `fallback` | `cfg.get("host") ?? "localhost"` |
| `a ??= default` | 仅当 `a` 为空时赋默认值 | `label ??= "默认昵称"` |
| `a?.field` / `a?.method()` | 可选链安全访问 | `user?.name ?? "匿名"` |
| `if (const x = expr) { ... }` | 条件解包，`x` 在块内为非空 `T` | `if (const nick = findNickname(true)) { ... }` |
| `.isSome()` / `.isNone()` | 布尔判定 | `assert(o1.isSome())` |
| `.unwrapOr(fallback)` | 方法链式安全解包 | `maybePositive(-1).unwrapOr(0)` |
| `match opt { Some(v) => ..., None => ... }` | 穷尽模式匹配 | 适合多分支复杂处理 |

---

## 5.2 显式结果类型：`Result`（`T ! E`）

可能失败的函数使用 `T ! E` 标注返回类型（成功返回 `Ok(v)`，失败返回 `Err(e)`）：

```zk
fn parsePort(raw: string): i64 ! string {
  const n = parseInt(raw)?
  if n <= 0 || n > 65535 {
    return Err(`非法端口号: ${n}`)
  }
  Ok(n)
}
```

### 错误处理五件套

#### 1. `?` 向上传播

要求当前函数也返回 `Result`（否则报 `E0307`）：

```zk
fn loadConfig(path: string): string ! string {
  const text = fs.read(path)?
  Ok(text.trim())
}
```

#### 2. `catch` 局部兜底（值或闭包）

```zk
// 直接给默认兜底值
const cfg = json.parse(raw) catch json`{}`

// 带错误参数的闭包兜底
const port = parsePort("abc") catch (err) => {
  eprintln(`解析失败，回退默认端口: ${err}`)
  8080
}
```

#### 3. `or return` 提前返回

当当前函数需要自定义错误或提前结束时非常趁手：

```zk
const user = loadUser(id) or return http.json(`{"error":"not found"}`, status: 404)
```

#### 4. 铁路错误管道 `|?>`

多个返回 `Result` 的步骤串联时无需反复写中间变量和 `?`：

```zk
const price = rawInput
  |> parseInt
  |?> checkPositive
  |?> applyDiscount
  catch (err) => -1
```

#### 5. 方法糖与 `match`

```zk
const r = parsePort("8080")
assert(r.isOk())
assertEq(r.unwrapOr(80), 8080)

const msg = match r {
  Ok(p) => `监听端口 ${p}`,
  Err(e) => `启动失败: ${e}`,
}
```

---

## 5.3 编译期未处理错误检查与 `--draft` 草稿模式

在默认 `--dev` 与 `--release` 模式下，如果调用了返回 `T ! E` 的函数却既没有用 `?`/`catch`/`or return`/`match` 处理、也没有绑定给变量，编译器会直接拦截并报错 **`E0308`**（未处理的错误结果）。

而在早期写一次性脚本或快速验证思路时，可以开启 **`--draft`** 模式：

```bash
zk run --draft prototype.zk
```

在 `--draft` 模式下，未处理的 `Result` 不会阻塞编译，编译器会自动注入带源码定位的快速兜底，待原型跑通后再切回 `--dev` 或 `--release` 补齐健壮的错误处理即可。

---

## 5.4 源码级 `.zk` 中文运行时调用栈

在原生 C11 后端运行程序时，如果发生 `panic(...)`、`assert(...)` 失败或契约（`requires`/`ensures`）违约，运行时不会抛出难以读懂的底层 C 地址或 `.c` 文件行号，而是自动打印**精准映射到原始 `.zk` 文件与函数名的中文调用栈**：

```text
[zk 运行时崩溃] 断言失败: discountPct >= 0 && discountPct <= 100
调用栈 (最近调用在前):
  #0 calcOrderTotal (examples/10_ai_contracts.zk:4)
  #1 main (examples/10_ai_contracts.zk:14)
```

---

[📚 文档目录](README.md) · [← 第 4 章：类型系统、泛型与 Trait](04-types-generics-traits.md) · [下一章：简化版 Borrow Checker 与双模式内存 →](06-memory-and-borrowing.md)
