use crate::diagnostic::Diagnostic;
use crate::span::Span;
use crate::token::{TemplateSegment, Token, TokenKind};

pub struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    file_id: usize,
    pos: usize,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str, file_id: usize) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            file_id,
            pos: 0,
            diagnostics: Vec::new(),
        }
    }

    pub fn tokenize(mut self) -> (Vec<Token>, Vec<Diagnostic>) {
        let mut tokens = Vec::new();
        loop {
            let newline_before = self.skip_whitespace_and_comments();
            let start = self.pos;
            if self.is_eof() {
                tokens.push(Token::new(
                    TokenKind::Eof,
                    Span::new(self.file_id, start, start),
                    newline_before,
                ));
                break;
            }

            let b = self.peek();
            if b == b'"' {
                if self.starts_with(b"\"\"\"") {
                    let s = self.lex_multiline_string(start);
                    tokens.push(Token::new(
                        TokenKind::String(s),
                        Span::new(self.file_id, start, self.pos),
                        newline_before,
                    ));
                } else {
                    let s = self.lex_string(b'"', start);
                    tokens.push(Token::new(
                        TokenKind::String(s),
                        Span::new(self.file_id, start, self.pos),
                        newline_before,
                    ));
                }
                continue;
            }

            if b == b'\'' {
                let s = self.lex_string(b'\'', start);
                tokens.push(Token::new(
                    TokenKind::String(s),
                    Span::new(self.file_id, start, self.pos),
                    newline_before,
                ));
                continue;
            }

            if b == b'`' {
                let segs = self.lex_template(start);
                tokens.push(Token::new(
                    TokenKind::Template(segs),
                    Span::new(self.file_id, start, self.pos),
                    newline_before,
                ));
                continue;
            }

            if b.is_ascii_digit() {
                let kind = self.lex_number(start);
                tokens.push(Token::new(
                    kind,
                    Span::new(self.file_id, start, self.pos),
                    newline_before,
                ));
                continue;
            }

            if is_ident_start(self.peek_char()) {
                let ident = self.lex_ident();
                // Check for tagged template literal: sql`...`, re`...`, json`...`
                if !self.is_eof() && self.peek() == b'`' && !is_keyword(&ident) && ident != "_" {
                    let segs = self.lex_template(self.pos);
                    tokens.push(Token::new(
                        TokenKind::TaggedTemplate {
                            tag: ident,
                            segments: segs,
                        },
                        Span::new(self.file_id, start, self.pos),
                        newline_before,
                    ));
                } else {
                    let kind = keyword_or_ident(ident);
                    tokens.push(Token::new(
                        kind,
                        Span::new(self.file_id, start, self.pos),
                        newline_before,
                    ));
                }
                continue;
            }

            // Punctuation & multi-char operators
            let kind = self.lex_punct(start);
            if let Some(k) = kind {
                tokens.push(Token::new(
                    k,
                    Span::new(self.file_id, start, self.pos),
                    newline_before,
                ));
            }
        }
        (tokens, self.diagnostics)
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> u8 {
        if self.pos < self.bytes.len() {
            self.bytes[self.pos]
        } else {
            0
        }
    }

    fn peek_at(&self, offset: usize) -> u8 {
        if self.pos + offset < self.bytes.len() {
            self.bytes[self.pos + offset]
        } else {
            0
        }
    }

    fn peek_char(&self) -> char {
        self.src[self.pos..].chars().next().unwrap_or('\0')
    }

    fn starts_with(&self, pat: &[u8]) -> bool {
        self.bytes[self.pos..].starts_with(pat)
    }

    fn advance(&mut self) -> u8 {
        let b = self.peek();
        if self.pos < self.bytes.len() {
            self.pos += 1;
        }
        b
    }

    fn advance_char(&mut self) -> char {
        let ch = self.peek_char();
        self.pos += ch.len_utf8();
        ch
    }

    fn skip_whitespace_and_comments(&mut self) -> bool {
        let mut saw_newline = false;
        loop {
            while !self.is_eof() {
                match self.peek() {
                    b' ' | b'\t' | b'\r' => {
                        self.pos += 1;
                    }
                    b'\n' => {
                        saw_newline = true;
                        self.pos += 1;
                    }
                    _ => break,
                }
            }

            if self.starts_with(b"//") {
                self.pos += 2;
                while !self.is_eof() && self.peek() != b'\n' {
                    self.pos += 1;
                }
                continue;
            }

            if self.starts_with(b"/*") {
                let comment_start = self.pos;
                self.pos += 2;
                let mut depth = 1usize;
                while !self.is_eof() && depth > 0 {
                    if self.starts_with(b"/*") {
                        depth += 1;
                        self.pos += 2;
                    } else if self.starts_with(b"*/") {
                        depth -= 1;
                        self.pos += 2;
                    } else {
                        if self.peek() == b'\n' {
                            saw_newline = true;
                        }
                        self.pos += 1;
                    }
                }
                if depth > 0 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0104",
                            "多行注释未闭合",
                            Span::new(self.file_id, comment_start, self.pos),
                        )
                        .with_explanation("检测到 `/*` 开始的多行注释，但直到文件末尾都没有找到配对的 `*/`。")
                        .with_suggestion("在注释结尾补上 `*/`。"),
                    );
                }
                continue;
            }

            break;
        }
        saw_newline
    }

    fn lex_ident(&mut self) -> String {
        let start = self.pos;
        while !self.is_eof() && is_ident_continue(self.peek_char()) {
            self.advance_char();
        }
        self.src[start..self.pos].to_string()
    }

    fn lex_number(&mut self, start: usize) -> TokenKind {
        if self.starts_with(b"0x") || self.starts_with(b"0X") {
            self.pos += 2;
            let hex_start = self.pos;
            while !self.is_eof() && (self.peek().is_ascii_hexdigit() || self.peek() == b'_') {
                self.pos += 1;
            }
            let raw: String = self.src[hex_start..self.pos].chars().filter(|&c| c != '_').collect();
            match i64::from_str_radix(&raw, 16) {
                Ok(v) => return TokenKind::Int(v),
                Err(_) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0103",
                            "无效的十六进制整数字面量",
                            Span::new(self.file_id, start, self.pos),
                        )
                        .with_explanation("十六进制字面量 `0x...` 后必须紧跟合法的 0-9 / a-f 数字，且不能超过 64 位整数范围。"),
                    );
                    return TokenKind::Int(0);
                }
            }
        }
        if self.starts_with(b"0b") || self.starts_with(b"0B") {
            self.pos += 2;
            let bin_start = self.pos;
            while !self.is_eof() && matches!(self.peek(), b'0' | b'1' | b'_') {
                self.pos += 1;
            }
            let raw: String = self.src[bin_start..self.pos].chars().filter(|&c| c != '_').collect();
            match i64::from_str_radix(&raw, 2) {
                Ok(v) => return TokenKind::Int(v),
                Err(_) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0103",
                            "无效的二进制整数字面量",
                            Span::new(self.file_id, start, self.pos),
                        )
                        .with_explanation("二进制字面量 `0b...` 后必须紧跟 0 或 1。"),
                    );
                    return TokenKind::Int(0);
                }
            }
        }

        let mut is_float = false;
        while !self.is_eof() && (self.peek().is_ascii_digit() || self.peek() == b'_') {
            self.pos += 1;
        }
        if self.peek() == b'.' && self.peek_at(1).is_ascii_digit() {
            is_float = true;
            self.pos += 1;
            while !self.is_eof() && (self.peek().is_ascii_digit() || self.peek() == b'_') {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), b'e' | b'E') {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), b'+' | b'-') {
                self.pos += 1;
            }
            while !self.is_eof() && (self.peek().is_ascii_digit() || self.peek() == b'_') {
                self.pos += 1;
            }
        }

        let cleaned: String = self.src[start..self.pos].chars().filter(|&c| c != '_').collect();
        if is_float {
            match cleaned.parse::<f64>() {
                Ok(v) => TokenKind::Float(v),
                Err(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0103",
                        "无效的浮点数字面量",
                        Span::new(self.file_id, start, self.pos),
                    ));
                    TokenKind::Float(0.0)
                }
            }
        } else {
            match cleaned.parse::<i64>() {
                Ok(v) => TokenKind::Int(v),
                Err(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0103",
                        "整数字面量超出 64 位有符号范围",
                        Span::new(self.file_id, start, self.pos),
                    ));
                    TokenKind::Int(0)
                }
            }
        }
    }

    fn lex_string(&mut self, quote: u8, start: usize) -> String {
        self.pos += 1; // opening quote
        let mut out = String::new();
        let mut closed = false;
        while !self.is_eof() {
            let b = self.peek();
            if b == quote {
                self.pos += 1;
                closed = true;
                break;
            }
            if b == b'\n' {
                break;
            }
            if b == b'\\' {
                self.pos += 1;
                if self.is_eof() {
                    break;
                }
                let esc = self.advance_char();
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    '`' => out.push('`'),
                    '0' => out.push('\0'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(self.advance_char());
            }
        }
        if !closed {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0101",
                    "字符串字面量未闭合",
                    Span::new(self.file_id, start, self.pos),
                )
                .with_explanation("单行字符串必须以成对的引号结束，如需多行文本请使用三引号 `\"\"\"...\"\"\"` 或反引号 `` `...` ``。")
                .with_suggestion("在字符串末尾补上闭合引号。"),
            );
        }
        out
    }

    fn lex_multiline_string(&mut self, start: usize) -> String {
        self.pos += 3; // """
        if self.peek() == b'\r' {
            self.pos += 1;
        }
        if self.peek() == b'\n' {
            self.pos += 1;
        }
        let body_start = self.pos;
        let mut closed = false;
        while !self.is_eof() {
            if self.starts_with(b"\"\"\"") {
                closed = true;
                break;
            }
            self.advance_char();
        }
        let raw = &self.src[body_start..self.pos];
        if closed {
            self.pos += 3;
        } else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0101",
                    "多行字符串 `\"\"\"` 未闭合",
                    Span::new(self.file_id, start, self.pos),
                )
                .with_suggestion("在多行字符串末尾补上 `\"\"\"`。"),
            );
        }
        dedent_multiline(raw)
    }

    fn lex_template(&mut self, start: usize) -> Vec<TemplateSegment> {
        self.pos += 1; // opening `
        let mut segments = Vec::new();
        let mut literal = String::new();
        let mut closed = false;

        while !self.is_eof() {
            let b = self.peek();
            if b == b'`' {
                self.pos += 1;
                closed = true;
                break;
            }
            if b == b'\\' {
                self.pos += 1;
                if self.is_eof() {
                    break;
                }
                match self.advance_char() {
                    'n' => literal.push('\n'),
                    'r' => literal.push('\r'),
                    't' => literal.push('\t'),
                    '`' => literal.push('`'),
                    '$' => literal.push('$'),
                    '\\' => literal.push('\\'),
                    other => {
                        literal.push('\\');
                        literal.push(other);
                    }
                }
                continue;
            }
            if b == b'$' && self.peek_at(1) == b'{' {
                if !literal.is_empty() {
                    segments.push(TemplateSegment::Literal(std::mem::take(&mut literal)));
                }
                self.pos += 2; // skip ${
                let expr_start = self.pos;
                let mut depth = 1usize;
                let mut in_str: Option<u8> = None;
                let mut fmt_colon: Option<usize> = None;

                while !self.is_eof() && depth > 0 {
                    let cb = self.peek();
                    if let Some(q) = in_str {
                        if cb == b'\\' {
                            self.pos += 2.min(self.bytes.len() - self.pos);
                            continue;
                        }
                        if cb == q {
                            in_str = None;
                        }
                        self.pos += 1;
                        continue;
                    }
                    match cb {
                        b'"' | b'\'' | b'`' => {
                            in_str = Some(cb);
                            self.pos += 1;
                        }
                        b'{' => {
                            depth += 1;
                            self.pos += 1;
                        }
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            self.pos += 1;
                        }
                        b':' if depth == 1 && self.peek_at(1) == b'.' => {
                            fmt_colon = Some(self.pos);
                            self.pos += 1;
                        }
                        _ => {
                            self.pos += 1;
                        }
                    }
                }
                let expr_end = self.pos;
                if !self.is_eof() && self.peek() == b'}' {
                    self.pos += 1;
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0101",
                            "模板字符串插值 `${...}` 缺少闭合花括号 `}`",
                            Span::new(self.file_id, expr_start, self.pos),
                        ),
                    );
                }

                let (expr_src, fmt_spec) = if let Some(cpos) = fmt_colon {
                    (
                        self.src[expr_start..cpos].trim().to_string(),
                        Some(self.src[cpos + 1..expr_end].trim().to_string()),
                    )
                } else {
                    (self.src[expr_start..expr_end].trim().to_string(), None)
                };

                segments.push(TemplateSegment::Expr {
                    source: expr_src,
                    format_spec: fmt_spec,
                    span: Span::new(self.file_id, expr_start, expr_end),
                });
                continue;
            }
            literal.push(self.advance_char());
        }

        if !literal.is_empty() || segments.is_empty() {
            segments.push(TemplateSegment::Literal(literal));
        }
        if !closed {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0101",
                    "模板字符串反引号 `` ` `` 未闭合",
                    Span::new(self.file_id, start, self.pos),
                )
                .with_suggestion("在模板字符串结尾补上反引号 `` ` ``。"),
            );
        }
        segments
    }

    fn lex_punct(&mut self, start: usize) -> Option<TokenKind> {
        // 3-char operators first
        if self.starts_with(b"|?>") {
            self.pos += 3;
            return Some(TokenKind::TryPipe);
        }
        if self.starts_with(b"||>") {
            self.pos += 3;
            return Some(TokenKind::ParPipe);
        }
        if self.starts_with(b"??=") {
            self.pos += 3;
            return Some(TokenKind::QuestionQEq);
        }
        if self.starts_with(b"...") {
            self.pos += 3;
            return Some(TokenKind::DotDotDot);
        }
        if self.starts_with(b"..=") {
            self.pos += 3;
            return Some(TokenKind::DotDotEq);
        }

        // 2-char operators
        if self.starts_with(b"|>") {
            self.pos += 2;
            return Some(TokenKind::Pipe);
        }
        if self.starts_with(b">>") {
            self.pos += 2;
            return Some(TokenKind::Compose);
        }
        if self.starts_with(b"#{") {
            self.pos += 2;
            return Some(TokenKind::HashBrace);
        }
        if self.starts_with(b"=>") {
            self.pos += 2;
            return Some(TokenKind::Arrow);
        }
        if self.starts_with(b"->") {
            self.pos += 2;
            return Some(TokenKind::ThinArrow);
        }
        if self.starts_with(b"?.") {
            self.pos += 2;
            return Some(TokenKind::QuestionDot);
        }
        if self.starts_with(b"??") {
            self.pos += 2;
            return Some(TokenKind::QuestionQ);
        }
        if self.starts_with(b"..") {
            self.pos += 2;
            return Some(TokenKind::DotDot);
        }
        if self.starts_with(b"==") {
            self.pos += 2;
            return Some(TokenKind::EqEq);
        }
        if self.starts_with(b"!=") {
            self.pos += 2;
            return Some(TokenKind::BangEq);
        }
        if self.starts_with(b"<=") {
            self.pos += 2;
            return Some(TokenKind::LtEq);
        }
        if self.starts_with(b">=") {
            self.pos += 2;
            return Some(TokenKind::GtEq);
        }
        if self.starts_with(b"&&") {
            self.pos += 2;
            return Some(TokenKind::AmpAmp);
        }
        if self.starts_with(b"||") {
            self.pos += 2;
            return Some(TokenKind::BarBar);
        }
        if self.starts_with(b"+=") {
            self.pos += 2;
            return Some(TokenKind::PlusEq);
        }
        if self.starts_with(b"-=") {
            self.pos += 2;
            return Some(TokenKind::MinusEq);
        }
        if self.starts_with(b"*=") {
            self.pos += 2;
            return Some(TokenKind::StarEq);
        }
        if self.starts_with(b"/=") {
            self.pos += 2;
            return Some(TokenKind::SlashEq);
        }

        // Single-char tokens
        let b = self.advance();
        let kind = match b {
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b',' => TokenKind::Comma,
            b':' => TokenKind::Colon,
            b';' => TokenKind::Semicolon,
            b'.' => TokenKind::Dot,
            b'@' => TokenKind::At,
            b'?' => TokenKind::Question,
            b'!' => TokenKind::Bang,
            b'=' => TokenKind::Eq,
            b'<' => TokenKind::Lt,
            b'>' => TokenKind::Gt,
            b'+' => TokenKind::Plus,
            b'-' => TokenKind::Minus,
            b'*' => TokenKind::Star,
            b'/' => TokenKind::Slash,
            b'%' => TokenKind::Percent,
            b'&' => TokenKind::Amp,
            b'|' => TokenKind::Bar,
            _ => {
                // Rewind byte and consume full UTF-8 char for accurate error reporting
                self.pos = start;
                let bad = self.advance_char();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0102",
                        format!("无法识别的字符 `{}`", bad),
                        Span::new(self.file_id, start, self.pos),
                    )
                    .with_explanation("zk 源码中出现了非法标点或控制字符（例如全角符号）。")
                    .with_suggestion("请检查是否误输入了中文全角标点，将其替换为英文半角符号。"),
                );
                return None;
            }
        };
        Some(kind)
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn is_keyword(s: &str) -> bool {
    matches!(
        s,
        "const"
            | "let"
            | "fn"
            | "pure"
            | "async"
            | "await"
            | "comptime"
            | "type"
            | "struct"
            | "enum"
            | "trait"
            | "impl"
            | "if"
            | "else"
            | "match"
            | "for"
            | "in"
            | "while"
            | "loop"
            | "break"
            | "continue"
            | "return"
            | "import"
            | "export"
            | "from"
            | "as"
            | "is"
            | "with"
            | "catch"
            | "or"
            | "defer"
            | "spawn"
            | "move"
            | "mut"
            | "true"
            | "false"
            | "null"
            | "requires"
            | "ensures"
            | "test"
            | "extern"
    )
}

