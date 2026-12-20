use crate::ast::*;
use crate::diagnostic::Diagnostic;
use crate::lexer::Lexer;
use crate::span::Span;
use crate::token::{TemplateSegment, Token, TokenKind};

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    file_id: usize,
    pub diagnostics: Vec<Diagnostic>,
    /// Disallow `{ ... }` as trailing closure or struct literal inside `if/while/for/match` condition headers.
    no_brace_expr: bool,
    /// Disallow `(A, B) => C` arrow function types directly as a `fn` return type so `: (B, A) => body` is unambiguous.
    no_arrow_fn_type: bool,
}

impl Parser {
    pub fn new(tokens: Vec<Token>, file_id: usize) -> Self {
        Self {
            tokens,
            pos: 0,
            file_id,
            diagnostics: Vec::new(),
            no_brace_expr: false,
            no_arrow_fn_type: false,
        }
    }

    pub fn parse_source(src: &str, file_id: usize) -> (Program, Vec<Diagnostic>) {
        let (tokens, mut diags) = Lexer::new(src, file_id).tokenize();
        let mut parser = Parser::new(tokens, file_id);
        let prog = parser.parse_program();
        diags.extend(parser.diagnostics);
        (prog, diags)
    }

    pub fn parse_expr_snippet(src: &str, file_id: usize) -> (Option<Expr>, Vec<Diagnostic>) {
        let (tokens, mut diags) = Lexer::new(src, file_id).tokenize();
        let mut parser = Parser::new(tokens, file_id);
        let expr = parser.parse_expr();
        diags.extend(parser.diagnostics);
        (expr, diags)
    }

    pub fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        while !self.is_eof() {
            self.skip_semicolons();
            if self.is_eof() {
                break;
            }
            if let Some(item) = self.parse_item() {
                items.push(item);
            } else {
                // Synchronize on next top-level keyword
                self.advance();
            }
        }
        Program { items }
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn is_eof(&self) -> bool {
        matches!(self.kind(), TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn check(&self, expected: &TokenKind) -> bool {
        std::mem::discriminant(self.kind()) == std::mem::discriminant(expected)
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if self.check(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> Option<Token> {
        if self.check(expected) {
            Some(self.advance())
        } else {
            let sp = self.peek().span;
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!("语法错误：此处应为 `{}`", label),
                    sp,
                )
                .with_primary_label(format!("预期 `{}`", label))
                .with_explanation(format!(
                    "解析器在当前位置期望看到 `{}`，但遇到了其他词法单元。",
                    label
                )),
            );
            None
        }
    }

    fn expect_ident(&mut self, ctx: &str) -> Option<(String, Span)> {
        match self.kind().clone() {
            TokenKind::Ident(s) => {
                let sp = self.advance().span;
                Some((s, sp))
            }
            // Allow some contextual keywords as field/method names where appropriate
            _ => {
                let sp = self.peek().span;
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0202",
                        format!("语法错误：{} 处应为合法标识符", ctx),
                        sp,
                    )
                    .with_primary_label("需要标识符名称"),
                );
                None
            }
        }
    }

    fn expect_field_name(&mut self) -> Option<(String, Span)> {
        let sp = self.peek().span;
        let name = match self.kind().clone() {
            TokenKind::Ident(s) => s,
            TokenKind::Type => "type".into(),
            TokenKind::From => "from".into(),
            TokenKind::In => "in".into(),
            TokenKind::Is => "is".into(),
            TokenKind::As => "as".into(),
            TokenKind::Or => "or".into(),
            TokenKind::With => "with".into(),
            TokenKind::Catch => "catch".into(),
            TokenKind::Test => "test".into(),
            TokenKind::Pure => "pure".into(),
            TokenKind::Async => "async".into(),
            TokenKind::Match => "match".into(),
            TokenKind::Requires => "requires".into(),
            TokenKind::Ensures => "ensures".into(),
            TokenKind::Move => "move".into(),
            TokenKind::Mut => "mut".into(),
            TokenKind::String(s) => s,
            _ => {
                self.diagnostics.push(
                    Diagnostic::error("E0202", "语法错误：此处应为字段名或方法名", sp),
                );
                return None;
            }
        };
        self.advance();
        Some((name, sp))
    }

    fn skip_semicolons(&mut self) {
        while matches!(self.kind(), TokenKind::Semicolon) {
            self.advance();
        }
    }

