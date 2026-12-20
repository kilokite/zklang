use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub enum TemplateSegment {
    Literal(String),
    Expr {
        source: String,
        format_spec: Option<String>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Literals & Identifiers
    Ident(String),
    Int(i64),
    Float(f64),
    String(String),
    Template(Vec<TemplateSegment>),
    TaggedTemplate {
        tag: String,
        segments: Vec<TemplateSegment>,
    },

    // Keywords
    Const,
    Let,
    Fn,
    Pure,
    Async,
    Await,
    Comptime,
    Type,
    Struct,
    Enum,
    Trait,
    Impl,
    If,
    Else,
    Match,
    For,
    In,
    While,
    Loop,
    Break,
    Continue,
    Return,
    Import,
    Export,
    From,
    As,
    Is,
    With,
    Catch,
    Or,
    Defer,
    Spawn,
    Move,
    Mut,
    True,
    False,
    Null,
    Requires,
    Ensures,
    Test,
    Extern,

    // Pipelines & functional composition
    Pipe,      // |>
    Compose,   // >>
    TryPipe,   // |?>
    ParPipe,   // ||>

    // Punctuation & Operators
    LParen,      // (
    RParen,      // )
    LBrace,      // {
    RBrace,      // }
    LBracket,    // [
    RBracket,    // ]
    HashBrace,   // #{
    Comma,       // ,
    Colon,       // :
    Semicolon,   // ;
    Dot,         // .
    DotDot,      // ..
    DotDotEq,    // ..=
    DotDotDot,   // ...
    At,          // @
    Underscore,  // _

    Arrow,       // =>
    ThinArrow,   // ->
    Question,    // ?
    QuestionDot, // ?.
    QuestionQ,   // ??
    QuestionQEq, // ??=
    Bang,        // !

    Eq,          // =
    EqEq,        // ==
    BangEq,      // !=
    Lt,          // <
    LtEq,        // <=
    Gt,          // >
    GtEq,        // >=

    Plus,        // +
    Minus,       // -
    Star,        // *
    Slash,       // /
    Percent,     // %
    PlusEq,      // +=
    MinusEq,     // -=
    StarEq,      // *=
    SlashEq,     // /=

    Amp,         // &
    AmpAmp,      // &&
    Bar,         // |
    BarBar,      // ||

    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub newline_before: bool,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span, newline_before: bool) -> Self {
        Self {
            kind,
            span,
            newline_before,
        }
    }
}
