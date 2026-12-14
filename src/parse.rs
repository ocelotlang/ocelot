use crate::ast::*;
use crate::diag::Diagnostics;
use crate::lex::{Token, TokenKind};
use crate::source::Span;

pub struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    diags: &'a mut Diagnostics,
}

struct RawParam {
    name: String,
    name_span: Span,
    ty: Option<TypeExpr>,
    variadic: bool,
    span: Span,
}

struct ParsedBranch {
    cond: Expr,
    pattern: Option<Pattern>,
    body: Vec<Stmt>,
}

pub fn parse(tokens: Vec<Token>, diags: &mut Diagnostics) -> Module {
    let mut parser = Parser {
        tokens,
        pos: 0,
        diags,
    };
    parser.parse_module()
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos.min(self.tokens.len() - 1)].kind
    }

    fn peek_token(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_at(&self, n: usize) -> &TokenKind {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind
    }

    fn span(&self) -> Span {
        self.peek_token().span
    }

    fn bump(&mut self) -> Token {
        let token = self.tokens[self.pos.min(self.tokens.len() - 1)].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        token
    }

    fn at(&self, kind: &TokenKind) -> bool {
        self.peek() == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> bool {
        if self.eat(kind) {
            true
        } else {
            let span = self.span();
            self.diags.items.push(crate::diag::Diagnostic::error(
                "E0100",
                format!("expected {}, found {}", what, describe(self.peek())),
                span,
            ));
            false
        }
    }

    fn expect_ident(&mut self, what: &str) -> (String, Span) {
        let span = self.span();
        match self.peek().clone() {
            TokenKind::Ident(name) => {
                self.bump();
                (name, span)
            }
            TokenKind::SelfKw => {
                self.bump();
                ("Self".into(), span)
            }
            other => {
                self.diags.items.push(crate::diag::Diagnostic::error(
                    "E0101",
                    format!("expected {}, found {}", what, describe(&other)),
                    span,
                ));
                ("<error>".into(), span)
            }
        }
    }

    fn expect_qualified_ident(&mut self, what: &str) -> (String, Span) {
        let (mut name, mut span) = self.expect_ident(what);
        while self.eat(&TokenKind::Dot) {
            let (part, part_span) = self.expect_ident(what);
            name.push('.');
            name.push_str(&part);
            span = span.merge(part_span);
        }
        (name, span)
    }

    fn expect_member_name(&mut self) -> (String, Span) {
        let span = self.span();
        match self.peek().clone() {
            TokenKind::Ident(name) => {
                self.bump();
                (name, span)
            }
            other => {
                let text = token_text(&other);
                if !text.is_empty() {
                    self.bump();
                    (text.to_string(), span)
                } else {
                    self.diags.items.push(crate::diag::Diagnostic::error(
                        "E0101",
                        format!("expected member name, found {}", describe(&other)),
                        span,
                    ));
                    ("<error>".into(), span)
                }
            }
        }
    }

    fn skip_newlines(&mut self) {
        while self.at(&TokenKind::Newline) {
            self.bump();
        }
    }

    fn parse_module(&mut self) -> Module {
        let mut module = Module {
            items: Vec::new(),
            stmts: Vec::new(),
        };
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Eof) {
                break;
            }
            let before = self.pos;
            self.parse_top_entry(&mut module.items, &mut module.stmts);
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        module
    }

    fn parse_top_entry(&mut self, items: &mut Vec<Item>, stmts: &mut Vec<Stmt>) {
        match self.peek() {
            TokenKind::Extern => {
                items.extend(self.parse_extern_items(false));
                return;
            }
            TokenKind::Export if self.peek_at(1) == &TokenKind::Extern => {
                self.bump();
                items.extend(self.parse_extern_items(true));
                return;
            }
            TokenKind::Static if self.peek_at(1) == &TokenKind::If => {
                items.push(Item::TopIf(self.parse_top_if()));
                return;
            }
            _ => {}
        }
        if self.is_exported_bulk_const_start() {
            self.bump();
            items.extend(
                self.parse_bulk_const(true)
                    .into_iter()
                    .map(Item::Const),
            );
            return;
        }
        if self.is_bulk_const_start() {
            items.extend(
                self.parse_bulk_const(false)
                    .into_iter()
                    .map(Item::Const),
            );
            return;
        }
        if self.is_bulk_var_start() {
            stmts.extend(self.parse_bulk_var());
            return;
        }
        if starts_item(self.peek(), self.peek_at(1)) {
            if let Some(item) = self.parse_item() {
                items.push(item);
            }
        } else if let Some(stmt) = self.parse_stmt() {
            stmts.push(stmt);
        }
    }

    fn parse_item(&mut self) -> Option<Item> {
        let start = self.span();
        match self.peek().clone() {
            TokenKind::Const => self.parse_const(false, start).map(Item::Const),
            TokenKind::Test => self.parse_test().map(Item::Test),
            TokenKind::Type => self.parse_struct(false).map(Item::Struct),
            TokenKind::Enum => self.parse_enum(false).map(Item::Enum),
            TokenKind::Trait => self.parse_trait(false).map(Item::Trait),
            TokenKind::Inst => self.parse_inst().map(Item::Inst),
            TokenKind::Import | TokenKind::Use => self.parse_use().map(Item::Use),
            TokenKind::Export => {
                self.bump();
                match self.peek() {
                    TokenKind::Const => self.parse_const(true, start).map(Item::Const),
                    TokenKind::Fn => self.parse_fn(false, false, true, start).map(Item::Fn),
                    TokenKind::Type => self.parse_struct(true).map(Item::Struct),
                    TokenKind::Enum => self.parse_enum(true).map(Item::Enum),
                    TokenKind::Trait => self.parse_trait(true).map(Item::Trait),
                    TokenKind::Extern => self.parse_extern_items(true).into_iter().next(),
                    _ => {
                        self.error_here(
                            "expected `const`, `fn`, `type`, `enum`, `trait` or `extern` after `export`",
                        );
                        None
                    }
                }
            }
            TokenKind::Fn => self.parse_fn(false, false, false, start).map(Item::Fn),
            TokenKind::Pure => {
                self.bump();
                if self.at(&TokenKind::Fn) {
                    self.parse_fn(true, false, false, start).map(Item::Fn)
                } else {
                    self.error_here("expected `fn` after `pure`");
                    None
                }
            }
            TokenKind::Static => {
                if self.peek_at(1) == &TokenKind::If {
                    Some(Item::TopIf(self.parse_top_if()))
                } else {
                    self.bump();
                    if self.at(&TokenKind::Fn) {
                        self.parse_fn(false, true, false, start).map(Item::Fn)
                    } else {
                        self.error_here("expected `fn` after `static`");
                        None
                    }
                }
            }
            TokenKind::Extern => self.parse_extern_items(false).into_iter().next(),
            _ => {
                self.error_here("expected an item declaration");
                self.skip_statement();
                None
            }
        }
    }

    fn parse_extern_items(&mut self, is_exported: bool) -> Vec<Item> {
        let start = self.span();
        self.expect(&TokenKind::Extern, "`extern`");
        let abi = match self.peek().clone() {
            TokenKind::Str(s) => {
                self.bump();
                s
            }
            _ => "C".into(),
        };
        let library = if self.at(&TokenKind::Ident("from".into())) {
            self.bump();
            match self.peek().clone() {
                TokenKind::Str(s) => {
                    self.bump();
                    Some(s)
                }
                _ => {
                    self.error_here("expected a library name after `from`");
                    None
                }
            }
        } else {
            None
        };
        if self.eat(&TokenKind::Colon) {
            let block = self.parse_extern_block(&abi, library.as_deref(), start, is_exported);
            return block.into_iter().map(Item::Extern).collect();
        }
        vec![Item::Extern(self.parse_extern_fn(
            &abi,
            library.clone(),
            is_exported,
            start,
        ))]
    }

    fn parse_extern_block(
        &mut self,
        abi: &str,
        library: Option<&str>,
        start: Span,
        is_exported: bool,
    ) -> Vec<ExternItem> {
        let mut out = Vec::new();
        if !self.expect(&TokenKind::Newline, "newline") {
            return out;
        }
        self.skip_newlines();
        if !self.expect(&TokenKind::Indent, "indented extern block") {
            return out;
        }
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            if self.at(&TokenKind::Fn) {
                out.push(self.parse_extern_fn(
                    abi,
                    library.map(str::to_string),
                    is_exported,
                    start,
                ));
            } else {
                self.error_here("expected `fn` in extern block");
                self.skip_statement();
            }
        }
        self.eat(&TokenKind::Dedent);
        out
    }

    fn parse_extern_fn(
        &mut self,
        abi: &str,
        library: Option<String>,
        is_exported: bool,
        outer: Span,
    ) -> ExternItem {
        let start = self.span();
        self.expect(&TokenKind::Fn, "`fn`");
        let (name, name_span) = self.expect_ident("function name");
        let (params, variadic) = if self.at(&TokenKind::LParen) {
            let mut raw = self.parse_raw_group();
            let variadic = raw.last().map(|p| p.name == "...").unwrap_or(false);
            if variadic {
                raw.pop();
            }
            (self.raw_to_params(raw), variadic)
        } else {
            (Vec::new(), false)
        };
        let ret = if self.at(&TokenKind::Newline)
            || self.at(&TokenKind::Dedent)
            || self.at(&TokenKind::Eof)
            || (self.at(&TokenKind::Colon) && self.peek_at(1) == &TokenKind::Colon)
        {
            None
        } else {
            Some(self.parse_type_expr())
        };
        let (symbol, symbol_span) =
            if self.at(&TokenKind::Colon) && self.peek_at(1) == &TokenKind::Colon {
                self.bump();
                self.bump();
                let span = self.span();
                match self.peek().clone() {
                    TokenKind::Str(s) => {
                        self.bump();
                        (s, span)
                    }
                    _ => {
                        self.error_here("expected a symbol name after `::`");
                        (name.clone(), name_span)
                    }
                }
            } else {
                (name.clone(), name_span)
            };
        self.end_line();
        ExternItem {
            name,
            name_span,
            symbol,
            symbol_span,
            abi: abi.to_string(),
            library,
            params,
            variadic,
            is_exported,
            ret,
            span: outer.merge(start).merge(symbol_span),
        }
    }

    fn parse_top_if(&mut self) -> TopIf {
        let start = self.span();
        self.expect(&TokenKind::Static, "`static`");
        self.expect(&TokenKind::If, "`if`");
        let cond = self.parse_expr();
        self.expect(&TokenKind::Colon, "`:`");
        let block = self.parse_top_block();
        let mut branches = vec![(cond, block)];
        while self.at(&TokenKind::Elif) {
            self.bump();
            let cond = self.parse_expr();
            self.expect(&TokenKind::Colon, "`:`");
            branches.push((cond, self.parse_top_block()));
        }
        let else_body = if self.at(&TokenKind::Else) {
            self.bump();
            self.expect(&TokenKind::Colon, "`:`");
            Some(self.parse_top_block())
        } else {
            None
        };
        TopIf {
            branches,
            else_body,
            span: start,
        }
    }

    fn parse_top_block(&mut self) -> TopBlock {
        let mut block = TopBlock::default();
        if !self.expect(&TokenKind::Newline, "newline") {
            return block;
        }
        self.skip_newlines();
        if !self.expect(&TokenKind::Indent, "indented block") {
            return block;
        }
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let before = self.pos;
            self.parse_top_entry(&mut block.items, &mut block.stmts);
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        self.eat(&TokenKind::Dedent);
        block
    }

    fn error_here(&mut self, msg: impl Into<String>) {
        let span = self.span();
        self.diags
            .items
            .push(crate::diag::Diagnostic::error("E0102", msg, span));
    }

    fn skip_statement(&mut self) {
        let mut depth = 0usize;
        loop {
            match self.peek() {
                TokenKind::Eof => break,
                TokenKind::Newline if depth == 0 => {
                    self.bump();
                    break;
                }
                TokenKind::Indent | TokenKind::LParen | TokenKind::LBracket => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::Dedent | TokenKind::RParen | TokenKind::RBracket => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    self.bump();
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn parse_const(&mut self, is_exported: bool, start: Span) -> Option<ConstItem> {
        self.expect(&TokenKind::Const, "`const`");
        Some(self.parse_const_decl(start, is_exported))
    }

    fn parse_const_decl(&mut self, start: Span, is_exported: bool) -> ConstItem {
        let (name, name_span) = self.expect_ident("constant name");
        let ty = if self.at(&TokenKind::Assign) || self.at(&TokenKind::Newline) {
            None
        } else {
            Some(self.parse_type_expr())
        };
        self.expect(&TokenKind::Assign, "`=`");
        let value = self.parse_expr();
        let span = start.merge(value.span);
        self.end_line();
        ConstItem {
            name,
            name_span,
            ty,
            value,
            is_exported,
            span,
        }
    }

    fn is_bulk_const_start(&self) -> bool {
        self.at(&TokenKind::Const) && self.peek_at(1) == &TokenKind::Colon
    }

    fn is_exported_bulk_const_start(&self) -> bool {
        self.at(&TokenKind::Export)
            && self.peek_at(1) == &TokenKind::Const
            && self.peek_at(2) == &TokenKind::Colon
    }

    fn is_bulk_var_start(&self) -> bool {
        self.at(&TokenKind::Var) && self.peek_at(1) == &TokenKind::Colon
    }

    fn parse_bulk_const(&mut self, is_exported: bool) -> Vec<ConstItem> {
        self.expect(&TokenKind::Const, "`const`");
        self.expect(&TokenKind::Colon, "`:`");
        let mut out = Vec::new();
        if !self.expect(&TokenKind::Newline, "newline") {
            return out;
        }
        self.skip_newlines();
        if !self.expect(&TokenKind::Indent, "indented `const` block") {
            return out;
        }
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let before = self.pos;
            if self.is_exported_bulk_const_start() {
                self.bump();
                out.extend(self.parse_bulk_const(true));
            } else if self.is_bulk_const_start() {
                out.extend(self.parse_bulk_const(is_exported));
            } else {
                let decl_start = self.span();
                out.push(self.parse_const_decl(decl_start, is_exported));
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        self.eat(&TokenKind::Dedent);
        out
    }

    fn parse_use(&mut self) -> Option<UseItem> {
        let start = self.span();
        if !self.eat(&TokenKind::Use) {
            self.eat(&TokenKind::Import);
        }
        let mut path = Vec::new();
        match self.peek().clone() {
            TokenKind::Str(text) => {
                self.bump();
                for part in text.split('/') {
                    if !part.is_empty() {
                        path.push(part.to_string());
                    }
                }
            }
            _ => loop {
                let (part, _) = self.expect_module_part();
                path.push(part);
                if !self.eat(&TokenKind::Slash) {
                    break;
                }
            },
        }
        if path.is_empty() {
            self.error_here("expected a module path after `use`");
        }
        self.end_line();
        Some(UseItem { path, span: start })
    }

    fn expect_module_part(&mut self) -> (String, Span) {
        let span = self.span();
        if self.at(&TokenKind::Dot) {
            let mut part = String::new();
            while self.eat(&TokenKind::Dot) {
                part.push('.');
            }
            return (part, span);
        }
        self.expect_ident("module path")
    }

    fn parse_test(&mut self) -> Option<TestItem> {
        let start = self.span();
        self.expect(&TokenKind::Test, "`test`");
        let (name, name_span) = match self.peek().clone() {
            TokenKind::Str(s) => {
                let span = self.span();
                self.bump();
                (s, span)
            }
            _ => self.expect_ident("test name"),
        };
        self.expect(&TokenKind::Colon, "`:`");
        let body = self.parse_indented_block();
        Some(TestItem {
            name,
            name_span,
            body,
            span: start,
        })
    }

    fn parse_struct(&mut self, is_exported: bool) -> Option<StructItem> {
        let start = self.span();
        self.expect(&TokenKind::Type, "`type`");
        let (name, name_span) = self.expect_ident("type name");
        let generics = if self.at(&TokenKind::LParen) {
            self.parse_generic_group()
        } else {
            Vec::new()
        };
        self.expect(&TokenKind::Colon, "`:`");
        self.expect(&TokenKind::Newline, "newline");
        self.expect(&TokenKind::Indent, "indented type body");
        let mut fields = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let field_start = self.span();
            let (fname, fname_span) = self.expect_ident("field name");
            let ty = self.parse_type_expr();
            fields.push(FieldItem {
                name: fname,
                name_span: fname_span,
                ty,
                span: field_start,
            });
            self.end_line();
        }
        self.eat(&TokenKind::Dedent);
        Some(StructItem {
            name,
            name_span,
            generics,
            fields,
            is_exported,
            span: start,
        })
    }

    fn parse_enum(&mut self, is_exported: bool) -> Option<EnumItem> {
        let start = self.span();
        self.expect(&TokenKind::Enum, "`enum`");
        let (name, name_span) = self.expect_ident("enum name");
        let generics = if self.at(&TokenKind::LParen) {
            self.parse_generic_group()
        } else {
            Vec::new()
        };
        self.expect(&TokenKind::Colon, "`:`");
        self.expect(&TokenKind::Newline, "newline");
        self.expect(&TokenKind::Indent, "indented enum body");
        let mut variants = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let vstart = self.span();
            let (vname, vname_span) = self.expect_ident("variant name");
            let payload = if self.eat(&TokenKind::LParen) {
                let ty = self.parse_type_expr();
                self.expect(&TokenKind::RParen, "`)`");
                Some(ty)
            } else {
                None
            };
            variants.push(EnumVariant {
                name: vname,
                name_span: vname_span,
                payload,
                span: vstart,
            });
            self.end_line();
        }
        self.eat(&TokenKind::Dedent);
        Some(EnumItem {
            name,
            name_span,
            generics,
            variants,
            is_exported,
            span: start,
        })
    }

    fn parse_trait(&mut self, is_exported: bool) -> Option<TraitItem> {
        let start = self.span();
        self.expect(&TokenKind::Trait, "`trait`");
        let (name, name_span) = self.expect_ident("trait name");
        let generics = if self.at(&TokenKind::LParen) {
            self.parse_generic_group()
        } else {
            Vec::new()
        };
        self.expect(&TokenKind::Colon, "`:`");
        self.expect(&TokenKind::Newline, "newline");
        self.expect(&TokenKind::Indent, "indented trait body");
        let mut methods = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let method_start = self.span();
            let mut is_pure = false;
            let mut is_static = false;
            if self.eat(&TokenKind::Pure) {
                is_pure = true;
            }
            if self.eat(&TokenKind::Static) {
                is_static = true;
            }
            if self.at(&TokenKind::Fn) {
                if let Some(f) = self.parse_fn(is_pure, is_static, false, method_start) {
                    methods.push(f);
                }
            } else {
                self.skip_statement();
            }
        }
        self.eat(&TokenKind::Dedent);
        Some(TraitItem {
            name,
            name_span,
            generics,
            methods,
            is_exported,
            span: start,
        })
    }

    fn parse_inst(&mut self) -> Option<InstItem> {
        let start = self.span();
        self.expect(&TokenKind::Inst, "`inst`");
        let (trait_name, trait_span) = self.expect_qualified_ident("trait name");
        if !self.expect(&TokenKind::Ident("of".into()), "`of`") {
            self.skip_statement();
            return None;
        }
        let target = self.parse_type_expr();
        let where_clauses = if self.eat(&TokenKind::Where) {
            self.parse_where_clauses()
        } else {
            Vec::new()
        };
        self.expect(&TokenKind::Colon, "`:`");
        self.expect(&TokenKind::Newline, "newline");
        self.expect(&TokenKind::Indent, "indented instance body");
        let mut methods = Vec::new();
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let method_start = self.span();
            let mut is_pure = false;
            let mut is_static = false;
            if self.eat(&TokenKind::Pure) {
                is_pure = true;
            }
            if self.eat(&TokenKind::Static) {
                is_static = true;
            }
            if self.at(&TokenKind::Fn) {
                if let Some(f) = self.parse_fn(is_pure, is_static, false, method_start) {
                    methods.push(f);
                }
            } else {
                self.skip_statement();
            }
        }
        self.eat(&TokenKind::Dedent);
        Some(InstItem {
            trait_name,
            trait_span,
            target,
            generics: Vec::new(),
            where_clauses,
            methods,
            span: start,
        })
    }

    fn parse_fn(
        &mut self,
        is_pure: bool,
        is_static: bool,
        is_exported: bool,
        start: Span,
    ) -> Option<FnItem> {
        self.expect(&TokenKind::Fn, "`fn`");
        let (name, name_span) = self.expect_ident("function name");
        let mut generics = Vec::new();
        let mut params = Vec::new();
        if self.at(&TokenKind::LParen) {
            let first = self.parse_raw_group();
            if self.at(&TokenKind::LParen) {
                generics = first
                    .into_iter()
                    .map(|p| GenericParam {
                        name: p.name,
                        name_span: p.name_span,
                        value_ty: p.ty,
                        is_variadic: p.variadic,
                        span: p.span,
                    })
                    .collect();
                let second = self.parse_raw_group();
                params = self.raw_to_params(second);
            } else {
                params = self.raw_to_params(first);
            }
        }
        let ret = if self.at(&TokenKind::Colon)
            || self.at(&TokenKind::Arrow)
            || self.at(&TokenKind::Where)
            || self.at(&TokenKind::Newline)
            || self.at(&TokenKind::Eof)
        {
            None
        } else {
            Some(self.parse_type_expr())
        };
        let where_clauses = if self.eat(&TokenKind::Where) {
            self.parse_where_clauses()
        } else {
            Vec::new()
        };
        let body = if self.eat(&TokenKind::Arrow) {
            let expr = self.parse_expr();
            let span = expr.span;
            self.end_line();
            Some(vec![Stmt::Return {
                value: Some(expr),
                span,
            }])
        } else if self.eat(&TokenKind::Colon) {
            Some(self.parse_indented_block())
        } else {
            None
        };
        Some(FnItem {
            name,
            name_span,
            generics,
            params,
            ret,
            where_clauses,
            body,
            is_pure,
            is_static,
            is_exported,
            span: start,
        })
    }

    fn raw_to_params(&mut self, raw: Vec<RawParam>) -> Vec<Param> {
        let mut params = Vec::new();
        let mut pending: Vec<(String, Span, Span)> = Vec::new();
        for p in raw {
            match p.ty {
                Some(ty) => {
                    for (name, name_span, span) in pending.drain(..) {
                        params.push(Param {
                            name,
                            name_span,
                            ty: ty.clone(),
                            is_variadic: false,
                            span,
                        });
                    }
                    params.push(Param {
                        name: p.name,
                        name_span: p.name_span,
                        ty,
                        is_variadic: p.variadic,
                        span: p.span,
                    });
                }
                None => pending.push((p.name, p.name_span, p.span)),
            }
        }
        for (name, name_span, _) in pending {
            self.diags.items.push(crate::diag::Diagnostic::error(
                "E0103",
                format!("parameter `{}` is missing a type", name),
                name_span,
            ));
        }
        params
    }

    fn parse_raw_group(&mut self) -> Vec<RawParam> {
        let mut out = Vec::new();
        if !self.expect(&TokenKind::LParen, "`(`") {
            return out;
        }
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            if self.at(&TokenKind::Ellipsis) {
                let span = self.span();
                self.bump();
                out.push(RawParam {
                    name: "...".into(),
                    name_span: span,
                    ty: None,
                    variadic: true,
                    span,
                });
                break;
            }
            let start = self.span();
            let (name, name_span) = self.expect_ident("parameter name");
            if self.eat(&TokenKind::Ellipsis) {
                out.push(RawParam {
                    name,
                    name_span,
                    ty: None,
                    variadic: true,
                    span: start,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                continue;
            }
            let ty = if self.at(&TokenKind::Comma)
                || self.at(&TokenKind::RParen)
                || self.at(&TokenKind::Newline)
            {
                None
            } else {
                Some(self.parse_type_expr())
            };
            let variadic = self.eat(&TokenKind::Ellipsis);
            out.push(RawParam {
                name,
                name_span,
                ty,
                variadic,
                span: start,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`");
        out
    }

    fn parse_generic_group(&mut self) -> Vec<GenericParam> {
        self.parse_raw_group()
            .into_iter()
            .map(|p| GenericParam {
                name: p.name,
                name_span: p.name_span,
                value_ty: p.ty,
                is_variadic: p.variadic,
                span: p.span,
            })
            .collect()
    }

    fn parse_where_clauses(&mut self) -> Vec<WhereClause> {
        let mut out = Vec::new();
        loop {
            let (param, param_span) = self.expect_ident("type parameter");
            self.eat(&TokenKind::Ellipsis);
            self.expect(&TokenKind::Colon, "`:`");
            if self.at(&TokenKind::Fn) {
                let sig = self.parse_type_expr();
                let trait_span = sig.span;
                out.push(WhereClause {
                    param,
                    param_span,
                    trait_name: String::new(),
                    trait_span,
                    fn_sig: Some(sig),
                });
            } else {
                let (trait_name, trait_span) = self.expect_qualified_ident("trait name");
                out.push(WhereClause {
                    param,
                    param_span,
                    trait_name,
                    trait_span,
                    fn_sig: None,
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        out
    }

    fn parse_indented_block(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        if !self.expect(&TokenKind::Newline, "newline") {
            return stmts;
        }
        self.skip_newlines();
        if !self.expect(&TokenKind::Indent, "indented block") {
            return stmts;
        }
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let before = self.pos;
            if self.is_bulk_var_start() {
                stmts.extend(self.parse_bulk_var());
            } else if let Some(stmt) = self.parse_stmt() {
                stmts.push(stmt);
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        self.eat(&TokenKind::Dedent);
        stmts
    }

    fn end_line(&mut self) {
        if self.at(&TokenKind::Newline) {
            self.bump();
        } else if !self.at(&TokenKind::Dedent) && !self.at(&TokenKind::Eof) {
            self.error_here("expected end of line");
            self.skip_statement();
        }
    }

    fn parse_var_decl(&mut self, start: Span) -> Stmt {
        let (name, name_span) = self.expect_ident("variable name");
        let ty = if self.at(&TokenKind::Assign) || self.at(&TokenKind::Newline) {
            None
        } else {
            Some(self.parse_type_expr())
        };
        let value = if self.eat(&TokenKind::Assign) {
            Some(self.parse_expr())
        } else {
            None
        };
        let else_body = if self.at(&TokenKind::Else) {
            self.bump();
            self.expect(&TokenKind::Colon, "`:`");
            Some(self.parse_indented_block())
        } else {
            None
        };
        if else_body.is_none() {
            self.end_line();
        }
        Stmt::Var {
            name,
            name_span,
            ty,
            value,
            else_body,
            span: start,
        }
    }

    fn parse_bulk_var(&mut self) -> Vec<Stmt> {
        self.bump();
        self.expect(&TokenKind::Colon, "`:`");
        let mut out = Vec::new();
        if !self.expect(&TokenKind::Newline, "newline") {
            return out;
        }
        self.skip_newlines();
        if !self.expect(&TokenKind::Indent, "indented `var` block") {
            return out;
        }
        loop {
            self.skip_newlines();
            if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                break;
            }
            let before = self.pos;
            if self.is_bulk_var_start() {
                out.extend(self.parse_bulk_var());
            } else {
                let start = self.span();
                out.push(self.parse_var_decl(start));
            }
            if self.pos == before {
                self.bump();
            }
            self.skip_newlines();
        }
        self.eat(&TokenKind::Dedent);
        out
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        let start = self.span();
        match self.peek().clone() {
            TokenKind::Var => {
                self.bump();
                Some(self.parse_var_decl(start))
            }
            TokenKind::Return => {
                self.bump();
                let value = if self.at(&TokenKind::Newline)
                    || self.at(&TokenKind::Dedent)
                    || self.at(&TokenKind::Eof)
                {
                    None
                } else {
                    Some(self.parse_expr())
                };
                let span = value.as_ref().map(|v| start.merge(v.span)).unwrap_or(start);
                self.end_line();
                Some(Stmt::Return { value, span })
            }
            TokenKind::If => Some(self.parse_if(false)),
            TokenKind::For => Some(self.parse_for(false)),
            TokenKind::Match => Some(self.parse_match()),
            TokenKind::Par => Some(self.parse_par()),
            TokenKind::With => Some(self.parse_with()),
            TokenKind::Defer => {
                self.bump();
                let body = if self.eat(&TokenKind::Colon) {
                    self.parse_indented_block()
                } else {
                    match self.parse_stmt() {
                        Some(stmt) => vec![stmt],
                        None => Vec::new(),
                    }
                };
                let span = start.merge(self.span());
                Some(Stmt::Defer { body, span })
            }
            TokenKind::Static => {
                if self.peek_at(1) == &TokenKind::If {
                    self.bump();
                    Some(self.parse_if(true))
                } else if self.peek_at(1) == &TokenKind::For {
                    self.bump();
                    Some(self.parse_for(true))
                } else if self.peek_at(1) == &TokenKind::Assert {
                    self.bump();
                    Some(self.parse_static_assert(start))
                } else {
                    let expr = self.parse_expr();
                    self.end_line();
                    Some(Stmt::Expr(expr))
                }
            }
            TokenKind::Comptime => {
                if self.peek_at(1) == &TokenKind::If {
                    self.bump();
                    Some(self.parse_if(true))
                } else if self.peek_at(1) == &TokenKind::For {
                    self.bump();
                    Some(self.parse_for(true))
                } else if self.peek_at(1) == &TokenKind::Assert {
                    self.bump();
                    Some(self.parse_static_assert(start))
                } else {
                    let expr = self.parse_expr();
                    self.end_line();
                    Some(Stmt::Expr(expr))
                }
            }
            TokenKind::Break => {
                self.bump();
                self.end_line();
                Some(Stmt::Break { span: start })
            }
            TokenKind::Continue => {
                self.bump();
                self.end_line();
                Some(Stmt::Continue { span: start })
            }
            TokenKind::Pass => {
                self.bump();
                self.end_line();
                Some(Stmt::Pass { span: start })
            }
            TokenKind::Assert => {
                self.bump();
                let cond = self.parse_expr();
                let span = start.merge(cond.span);
                self.end_line();
                Some(Stmt::Assert { cond, span })
            }
            TokenKind::Task => {
                self.bump();
                self.expect(&TokenKind::Colon, "`:`");
                let expr = self.parse_expr();
                self.end_line();
                Some(Stmt::Expr(expr))
            }
            TokenKind::Ident(name) if name == "print" && self.peek_at(1) != &TokenKind::LParen => {
                self.bump();
                let arg = self.parse_expr();
                let span = start.merge(arg.span);
                self.end_line();
                let callee = Expr {
                    kind: ExprKind::Var("print".into()),
                    span: start,
                };
                Some(Stmt::Expr(Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(callee),
                        args: vec![arg],
                    },
                    span,
                }))
            }
            _ => {
                let target = self.parse_expr();
                let op = match self.peek() {
                    TokenKind::Assign => Some(AssignOp::Assign),
                    TokenKind::PlusEq => Some(AssignOp::Add),
                    TokenKind::MinusEq => Some(AssignOp::Sub),
                    TokenKind::StarEq => Some(AssignOp::Mul),
                    TokenKind::SlashEq => Some(AssignOp::Div),
                    TokenKind::PercentEq => Some(AssignOp::Rem),
                    _ => None,
                };
                if let Some(op) = op {
                    self.bump();
                    let value = self.parse_expr();
                    let span = start.merge(value.span);
                    self.end_line();
                    Some(Stmt::Assign {
                        target,
                        op,
                        value,
                        span,
                    })
                } else {
                    self.end_line();
                    Some(Stmt::Expr(target))
                }
            }
        }
    }

    fn parse_static_assert(&mut self, start: Span) -> Stmt {
        self.expect(&TokenKind::Assert, "`assert`");
        let cond = self.parse_expr();
        let span = start.merge(cond.span);
        self.end_line();
        Stmt::StaticAssert { cond, span }
    }

    fn parse_if(&mut self, is_static: bool) -> Stmt {
        let start = self.span();
        self.expect(&TokenKind::If, "`if`");
        let mut branches: Vec<ParsedBranch> = Vec::new();
        let mut cond = self.parse_expr();
        loop {
            let (value, pattern) = if is_static {
                (cond, None)
            } else {
                match Self::split_is_pattern(&cond) {
                    Some((value, pattern)) => (value, Some(pattern)),
                    None => (cond, None),
                }
            };
            self.expect(&TokenKind::Colon, "`:`");
            let body = self.parse_indented_block();
            branches.push(ParsedBranch {
                cond: value,
                pattern,
                body,
            });
            if !self.at(&TokenKind::Elif) {
                break;
            }
            self.bump();
            cond = self.parse_expr();
        }
        let else_body = if self.at(&TokenKind::Else) {
            self.bump();
            self.expect(&TokenKind::Colon, "`:`");
            Some(self.parse_indented_block())
        } else {
            None
        };
        if is_static {
            let branches = branches
                .into_iter()
                .map(|branch| (branch.cond, branch.body))
                .collect();
            return Stmt::StaticIf {
                branches,
                else_body,
                span: start,
            };
        }
        if branches.iter().all(|branch| branch.pattern.is_none()) {
            let branches = branches
                .into_iter()
                .map(|branch| (branch.cond, branch.body))
                .collect();
            return Stmt::If {
                branches,
                else_body,
                span: start,
            };
        }
        let mut tail = else_body;
        for branch in branches.into_iter().rev() {
            let span = branch.cond.span;
            let stmt = match branch.pattern {
                Some(pattern) => Stmt::Match {
                    value: branch.cond,
                    arms: vec![
                        MatchArm {
                            pattern,
                            body: branch.body,
                            span,
                        },
                        MatchArm {
                            pattern: Pattern::Wildcard { span },
                            body: tail.unwrap_or_default(),
                            span,
                        },
                    ],
                    span,
                },
                None => Stmt::If {
                    branches: vec![(branch.cond, branch.body)],
                    else_body: tail,
                    span,
                },
            };
            tail = Some(vec![stmt]);
        }
        tail.and_then(|mut stmts| stmts.pop())
            .unwrap_or(Stmt::Pass { span: start })
    }

    fn split_is_pattern(cond: &Expr) -> Option<(Expr, Pattern)> {
        let ExprKind::Binary(BinOp::Is, value, pattern) = &cond.kind else {
            return None;
        };
        let pattern = Self::expr_to_pattern(pattern)?;
        Some(((**value).clone(), pattern))
    }

    fn expr_to_pattern(expr: &Expr) -> Option<Pattern> {
        match &expr.kind {
            ExprKind::Var(name) if name == "_" => Some(Pattern::Wildcard { span: expr.span }),
            ExprKind::Var(name) => Some(Pattern::Variant {
                name: name.clone(),
                name_span: expr.span,
                bindings: Vec::new(),
                nested: None,
                span: expr.span,
            }),
            ExprKind::Call { callee, args } => {
                let ExprKind::Var(name) = &callee.kind else {
                    return None;
                };
                let mut bindings = Vec::new();
                let mut nested = None;
                if args.len() == 1 && Self::is_nested_pattern_expr(&args[0]) {
                    nested = Some(Box::new(Self::expr_to_pattern(&args[0])?));
                } else {
                    for arg in args {
                        let ExprKind::Var(binding) = &arg.kind else {
                            return None;
                        };
                        bindings.push((binding.clone(), arg.span));
                    }
                }
                Some(Pattern::Variant {
                    name: name.clone(),
                    name_span: callee.span,
                    bindings,
                    nested,
                    span: expr.span,
                })
            }
            _ => None,
        }
    }

    fn is_nested_pattern_expr(expr: &Expr) -> bool {
        matches!(expr.kind, ExprKind::Call { .. })
    }

    fn parse_for(&mut self, is_static: bool) -> Stmt {
        let start = self.span();
        self.expect(&TokenKind::For, "`for`");
        let is_range =
            matches!(self.peek(), TokenKind::Ident(_)) && self.peek_at(1) == &TokenKind::In;
        if !is_static && !is_range {
            let cond = if self.at(&TokenKind::Colon) {
                Expr {
                    kind: ExprKind::Bool(true),
                    span: start,
                }
            } else {
                self.parse_expr()
            };
            self.expect(&TokenKind::Colon, "`:`");
            let body = self.parse_indented_block();
            return Stmt::While {
                cond,
                body,
                span: start,
            };
        }
        let (var, var_span) = self.expect_ident("loop variable");
        self.expect(&TokenKind::In, "`in`");
        let iter = self.parse_expr();
        self.expect(&TokenKind::Colon, "`:`");
        let body = self.parse_indented_block();
        if is_static {
            Stmt::StaticFor {
                var,
                var_span,
                iter,
                body,
                span: start,
            }
        } else {
            Stmt::For {
                var,
                var_span,
                iter,
                body,
                span: start,
            }
        }
    }

    fn parse_match(&mut self) -> Stmt {
        let start = self.span();
        self.expect(&TokenKind::Match, "`match`");
        let value = self.parse_expr();
        self.expect(&TokenKind::Colon, "`:`");
        if !self.expect(&TokenKind::Newline, "newline") {
            return Stmt::Match {
                value,
                arms: Vec::new(),
                span: start,
            };
        }
        self.skip_newlines();
        let mut arms = Vec::new();
        if self.expect(&TokenKind::Indent, "indented match body") {
            loop {
                self.skip_newlines();
                if self.at(&TokenKind::Dedent) || self.at(&TokenKind::Eof) {
                    break;
                }
                let arm_start = self.span();
                let before = self.pos;
                let pattern = self.parse_pattern();
                self.expect(&TokenKind::Colon, "`:`");
                let body = self.parse_indented_block();
                arms.push(MatchArm {
                    pattern,
                    body,
                    span: arm_start,
                });
                if self.pos == before {
                    self.bump();
                }
                self.skip_newlines();
            }
            self.eat(&TokenKind::Dedent);
        }
        Stmt::Match {
            value,
            arms,
            span: start,
        }
    }

    fn parse_pattern(&mut self) -> Pattern {
        let start = self.span();
        if self.eat(&TokenKind::Underscore) {
            return Pattern::Wildcard { span: start };
        }
        let (name, name_span) = self.expect_ident("pattern name");
        let mut bindings = Vec::new();
        let mut nested: Option<Box<Pattern>> = None;
        let mut end = name_span;
        if self.eat(&TokenKind::LParen) {
            let nested_payload = matches!(self.peek(), TokenKind::Ident(_))
                && matches!(self.peek_at(1), TokenKind::Dot | TokenKind::LParen);
            if nested_payload {
                let inner = self.parse_pattern();
                end = end.merge(self.span());
                nested = Some(Box::new(inner));
            } else {
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    let binding_span = self.span();
                    let binding = if self.eat(&TokenKind::Underscore) {
                        "_".to_string()
                    } else {
                        self.expect_ident("binding name").0
                    };
                    bindings.push((binding, binding_span));
                    end = binding_span;
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
            end = end.merge(self.span());
        }
        if nested.is_none() && self.eat(&TokenKind::Dot) {
            let inner = self.parse_pattern();
            end = end.merge(self.span());
            nested = Some(Box::new(inner));
        }
        Pattern::Variant {
            name,
            name_span,
            bindings,
            nested,
            span: start.merge(end),
        }
    }

    fn parse_with(&mut self) -> Stmt {
        let start = self.span();
        self.expect(&TokenKind::With, "`with`");
        let mut lock = self.parse_primary();
        loop {
            match self.peek().clone() {
                TokenKind::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                        args.push(self.parse_expr());
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)`");
                    let span = lock.span.merge(self.span());
                    lock = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(lock),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.bump();
                    let index = self.parse_expr();
                    self.expect(&TokenKind::RBracket, "`]`");
                    let span = lock.span.merge(self.span());
                    lock = Expr {
                        kind: ExprKind::Index {
                            base: Box::new(lock),
                            index: Box::new(index),
                        },
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.bump();
                    let (name, name_span) = self.expect_member_name();
                    let span = lock.span.merge(name_span);
                    lock = Expr {
                        kind: ExprKind::Member {
                            base: Box::new(lock),
                            name,
                            name_span,
                        },
                        span,
                    };
                }
                _ => break,
            }
        }
        self.expect(&TokenKind::As, "`as`");
        let (name, name_span) = self.expect_ident("lock binding name");
        self.expect(&TokenKind::Colon, "`:`");
        let body = self.parse_indented_block();
        Stmt::With {
            lock,
            name,
            name_span,
            body,
            span: start,
        }
    }

    fn parse_par(&mut self) -> Stmt {
        let start = self.span();
        self.expect(&TokenKind::Par, "`par`");
        if self.eat(&TokenKind::For) {
            let (var, var_span) = self.expect_ident("loop variable");
            self.expect(&TokenKind::In, "`in`");
            let iter = self.parse_expr();
            let reduce = if self.eat(&TokenKind::Reduce) {
                let rstart = self.span();
                self.expect(&TokenKind::LParen, "`(`");
                let op = match self.peek() {
                    TokenKind::Plus => BinOp::Add,
                    TokenKind::Minus => BinOp::Sub,
                    TokenKind::Star => BinOp::Mul,
                    TokenKind::Slash => BinOp::Div,
                    _ => {
                        self.error_here("expected a reduction operator");
                        BinOp::Add
                    }
                };
                self.bump();
                self.expect(&TokenKind::Colon, "`:`");
                let (rvar, rvar_span) = self.expect_ident("reduction variable");
                self.expect(&TokenKind::RParen, "`)`");
                Some(ReduceClause {
                    op,
                    var: rvar,
                    var_span: rvar_span,
                    span: rstart,
                })
            } else {
                None
            };
            self.expect(&TokenKind::Colon, "`:`");
            let body = self.parse_indented_block();
            Stmt::ParFor {
                var,
                var_span,
                iter,
                reduce,
                body,
                span: start,
            }
        } else if self.eat(&TokenKind::Colon) {
            let body = self.parse_indented_block();
            let tasks = body
                .into_iter()
                .filter_map(|s| match s {
                    Stmt::Expr(e) => Some(e),
                    _ => None,
                })
                .collect();
            Stmt::ParBlock { tasks, span: start }
        } else {
            self.error_here("expected `for` or `:` after `par`");
            Stmt::Expr(Expr {
                kind: ExprKind::Bool(false),
                span: start,
            })
        }
    }

    fn parse_type_expr(&mut self) -> TypeExpr {
        let start = self.span();
        match self.peek().clone() {
            TokenKind::Fn => {
                self.bump();
                self.expect(&TokenKind::LParen, "`(`");
                let mut params = Vec::new();
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    params.push(self.parse_type_expr());
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)`");
                let ret = if self.at_type_start() {
                    Some(Box::new(self.parse_type_expr()))
                } else {
                    None
                };
                TypeExpr {
                    kind: TypeExprKind::Fn(params, ret),
                    span: start.merge(self.span()),
                }
            }
            TokenKind::Ref => {
                self.bump();
                let inner = self.parse_type_expr();
                TypeExpr {
                    kind: TypeExprKind::Ref(Box::new(inner)),
                    span: start,
                }
            }
            TokenKind::LBracket => {
                self.bump();
                self.expect(&TokenKind::RBracket, "`]`");
                let inner = self.parse_type_expr();
                TypeExpr {
                    kind: TypeExprKind::Slice(Box::new(inner)),
                    span: start,
                }
            }
            TokenKind::Underscore => {
                self.bump();
                TypeExpr {
                    kind: TypeExprKind::Infer,
                    span: start,
                }
            }
            TokenKind::Int(v) => {
                self.bump();
                TypeExpr {
                    kind: TypeExprKind::Value(v),
                    span: start,
                }
            }
            TokenKind::SelfKw => {
                self.bump();
                TypeExpr {
                    kind: TypeExprKind::Name("Self".into(), Vec::new()),
                    span: start,
                }
            }
            TokenKind::Ident(_) => {
                let (name, name_span) = self.expect_qualified_ident("type name");
                let mut args = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                        args.push(self.parse_type_expr());
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)`");
                }
                TypeExpr {
                    kind: TypeExprKind::Name(name, args),
                    span: start.merge(name_span),
                }
            }
            other => {
                self.error_here(format!("expected a type, found {}", describe(&other)));
                self.bump();
                TypeExpr {
                    kind: TypeExprKind::Name("<error>".into(), Vec::new()),
                    span: start,
                }
            }
        }
    }

    fn at_type_start(&self) -> bool {
        matches!(
            self.peek(),
            TokenKind::Ident(_)
                | TokenKind::SelfKw
                | TokenKind::Ref
                | TokenKind::LBracket
                | TokenKind::Underscore
                | TokenKind::Int(_)
                | TokenKind::Fn
        )
    }

    fn parse_expr(&mut self) -> Expr {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Expr {
        let mut lhs = self.parse_and();
        while self.at(&TokenKind::Or) {
            self.bump();
            let rhs = self.parse_and();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_and(&mut self) -> Expr {
        let mut lhs = self.parse_cmp();
        while self.at(&TokenKind::And) {
            self.bump();
            let rhs = self.parse_cmp();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::And, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_cmp(&mut self) -> Expr {
        let mut lhs = self.parse_bitor();
        loop {
            let op = match self.peek() {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::NotEq => BinOp::Ne,
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Ge => BinOp::Ge,
                TokenKind::Is => BinOp::Is,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_bitor();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_bitor(&mut self) -> Expr {
        let mut lhs = self.parse_bitxor();
        while self.at(&TokenKind::Pipe) {
            self.bump();
            let rhs = self.parse_bitxor();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::BitOr, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_bitxor(&mut self) -> Expr {
        let mut lhs = self.parse_bitand();
        while self.at(&TokenKind::Caret) {
            self.bump();
            let rhs = self.parse_bitand();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::BitXor, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_bitand(&mut self) -> Expr {
        let mut lhs = self.parse_shift();
        while self.at(&TokenKind::Amp) {
            self.bump();
            let rhs = self.parse_shift();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(BinOp::BitAnd, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_shift(&mut self) -> Expr {
        let mut lhs = self.parse_add();
        loop {
            let op = match self.peek() {
                TokenKind::Shl => BinOp::Shl,
                TokenKind::Shr => BinOp::Shr,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_add(&mut self) -> Expr {
        let mut lhs = self.parse_mul();
        loop {
            let op = match self.peek() {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_mul(&mut self) -> Expr {
        let mut lhs = self.parse_unary();
        loop {
            let op = match self.peek() {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary();
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn parse_unary(&mut self) -> Expr {
        let start = self.span();
        let op = match self.peek() {
            TokenKind::Minus => Some(UnOp::Neg),
            TokenKind::Not => Some(UnOp::Not),
            TokenKind::Bang => Some(UnOp::Not),
            TokenKind::Caret | TokenKind::Tilde => Some(UnOp::BitNot),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let value = self.parse_unary();
            let span = start.merge(value.span);
            return Expr {
                kind: ExprKind::Unary(op, Box::new(value)),
                span,
            };
        }
        if self.at(&TokenKind::Spawn) {
            self.bump();
            let value = self.parse_unary();
            let span = start.merge(value.span);
            return Expr {
                kind: ExprKind::Spawn(Box::new(value)),
                span,
            };
        }
        if self.at(&TokenKind::Static) || self.at(&TokenKind::Comptime) {
            self.bump();
            let value = self.parse_unary();
            let span = start.merge(value.span);
            return Expr {
                kind: ExprKind::Static(Box::new(value)),
                span,
            };
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut expr = self.parse_primary();
        loop {
            match self.peek().clone() {
                TokenKind::LParen => {
                    self.bump();
                    let mut args = Vec::new();
                    while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                        let arg = self.parse_expr();
                        if self.eat(&TokenKind::Ellipsis) {
                            let span = arg.span.merge(self.span());
                            args.push(Expr {
                                kind: ExprKind::Spread(Box::new(arg)),
                                span,
                            });
                        } else {
                            args.push(arg);
                        }
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)`");
                    let span = expr.span.merge(self.span());
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    if let Some(elem) = Self::vec_type_arg(&expr) {
                        let (values, list_span) = self.parse_vector_values();
                        let span = expr.span.merge(list_span);
                        expr = Expr {
                            kind: ExprKind::VecLiteral { elem, values },
                            span,
                        };
                        continue;
                    }
                    self.bump();
                    let index = self.parse_expr();
                    self.expect(&TokenKind::RBracket, "`]`");
                    let span = expr.span.merge(self.span());
                    expr = Expr {
                        kind: ExprKind::Index {
                            base: Box::new(expr),
                            index: Box::new(index),
                        },
                        span,
                    };
                }
                TokenKind::Dot => {
                    self.bump();
                    let (name, name_span) = self.expect_member_name();
                    let span = expr.span.merge(name_span);
                    expr = Expr {
                        kind: ExprKind::Member {
                            base: Box::new(expr),
                            name,
                            name_span,
                        },
                        span,
                    };
                }
                TokenKind::As => {
                    self.bump();
                    let ty = self.parse_type_expr();
                    let span = expr.span.merge(ty.span);
                    expr = Expr {
                        kind: ExprKind::Cast {
                            value: Box::new(expr),
                            ty,
                        },
                        span,
                    };
                }
                TokenKind::Question => {
                    self.bump();
                    let span = expr.span.merge(self.span());
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span,
                    };
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_primary(&mut self) -> Expr {
        let start = self.span();
        match self.peek().clone() {
            TokenKind::Colon => {
                self.bump();
                let mut name = String::from(":");
                loop {
                    let part = match self.peek().clone() {
                        TokenKind::Ident(part) => {
                            self.bump();
                            part
                        }
                        TokenKind::Alloc => {
                            self.bump();
                            "alloc".to_string()
                        }
                        TokenKind::AllocUninit => {
                            self.bump();
                            "alloc_uninit".to_string()
                        }
                        other => {
                            self.error_here(format!(
                                "expected builtin name, found {}",
                                describe(&other)
                            ));
                            break;
                        }
                    };
                    name.push_str(&part);
                    if !self.eat(&TokenKind::Dot) {
                        break;
                    }
                    name.push('.');
                }
                let span = start.merge(self.span());
                Expr {
                    kind: ExprKind::Var(name),
                    span,
                }
            }
            TokenKind::Int(v) => {
                self.bump();
                Expr {
                    kind: ExprKind::Int(v),
                    span: start,
                }
            }
            TokenKind::Float(v) => {
                self.bump();
                Expr {
                    kind: ExprKind::Float(v),
                    span: start,
                }
            }
            TokenKind::Str(v) => {
                self.bump();
                Expr {
                    kind: ExprKind::Str(v),
                    span: start,
                }
            }
            TokenKind::Rune(v) => {
                self.bump();
                Expr {
                    kind: ExprKind::Rune(v),
                    span: start,
                }
            }
            TokenKind::True => {
                self.bump();
                Expr {
                    kind: ExprKind::Bool(true),
                    span: start,
                }
            }
            TokenKind::False => {
                self.bump();
                Expr {
                    kind: ExprKind::Bool(false),
                    span: start,
                }
            }
            TokenKind::Ref => {
                self.bump();
                let inner = self.parse_primary();
                let span = start.merge(inner.span);
                Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(Expr {
                            kind: ExprKind::Var("ref".into()),
                            span: start,
                        }),
                        args: vec![inner],
                    },
                    span,
                }
            }
            TokenKind::Ident(name) => {
                self.bump();
                Expr {
                    kind: ExprKind::Var(name),
                    span: start,
                }
            }
            TokenKind::SelfKw => {
                self.bump();
                Expr {
                    kind: ExprKind::Var("Self".into()),
                    span: start,
                }
            }
            TokenKind::Underscore => {
                self.bump();
                Expr {
                    kind: ExprKind::Var("_".into()),
                    span: start,
                }
            }
            TokenKind::LParen => {
                self.bump();
                let expr = self.parse_expr();
                self.expect(&TokenKind::RParen, "`)`");
                expr
            }
            TokenKind::LBracket => self.parse_list(),
            TokenKind::Make => self.parse_make(),
            TokenKind::Alloc | TokenKind::AllocUninit => self.parse_alloc(),
            TokenKind::Spawn => {
                self.bump();
                let value = self.parse_unary();
                let span = start.merge(value.span);
                Expr {
                    kind: ExprKind::Spawn(Box::new(value)),
                    span,
                }
            }
            TokenKind::Static | TokenKind::Comptime => {
                self.bump();
                let value = self.parse_unary();
                let span = start.merge(value.span);
                Expr {
                    kind: ExprKind::Static(Box::new(value)),
                    span,
                }
            }
            other => {
                self.error_here(format!(
                    "expected an expression, found {}",
                    describe(&other)
                ));
                self.bump();
                Expr {
                    kind: ExprKind::Bool(false),
                    span: start,
                }
            }
        }
    }

    fn vec_type_arg(expr: &Expr) -> Option<TypeExpr> {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return None;
        };
        let ExprKind::Var(name) = &callee.kind else {
            return None;
        };
        if name != "vec" || args.len() != 1 {
            return None;
        }
        Self::expr_as_type(&args[0])
    }

    fn expr_as_type(expr: &Expr) -> Option<TypeExpr> {
        match &expr.kind {
            ExprKind::Var(name) => Some(TypeExpr {
                kind: TypeExprKind::Name(name.clone(), Vec::new()),
                span: expr.span,
            }),
            ExprKind::Call { callee, args } => {
                let ExprKind::Var(name) = &callee.kind else {
                    return None;
                };
                if name == "ref" && args.len() == 1 {
                    return Some(TypeExpr {
                        kind: TypeExprKind::Ref(Box::new(Self::expr_as_type(&args[0])?)),
                        span: expr.span,
                    });
                }
                let mut type_args = Vec::new();
                for arg in args {
                    type_args.push(Self::expr_as_type(arg)?);
                }
                Some(TypeExpr {
                    kind: TypeExprKind::Name(name.clone(), type_args),
                    span: expr.span,
                })
            }
            _ => None,
        }
    }

    fn skip_bracket_trivia(&mut self) {
        loop {
            match self.peek() {
                TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent => {
                    self.bump();
                }
                _ => break,
            }
        }
    }

    fn parse_vector_values(&mut self) -> (Vec<Expr>, Span) {
        let start = self.span();
        self.expect(&TokenKind::LBracket, "`[`");
        self.skip_bracket_trivia();
        let mut values = Vec::new();
        if !self.eat(&TokenKind::RBracket) {
            loop {
                self.skip_bracket_trivia();
                values.push(self.parse_expr());
                self.skip_bracket_trivia();
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_bracket_trivia();
                if self.at(&TokenKind::RBracket) {
                    break;
                }
            }
            self.skip_bracket_trivia();
            self.expect(&TokenKind::RBracket, "`]`");
        }
        (values, start.merge(self.span()))
    }

    fn parse_list(&mut self) -> Expr {
        let start = self.span();
        self.expect(&TokenKind::LBracket, "`[`");
        if self.eat(&TokenKind::RBracket) {
            return Expr {
                kind: ExprKind::List(Vec::new()),
                span: start,
            };
        }
        let first = self.parse_expr();
        if self.eat(&TokenKind::For) {
            let (var, var_span) = self.expect_ident("loop variable");
            self.expect(&TokenKind::In, "`in`");
            let iter = self.parse_expr();
            self.expect(&TokenKind::RBracket, "`]`");
            let span = start.merge(self.span());
            return Expr {
                kind: ExprKind::ListComp {
                    value: Box::new(first),
                    var,
                    var_span,
                    iter: Box::new(iter),
                },
                span,
            };
        }
        let mut values = vec![first];
        while self.eat(&TokenKind::Comma) {
            if self.at(&TokenKind::RBracket) {
                break;
            }
            values.push(self.parse_expr());
        }
        self.expect(&TokenKind::RBracket, "`]`");
        let span = start.merge(self.span());
        Expr {
            kind: ExprKind::List(values),
            span,
        }
    }

    fn paren_followed_by_paren(&self) -> bool {
        if !self.at(&TokenKind::LParen) {
            return false;
        }
        let mut depth = 0usize;
        let mut i = self.pos;
        while i < self.tokens.len() {
            match self.tokens[i].kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            self.tokens.get(i + 1).map(|t| &t.kind),
                            Some(TokenKind::LParen)
                        );
                    }
                }
                TokenKind::Eof => break,
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_make(&mut self) -> Expr {
        let start = self.span();
        self.expect(&TokenKind::Make, "`make`");
        let ty = self.parse_make_type();
        let mut args = Vec::new();
        if self.eat(&TokenKind::LParen) {
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                args.push(self.parse_expr());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
        }
        let span = start.merge(self.span());
        Expr {
            kind: ExprKind::Make { ty, args, span },
            span,
        }
    }

    fn parse_make_type(&mut self) -> TypeExpr {
        let start = self.span();
        match self.peek().clone() {
            TokenKind::Ref => {
                self.bump();
                let inner = self.parse_make_type();
                TypeExpr {
                    kind: TypeExprKind::Ref(Box::new(inner)),
                    span: start,
                }
            }
            TokenKind::SelfKw => {
                self.bump();
                TypeExpr {
                    kind: TypeExprKind::Name("Self".into(), Vec::new()),
                    span: start,
                }
            }
            TokenKind::Ident(name) => {
                self.bump();
                let mut args = Vec::new();
                if self.paren_followed_by_paren() {
                    self.expect(&TokenKind::LParen, "`(`");
                    while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                        args.push(self.parse_type_expr());
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)`");
                }
                TypeExpr {
                    kind: TypeExprKind::Name(name, args),
                    span: start,
                }
            }
            other => {
                self.error_here(format!("expected a type, found {}", describe(&other)));
                self.bump();
                TypeExpr {
                    kind: TypeExprKind::Name("<error>".into(), Vec::new()),
                    span: start,
                }
            }
        }
    }

    fn parse_alloc(&mut self) -> Expr {
        let start = self.span();
        self.bump();
        let ty = self.parse_make_type();
        let mut args = Vec::new();
        if self.eat(&TokenKind::LParen) {
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                args.push(self.parse_expr());
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen, "`)`");
        }
        let span = start.merge(self.span());
        let callee = Expr {
            kind: ExprKind::Var("alloc".into()),
            span: start,
        };
        Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args: vec![Expr {
                    kind: ExprKind::Make { ty, args, span },
                    span,
                }],
            },
            span,
        }
    }
}

fn rune_display(value: u32) -> String {
    match char::from_u32(value) {
        Some('\n') => "\\n".into(),
        Some('\t') => "\\t".into(),
        Some('\r') => "\\r".into(),
        Some('\\') => "\\\\".into(),
        Some('\'') => "\\'".into(),
        Some(ch) if !ch.is_control() => ch.to_string(),
        _ => format!("U+{:04X}", value),
    }
}

fn starts_item(kind: &TokenKind, next: &TokenKind) -> bool {
    match kind {
        TokenKind::Const
        | TokenKind::Test
        | TokenKind::Type
        | TokenKind::Enum
        | TokenKind::Trait
        | TokenKind::Inst
        | TokenKind::Import
        | TokenKind::Use
        | TokenKind::Export
        | TokenKind::Extern
        | TokenKind::Fn => true,
        TokenKind::Pure => matches!(next, TokenKind::Fn),
        TokenKind::Static => matches!(next, TokenKind::Fn),
        _ => false,
    }
}

fn describe(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Ident(s) => format!("`{}`", s),
        TokenKind::Int(v) => format!("`{}`", v),
        TokenKind::Float(v) => format!("`{}`", v),
        TokenKind::Str(_) => "a string".into(),
        TokenKind::Rune(v) => format!("`{}`", rune_display(*v)),
        TokenKind::Newline => "newline".into(),
        TokenKind::Indent => "indent".into(),
        TokenKind::Dedent => "dedent".into(),
        TokenKind::Eof => "end of file".into(),
        other => format!("`{}`", token_text(other)),
    }
}

fn token_text(kind: &TokenKind) -> &'static str {
    match kind {
        TokenKind::Fn => "fn",
        TokenKind::Pure => "pure",
        TokenKind::Static => "static",
        TokenKind::Const => "const",
        TokenKind::Type => "type",
        TokenKind::Enum => "enum",
        TokenKind::Trait => "trait",
        TokenKind::Inst => "inst",
        TokenKind::Return => "return",
        TokenKind::If => "if",
        TokenKind::Elif => "elif",
        TokenKind::Else => "else",
        TokenKind::For => "for",
        TokenKind::In => "in",
        TokenKind::Match => "match",
        TokenKind::Par => "par",
        TokenKind::With => "with",
        TokenKind::Defer => "defer",
        TokenKind::Spawn => "spawn",
        TokenKind::Task => "task",
        TokenKind::Reduce => "reduce",
        TokenKind::As => "as",
        TokenKind::Where => "where",
        TokenKind::SelfKw => "Self",
        TokenKind::Dot => ".",
        TokenKind::Ellipsis => "...",
        TokenKind::Ref => "ref",
        TokenKind::Var => "var",
        TokenKind::Break => "break",
        TokenKind::Continue => "continue",
        TokenKind::Pass => "pass",
        TokenKind::Tilde => "~",
        TokenKind::Assert => "assert",
        TokenKind::Test => "test",
        TokenKind::Use => "use",
        TokenKind::Export => "export",
        TokenKind::Import => "import",
        TokenKind::Extern => "extern",
        TokenKind::True => "true",
        TokenKind::False => "false",
        TokenKind::And => "and",
        TokenKind::Or => "or",
        TokenKind::Not => "not",
        TokenKind::Make => "make",
        TokenKind::Alloc => "alloc",
        TokenKind::AllocUninit => "alloc_uninit",
        TokenKind::Is => "is",
        TokenKind::Comptime => "comptime",
        TokenKind::Plus => "+",
        TokenKind::Minus => "-",
        TokenKind::Star => "*",
        TokenKind::Slash => "/",
        TokenKind::Percent => "%",
        TokenKind::EqEq => "==",
        TokenKind::NotEq => "!=",
        TokenKind::Lt => "<",
        TokenKind::Le => "<=",
        TokenKind::Gt => ">",
        TokenKind::Ge => ">=",
        TokenKind::Assign => "=",
        TokenKind::PlusEq => "+=",
        TokenKind::MinusEq => "-=",
        TokenKind::StarEq => "*=",
        TokenKind::SlashEq => "/=",
        TokenKind::PercentEq => "%=",
        TokenKind::Arrow => "->",
        TokenKind::LParen => "(",
        TokenKind::RParen => ")",
        TokenKind::LBracket => "[",
        TokenKind::RBracket => "]",
        TokenKind::LBrace => "{",
        TokenKind::RBrace => "}",
        TokenKind::Comma => ",",
        TokenKind::Colon => ":",
        TokenKind::Underscore => "_",
        TokenKind::Question => "?",
        TokenKind::Amp => "&",
        TokenKind::Pipe => "|",
        TokenKind::Caret => "^",
        TokenKind::Shl => "<<",
        TokenKind::Shr => ">>",
        TokenKind::Bang => "!",
        TokenKind::Semicolon => ";",
        TokenKind::Rune(_) => "rune",
        TokenKind::Newline => "newline",
        TokenKind::Indent => "indent",
        TokenKind::Dedent => "dedent",
        TokenKind::Eof => "eof",
        TokenKind::Int(_) | TokenKind::Float(_) | TokenKind::Str(_) | TokenKind::Ident(_) => "",
    }
}
