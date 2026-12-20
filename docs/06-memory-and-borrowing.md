[📚 文档目录](README.md) · [← 第 5 章：错误处理与空安全](05-errors-and-null-safety.md) · **第 6 章：简化版 Borrow Checker 与双模式内存策略** · [下一章：全链路编译期执行 (comptime) →](07-comptime-and-macros.md)

---

# 第 6 章：简化版 Borrow Checker 与双模式内存策略

许多开发者喜欢 Rust 的零 GC 性能与内存安全，却对满屏的 `'a` 生命周期标注和写原型时频繁与借用检查器“搏斗”感到心智疲劳。`zk` 的答案是：**简化版 Borrow Checker + 双模式内存策略**。

---

## 6.1 核心原则：零 `'a` 生命周期标注

在 `zk` 中，你**永远不需要手写任何 `'a` 生命周期标注**。所有权与借用规则压缩为三条直观约定：

1. **函数参数默认自动不可变借用**：`fn lenOf(xs: i64[])` 不会偷走调用方的 `xs`，调用后可继续使用。
2. **可变修改必须显式 `mut`**：修改绑定需要 `let`（而非 `const`），跨函数修改参数需要 `mut`。
3. **所有权转移（Move）只在显式语义处发生**：
   - 调用带 `move` 修饰符的参数（如 `fn consume(move xs: i64[])`）；
   - 跨线程闭包 `spawn { ... }` / `||>` 捕获外部自有值；
   - 不可变更新 `x with { ... }` 消费唯一所有权（触发 FBIP 原地复用）。

```mermaid
flowchart LR
  Owned["拥有所有权 (Owned)"] -->|"默认传参"| Borrow["不可变借用 (Shared Borrow)"]
  Borrow -->|"调用结束"| Owned
  Owned -->|"mut 传参"| MutBorrow["独占可变借用 (Mut Borrow)"]
  MutBorrow -->|"调用结束"| Owned
  Owned -->|"move 传参 / 跨线程捕获"| Moved["已转移 (Moved)"]
  Moved -->|"再次读取 (--dev)"| DevClone["自动插入 .clone() + W0401 提示"]
  Moved -->|"再次读取 (--release)"| RelErr["E0401 硬报错 + FixIt 补丁"]
```

---

## 6.2 四大编译期借用安全规则

| 错误码 | 触发场景 | 示例 |
| :--- | :--- | :--- |
| **`E0401`** | **转移后使用（Use-after-move）** | 变量传给 `move` 参数后在后续代码中再次读取（`--release` 报错） |
| **`E0402`** | **修改不可变绑定** | 对 `const` 声明的变量赋值、自增或传给 `mut` 参数 |
| **`E0403`** | **可变别名借用冲突** | 同一次调用中把同一变量同时作为两个 `mut` 参数传入，或同时混用可变借用与不可变借用 |
| **`E0404`** | **循环体内转移外部变量** | 在 `for`/`while`/`loop` 中把外层变量传给 `move` 参数（第二次迭代将失效） |

---

## 6.3 双模式内存策略：`--dev` vs `--release`

看一段经典代码（[examples/04_borrow_modes.zk](../examples/04_borrow_modes.zk)）：

```zk
fn consumeList(move items: i64[]): i64 {
  items.sum()
}

fn main() {
  const nums = [10, 20, 30]
  const total = consumeList(nums) // nums 转移给 consumeList，但下一行还要用！
  print(`总和=${total}, 原数组长度=${nums.len}`)
}
```

### 在 `--dev`（开发模式，默认）下

编译器分析到 `nums` 后续仍需使用，**不会打断你的思路**——它自动在 AST 中将调用改写为 `consumeList(nums.clone())`，程序直接通过编译并正确运行，同时输出清晰的中文黄色优化建议 **`W0401`**（循环内为 **`W0402`**），告诉你哪一行发生了隐式克隆。

```bash
zk run --dev examples/04_borrow_modes.zk
```

### 在 `--release`（发布模式）下

发布模式坚持**零静默开销**原则：拒绝隐式插入 `.clone()`，输出 **`E0401`** 中文报错并附带确定性 `FixIt` 补丁：

```bash
zk check --release examples/04_borrow_modes.zk
# 报错 [E0401]: 变量 `nums` 在转移后被再次使用
# 修复建议: 将传入处改为 `nums.clone()`，或调整 consumeList 去掉 `move` 改为借用。
```

### 使用 `zk fix` 一键自动修复

```bash
zk fix --release --dry-run examples/04_borrow_modes.zk  # 预览补丁
zk fix --release examples/04_borrow_modes.zk            # 自动写入 .clone()
```

---

## 6.4 结构体深拷贝（Deep Clone）

`zk` 对所有数组、字符串与嵌套结构体（包含 `struct` 内部嵌套的 `T[]` 数组字段）自动生成**深拷贝 `.clone()`** 实现，避免浅拷贝导致悬垂或共享可变污染：

```zk
let copyApp = prodApp.clone()
copyApp.tags.push("cloned")
assertEq(prodApp.tags.len, 2) // 原对象完全不受影响
assertEq(copyApp.tags.len, 3)
```

---

## 6.5 FBIP 原地复用优化

当你写不可变风格的状态更新：

```zk
const next = state with { count: state.count + 1 }
```

借用分析器会自动检查 `state` 在此后是否仍被使用：
- 若 `state` 后续**不再被读取**：触发 **FBIP（Functional But In-Place）**，C 后端直接原地复用 `state` 的内存，零额外拷贝；
- 若 `state` 后续**仍需保留旧版本**：自动执行值拷贝，确保旧值语义不可变。

---

[📚 文档目录](README.md) · [← 第 5 章：错误处理与空安全](05-errors-and-null-safety.md) · [下一章：全链路编译期执行 (comptime) →](07-comptime-and-macros.md)
