use crate::diag::Diagnostics;
use crate::source::{FileId, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Newline,
    Indent,
    Dedent,
    Eof,
    Int(i128),
    Float(f64),
    Str(String),
    Rune(u32),
    Ident(String),
    Fn,
    Pure,
    Static,
    Const,
    Type,
    Enum,
    Trait,
    Inst,
    Return,
    If,
    Elif,
    Else,
    For,
    In,
    Match,
    Par,
    With,
    Defer,
    Spawn,
    Task,
    Reduce,
    As,
    Where,
    SelfKw,
    Ref,
    Var,
    Break,
    Continue,
    Pass,
    Assert,
    Test,
    Use,
    Export,
    Import,
    Extern,
    True,
    False,
    And,
    Or,
    Not,
    Make,
    Alloc,
    AllocUninit,
    Is,
    Comptime,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Assign,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    Arrow,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Colon,
    Dot,
    Ellipsis,
    Underscore,
    Question,
    Amp,
    Pipe,
    Caret,
    Tilde,
    Shl,
    Shr,
    Bang,
    Semicolon,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn is(&self, kind: &TokenKind) -> bool {
        &self.kind == kind
    }
}

pub struct Lexer<'a> {
    src: &'a [u8],
    file: FileId,
    pos: usize,
    tokens: Vec<Token>,
    diags: &'a mut Diagnostics,
    indents: Vec<usize>,
    at_line_start: bool,
    paren_depth: usize,
}