    fn parse_item(&mut self) -> Option<Item> {
        let attrs = self.parse_attributes();
        let exported = self.eat(&TokenKind::Export);

        match self.kind() {
            TokenKind::Import => self.parse_import().map(Item::Import),
            TokenKind::Extern => self.parse_extern_c_fn().map(Item::ExternCFn),
            TokenKind::Type => self.parse_type_alias(exported).map(Item::TypeAlias),
            TokenKind::Struct => self.parse_struct_decl(exported).map(Item::Struct),
            TokenKind::Enum => self.parse_enum_decl(exported).map(Item::Enum),
            TokenKind::Trait => self.parse_trait_decl(exported).map(Item::Trait),
            TokenKind::Impl => self.parse_impl_decl().map(Item::Impl),
            TokenKind::Test => self.parse_test_decl().map(Item::Test),
            TokenKind::Comptime => {
                if matches!(self.peek_at(1).kind, TokenKind::LBrace) {
                    self.advance();
                    let blk = self.parse_block()?;
                    Some(Item::ComptimeBlock(blk))
                } else if matches!(self.peek_at(1).kind, TokenKind::Const | TokenKind::Let) {
                    self.advance();
                    self.parse_const_item(exported, true).map(Item::Const)
                } else {
                    self.parse_fn_decl(exported, attrs).map(Item::Function)
                }
            }
            TokenKind::Pure | TokenKind::Async | TokenKind::Fn => {
                self.parse_fn_decl(exported, attrs).map(Item::Function)
            }
            TokenKind::Const | TokenKind::Let => {
                self.parse_const_item(exported, false).map(Item::Const)
            }
            _ => {
                let sp = self.peek().span;
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0203",
                        "顶层出现无法识别的声明",
                        sp,
                    )
                    .with_explanation("顶层仅允许 `import`、`type`、`struct`、`enum`、`fn`/`pure fn`/`async fn`、`const`/`let`、`comptime`、`extern` 或 `test` 声明。")
                    .with_suggestion("如果是可执行逻辑，请放入 `fn main() { ... }` 中。"),
                );
                None
            }
        }
    }

    fn parse_attributes(&mut self) -> Vec<Attribute> {
        let mut attrs = Vec::new();
        while matches!(self.kind(), TokenKind::At) {
            let start = self.advance().span;
            let Some((name, nspan)) = self.expect_field_name() else {
                break;
            };
            let mut end = nspan;
            let mut args = Vec::new();
            if self.eat(&TokenKind::LParen) {
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                    match self.kind().clone() {
                        TokenKind::String(s) => {
                            self.advance();
                            args.push(s);
                        }
                        TokenKind::Ident(s) => {
                            self.advance();
                            args.push(s);
                        }
                        TokenKind::Int(n) => {
                            self.advance();
                            args.push(n.to_string());
                        }
                        _ => {
                            self.advance();
                        }
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                if let Some(rp) = self.expect(&TokenKind::RParen, ")") {
                    end = rp.span;
                }
            }
            attrs.push(Attribute {
                name,
                args,
                span: start.merge(end),
            });
        }
        attrs
    }

    fn parse_import(&mut self) -> Option<ImportDecl> {
        let start = self.advance().span; // import
        // import c "header.h" [as alias]
        if let TokenKind::Ident(s) = self.kind() {
            if s == "c" && matches!(self.peek_at(1).kind, TokenKind::String(_)) {
                self.advance();
                let (header, hspan) = match self.advance() {
                    Token {
                        kind: TokenKind::String(h),
                        span,
                        ..
                    } => (h, span),
                    _ => unreachable!(),
                };
                let mut end = hspan;
                let alias = if self.eat(&TokenKind::As) {
                    let (a, asp) = self.expect_ident("C 头文件别名")?;
                    end = asp;
                    Some(a)
                } else {
                    None
                };
                self.skip_semicolons();
                return Some(ImportDecl {
                    kind: ImportKind::CHeader { header, alias },
                    span: start.merge(end),
                });
            }
        }

        // import { a, b as c } from "source"
        if self.eat(&TokenKind::LBrace) {
            let mut names = Vec::new();
            while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
                let (nm, _) = self.expect_field_name()?;
                let alias = if self.eat(&TokenKind::As) {
                    Some(self.expect_ident("导入别名")?.0)
                } else {
                    None
                };
                names.push((nm, alias));
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBrace, "}")?;
            self.expect(&TokenKind::From, "from")?;
            let (source, sspan) = match self.kind().clone() {
                TokenKind::String(s) => (s, self.advance().span),
                _ => {
                    self.diagnostics.push(Diagnostic::error(
                        "E0204",
                        "import from 后必须提供字符串模块路径",
                        self.peek().span,
                    ));
                    return None;
                }
            };
            self.skip_semicolons();
            return Some(ImportDecl {
                kind: ImportKind::Named { names, source },
                span: start.merge(sspan),
            });
        }

        // import * as foo from "source"
        if self.eat(&TokenKind::Star) {
            self.expect(&TokenKind::As, "as")?;
            let (alias, _) = self.expect_ident("命名空间别名")?;
            self.expect(&TokenKind::From, "from")?;
            let (source, sspan) = match self.kind().clone() {
                TokenKind::String(s) => (s, self.advance().span),
                _ => return None,
            };
            self.skip_semicolons();
            return Some(ImportDecl {
                kind: ImportKind::Default { alias, source },
                span: start.merge(sspan),
            });
        }

        // import fs from "std:fs"
        let (alias, _) = self.expect_ident("导入模块名")?;
        self.expect(&TokenKind::From, "from")?;
        let (source, sspan) = match self.kind().clone() {
            TokenKind::String(s) => (s, self.advance().span),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E0204",
                    "import from 后必须提供字符串模块路径",
                    self.peek().span,
                ));
                return None;
            }
        };
        self.skip_semicolons();
        Some(ImportDecl {
            kind: ImportKind::Default { alias, source },
            span: start.merge(sspan),
        })
    }

    fn parse_extern_c_fn(&mut self) -> Option<ExternCFnDecl> {
        let start = self.advance().span; // extern
        // optional "c" or "C"
        match self.kind().clone() {
            TokenKind::Ident(s) if s.eq_ignore_ascii_case("c") => {
                self.advance();
            }
            TokenKind::String(s) if s.eq_ignore_ascii_case("c") => {
                self.advance();
            }
            _ => {}
        }
        self.expect(&TokenKind::Fn, "fn")?;
        let (name, _) = self.expect_ident("extern 函数名")?;
        let c_name = if self.eat(&TokenKind::As) {
            match self.kind().clone() {
                TokenKind::String(s) => {
                    self.advance();
                    s
                }
                TokenKind::Ident(s) => {
                    self.advance();
                    s
                }
                _ => name.clone(),
            }
        } else {
            name.clone()
        };
        let params = self.parse_param_list()?;
        let ret_type = if self.eat(&TokenKind::Colon) || self.eat(&TokenKind::ThinArrow) {
            let prev = self.no_arrow_fn_type;
            self.no_arrow_fn_type = true;
            let rt = self.parse_type()?;
            self.no_arrow_fn_type = prev;
            Some(rt)
        } else {
            None
        };
        let end = self.peek().span;
        self.skip_semicolons();
        Some(ExternCFnDecl {
            name,
            c_name,
            params,
            ret_type,
            span: start.merge(end),
        })
    }

    fn parse_type_params_with_bounds(&mut self) -> (Vec<String>, Vec<(String, Vec<String>)>) {
        let mut params = Vec::new();
        let mut bounds = Vec::new();
        if self.eat(&TokenKind::Lt) {
            while !self.is_eof() && !matches!(self.kind(), TokenKind::Gt) {
                if let Some((nm, _)) = self.expect_ident("泛型类型参数") {
                    let mut bs = Vec::new();
                    if self.eat(&TokenKind::Colon) {
                        if let Some((tr, _)) = self.expect_ident("Trait 约束名") {
                            bs.push(tr);
                        }
                        while self.eat(&TokenKind::Plus) {
                            if let Some((tr, _)) = self.expect_ident("Trait 约束名") {
                                bs.push(tr);
                            }
                        }
                    }
                    if !bs.is_empty() {
                        bounds.push((nm.clone(), bs));
                    }
                    params.push(nm);
                } else {
                    break;
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::Gt, ">");
        }
        (params, bounds)
    }

    fn parse_type_params(&mut self) -> Vec<String> {
        self.parse_type_params_with_bounds().0
    }

    fn parse_trait_decl(&mut self, exported: bool) -> Option<TraitDecl> {
        let start = self.advance().span; // trait
        let (name, _) = self.expect_ident("Trait 名称")?;
        self.expect(&TokenKind::LBrace, "{")?;
        let mut methods = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            let mstart = self.peek().span;
            let is_pure = self.eat(&TokenKind::Pure);
            self.expect(&TokenKind::Fn, "fn")?;
            let (mname, _) = self.expect_ident("Trait 方法名")?;
            let params = self.parse_param_list()?;
            let ret_type = if self.eat(&TokenKind::Colon) || self.eat(&TokenKind::ThinArrow) {
                let prev = self.no_arrow_fn_type;
                self.no_arrow_fn_type = true;
                let rt = self.parse_type()?;
                self.no_arrow_fn_type = prev;
                Some(rt)
            } else {
                None
            };
            let default_body = if self.eat(&TokenKind::Arrow) {
                let e = self.parse_expr()?;
                let sp = e.span;
                Some(Block {
                    stmts: Vec::new(),
                    tail: Some(Box::new(e)),
                    span: sp,
                })
            } else if matches!(self.kind(), TokenKind::LBrace) {
                Some(self.parse_block()?)
            } else {
                None
            };
            let mend = default_body
                .as_ref()
                .map(|b| b.span)
                .or_else(|| ret_type.as_ref().map(|t| t.span()))
                .unwrap_or(mstart);
            methods.push(TraitMethodSig {
                is_pure,
                name: mname,
                params,
                ret_type,
                default_body,
                span: mstart.merge(mend),
            });
            self.skip_semicolons();
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(TraitDecl {
            exported,
            name,
            methods,
            span: start.merge(rb.span),
        })
    }

    fn parse_impl_decl(&mut self) -> Option<ImplDecl> {
        let start = self.advance().span; // impl
        let (first_name, _) = self.expect_ident("Trait 或目标类型名")?;
        let (trait_name, target_type) = if self.eat(&TokenKind::For) {
            let (target, _) = self.expect_ident("目标类型名")?;
            (Some(first_name), target)
        } else {
            (None, first_name)
        };
        self.expect(&TokenKind::LBrace, "{")?;
        let mut methods = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            self.skip_semicolons();
            if matches!(self.kind(), TokenKind::RBrace) {
                break;
            }
            let attrs = self.parse_attributes();
            let exported = self.eat(&TokenKind::Export);
            if let Some(m) = self.parse_fn_decl(exported, attrs) {
                methods.push(m);
            } else {
                self.advance();
            }
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(ImplDecl {
            trait_name,
            target_type,
            methods,
            span: start.merge(rb.span),
        })
    }

    fn parse_type_alias(&mut self, exported: bool) -> Option<TypeAliasDecl> {
        let start = self.advance().span; // type
        let (name, _) = self.expect_ident("类型别名")?;
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::Eq, "=")?;
        let ty = self.parse_type()?;
        let end = ty.span();
        self.skip_semicolons();
        Some(TypeAliasDecl {
            exported,
            name,
            type_params,
            ty,
            span: start.merge(end),
        })
    }

    fn parse_struct_decl(&mut self, exported: bool) -> Option<StructDecl> {
        let start = self.advance().span; // struct
        let (name, _) = self.expect_ident("结构体名称")?;
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::LBrace, "{")?;
        let mut fields = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            let (fname, fspan) = self.expect_field_name()?;
            self.expect(&TokenKind::Colon, ":")?;
            let fty = self.parse_type()?;
            let default = if self.eat(&TokenKind::Eq) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            let end = default.as_ref().map(|e| e.span).unwrap_or(fty.span());
            fields.push(StructField {
                name: fname,
                ty: fty,
                default,
                span: fspan.merge(end),
            });
            self.eat(&TokenKind::Comma);
            self.eat(&TokenKind::Semicolon);
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(StructDecl {
            exported,
            name,
            type_params,
            fields,
            span: start.merge(rb.span),
        })
    }

    fn parse_enum_decl(&mut self, exported: bool) -> Option<EnumDecl> {
        let start = self.advance().span; // enum
        let (name, _) = self.expect_ident("枚举名称")?;
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::LBrace, "{")?;
        let mut variants = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            let (vname, vspan) = self.expect_ident("枚举变体名")?;
            let mut fields = Vec::new();
            let mut end = vspan;
            if self.eat(&TokenKind::LParen) {
                let mut idx = 0usize;
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                    // Check `name: Type` vs positional `Type`
                    let is_named = matches!(self.kind(), TokenKind::Ident(_))
                        && matches!(self.peek_at(1).kind, TokenKind::Colon);
                    if is_named {
                        let (fnm, _) = self.expect_ident("字段名")?;
                        self.advance(); // :
                        let fty = self.parse_type()?;
                        fields.push((fnm, fty));
                    } else {
                        let fty = self.parse_type()?;
                        fields.push((format!("_{}", idx), fty));
                    }
                    idx += 1;
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                if let Some(rp) = self.expect(&TokenKind::RParen, ")") {
                    end = rp.span;
                }
            }
            variants.push(EnumVariant {
                name: vname,
                fields,
                span: vspan.merge(end),
            });
            self.eat(&TokenKind::Comma);
            self.eat(&TokenKind::Semicolon);
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(EnumDecl {
            exported,
            name,
            type_params,
            variants,
            span: start.merge(rb.span),
        })
    }

    fn parse_const_item(&mut self, exported: bool, is_comptime: bool) -> Option<ConstItemDecl> {
        let start = self.peek().span;
        let is_mut = matches!(self.kind(), TokenKind::Let);
        self.advance(); // const | let
        let (name, _) = self.expect_ident("常量/变量名")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "=")?;
        let value = self.parse_expr()?;
        let end = value.span;
        self.skip_semicolons();
        Some(ConstItemDecl {
            exported,
            is_comptime,
            is_mut,
            name,
            ty,
            value,
            span: start.merge(end),
        })
    }

    fn parse_test_decl(&mut self) -> Option<TestDecl> {
        let start = self.advance().span; // test
        let name = match self.kind().clone() {
            TokenKind::String(s) => {
                self.advance();
                s
            }
            TokenKind::Ident(s) => {
                self.advance();
                s
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E0205",
                    "`test` 后必须提供字符串测试名称",
                    self.peek().span,
                ));
                return None;
            }
        };
        let body = self.parse_block()?;
        let end = body.span;
        Some(TestDecl {
            name,
            body,
            span: start.merge(end),
        })
    }

    fn parse_fn_decl(&mut self, exported: bool, attrs: Vec<Attribute>) -> Option<FnDecl> {
        let start = self.peek().span;
        let mut is_pure = false;
        let mut is_async = false;
        let mut is_comptime = false;
        loop {
            match self.kind() {
                TokenKind::Pure => {
                    is_pure = true;
                    self.advance();
                }
                TokenKind::Async => {
                    is_async = true;
                    self.advance();
                }
                TokenKind::Comptime => {
                    is_comptime = true;
                    self.advance();
                }
                _ => break,
            }
        }
        self.expect(&TokenKind::Fn, "fn")?;
        let (name, _) = self.expect_ident("函数名")?;
        let (type_params, type_bounds) = self.parse_type_params_with_bounds();
        let params = self.parse_param_list()?;
        let ret_type = if self.eat(&TokenKind::Colon) || self.eat(&TokenKind::ThinArrow) {
            let prev = self.no_arrow_fn_type;
            self.no_arrow_fn_type = true;
            let rt = self.parse_type()?;
            self.no_arrow_fn_type = prev;
            Some(rt)
        } else {
            None
        };

        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        loop {
            if self.eat(&TokenKind::Requires) {
                let prev = self.no_brace_expr;
                self.no_brace_expr = true;
                if let Some(cond) = self.parse_expr() {
                    requires.push(cond);
                }
                self.no_brace_expr = prev;
            } else if self.eat(&TokenKind::Ensures) {
                let prev = self.no_brace_expr;
                self.no_brace_expr = true;
                if let Some(cond) = self.parse_expr() {
                    ensures.push(cond);
                }
                self.no_brace_expr = prev;
            } else {
                break;
            }
        }

        let body = if self.eat(&TokenKind::Arrow) {
            let expr = self.parse_expr()?;
            let sp = expr.span;
            self.skip_semicolons();
            Block {
                stmts: Vec::new(),
                tail: Some(Box::new(expr)),
                span: sp,
            }
        } else {
            self.parse_block()?
        };

        let end = body.span;
        Some(FnDecl {
            exported,
            attrs,
            is_pure,
            is_async,
            is_comptime,
            name,
            type_params,
            type_bounds,
            params,
            ret_type,
            requires,
            ensures,
            body,
            span: start.merge(end),
        })
    }

    fn parse_param_list(&mut self) -> Option<Vec<Param>> {
        self.expect(&TokenKind::LParen, "(")?;
        let mut params = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
            let pstart = self.peek().span;
            let mut is_mut = false;
            let mut is_move = false;
            loop {
                if self.eat(&TokenKind::Mut) {
                    is_mut = true;
                } else if self.eat(&TokenKind::Move) {
                    is_move = true;
                } else {
                    break;
                }
            }
            let (name, nspan) = self.expect_ident("参数名")?;
            let ty = if self.eat(&TokenKind::Colon) {
                Some(self.parse_type()?)
            } else {
                None
            };
            let default = if self.eat(&TokenKind::Eq) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            let pend = default
                .as_ref()
                .map(|e| e.span)
                .or_else(|| ty.as_ref().map(|t| t.span()))
                .unwrap_or(nspan);
            params.push(Param {
                name,
                is_mut,
                is_move,
                ty,
                default,
                span: pstart.merge(pend),
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, ")")?;
        Some(params)
    }

    // ==================== Type Expressions ====================

    pub fn parse_type(&mut self) -> Option<TypeExpr> {
        self.parse_result_type()
    }

    fn parse_result_type(&mut self) -> Option<TypeExpr> {
        let left = self.parse_union_type()?;
        if self.eat(&TokenKind::Bang) {
            let err_ty = self.parse_union_type()?;
            let sp = left.span().merge(err_ty.span());
            return Some(TypeExpr::Result(Box::new(left), Box::new(err_ty), sp));
        }
        Some(left)
    }

    fn parse_union_type(&mut self) -> Option<TypeExpr> {
        let first = self.parse_intersection_type()?;
        if !matches!(self.kind(), TokenKind::Bar) {
            return Some(first);
        }
        let mut items = vec![first];
        while self.eat(&TokenKind::Bar) {
            items.push(self.parse_intersection_type()?);
        }
        let sp = items.first().unwrap().span().merge(items.last().unwrap().span());
        Some(TypeExpr::Union(items, sp))
    }

    fn parse_intersection_type(&mut self) -> Option<TypeExpr> {
        let first = self.parse_postfix_type()?;
        if !matches!(self.kind(), TokenKind::Amp) {
            return Some(first);
        }
        let mut items = vec![first];
        while self.eat(&TokenKind::Amp) {
            items.push(self.parse_postfix_type()?);
        }
        let sp = items.first().unwrap().span().merge(items.last().unwrap().span());
        Some(TypeExpr::Intersection(items, sp))
    }

    fn parse_postfix_type(&mut self) -> Option<TypeExpr> {
        let mut ty = self.parse_primary_type()?;
        loop {
            if matches!(self.kind(), TokenKind::LBracket)
                && matches!(self.peek_at(1).kind, TokenKind::RBracket)
            {
                self.advance();
                let rb = self.advance();
                let sp = ty.span().merge(rb.span);
                ty = TypeExpr::Array(Box::new(ty), sp);
            } else if self.eat(&TokenKind::Question) {
                let sp = ty.span().merge(self.peek().span);
                ty = TypeExpr::Optional(Box::new(ty), sp);
            } else {
                break;
            }
        }
        Some(ty)
    }

    fn parse_primary_type(&mut self) -> Option<TypeExpr> {
        let sp = self.peek().span;
        match self.kind().clone() {
            TokenKind::String(s) => {
                self.advance();
                Some(TypeExpr::LiteralStr(s, sp))
            }
            TokenKind::Int(n) => {
                self.advance();
                Some(TypeExpr::LiteralInt(n, sp))
            }
            TokenKind::Null => {
                self.advance();
                Some(TypeExpr::Named {
                    name: "null".into(),
                    args: Vec::new(),
                    span: sp,
                })
            }
            TokenKind::LBrace => {
                self.advance();
                let mut fields = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
                    let (fname, _) = self.expect_field_name()?;
                    let opt = self.eat(&TokenKind::Question);
                    self.expect(&TokenKind::Colon, ":")?;
                    let fty = self.parse_type()?;
                    fields.push((fname, fty, opt));
                    self.eat(&TokenKind::Comma);
                    self.eat(&TokenKind::Semicolon);
                }
                let rb = self.expect(&TokenKind::RBrace, "}")?;
                Some(TypeExpr::Object {
                    fields,
                    span: sp.merge(rb.span),
                })
            }
            TokenKind::LParen => {
                self.advance();
                let mut types = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                    // Optional param name `x: Type` in fn type `(x: i64) => i64`
                    if matches!(self.kind(), TokenKind::Ident(_))
                        && matches!(self.peek_at(1).kind, TokenKind::Colon)
                    {
                        self.advance();
                        self.advance();
                    }
                    types.push(self.parse_type()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rp = self.expect(&TokenKind::RParen, ")")?;
                if (!self.no_arrow_fn_type && self.eat(&TokenKind::Arrow)) || self.eat(&TokenKind::ThinArrow) {
                    let ret = self.parse_type()?;
                    let end = ret.span();
                    Some(TypeExpr::Fn {
                        params: types,
                        ret: Box::new(ret),
                        span: sp.merge(end),
                    })
                } else if types.len() == 1 {
                    Some(types.into_iter().next().unwrap())
                } else {
                    Some(TypeExpr::Tuple(types, sp.merge(rp.span)))
                }
            }
            TokenKind::Ident(name) => {
                self.advance();
                let mut args = Vec::new();
                let mut end = sp;
                if self.eat(&TokenKind::Lt) {
                    while !self.is_eof() && !matches!(self.kind(), TokenKind::Gt) {
                        args.push(self.parse_type()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    if let Some(gt) = self.expect(&TokenKind::Gt, ">") {
                        end = gt.span;
                    }
                }
                if name == "Map" && args.len() == 2 {
                    let mut it = args.into_iter();
                    let k = it.next().unwrap();
                    let v = it.next().unwrap();
                    return Some(TypeExpr::Map(Box::new(k), Box::new(v), sp.merge(end)));
                }
                Some(TypeExpr::Named {
                    name,
                    args,
                    span: sp.merge(end),
                })
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error("E0206", "此处预期一个类型表达式", sp)
                        .with_explanation("支持基础类型（`i64`/`f64`/`bool`/`string`/`void`）、结构体形状 `{ k: T }`、联合 `A | B`、交叉 `A & B`、可选 `T?`、结果 `T ! E` 或数组 `T[]`。"),
                );
                None
            }
        }
    }

    // ==================== Blocks & Statements ====================

    fn parse_block(&mut self) -> Option<Block> {
        let lb = self.expect(&TokenKind::LBrace, "{")?;
        let mut stmts = Vec::new();
        let mut tail: Option<Box<Expr>> = None;

        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            self.skip_semicolons();
            if matches!(self.kind(), TokenKind::RBrace) || self.is_eof() {
                break;
            }
            let stmt = self.parse_stmt()?;
            let had_semi = self.eat(&TokenKind::Semicolon);
            if matches!(self.kind(), TokenKind::RBrace) && !had_semi {
                if let Stmt::Expr(e) = stmt {
                    tail = Some(Box::new(e));
                    break;
                }
            }
            stmts.push(stmt);
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(Block {
            stmts,
            tail,
            span: lb.span.merge(rb.span),
        })
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let start = self.peek().span;
        match self.kind() {
            TokenKind::Comptime => {
                if matches!(self.peek_at(1).kind, TokenKind::LBrace) {
                    self.advance();
                    return Some(Stmt::ComptimeBlock(self.parse_block()?));
                }
                if matches!(self.peek_at(1).kind, TokenKind::Const | TokenKind::Let) {
                    self.advance();
                    return self.parse_var_decl(true);
                }
                let expr = self.parse_expr()?;
                Some(Stmt::Expr(expr))
            }
            TokenKind::Const | TokenKind::Let => self.parse_var_decl(false),
            TokenKind::Return => {
                self.advance();
                if matches!(
                    self.kind(),
                    TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
                ) || self.peek().newline_before
                {
                    return Some(Stmt::Return(None, start));
                }
                let val = self.parse_expr()?;
                let end = val.span;
                Some(Stmt::Return(Some(val), start.merge(end)))
            }
            TokenKind::Break => {
                self.advance();
                Some(Stmt::Break(start))
            }
            TokenKind::Continue => {
                self.advance();
                Some(Stmt::Continue(start))
            }
            TokenKind::Loop => {
                self.advance();
                let body = self.parse_block()?;
                let end = body.span;
                Some(Stmt::Loop {
                    body,
                    span: start.merge(end),
                })
            }
            TokenKind::While => {
                self.advance();
                let prev = self.no_brace_expr;
                self.no_brace_expr = true;
                let cond = if self.eat(&TokenKind::LParen) {
                    self.no_brace_expr = false;
                    let c = self.parse_expr()?;
                    self.expect(&TokenKind::RParen, ")")?;
                    c
                } else {
                    self.parse_expr()?
                };
                self.no_brace_expr = prev;
                let body = self.parse_block()?;
                let end = body.span;
                Some(Stmt::While {
                    cond,
                    body,
                    span: start.merge(end),
                })
            }
            TokenKind::For => {
                self.advance();
                let has_paren = self.eat(&TokenKind::LParen);
                let (var, _) = self.expect_ident("for 循环变量")?;
                self.expect(&TokenKind::In, "in")?;
                let prev = self.no_brace_expr;
                self.no_brace_expr = !has_paren;
                let iter = self.parse_expr()?;
                self.no_brace_expr = prev;
                if has_paren {
                    self.expect(&TokenKind::RParen, ")")?;
                }
                let body = self.parse_block()?;
                let end = body.span;
                Some(Stmt::ForIn {
                    var,
                    iter,
                    body,
                    span: start.merge(end),
                })
            }
            TokenKind::Defer => {
                self.advance();
                let expr = self.parse_expr()?;
                let end = expr.span;
                Some(Stmt::Defer {
                    expr,
                    span: start.merge(end),
                })
            }
            _ => {
                let expr = self.parse_expr()?;
                let op = match self.kind() {
                    TokenKind::Eq => Some(AssignOp::Assign),
                    TokenKind::PlusEq => Some(AssignOp::AddAssign),
                    TokenKind::MinusEq => Some(AssignOp::SubAssign),
                    TokenKind::StarEq => Some(AssignOp::MulAssign),
                    TokenKind::SlashEq => Some(AssignOp::DivAssign),
                    TokenKind::QuestionQEq => Some(AssignOp::NullCoalesceAssign),
                    _ => None,
                };
                if let Some(assign_op) = op {
                    self.advance();
                    let val = self.parse_expr()?;
                    let sp = expr.span.merge(val.span);
                    Some(Stmt::Assign {
                        target: expr,
                        op: assign_op,
                        value: val,
                        span: sp,
                    })
                } else {
                    Some(Stmt::Expr(expr))
                }
            }
        }
    }

    fn parse_var_decl(&mut self, is_comptime: bool) -> Option<Stmt> {
        let kw = self.advance();
        let is_mut = matches!(kw.kind, TokenKind::Let);
        let pattern = self.parse_binding_pattern()?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "=")?;
        let value = self.parse_expr()?;
        let end = value.span;
        Some(Stmt::VarDecl {
            is_mut,
            is_comptime,
            keyword_span: kw.span,
            pattern,
            ty,
            value,
            span: kw.span.merge(end),
        })
    }

    fn parse_binding_pattern(&mut self) -> Option<BindingPattern> {
        let start = self.peek().span;
        match self.kind() {
            TokenKind::LBrace => {
                self.advance();
                let mut fields = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
                    let (f, _) = self.expect_field_name()?;
                    let alias = if self.eat(&TokenKind::Colon) {
                        Some(self.expect_ident("解构变量名")?.0)
                    } else {
                        None
                    };
                    fields.push((f, alias));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rb = self.expect(&TokenKind::RBrace, "}")?;
                Some(BindingPattern::Object(fields, start.merge(rb.span)))
            }
            TokenKind::LBracket => {
                self.advance();
                let mut names = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RBracket) {
                    if self.eat(&TokenKind::Underscore) {
                        names.push("_".into());
                    } else {
                        names.push(self.expect_ident("数组解构变量")?.0);
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rb = self.expect(&TokenKind::RBracket, "]")?;
                Some(BindingPattern::Array(names, start.merge(rb.span)))
            }
            TokenKind::LParen => {
                self.advance();
                let mut names = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                    if self.eat(&TokenKind::Underscore) {
                        names.push("_".into());
                    } else {
                        names.push(self.expect_ident("元组解构变量")?.0);
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rp = self.expect(&TokenKind::RParen, ")")?;
                Some(BindingPattern::Tuple(names, start.merge(rp.span)))
            }
            TokenKind::Underscore => {
                let sp = self.advance().span;
                Some(BindingPattern::Ident("_".into(), sp))
            }
            _ => {
                let (name, sp) = self.expect_ident("变量名")?;
                Some(BindingPattern::Ident(name, sp))
            }
        }
    }

    // ==================== Expressions (Pratt Parser) ====================

    pub fn parse_expr(&mut self) -> Option<Expr> {
        self.parse_bp(0)
    }

    fn parse_bp(&mut self, min_bp: u8) -> Option<Expr> {
        let mut lhs = self.parse_prefix()?;

        loop {
            // Postfix operators tightly bound before infix
            lhs = self.parse_postfix(lhs)?;

            // Special infix: `catch`, `or return`, `with { ... }`, `is Type`
            if min_bp <= 3 && matches!(self.kind(), TokenKind::Catch) {
                self.advance();
                let (err_var, handler) = if matches!(self.kind(), TokenKind::LParen)
                    && matches!(self.peek_at(1).kind, TokenKind::Ident(_))
                    && matches!(self.peek_at(2).kind, TokenKind::RParen)
                    && matches!(self.peek_at(3).kind, TokenKind::Arrow)
                {
                    self.advance(); // (
                    let (ev, _) = self.expect_ident("错误变量")?;
                    self.advance(); // )
                    self.advance(); // =>
                    let h = self.parse_bp(3)?;
                    (Some(ev), h)
                } else {
                    let h = self.parse_bp(3)?;
                    (None, h)
                };
                let sp = lhs.span.merge(handler.span);
                lhs = Expr::new(
                    ExprKind::Catch {
                        expr: Box::new(lhs),
                        err_var,
                        handler: Box::new(handler),
                    },
                    sp,
                );
                continue;
            }

            if min_bp <= 3
                && matches!(self.kind(), TokenKind::Or)
                && matches!(self.peek_at(1).kind, TokenKind::Return)
            {
                self.advance(); // or
                self.advance(); // return
                let ret_expr = self.parse_bp(3)?;
                let sp = lhs.span.merge(ret_expr.span);
                lhs = Expr::new(
                    ExprKind::OrReturn {
                        expr: Box::new(lhs),
                        return_expr: Box::new(ret_expr),
                    },
                    sp,
                );
                continue;
            }

            if min_bp <= 18 && matches!(self.kind(), TokenKind::With) {
                self.advance(); // with
                self.expect(&TokenKind::LBrace, "{")?;
                let mut updates = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
                    let ustart = self.peek().span;
                    let mut path = Vec::new();
                    let (first, _) = self.expect_field_name()?;
                    path.push(first);
                    while self.eat(&TokenKind::Dot) {
                        let (seg, _) = self.expect_field_name()?;
                        path.push(seg);
                    }
                    self.expect(&TokenKind::Colon, ":")?;
                    let val = self.parse_expr()?;
                    let uend = val.span;
                    updates.push(WithUpdateItem {
                        path,
                        value: val,
                        span: ustart.merge(uend),
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rb = self.expect(&TokenKind::RBrace, "}")?;
                let sp = lhs.span.merge(rb.span);
                lhs = Expr::new(
                    ExprKind::WithUpdate {
                        base: Box::new(lhs),
                        updates,
                        in_place_reuse: false,
                    },
                    sp,
                );
                continue;
            }

            if min_bp <= 12 && matches!(self.kind(), TokenKind::Is) {
                self.advance();
                let target = self.parse_type()?;
                let sp = lhs.span.merge(target.span());
                lhs = Expr::new(
                    ExprKind::IsType {
                        expr: Box::new(lhs),
                        target,
                    },
                    sp,
                );
                continue;
            }

            // Don't cross line boundary for `-` or `(` that starts a new statement
            if self.peek().newline_before
                && matches!(self.kind(), TokenKind::LParen | TokenKind::LBracket)
            {
                break;
            }

            // Leave open-ended `start..]` slice ranges for the postfix `Slice` parser
            if matches!(self.kind(), TokenKind::DotDot | TokenKind::DotDotEq)
                && matches!(self.peek_at(1).kind, TokenKind::RBracket)
            {
                break;
            }

            let Some((op, l_bp, r_bp)) = infix_binding_power(self.kind()) else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            self.advance();
            let rhs = self.parse_bp(r_bp)?;
            let sp = lhs.span.merge(rhs.span);
            lhs = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                sp,
            );
        }

        Some(lhs)
    }

    fn parse_postfix(&mut self, mut expr: Expr) -> Option<Expr> {
        loop {
            // Avoid consuming `(` or `[` on a new line as call/index
            if self.peek().newline_before
                && matches!(
                    self.kind(),
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace
                )
            {
                break;
            }

            // `expr?` error propagation (make sure it's not `?.` or `??`)
            if matches!(self.kind(), TokenKind::Question) {
                let qsp = self.advance().span;
                let sp = expr.span.merge(qsp);
                expr = Expr::new(ExprKind::Try(Box::new(expr)), sp);
                continue;
            }

            // `.field`, `?.field`, `.method(...)`, `?.method(...)`
            if matches!(self.kind(), TokenKind::Dot | TokenKind::QuestionDot) {
                let optional = matches!(self.kind(), TokenKind::QuestionDot);
                self.advance();
                // Allow tuple index `.0`, `.1`
                let (member, mspan) = if let TokenKind::Int(idx) = self.kind().clone() {
                    let sp = self.advance().span;
                    (idx.to_string(), sp)
                } else {
                    self.expect_field_name()?
                };

                // Optional generic type arguments on method call: `.parse<i64>()`
                let type_args = if self.looks_like_call_type_args() {
                    self.parse_call_type_args()?
                } else {
                    Vec::new()
                };

                if matches!(self.kind(), TokenKind::LParen) {
                    let (mut args, rp_span) = self.parse_call_args()?;
                    let mut end = rp_span;
                    // Optional trailing closure: `app.get("/x") { (req) => ... }`
                    if !self.no_brace_expr
                        && !self.peek().newline_before
                        && matches!(self.kind(), TokenKind::LBrace)
                    {
                        if let Some(cl) = self.parse_trailing_closure() {
                            end = cl.span;
                            args.push(CallArg {
                                name: None,
                                span: cl.span,
                                value: cl,
                                is_spread: false,
                            });
                        }
                    }
                    let sp = expr.span.merge(end);
                    expr = Expr::new(
                        ExprKind::MethodCall {
                            receiver: Box::new(expr),
                            method: member,
                            type_args,
                            args,
                            optional,
                        },
                        sp,
                    );
                } else if !self.no_brace_expr
                    && !self.peek().newline_before
                    && matches!(self.kind(), TokenKind::LBrace)
                    && !type_args.is_empty()
                {
                    let cl = self.parse_trailing_closure()?;
                    let sp = expr.span.merge(cl.span);
                    expr = Expr::new(
                        ExprKind::MethodCall {
                            receiver: Box::new(expr),
                            method: member,
                            type_args,
                            args: vec![CallArg {
                                name: None,
                                span: cl.span,
                                value: cl,
                                is_spread: false,
                            }],
                            optional,
                        },
                        sp,
                    );
                } else {
                    let sp = expr.span.merge(mspan);
                    expr = Expr::new(
                        ExprKind::FieldAccess {
                            object: Box::new(expr),
                            field: member,
                            optional,
                        },
                        sp,
                    );
                }
                continue;
            }

            // Generic call `foo<T>(...)`
            if self.looks_like_call_type_args() {
                let type_args = self.parse_call_type_args()?;
                let (mut args, rp_span) = self.parse_call_args()?;
                let mut end = rp_span;
                if !self.no_brace_expr
                    && !self.peek().newline_before
                    && matches!(self.kind(), TokenKind::LBrace)
                {
                    if let Some(cl) = self.parse_trailing_closure() {
                        end = cl.span;
                        args.push(CallArg {
                            name: None,
                            span: cl.span,
                            value: cl,
                            is_spread: false,
                        });
                    }
                }
                let sp = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::Call {
                        callee: Box::new(expr),
                        type_args,
                        args,
                    },
                    sp,
                );
                continue;
            }

            // Function call `callee(args...)`
            if matches!(self.kind(), TokenKind::LParen) {
                let (mut args, rp_span) = self.parse_call_args()?;
                let mut end = rp_span;
                if !self.no_brace_expr
                    && !self.peek().newline_before
                    && matches!(self.kind(), TokenKind::LBrace)
                {
                    if let Some(cl) = self.parse_trailing_closure() {
                        end = cl.span;
                        args.push(CallArg {
                            name: None,
                            span: cl.span,
                            value: cl,
                            is_spread: false,
                        });
                    }
                }
                let sp = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::Call {
                        callee: Box::new(expr),
                        type_args: Vec::new(),
                        args,
                    },
                    sp,
                );
                continue;
            }

            // Index or Slice `arr[i]` / `arr[1..-1]` / `arr[..3]` / `arr[1..]`
            if matches!(self.kind(), TokenKind::LBracket) {
                self.advance();
                if matches!(self.kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                    let inc = matches!(self.kind(), TokenKind::DotDotEq);
                    self.advance();
                    let end_e = if matches!(self.kind(), TokenKind::RBracket) {
                        None
                    } else {
                        Some(Box::new(self.parse_expr()?))
                    };
                    let rb = self.expect(&TokenKind::RBracket, "]")?;
                    let sp = expr.span.merge(rb.span);
                    expr = Expr::new(
                        ExprKind::Slice {
                            object: Box::new(expr),
                            start: None,
                            end: end_e,
                            inclusive: inc,
                        },
                        sp,
                    );
                } else {
                    let first = self.parse_expr()?;
                    // If `first` was parsed as Binary Range (`start..end`), turn it into Slice!
                    if let ExprKind::Binary {
                        op: op @ (BinaryOp::Range | BinaryOp::RangeInc),
                        left,
                        right,
                    } = first.kind
                    {
                        let rb = self.expect(&TokenKind::RBracket, "]")?;
                        let sp = expr.span.merge(rb.span);
                        expr = Expr::new(
                            ExprKind::Slice {
                                object: Box::new(expr),
                                start: Some(left),
                                end: Some(right),
                                inclusive: op == BinaryOp::RangeInc,
                            },
                            sp,
                        );
                    } else if matches!(self.kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                        let inc = matches!(self.kind(), TokenKind::DotDotEq);
                        self.advance();
                        let end_e = if matches!(self.kind(), TokenKind::RBracket) {
                            None
                        } else {
                            Some(Box::new(self.parse_expr()?))
                        };
                        let rb = self.expect(&TokenKind::RBracket, "]")?;
                        let sp = expr.span.merge(rb.span);
                        expr = Expr::new(
                            ExprKind::Slice {
                                object: Box::new(expr),
                                start: Some(Box::new(first)),
                                end: end_e,
                                inclusive: inc,
                            },
                            sp,
                        );
                    } else {
                        let rb = self.expect(&TokenKind::RBracket, "]")?;
                        let sp = expr.span.merge(rb.span);
                        expr = Expr::new(
                            ExprKind::Index {
                                object: Box::new(expr),
                                index: Box::new(first),
                            },
                            sp,
                        );
                    }
                }
                continue;
            }

            break;
        }
        Some(expr)
    }

    fn looks_like_call_type_args(&self) -> bool {
        if !matches!(self.kind(), TokenKind::Lt) {
            return false;
        }
        let mut depth = 0i32;
        let mut i = 0usize;
        while self.pos + i < self.tokens.len() {
            match &self.tokens[self.pos + i].kind {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            self.tokens.get(self.pos + i + 1).map(|t| &t.kind),
                            Some(TokenKind::LParen)
                        );
                    }
                }
                TokenKind::Semicolon | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof => {
                    return false;
                }
                TokenKind::Plus | TokenKind::Minus | TokenKind::Star | TokenKind::Eq => {
                    return false;
                }
                _ => {}
            }
            i += 1;
            if i > 40 {
                return false;
            }
        }
        false
    }

    fn parse_call_type_args(&mut self) -> Option<Vec<TypeExpr>> {
        self.expect(&TokenKind::Lt, "<")?;
        let mut args = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::Gt) {
            args.push(self.parse_type()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::Gt, ">")?;
        Some(args)
    }

    fn parse_call_args(&mut self) -> Option<(Vec<CallArg>, Span)> {
        self.expect(&TokenKind::LParen, "(")?;
        let mut args = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
            let astart = self.peek().span;
            if self.eat(&TokenKind::DotDotDot) {
                let v = self.parse_expr()?;
                let end = v.span;
                args.push(CallArg {
                    name: None,
                    value: v,
                    is_spread: true,
                    span: astart.merge(end),
                });
            } else if matches!(self.kind(), TokenKind::Ident(_))
                && matches!(self.peek_at(1).kind, TokenKind::Colon)
            {
                let (nm, _) = self.expect_ident("命名参数")?;
                self.advance(); // :
                let v = self.parse_expr()?;
                let end = v.span;
                args.push(CallArg {
                    name: Some(nm),
                    value: v,
                    is_spread: false,
                    span: astart.merge(end),
                });
            } else {
                let v = self.parse_expr()?;
                let end = v.span;
                args.push(CallArg {
                    name: None,
                    value: v,
                    is_spread: false,
                    span: astart.merge(end),
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let rp = self.expect(&TokenKind::RParen, ")")?;
        Some((args, rp.span))
    }

    /// Trailing closure: `{ (req) => ... }` or `{ async (req) => ... }` or `{ req => ... }` or `{ body }`
    fn parse_trailing_closure(&mut self) -> Option<Expr> {
        let lb = self.expect(&TokenKind::LBrace, "{")?;
        let is_async = self.eat(&TokenKind::Async);
        // Check `{ (a, b) => ... }` or `{ a => ... }`
        let params = if self.looks_like_arrow_params_inside_brace() {
            if matches!(self.kind(), TokenKind::LParen) {
                let ps = self.parse_param_list()?;
                self.expect(&TokenKind::Arrow, "=>")?;
                ps
            } else {
                let (nm, sp) = self.expect_ident("闭包参数")?;
                self.expect(&TokenKind::Arrow, "=>")?;
                vec![Param {
                    name: nm,
                    is_mut: false,
                    is_move: false,
                    ty: None,
                    default: None,
                    span: sp,
                }]
            }
        } else {
            Vec::new()
        };

        let mut stmts = Vec::new();
        let mut tail = None;
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            self.skip_semicolons();
            if matches!(self.kind(), TokenKind::RBrace) || self.is_eof() {
                break;
            }
            let st = self.parse_stmt()?;
            let had_semi = self.eat(&TokenKind::Semicolon);
            if matches!(self.kind(), TokenKind::RBrace) && !had_semi {
                if let Stmt::Expr(e) = st {
                    tail = Some(Box::new(e));
                    break;
                }
            }
            stmts.push(st);
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        let sp = lb.span.merge(rb.span);
        let body = Expr::new(
            ExprKind::Block(Block {
                stmts,
                tail,
                span: sp,
            }),
            sp,
        );
        Some(Expr::new(
            ExprKind::Lambda {
                is_async,
                params,
                body: Box::new(body),
            },
            sp,
        ))
    }

    fn looks_like_arrow_params_inside_brace(&self) -> bool {
        if matches!(self.kind(), TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::Arrow)
        {
            return true;
        }
        if matches!(self.kind(), TokenKind::LParen) {
            return self.looks_like_paren_arrow();
        }
        false
    }

    fn looks_like_paren_arrow(&self) -> bool {
        if !matches!(self.kind(), TokenKind::LParen) {
            return false;
        }
        let mut depth = 0i32;
        let mut i = 0usize;
        while self.pos + i < self.tokens.len() {
            match self.tokens[self.pos + i].kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            self.tokens.get(self.pos + i + 1).map(|t| &t.kind),
                            Some(TokenKind::Arrow)
                        );
                    }
                }
                TokenKind::Eof => return false,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn looks_like_object_literal(&self) -> bool {
        if !matches!(self.kind(), TokenKind::LBrace) {
            return false;
        }
        // Empty `{}`: treat as empty block unless in expression position? Wait: `const o = {}` -> empty object if RBrace immediately follows.
        match &self.peek_at(1).kind {
            TokenKind::RBrace => true,
            TokenKind::DotDotDot => true,
            TokenKind::String(_) => matches!(self.peek_at(2).kind, TokenKind::Colon),
            TokenKind::Ident(_) => match self.peek_at(2).kind {
                TokenKind::Colon | TokenKind::Comma | TokenKind::RBrace => {
                    // Careful: `{ x }` could be a single-ident block OR shorthand object `{ x }`!
                    // In JS/zk: `{ x, y }` or `{ x: 1 }` is object; `{ x }` with comma or colon is object.
                    // If it's `{ x }` without comma/colon, treat as block returning x unless preceded by type name.
                    matches!(self.peek_at(2).kind, TokenKind::Colon | TokenKind::Comma)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn parse_prefix(&mut self) -> Option<Expr> {
        let start = self.peek().span;
        match self.kind().clone() {
            TokenKind::Int(n) => {
                self.advance();
                Some(Expr::new(ExprKind::Int(n), start))
            }
            TokenKind::Float(f) => {
                self.advance();
                Some(Expr::new(ExprKind::Float(f), start))
            }
            TokenKind::True => {
                self.advance();
                Some(Expr::new(ExprKind::Bool(true), start))
            }
            TokenKind::False => {
                self.advance();
                Some(Expr::new(ExprKind::Bool(false), start))
            }
            TokenKind::Null => {
                self.advance();
                Some(Expr::new(ExprKind::Null, start))
            }
            TokenKind::String(s) => {
                self.advance();
                Some(Expr::new(ExprKind::String(s), start))
            }
            TokenKind::Underscore => {
                self.advance();
                Some(Expr::new(ExprKind::Placeholder, start))
            }
            TokenKind::Template(segs) => {
                self.advance();
                let parts = self.parse_template_segments(segs);
                Some(Expr::new(ExprKind::Template(parts), start))
            }
            TokenKind::TaggedTemplate { tag, segments } => {
                self.advance();
                let parts = self.parse_template_segments(segments);
                Some(Expr::new(ExprKind::TaggedTemplate { tag, parts }, start))
            }
            TokenKind::Minus => {
                self.advance();
                let e = self.parse_bp(19)?;
                let sp = start.merge(e.span);
                Some(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(e),
                    },
                    sp,
                ))
            }
            TokenKind::Bang => {
                self.advance();
                let e = self.parse_bp(19)?;
                let sp = start.merge(e.span);
                Some(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(e),
                    },
                    sp,
                ))
            }
            TokenKind::Await => {
                self.advance();
                let e = self.parse_bp(19)?;
                let sp = start.merge(e.span);
                Some(Expr::new(ExprKind::Await(Box::new(e)), sp))
            }
            TokenKind::Spawn => {
                self.advance();
                let e = self.parse_bp(19)?;
                let sp = start.merge(e.span);
                Some(Expr::new(ExprKind::Spawn(Box::new(e)), sp))
            }
            TokenKind::Move => {
                self.advance();
                let e = self.parse_bp(19)?;
                let sp = start.merge(e.span);
                Some(Expr::new(ExprKind::Move(Box::new(e)), sp))
            }
            TokenKind::Comptime => {
                self.advance();
                let e = self.parse_bp(19)?;
                let sp = start.merge(e.span);
                Some(Expr::new(ExprKind::Comptime(Box::new(e)), sp))
            }
            TokenKind::Async => {
                self.advance();
                // async (a, b) => expr  OR  async x => expr
                let params = if matches!(self.kind(), TokenKind::LParen) {
                    self.parse_param_list()?
                } else {
                    let (nm, sp) = self.expect_ident("async 闭包参数")?;
                    vec![Param {
                        name: nm,
                        is_mut: false,
                        is_move: false,
                        ty: None,
                        default: None,
                        span: sp,
                    }]
                };
                self.expect(&TokenKind::Arrow, "=>")?;
                let body = self.parse_bp(2)?;
                let sp = start.merge(body.span);
                Some(Expr::new(
                    ExprKind::Lambda {
                        is_async: true,
                        params,
                        body: Box::new(body),
                    },
                    sp,
                ))
            }
            TokenKind::If => self.parse_if_expr(),
            TokenKind::Match => self.parse_match_expr(),
            TokenKind::LBracket => self.parse_array_or_comp(),
            TokenKind::HashBrace => self.parse_map_literal(),
            TokenKind::LBrace => {
                if self.looks_like_object_literal() {
                    self.parse_object_literal(None, start)
                } else {
                    let blk = self.parse_block()?;
                    let sp = blk.span;
                    Some(Expr::new(ExprKind::Block(blk), sp))
                }
            }
            TokenKind::LParen => {
                if self.looks_like_paren_arrow() {
                    let params = self.parse_param_list()?;
                    self.expect(&TokenKind::Arrow, "=>")?;
                    let body = self.parse_bp(2)?;
                    let sp = start.merge(body.span);
                    return Some(Expr::new(
                        ExprKind::Lambda {
                            is_async: false,
                            params,
                            body: Box::new(body),
                        },
                        sp,
                    ));
                }
                self.advance(); // (
                if matches!(self.kind(), TokenKind::RParen) {
                    let rp = self.advance();
                    return Some(Expr::new(ExprKind::Tuple(Vec::new()), start.merge(rp.span)));
                }
                let first = self.parse_expr()?;
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                        elems.push(self.parse_expr()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let rp = self.expect(&TokenKind::RParen, ")")?;
                    Some(Expr::new(ExprKind::Tuple(elems), start.merge(rp.span)))
                } else {
                    self.expect(&TokenKind::RParen, ")")?;
                    Some(first)
                }
            }
            TokenKind::Ident(name) => {
                self.advance();
                // Single-param arrow function: `x => x * 2`
                if matches!(self.kind(), TokenKind::Arrow) {
                    self.advance();
                    let body = self.parse_bp(2)?;
                    let sp = start.merge(body.span);
                    return Some(Expr::new(
                        ExprKind::Lambda {
                            is_async: false,
                            params: vec![Param {
                                name,
                                is_mut: false,
                                is_move: false,
                                ty: None,
                                default: None,
                                span: start,
                            }],
                            body: Box::new(body),
                        },
                        sp,
                    ));
                }
                // Typed struct literal: `User { id: 1, name: "a" }` (only if starts with uppercase & not in condition header)
                if !self.no_brace_expr
                    && !self.peek().newline_before
                    && matches!(self.kind(), TokenKind::LBrace)
                    && name.chars().next().map(|c| c.is_uppercase()).unwrap_or(false)
                {
                    return self.parse_object_literal(Some(name), start);
                }
                Some(Expr::new(ExprKind::Ident(name), start))
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error("E0207", "此处无法解析为合法表达式", start)
                        .with_explanation("遇到意外的词法单元，无法作为表达式开头。"),
                );
                None
            }
        }
    }

    fn parse_template_segments(&mut self, segs: Vec<TemplateSegment>) -> Vec<TemplateExprPart> {
        let mut parts = Vec::new();
        for seg in segs {
            match seg {
                TemplateSegment::Literal(s) => parts.push(TemplateExprPart::Literal(s)),
                TemplateSegment::Expr {
                    source,
                    format_spec,
                    span,
                } => {
                    let (mut sub_tokens, mut sub_diags) = Lexer::new(&source, self.file_id).tokenize();
                    // Shift sub-spans so error positions point to real location in file
                    for t in &mut sub_tokens {
                        t.span.start += span.start;
                        t.span.end += span.start;
                    }
                    for d in &mut sub_diags {
                        for l in &mut d.labels {
                            l.span.start += span.start;
                            l.span.end += span.start;
                        }
                    }
                    self.diagnostics.extend(sub_diags);
                    let mut sub_parser = Parser::new(sub_tokens, self.file_id);
                    if let Some(expr) = sub_parser.parse_expr() {
                        parts.push(TemplateExprPart::Expr { expr, format_spec });
                    }
                    self.diagnostics.extend(sub_parser.diagnostics);
                }
            }
        }
        parts
    }

    fn parse_if_expr(&mut self) -> Option<Expr> {
        let start = self.advance().span; // if
        let has_paren = self.eat(&TokenKind::LParen);
        let prev = self.no_brace_expr;
        self.no_brace_expr = !has_paren;

        // Support `if (const u = maybeUser)` / `if const u = maybeUser`
        let (let_binding, cond) = if matches!(self.kind(), TokenKind::Const | TokenKind::Let) {
            self.advance();
            let (nm, _) = self.expect_ident("条件绑定变量")?;
            self.expect(&TokenKind::Eq, "=")?;
            let c = self.parse_expr()?;
            (Some(nm), c)
        } else {
            (None, self.parse_expr()?)
        };

        self.no_brace_expr = prev;
        if has_paren {
            self.expect(&TokenKind::RParen, ")")?;
        }
        let then_branch = self.parse_block()?;
        let mut end = then_branch.span;
        let else_branch = if self.eat(&TokenKind::Else) {
            if matches!(self.kind(), TokenKind::If) {
                let e = self.parse_if_expr()?;
                end = e.span;
                Some(Box::new(e))
            } else {
                let blk = self.parse_block()?;
                end = blk.span;
                Some(Box::new(Expr::new(ExprKind::Block(blk), end)))
            }
        } else {
            None
        };
        Some(Expr::new(
            ExprKind::If {
                cond: Box::new(cond),
                let_binding,
                then_branch,
                else_branch,
            },
            start.merge(end),
        ))
    }

    fn parse_match_expr(&mut self) -> Option<Expr> {
        let start = self.advance().span; // match
        let prev = self.no_brace_expr;
        self.no_brace_expr = true;
        let scrutinee = self.parse_expr()?;
        self.no_brace_expr = prev;
        self.expect(&TokenKind::LBrace, "{")?;
        let mut arms = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            let astart = self.peek().span;
            let pattern = self.parse_pattern()?;
            let guard = if self.eat(&TokenKind::If) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            self.expect(&TokenKind::Arrow, "=>")?;
            let body = self.parse_expr()?;
            let aend = body.span;
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span: astart.merge(aend),
            });
            self.eat(&TokenKind::Comma);
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(Expr::new(
            ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            start.merge(rb.span),
        ))
    }

    fn parse_pattern(&mut self) -> Option<Pattern> {
        let first = self.parse_single_pattern()?;
        if !matches!(self.kind(), TokenKind::Bar) {
            return Some(first);
        }
        let start = pattern_span(&first);
        let mut alts = vec![first];
        while self.eat(&TokenKind::Bar) {
            alts.push(self.parse_single_pattern()?);
        }
        let end = pattern_span(alts.last().unwrap());
        Some(Pattern::Or(alts, start.merge(end)))
    }

    fn parse_single_pattern(&mut self) -> Option<Pattern> {
        let start = self.peek().span;
        match self.kind().clone() {
            TokenKind::Underscore => {
                self.advance();
                Some(Pattern::Wildcard(start))
            }
            TokenKind::True => {
                self.advance();
                Some(Pattern::Bool(true, start))
            }
            TokenKind::False => {
                self.advance();
                Some(Pattern::Bool(false, start))
            }
            TokenKind::Null => {
                self.advance();
                Some(Pattern::Null(start))
            }
            TokenKind::String(s) => {
                self.advance();
                Some(Pattern::String(s, start))
            }
            TokenKind::Is => {
                self.advance();
                let ty = self.parse_type()?;
                let end = ty.span();
                Some(Pattern::IsType(ty, start.merge(end)))
            }
            TokenKind::Int(n) => {
                self.advance();
                if matches!(self.kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                    let inc = matches!(self.kind(), TokenKind::DotDotEq);
                    self.advance();
                    let (end_val, end_sp) = match self.kind().clone() {
                        TokenKind::Int(m) => (Some(m), self.advance().span),
                        TokenKind::Minus if matches!(self.peek_at(1).kind, TokenKind::Int(_)) => {
                            self.advance();
                            if let TokenKind::Int(m) = self.advance().kind {
                                (Some(-m), self.peek().span)
                            } else {
                                (None, start)
                            }
                        }
                        _ => (None, start),
                    };
                    return Some(Pattern::Range {
                        start: Some(n),
                        end: end_val,
                        inclusive: inc,
                        span: start.merge(end_sp),
                    });
                }
                Some(Pattern::Int(n, start))
            }
            TokenKind::Minus => {
                self.advance();
                if let TokenKind::Int(n) = self.kind().clone() {
                    let esp = self.advance().span;
                    let neg = -n;
                    if matches!(self.kind(), TokenKind::DotDot | TokenKind::DotDotEq) {
                        let inc = matches!(self.kind(), TokenKind::DotDotEq);
                        self.advance();
                        let end_val = if let TokenKind::Int(m) = self.kind().clone() {
                            self.advance();
                            Some(m)
                        } else {
                            None
                        };
                        return Some(Pattern::Range {
                            start: Some(neg),
                            end: end_val,
                            inclusive: inc,
                            span: start.merge(esp),
                        });
                    }
                    return Some(Pattern::Int(neg, start.merge(esp)));
                }
                None
            }
            TokenKind::Float(f) => {
                self.advance();
                Some(Pattern::Float(f, start))
            }
            TokenKind::LBrace => {
                self.advance();
                let mut fields = Vec::new();
                while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
                    let (fnm, fsp) = self.expect_field_name()?;
                    let pat = if self.eat(&TokenKind::Colon) {
                        self.parse_pattern()?
                    } else {
                        Pattern::Ident(fnm.clone(), fsp)
                    };
                    fields.push((fnm, pat));
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                let rb = self.expect(&TokenKind::RBrace, "}")?;
                Some(Pattern::Struct {
                    fields,
                    span: start.merge(rb.span),
                })
            }
            TokenKind::Ident(name) => {
                self.advance();
                // Enum.Variant(...) or Ok(v) / Err(e) / Some(v) / None
                if self.eat(&TokenKind::Dot) {
                    let (var, vsp) = self.expect_ident("枚举变体名")?;
                    let mut bindings = Vec::new();
                    let mut end = vsp;
                    if self.eat(&TokenKind::LParen) {
                        while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                            bindings.push(self.parse_pattern()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        if let Some(rp) = self.expect(&TokenKind::RParen, ")") {
                            end = rp.span;
                        }
                    }
                    return Some(Pattern::Variant {
                        enum_name: Some(name),
                        variant: var,
                        bindings,
                        span: start.merge(end),
                    });
                }
                if matches!(self.kind(), TokenKind::LParen) {
                    self.advance();
                    let mut bindings = Vec::new();
                    while !self.is_eof() && !matches!(self.kind(), TokenKind::RParen) {
                        bindings.push(self.parse_pattern()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    let rp = self.expect(&TokenKind::RParen, ")")?;
                    return Some(Pattern::Variant {
                        enum_name: None,
                        variant: name,
                        bindings,
                        span: start.merge(rp.span),
                    });
                }
                if name == "None" {
                    return Some(Pattern::Variant {
                        enum_name: None,
                        variant: name,
                        bindings: Vec::new(),
                        span: start,
                    });
                }
                Some(Pattern::Ident(name, start))
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E0208",
                    "无效的 match 匹配模式",
                    start,
                ));
                None
            }
        }
    }

    fn parse_array_or_comp(&mut self) -> Option<Expr> {
        let lb = self.expect(&TokenKind::LBracket, "[")?;
        if matches!(self.kind(), TokenKind::RBracket) {
            let rb = self.advance();
            return Some(Expr::new(
                ExprKind::Array(Vec::new()),
                lb.span.merge(rb.span),
            ));
        }

        if self.eat(&TokenKind::DotDotDot) {
            let first = self.parse_expr()?;
            let mut elems = vec![ArrayElem::Spread(first)];
            while self.eat(&TokenKind::Comma) {
                if matches!(self.kind(), TokenKind::RBracket) {
                    break;
                }
                if self.eat(&TokenKind::DotDotDot) {
                    elems.push(ArrayElem::Spread(self.parse_expr()?));
                } else {
                    elems.push(ArrayElem::Single(self.parse_expr()?));
                }
            }
            let rb = self.expect(&TokenKind::RBracket, "]")?;
            return Some(Expr::new(ExprKind::Array(elems), lb.span.merge(rb.span)));
        }

        let first = self.parse_expr()?;
        // List comprehension: `[expr for var in iter (if cond)?]`
        if self.eat(&TokenKind::For) {
            let (var, _) = self.expect_ident("推导式变量")?;
            self.expect(&TokenKind::In, "in")?;
            let iter = self.parse_expr()?;
            let cond = if self.eat(&TokenKind::If) {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            let rb = self.expect(&TokenKind::RBracket, "]")?;
            return Some(Expr::new(
                ExprKind::ListComp {
                    elem: Box::new(first),
                    var,
                    iter: Box::new(iter),
                    cond,
                },
                lb.span.merge(rb.span),
            ));
        }

        let mut elems = vec![ArrayElem::Single(first)];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.kind(), TokenKind::RBracket) {
                break;
            }
            if self.eat(&TokenKind::DotDotDot) {
                elems.push(ArrayElem::Spread(self.parse_expr()?));
            } else {
                elems.push(ArrayElem::Single(self.parse_expr()?));
            }
        }
        let rb = self.expect(&TokenKind::RBracket, "]")?;
        Some(Expr::new(ExprKind::Array(elems), lb.span.merge(rb.span)))
    }

    fn parse_map_literal(&mut self) -> Option<Expr> {
        let start = self.advance().span; // #{
        let mut entries = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            let key = if matches!(self.kind(), TokenKind::Ident(_))
                && matches!(self.peek_at(1).kind, TokenKind::Colon)
            {
                let (k, ksp) = self.expect_ident("Map 键")?;
                Expr::new(ExprKind::String(k), ksp)
            } else {
                self.parse_expr()?
            };
            self.expect(&TokenKind::Colon, ":")?;
            let val = self.parse_expr()?;
            entries.push((key, val));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(Expr::new(ExprKind::Map(entries), start.merge(rb.span)))
    }

    fn parse_object_literal(&mut self, type_name: Option<String>, start: Span) -> Option<Expr> {
        self.expect(&TokenKind::LBrace, "{")?;
        let mut fields = Vec::new();
        while !self.is_eof() && !matches!(self.kind(), TokenKind::RBrace) {
            let fstart = self.peek().span;
            if self.eat(&TokenKind::DotDotDot) {
                let e = self.parse_expr()?;
                let end = e.span;
                fields.push(ObjectFieldInit::Spread {
                    expr: e,
                    span: fstart.merge(end),
                });
            } else {
                let (fname, fsp) = self.expect_field_name()?;
                let (val, end) = if self.eat(&TokenKind::Colon) {
                    let v = self.parse_expr()?;
                    let e = v.span;
                    (v, e)
                } else {
                    // JS shorthand `{ id, name }`
                    (Expr::new(ExprKind::Ident(fname.clone()), fsp), fsp)
                };
                fields.push(ObjectFieldInit::Field {
                    name: fname,
                    value: val,
                    span: fstart.merge(end),
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let rb = self.expect(&TokenKind::RBrace, "}")?;
        Some(Expr::new(
            ExprKind::Object { type_name, fields },
            start.merge(rb.span),
        ))
    }
}

fn infix_binding_power(kind: &TokenKind) -> Option<(BinaryOp, u8, u8)> {
    let pair = match kind {
        TokenKind::Pipe => (BinaryOp::Pipe, 4, 5),
        TokenKind::TryPipe => (BinaryOp::TryPipe, 4, 5),
        TokenKind::ParPipe => (BinaryOp::ParPipe, 4, 5),
        TokenKind::Compose => (BinaryOp::Compose, 5, 6),
        TokenKind::QuestionQ => (BinaryOp::NullCoalesce, 6, 7),
        TokenKind::BarBar => (BinaryOp::Or, 7, 8),
        TokenKind::AmpAmp => (BinaryOp::And, 9, 10),
        TokenKind::EqEq => (BinaryOp::Eq, 11, 12),
        TokenKind::BangEq => (BinaryOp::Neq, 11, 12),
        TokenKind::Lt => (BinaryOp::Lt, 12, 13),
        TokenKind::LtEq => (BinaryOp::Lte, 12, 13),
        TokenKind::Gt => (BinaryOp::Gt, 12, 13),
        TokenKind::GtEq => (BinaryOp::Gte, 12, 13),
        TokenKind::DotDot => (BinaryOp::Range, 13, 14),
        TokenKind::DotDotEq => (BinaryOp::RangeInc, 13, 14),
        TokenKind::Plus => (BinaryOp::Add, 14, 15),
        TokenKind::Minus => (BinaryOp::Sub, 14, 15),
        TokenKind::Star => (BinaryOp::Mul, 16, 17),
        TokenKind::Slash => (BinaryOp::Div, 16, 17),
        TokenKind::Percent => (BinaryOp::Mod, 16, 17),
        _ => return None,
    };
    Some(pair)
}

fn pattern_span(p: &Pattern) -> Span {
    match p {
        Pattern::Wildcard(s)
        | Pattern::Ident(_, s)
        | Pattern::Int(_, s)
        | Pattern::Float(_, s)
        | Pattern::Bool(_, s)
        | Pattern::String(_, s)
        | Pattern::Null(s)
        | Pattern::Range { span: s, .. }
        | Pattern::Or(_, s)
        | Pattern::IsType(_, s)
        | Pattern::Variant { span: s, .. }
        | Pattern::Struct { span: s, .. } => *s,
    }
}