fn keyword_or_ident(s: String) -> TokenKind {
    match s.as_str() {
        "_" => TokenKind::Underscore,
        "const" => TokenKind::Const,
        "let" => TokenKind::Let,
        "fn" => TokenKind::Fn,
        "pure" => TokenKind::Pure,
        "async" => TokenKind::Async,
        "await" => TokenKind::Await,
        "comptime" => TokenKind::Comptime,
        "type" => TokenKind::Type,
        "struct" => TokenKind::Struct,
        "enum" => TokenKind::Enum,
        "trait" => TokenKind::Trait,
        "impl" => TokenKind::Impl,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "match" => TokenKind::Match,
        "for" => TokenKind::For,
        "in" => TokenKind::In,
        "while" => TokenKind::While,
        "loop" => TokenKind::Loop,
        "break" => TokenKind::Break,
        "continue" => TokenKind::Continue,
        "return" => TokenKind::Return,
        "import" => TokenKind::Import,
        "export" => TokenKind::Export,
        "from" => TokenKind::From,
        "as" => TokenKind::As,
        "is" => TokenKind::Is,
        "with" => TokenKind::With,
        "catch" => TokenKind::Catch,
        "or" => TokenKind::Or,
        "defer" => TokenKind::Defer,
        "spawn" => TokenKind::Spawn,
        "move" => TokenKind::Move,
        "mut" => TokenKind::Mut,
        "true" => TokenKind::True,
        "false" => TokenKind::False,
        "null" => TokenKind::Null,
        "requires" => TokenKind::Requires,
        "ensures" => TokenKind::Ensures,
        "test" => TokenKind::Test,
        "extern" => TokenKind::Extern,
        _ => TokenKind::Ident(s),
    }
}

fn dedent_multiline(raw: &str) -> String {
    let lines: Vec<&str> = raw.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let min_indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches(&[' ', '\t'][..]).len())
        .min()
        .unwrap_or(0);
    let mut trimmed: Vec<&str> = lines
        .into_iter()
        .map(|l| {
            if l.len() >= min_indent {
                &l[min_indent..]
            } else {
                l.trim_start()
            }
        })
        .collect();
    if trimmed.last().map(|l| l.is_empty()).unwrap_or(false) {
        trimmed.pop();
    }
    trimmed.join("\n")
}