pub fn lex(file: FileId, text: &str, diags: &mut Diagnostics) -> Vec<Token> {
    let mut lexer = Lexer {
        src: text.as_bytes(),
        file,
        pos: 0,
        tokens: Vec::new(),
        diags,
        indents: vec![0],
        at_line_start: true,
        paren_depth: 0,
    };
    lexer.run();
    lexer.tokens
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> u8 {
        *self.src.get(self.pos).unwrap_or(&0)
    }

    fn peek_at(&self, n: usize) -> u8 {
        *self.src.get(self.pos + n).unwrap_or(&0)
    }

    fn span(&self, start: usize) -> Span {
        Span::new(self.file, start as u32, self.pos as u32)
    }

    fn push(&mut self, kind: TokenKind, start: usize) {
        self.tokens.push(Token {
            kind,
            span: self.span(start),
        });
    }

    fn last_is(&self, kind: &TokenKind) -> bool {
        self.tokens.last().map(|t| &t.kind == kind).unwrap_or(false)
    }

    fn error(&mut self, code: &'static str, msg: impl Into<String>, start: usize) {
        self.diags
            .items
            .push(crate::diag::Diagnostic::error(code, msg, self.span(start)));
    }

    fn run(&mut self) {
        loop {
            if self.pos >= self.src.len() {
                break;
            }
            if self.at_line_start && self.paren_depth == 0 {
                if !self.handle_line_start() {
                    break;
                }
                continue;
            }
            let b = self.peek();
            match b {
                b' ' | b'\t' => {
                    self.pos += 1;
                }
                b'#' => {
                    while self.pos < self.src.len() && self.peek() != b'\n' {
                        self.pos += 1;
                    }
                }
                b'\n' | b'\r' => {
                    self.handle_newline();
                }
                b'"' => self.string(),
                b'\'' => self.char_literal(),
                b'\\' if self.peek_at(1) == b'\\' => self.multiline_string(),
                b'0'..=b'9' => self.number(),
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.ident(),
                _ if b >= 0x80 => self.ident(),
                _ => self.punct(),
            }
        }

        if !self.last_is(&TokenKind::Newline)
            && !self.last_is(&TokenKind::Indent)
            && !self.last_is(&TokenKind::Dedent)
            && !self.last_is(&TokenKind::Eof)
        {
            let start = self.pos;
            self.push(TokenKind::Newline, start);
        }
        while self.indents.len() > 1 {
            self.indents.pop();
            let start = self.pos;
            self.push(TokenKind::Dedent, start);
        }
        let start = self.pos;
        self.push(TokenKind::Eof, start);
    }

    fn handle_line_start(&mut self) -> bool {
        self.at_line_start = false;
        let start = self.pos;
        let mut spaces = 0;
        loop {
            match self.peek() {
                b' ' => {
                    self.pos += 1;
                    spaces += 1;
                }
                b'\t' => {
                    self.pos += 1;
                    self.error("E0002", "tabs are not allowed for indentation", start);
                    spaces += 4;
                }
                _ => break,
            }
        }
        if self.pos >= self.src.len() {
            return false;
        }
        let b = self.peek();
        if b == b'\n' || b == b'\r' {
            self.handle_newline();
            self.at_line_start = true;
            return true;
        }
        if b == b'#' {
            while self.pos < self.src.len() && self.peek() != b'\n' {
                self.pos += 1;
            }
            if self.pos < self.src.len() {
                self.handle_newline();
            }
            self.at_line_start = true;
            return true;
        }
        let top = *self.indents.last().unwrap();
        if spaces > top {
            self.indents.push(spaces);
            self.push(TokenKind::Indent, start);
        } else if spaces < top {
            while self.indents.len() > 1 && *self.indents.last().unwrap() > spaces {
                self.indents.pop();
                self.push(TokenKind::Dedent, start);
            }
            if *self.indents.last().unwrap() != spaces {
                self.error(
                    "E0003",
                    "inconsistent dedent: indentation does not match an outer block",
                    start,
                );
                self.indents.push(spaces);
            }
        }
        true
    }

    fn handle_newline(&mut self) {
        let start = self.pos;
        if self.peek() == b'\r' {
            self.pos += 1;
            if self.peek() == b'\n' {
                self.pos += 1;
            }
        } else {
            self.pos += 1;
        }
        if self.paren_depth == 0 {
            if self.continues_with_dot()
                || self.continues_with_operator()
                || self.ends_with_operator()
            {
                return;
            }
            if !self.last_is(&TokenKind::Newline) && !self.last_is(&TokenKind::Indent) {
                self.push(TokenKind::Newline, start);
            }
            self.at_line_start = true;
        }
    }

    fn continues_with_dot(&self) -> bool {
        let mut i = self.pos;
        while i < self.src.len() && matches!(self.src[i], b' ' | b'\t') {
            i += 1;
        }
        self.src.get(i) == Some(&b'.')
    }

    fn continues_with_operator(&self) -> bool {
        let mut i = self.pos;
        while i < self.src.len() && matches!(self.src[i], b' ' | b'\t') {
            i += 1;
        }
        let Some(&first) = self.src.get(i) else {
            return false;
        };
        match first {
            b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'<' | b'>' => true,
            b'=' => self.src.get(i + 1) == Some(&b'='),
            b'!' => self.src.get(i + 1) == Some(&b'='),
            b'a' => self.word_at(i, b"and") || self.word_at(i, b"as"),
            b'o' => self.word_at(i, b"or"),
            b'i' => self.word_at(i, b"is"),
            _ => false,
        }
    }

    fn word_at(&self, at: usize, word: &[u8]) -> bool {
        let end = at + word.len();
        if end > self.src.len() || &self.src[at..end] != word {
            return false;
        }
        match self.src.get(end) {
            Some(&b) if b.is_ascii_alphanumeric() || b == b'_' => false,
            _ => true,
        }
    }

    fn ends_with_operator(&self) -> bool {
        matches!(
            self.tokens.last().map(|token| &token.kind),
            Some(
                TokenKind::Plus
                    | TokenKind::Minus
                    | TokenKind::Star
                    | TokenKind::Slash
                    | TokenKind::Percent
                    | TokenKind::EqEq
                    | TokenKind::NotEq
                    | TokenKind::Lt
                    | TokenKind::Le
                    | TokenKind::Gt
                    | TokenKind::Ge
                    | TokenKind::Amp
                    | TokenKind::Pipe
                    | TokenKind::Caret
                    | TokenKind::Shl
                    | TokenKind::Shr
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::As
                    | TokenKind::Is
            )
        )
    }

    fn number(&mut self) {
        let start = self.pos;
        let mut buf = String::new();
        let mut is_float = false;
        if self.peek() == b'0' && (self.peek_at(1) == b'x' || self.peek_at(1) == b'X') {
            self.pos += 2;
            buf.push_str("0x");
            while self.peek().is_ascii_hexdigit() || self.peek() == b'_' {
                if self.peek() != b'_' {
                    buf.push(self.peek() as char);
                }
                self.pos += 1;
            }
            let digits = &buf[2..];
            match i128::from_str_radix(digits, 16) {
                Ok(v) => self.push(TokenKind::Int(v), start),
                Err(_) => {
                    self.error("E0004", "invalid hexadecimal literal", start);
                    self.push(TokenKind::Int(0), start);
                }
            }
            return;
        }
        if self.peek() == b'0' && (self.peek_at(1) == b'b' || self.peek_at(1) == b'B') {
            self.pos += 2;
            buf.push_str("0b");
            while self.peek() == b'0' || self.peek() == b'1' || self.peek() == b'_' {
                if self.peek() != b'_' {
                    buf.push(self.peek() as char);
                }
                self.pos += 1;
            }
            let digits = &buf[2..];
            match i128::from_str_radix(digits, 2) {
                Ok(v) => self.push(TokenKind::Int(v), start),
                Err(_) => {
                    self.error("E0004", "invalid binary literal", start);
                    self.push(TokenKind::Int(0), start);
                }
            }
            return;
        }
        while self.peek().is_ascii_digit() || self.peek() == b'_' {
            if self.peek() != b'_' {
                buf.push(self.peek() as char);
            }
            self.pos += 1;
        }
        if self.peek() == b'.' && self.peek_at(1).is_ascii_digit() {
            is_float = true;
            buf.push('.');
            self.pos += 1;
            while self.peek().is_ascii_digit() || self.peek() == b'_' {
                if self.peek() != b'_' {
                    buf.push(self.peek() as char);
                }
                self.pos += 1;
            }
        }
        if self.peek() == b'e' || self.peek() == b'E' {
            is_float = true;
            buf.push('e');
            self.pos += 1;
            if self.peek() == b'+' || self.peek() == b'-' {
                buf.push(self.peek() as char);
                self.pos += 1;
            }
            while self.peek().is_ascii_digit() || self.peek() == b'_' {
                if self.peek() != b'_' {
                    buf.push(self.peek() as char);
                }
                self.pos += 1;
            }
        }
        if is_float {
            match buf.parse::<f64>() {
                Ok(v) => self.push(TokenKind::Float(v), start),
                Err(_) => {
                    self.error("E0004", "invalid floating-point literal", start);
                    self.push(TokenKind::Float(0.0), start);
                }
            }
        } else {
            match buf.parse::<i128>() {
                Ok(v) => self.push(TokenKind::Int(v), start),
                Err(_) => {
                    self.error("E0004", "invalid integer literal", start);
                    self.push(TokenKind::Int(0), start);
                }
            }
        }
    }

    fn ident(&mut self) {
        let start = self.pos;
        let mut buf = String::new();
        while self.pos < self.src.len() {
            let b = self.peek();
            if b.is_ascii_alphanumeric() || b == b'_' {
                buf.push(b as char);
                self.pos += 1;
            } else if b >= 0x80 {
                let rest = std::str::from_utf8(&self.src[self.pos..]).ok();
                let ch = rest.and_then(|s| s.chars().next());
                if let Some(ch) = ch {
                    if ch.is_alphanumeric() {
                        buf.push(ch);
                        self.pos += ch.len_utf8();
                        continue;
                    }
                }
                break;
            } else {
                break;
            }
        }
        let kind = match buf.as_str() {
            "fn" => TokenKind::Fn,
            "pure" => TokenKind::Pure,
            "static" => TokenKind::Static,
            "const" => TokenKind::Const,
            "type" => TokenKind::Type,
            "enum" => TokenKind::Enum,
            "trait" => TokenKind::Trait,
            "inst" => TokenKind::Inst,
            "return" => TokenKind::Return,
            "if" => TokenKind::If,
            "elif" => TokenKind::Elif,
            "else" => TokenKind::Else,
            "for" => TokenKind::For,
            "in" => TokenKind::In,
            "match" => TokenKind::Match,
            "par" => TokenKind::Par,
            "with" => TokenKind::With,
            "defer" => TokenKind::Defer,
            "spawn" => TokenKind::Spawn,
            "task" => TokenKind::Task,
            "reduce" => TokenKind::Reduce,
            "as" => TokenKind::As,
            "where" => TokenKind::Where,
            "Self" => TokenKind::SelfKw,
            "ref" => TokenKind::Ref,
            "var" => TokenKind::Var,
            "break" => TokenKind::Break,
            "continue" => TokenKind::Continue,
            "pass" => TokenKind::Pass,
            "assert" => TokenKind::Assert,
            "test" => TokenKind::Test,
            "use" => TokenKind::Use,
            "export" => TokenKind::Export,
            "import" => TokenKind::Import,
            "extern" => TokenKind::Extern,
            "true" => TokenKind::True,
            "false" => TokenKind::False,
            "and" => TokenKind::And,
            "or" => TokenKind::Or,
            "not" => TokenKind::Not,
            "make" => TokenKind::Make,
            "alloc" => TokenKind::Alloc,
            "alloc_uninit" => TokenKind::AllocUninit,
            "is" => TokenKind::Is,
            "comptime" => TokenKind::Comptime,
            "_" => TokenKind::Underscore,
            _ => TokenKind::Ident(buf.clone()),
        };
        self.push(kind, start);
    }

    fn string(&mut self) {
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();
        let mut terminated = false;
        while self.pos < self.src.len() {
            let b = self.peek();
            if b == b'"' {
                self.pos += 1;
                terminated = true;
                break;
            }
            if b == b'\n' || b == b'\r' {
                break;
            }
            if b == b'\\' {
                self.pos += 1;
                if self.pos >= self.src.len() {
                    break;
                }
                let esc = self.peek();
                self.pos += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    b'0' => out.push('\0'),
                    b'x' => {
                        let h1 = self.peek();
                        let h2 = self.peek_at(1);
                        let s = format!("{}{}", h1 as char, h2 as char);
                        if let Ok(v) = u8::from_str_radix(&s, 16) {
                            out.push(v as char);
                            self.pos += 2;
                        }
                    }
                    other => out.push(other as char),
                }
                continue;
            }
            if b >= 0x80 {
                let rest = std::str::from_utf8(&self.src[self.pos..]).ok();
                if let Some(ch) = rest.and_then(|s| s.chars().next()) {
                    out.push(ch);
                    self.pos += ch.len_utf8();
                    continue;
                }
            }
            out.push(b as char);
            self.pos += 1;
        }
        if !terminated {
            self.error("E0005", "unterminated string literal", start);
        }
        self.push(TokenKind::Str(out), start);
    }

    fn multiline_string(&mut self) {
        let start = self.pos;
        self.pos += 2;
        let mut out = String::new();
        loop {
            while self.pos < self.src.len() {
                let b = self.peek();
                if b == b'\n' || b == b'\r' {
                    break;
                }
                if b >= 0x80 {
                    let rest = std::str::from_utf8(&self.src[self.pos..]).ok();
                    if let Some(ch) = rest.and_then(|s| s.chars().next()) {
                        out.push(ch);
                        self.pos += ch.len_utf8();
                        continue;
                    }
                }
                out.push(b as char);
                self.pos += 1;
            }
            if self.pos >= self.src.len() {
                break;
            }
            let newline_start = self.pos;
            if self.peek() == b'\r' {
                self.pos += 1;
                if self.peek() == b'\n' {
                    self.pos += 1;
                }
            } else {
                self.pos += 1;
            }
            let mut scan = self.pos;
            while scan < self.src.len() && matches!(self.src[scan], b' ' | b'\t') {
                scan += 1;
            }
            if scan + 1 < self.src.len() && self.src[scan] == b'\\' && self.src[scan + 1] == b'\\' {
                out.push('\n');
                self.pos = scan + 2;
                continue;
            }
            self.pos = newline_start;
            break;
        }
        self.push(TokenKind::Str(out), start);
    }

    fn char_literal(&mut self) {
        let start = self.pos;
        self.pos += 1;
        let mut value = 0u32;
        if self.pos < self.src.len() {
            let b = self.peek();
            if b == b'\\' {
                self.pos += 1;
                let esc = self.peek();
                self.pos += 1;
                value = match esc {
                    b'n' => '\n' as u32,
                    b't' => '\t' as u32,
                    b'r' => '\r' as u32,
                    b'\\' => '\\' as u32,
                    b'\'' => '\'' as u32,
                    b'0' => 0,
                    b'u' => self.unicode_escape(start),
                    other => other as u32,
                };
            } else {
                let rest = std::str::from_utf8(&self.src[self.pos..]).ok();
                let ch = rest.and_then(|s| s.chars().next());
                if let Some(ch) = ch {
                    value = ch as u32;
                    self.pos += ch.len_utf8();
                } else {
                    self.error("E0006", "invalid UTF-8 in rune literal", start);
                    self.pos += 1;
                }
            }
        }
        if self.peek() == b'\'' {
            self.pos += 1;
        } else {
            self.error("E0006", "unterminated rune literal", start);
        }
        self.push(TokenKind::Rune(value), start);
    }

    fn unicode_escape(&mut self, start: usize) -> u32 {
        if self.peek() == b'{' {
            self.pos += 1;
        } else {
            self.error("E0006", "expected `{` after `\\u`", start);
            return 0xfffd;
        }
        let mut value = 0u32;
        let mut digits = 0usize;
        while self.peek().is_ascii_hexdigit() {
            let b = self.peek();
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => (b - b'a' + 10) as u32,
                _ => (b - b'A' + 10) as u32,
            };
            value = value.saturating_mul(16).saturating_add(digit);
            digits += 1;
            self.pos += 1;
        }
        if self.peek() == b'}' {
            self.pos += 1;
        } else {
            self.error("E0006", "expected `}` after unicode escape", start);
        }
        if digits == 0 || value > 0x10ffff || (0xd800..=0xdfff).contains(&value) {
            self.error("E0006", "invalid unicode escape", start);
            return 0xfffd;
        }
        value
    }

    fn punct(&mut self) {
        let start = self.pos;
        let b = self.peek();
        let b1 = self.peek_at(1);
        let b2 = self.peek_at(2);
        let kind = match b {
            b'+' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::PlusEq
            }
            b'+' => {
                self.pos += 1;
                TokenKind::Plus
            }
            b'-' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::MinusEq
            }
            b'-' if b1 == b'>' => {
                self.pos += 2;
                TokenKind::Arrow
            }
            b'-' => {
                self.pos += 1;
                TokenKind::Minus
            }
            b'*' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::StarEq
            }
            b'*' => {
                self.pos += 1;
                TokenKind::Star
            }
            b'/' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::SlashEq
            }
            b'/' => {
                self.pos += 1;
                TokenKind::Slash
            }
            b'%' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::PercentEq
            }
            b'%' => {
                self.pos += 1;
                TokenKind::Percent
            }
            b'=' if b1 == b'>' => {
                self.pos += 2;
                TokenKind::Arrow
            }
            b'=' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::EqEq
            }
            b'=' => {
                self.pos += 1;
                TokenKind::Assign
            }
            b'!' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::NotEq
            }
            b'!' => {
                self.pos += 1;
                TokenKind::Bang
            }
            b'<' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::Le
            }
            b'<' if b1 == b'<' => {
                self.pos += 2;
                TokenKind::Shl
            }
            b'<' => {
                self.pos += 1;
                TokenKind::Lt
            }
            b'>' if b1 == b'=' => {
                self.pos += 2;
                TokenKind::Ge
            }
            b'>' if b1 == b'>' => {
                self.pos += 2;
                TokenKind::Shr
            }
            b'>' => {
                self.pos += 1;
                TokenKind::Gt
            }
            b'(' => {
                self.pos += 1;
                self.paren_depth += 1;
                TokenKind::LParen
            }
            b')' => {
                self.pos += 1;
                self.paren_depth = self.paren_depth.saturating_sub(1);
                TokenKind::RParen
            }
            b'[' => {
                self.pos += 1;
                TokenKind::LBracket
            }
            b']' => {
                self.pos += 1;
                TokenKind::RBracket
            }
            b'{' => {
                self.pos += 1;
                TokenKind::LBrace
            }
            b'}' => {
                self.pos += 1;
                TokenKind::RBrace
            }
            b',' => {
                self.pos += 1;
                TokenKind::Comma
            }
            b':' => {
                self.pos += 1;
                TokenKind::Colon
            }
            b'.' => {
                if self.pos + 2 < self.src.len()
                    && self.src[self.pos + 1] == b'.'
                    && self.src[self.pos + 2] == b'.'
                {
                    self.pos += 3;
                    TokenKind::Ellipsis
                } else {
                    self.pos += 1;
                    TokenKind::Dot
                }
            }
            b'?' => {
                self.pos += 1;
                TokenKind::Question
            }
            b'&' if b1 == b'&' => {
                self.pos += 2;
                TokenKind::And
            }
            b'&' => {
                self.pos += 1;
                TokenKind::Amp
            }
            b'|' if b1 == b'|' => {
                self.pos += 2;
                TokenKind::Or
            }
            b'|' => {
                self.pos += 1;
                TokenKind::Pipe
            }
            b'^' => {
                self.pos += 1;
                TokenKind::Caret
            }
            b'~' => {
                self.pos += 1;
                TokenKind::Tilde
            }
            b';' => {
                self.pos += 1;
                TokenKind::Semicolon
            }
            _ => {
                let ch = b as char;
                let _ = (b1, b2);
                self.pos += 1;
                self.error("E0007", format!("unexpected character `{}`", ch), start);
                TokenKind::Eof
            }
        };
        self.push(kind, start);
    }
}
