use crate::span::Span;

#[derive(Debug, Clone)]
pub struct Program {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub enum Item {
    Import(ImportDecl),
    ExternCFn(ExternCFnDecl),
    TypeAlias(TypeAliasDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    Function(FnDecl),
    Const(ConstItemDecl),
    ComptimeBlock(Block),
    Test(TestDecl),
}

#[derive(Debug, Clone)]
pub enum ImportKind {
    /// `import { http, sqlite } from "std"` or `import { foo } from "./mod"`
    Named {
        names: Vec<(String, Option<String>)>,
        source: String,
    },
    /// `import fs from "std:fs"` or `import * as math from "std:math"`
    Default {
        alias: String,
        source: String,
    },
    /// `import c "math.h"` or `import c "<stdio.h>"`
    CHeader {
        header: String,
        alias: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub kind: ImportKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ExternCFnDecl {
    pub name: String,
    pub c_name: String,
    pub params: Vec<Param>,
    pub ret_type: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypeAliasDecl {
    pub exported: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructField {
    pub name: String,
    pub ty: TypeExpr,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct StructDecl {
    pub exported: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub fields: Vec<StructField>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    /// Named or positional payload fields: e.g. `Member(level: i64)` or `Value(i64)`
    pub fields: Vec<(String, TypeExpr)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub exported: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub is_mut: bool,
    pub is_move: bool,
    pub ty: Option<TypeExpr>,
    pub default: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Attribute {
    pub name: String,
    pub args: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitMethodSig {
    pub is_pure: bool,
    pub name: String,
    pub params: Vec<Param>,
    pub ret_type: Option<TypeExpr>,
    pub default_body: Option<Block>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub exported: bool,
    pub name: String,
    pub methods: Vec<TraitMethodSig>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ImplDecl {
    pub trait_name: Option<String>,
    pub target_type: String,
    pub methods: Vec<FnDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnDecl {
    pub exported: bool,
    pub attrs: Vec<Attribute>,
    pub is_pure: bool,
    pub is_async: bool,
    pub is_comptime: bool,
    pub name: String,
    pub type_params: Vec<String>,
    /// Generic trait bounds: e.g. `T: Printable` -> `("T", ["Printable"])`
    pub type_bounds: Vec<(String, Vec<String>)>,
    pub params: Vec<Param>,
    pub ret_type: Option<TypeExpr>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstItemDecl {
    pub exported: bool,
    pub is_comptime: bool,
    pub is_mut: bool,
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TestDecl {
    pub name: String,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypeExpr {
    Named {
        name: String,
        args: Vec<TypeExpr>,
        span: Span,
    },
    /// Structural object shape: `{ id: i64, name: string }`
    Object {
        fields: Vec<(String, TypeExpr, bool)>, // (name, ty, optional)
        span: Span,
    },
    /// String or int literal type: `"vip"`, `200`
    LiteralStr(String, Span),
    LiteralInt(i64, Span),
    /// `T[]`
    Array(Box<TypeExpr>, Span),
    /// `Map<K, V>`
    Map(Box<TypeExpr>, Box<TypeExpr>, Span),
    /// `T?`
    Optional(Box<TypeExpr>, Span),
    /// `T ! E`
    Result(Box<TypeExpr>, Box<TypeExpr>, Span),
    /// `A | B | C`
    Union(Vec<TypeExpr>, Span),
    /// `A & B`
    Intersection(Vec<TypeExpr>, Span),
    /// `(A, B) => C`
    Fn {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
        span: Span,
    },
    /// `(A, B)` tuple type
    Tuple(Vec<TypeExpr>, Span),
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named { span, .. }
            | TypeExpr::Object { span, .. }
            | TypeExpr::LiteralStr(_, span)
            | TypeExpr::LiteralInt(_, span)
            | TypeExpr::Array(_, span)
            | TypeExpr::Map(_, _, span)
            | TypeExpr::Optional(_, span)
            | TypeExpr::Result(_, _, span)
            | TypeExpr::Union(_, span)
            | TypeExpr::Intersection(_, span)
            | TypeExpr::Fn { span, .. }
            | TypeExpr::Tuple(_, span) => *span,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum BindingPattern {
    Ident(String, Span),
    Object(Vec<(String, Option<String>)>, Span),
    Array(Vec<String>, Span),
    Tuple(Vec<String>, Span),
}

#[derive(Debug, Clone)]
pub enum AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    NullCoalesceAssign,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    VarDecl {
        is_mut: bool,
        is_comptime: bool,
        keyword_span: Span,
        pattern: BindingPattern,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
    Return(Option<Expr>, Span),
    Break(Span),
    Continue(Span),
    While {
        cond: Expr,
        body: Block,
        span: Span,
    },
    Loop {
        body: Block,
        span: Span,
    },
    ForIn {
        var: String,
        iter: Expr,
        body: Block,
        span: Span,
    },
    Defer {
        expr: Expr,
        span: Span,
    },
    ComptimeBlock(Block),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
    NullCoalesce, // ??
    Pipe,         // |>
    Compose,      // >>
    TryPipe,      // |?>
    ParPipe,      // ||>
    Range,        // ..
    RangeInc,     // ..=
}

#[derive(Debug, Clone)]
pub enum TemplateExprPart {
    Literal(String),
    Expr {
        expr: Expr,
        format_spec: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct CallArg {
    pub name: Option<String>,
    pub value: Expr,
    pub is_spread: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ObjectFieldInit {
    Field {
        name: String,
        value: Expr,
        span: Span,
    },
    Spread {
        expr: Expr,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct WithUpdateItem {
    pub path: Vec<String>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Wildcard(Span),
    Ident(String, Span),
    Int(i64, Span),
    Float(f64, Span),
    Bool(bool, Span),
    String(String, Span),
    Null(Span),
    Range {
        start: Option<i64>,
        end: Option<i64>,
        inclusive: bool,
        span: Span,
    },
    Or(Vec<Pattern>, Span),
    IsType(TypeExpr, Span),
    Variant {
        enum_name: Option<String>,
        variant: String,
        bindings: Vec<Pattern>,
        span: Span,
    },
    Struct {
        fields: Vec<(String, Pattern)>,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ArrayElem {
    Single(Expr),
    Spread(Expr),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
    Null,
    Template(Vec<TemplateExprPart>),
    TaggedTemplate {
        tag: String,
        parts: Vec<TemplateExprPart>,
    },
    Ident(String),
    Placeholder, // `_`

    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    IsType {
        expr: Box<Expr>,
        target: TypeExpr,
    },

    Call {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        args: Vec<CallArg>,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: String,
        type_args: Vec<TypeExpr>,
        args: Vec<CallArg>,
        optional: bool,
    },
    FieldAccess {
        object: Box<Expr>,
        field: String,
        optional: bool,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Slice {
        object: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        inclusive: bool,
    },

    Array(Vec<ArrayElem>),
    Tuple(Vec<Expr>),
    ListComp {
        elem: Box<Expr>,
        var: String,
        iter: Box<Expr>,
        cond: Option<Box<Expr>>,
    },
    Map(Vec<(Expr, Expr)>),
    Object {
        type_name: Option<String>,
        fields: Vec<ObjectFieldInit>,
    },
    WithUpdate {
        base: Box<Expr>,
        updates: Vec<WithUpdateItem>,
        in_place_reuse: bool,
    },

    Block(Block),
    If {
        cond: Box<Expr>,
        let_binding: Option<String>,
        then_branch: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Lambda {
        is_async: bool,
        params: Vec<Param>,
        body: Box<Expr>,
    },

    Try(Box<Expr>), // `expr?`
    Catch {
        expr: Box<Expr>,
        err_var: Option<String>,
        handler: Box<Expr>,
    },
    OrReturn {
        expr: Box<Expr>,
        return_expr: Box<Expr>,
    },
    Await(Box<Expr>),
    Spawn(Box<Expr>),
    Move(Box<Expr>),
    Comptime(Box<Expr>),
    AutoClone(Box<Expr>),
}
