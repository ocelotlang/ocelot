use std::collections::HashSet;

use crate::ast::*;
use crate::diag::Diagnostics;
use crate::source::{FileId, Span};

const LINT_MATCH: &str = "L001";
const LINT_VOID: &str = "L002";
const LINT_UNWRAP: &str = "L003";

pub struct Finding {
    pub code: &'static str,
    pub message: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Clone)]
struct Edit {
    start: u32,
    end: u32,
    replacement: String,
}

struct LintItem {
    finding: Finding,
    edit: Edit,
}

struct Line {
    start: usize,
    end: usize,
    indent: usize,
}

fn build_lines(text: &str) -> Vec<Line> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'\n' {
            continue;
        }
        let mut end = index;
        if end > start && bytes[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(line_at(text, start, end));
        start = index + 1;
    }
    if start < bytes.len() {
        let mut end = bytes.len();
        if end > start && bytes[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(line_at(text, start, end));
    }
    lines
}

fn line_at(text: &str, start: usize, end: usize) -> Line {
    let raw = &text[start..end];
    let indent = raw.len() - raw.trim_start_matches(' ').len();
    Line { start, end, indent }
}

fn line_of(lines: &[Line], offset: u32) -> usize {
    let offset = offset as usize;
    match lines.binary_search_by(|line| line.start.cmp(&offset)) {
        Ok(index) => index,
        Err(index) => index.saturating_sub(1),
    }
}

fn position(lines: &[Line], offset: u32) -> (u32, u32) {
    let index = line_of(lines, offset);
    let line = &lines[index];
    let column = offset as usize - line.start + 1;
    (index as u32 + 1, column as u32)
}

fn pattern_span(pattern: &Pattern) -> Span {
    match pattern {
        Pattern::Variant { span, .. } | Pattern::Wildcard { span } => *span,
    }
}

fn render_pattern(pattern: &Pattern, nested: bool) -> String {
    match pattern {
        Pattern::Wildcard { .. } => "_".into(),
        Pattern::Variant {
            name,
            bindings,
            nested: inner,
            ..
        } => {
            if let Some(inner) = inner {
                format!("{}({})", name, render_pattern(inner, true))
            } else if bindings.is_empty() {
                if nested {
                    format!("{}()", name)
                } else {
                    name.clone()
                }
            } else {
                let names: Vec<&str> = bindings.iter().map(|(name, _)| name.as_str()).collect();
                format!("{}({})", name, names.join(", "))
            }
        }
    }
}

fn expr_is_pure(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Str(_)
        | ExprKind::Rune(_)
        | ExprKind::Bool(_)
        | ExprKind::Var(_) => true,
        ExprKind::Unary(_, value) => expr_is_pure(value),
        ExprKind::Binary(_, left, right) => expr_is_pure(left) && expr_is_pure(right),
        ExprKind::Index { base, index } => expr_is_pure(base) && expr_is_pure(index),
        ExprKind::Member { base, .. } => expr_is_pure(base),
        ExprKind::Cast { value, .. } => expr_is_pure(value),
        _ => false,
    }
}

fn needs_parens(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Binary(BinOp::Or, _, _) | ExprKind::Binary(BinOp::And, _, _)
    )
}

fn match_value_text(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("match")?;
    let mut quote = None;
    let mut escaped = false;
    let mut colon = None;
    for (index, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '#' => break,
                ':' => colon = Some(index),
                _ => {}
            },
        }
    }
    let value = rest[..colon?].trim();
    (!value.is_empty()).then_some(value)
}

fn trailing_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '#' => return Some(line[index..].trim_end()),
                _ => {}
            },
        }
    }
    None
}

fn local_names(stmts: &[Stmt]) -> HashSet<String> {
    fn walk(stmts: &[Stmt], out: &mut HashSet<String>) {
        for stmt in stmts {
            match stmt {
                Stmt::Var {
                    name, else_body, ..
                } => {
                    out.insert(name.clone());
                    if let Some(body) = else_body {
                        walk(body, out);
                    }
                }
                Stmt::If {
                    branches,
                    else_body,
                    ..
                }
                | Stmt::StaticIf {
                    branches,
                    else_body,
                    ..
                } => {
                    for (_, body) in branches {
                        walk(body, out);
                    }
                    if let Some(body) = else_body {
                        walk(body, out);
                    }
                }
                Stmt::While { body, .. } | Stmt::Defer { body, .. } => walk(body, out),
                Stmt::For {
                    var, body, ..
                }
                | Stmt::StaticFor {
                    var, body, ..
                } => {
                    out.insert(var.clone());
                    walk(body, out);
                }
                Stmt::ParFor {
                    var, body, ..
                } => {
                    out.insert(var.clone());
                    walk(body, out);
                }
                Stmt::With {
                    name, body, ..
                } => {
                    out.insert(name.clone());
                    walk(body, out);
                }
                Stmt::Match { arms, .. } => {
                    for arm in arms {
                        walk(&arm.body, out);
                    }
                }
                Stmt::Assign { .. }
                | Stmt::Expr(_)
                | Stmt::Return { .. }
                | Stmt::ParBlock { .. }
                | Stmt::Break { .. }
                | Stmt::Continue { .. }
                | Stmt::Pass { .. }
                | Stmt::Assert { .. }
                | Stmt::StaticAssert { .. } => {}
            }
        }
    }
    let mut out = HashSet::new();
    walk(stmts, &mut out);
    out
}

fn stmt_diverges(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => true,
        Stmt::Assert { cond, .. } => matches!(cond.kind, ExprKind::Bool(false)),
        Stmt::Expr(expr) => matches!(
            &expr.kind,
            ExprKind::Call { callee, .. }
                if matches!(&callee.kind, ExprKind::Var(name) if name == "panic")
        ),
        _ => false,
    }
}

fn body_diverges(body: &[Stmt]) -> bool {
    body.last().map(stmt_diverges).unwrap_or(false)
}

enum UnwrapRole {
    Success(Option<String>),
    Failure,
}

fn classify_unwrap_arm(pattern: &Pattern) -> Option<(bool, UnwrapRole)> {
    let Pattern::Variant {
        name,
        bindings,
        nested: None,
        ..
    } = pattern
    else {
        return None;
    };
    let (is_result, success) = match name.as_str() {
        "Some" => (false, true),
        "None" => (false, false),
        "Fine" => (true, true),
        "Err" => (true, false),
        _ => return None,
    };
    if success {
        let binding = match bindings.as_slice() {
            [] => None,
            [(name, _)] if name == "_" => None,
            [(name, _)] => Some(name.clone()),
            _ => return None,
        };
        Some((is_result, UnwrapRole::Success(binding)))
    } else if bindings.is_empty() || (bindings.len() == 1 && bindings[0].0 == "_") {
        Some((is_result, UnwrapRole::Failure))
    } else {
        None
    }
}

struct Collector<'a> {
    text: &'a str,
    lines: Vec<Line>,
    newline: &'a str,
    items: Vec<LintItem>,
    local_decls: Vec<HashSet<String>>,
}

impl<'a> Collector<'a> {
    fn new(text: &'a str) -> Self {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        Self {
            text,
            lines: build_lines(text),
            newline,
            items: Vec::new(),
            local_decls: Vec::new(),
        }
    }

    fn collect(mut self, module: &Module) -> Vec<LintItem> {
        self.module(module);
        self.items
    }

    fn module(&mut self, module: &Module) {
        for item in &module.items {
            self.item(item);
        }
        if !module.stmts.is_empty() {
            self.local_decls.push(local_names(&module.stmts));
            self.stmts(&module.stmts);
            self.local_decls.pop();
        }
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Fn(function) => self.function(function),
            Item::Trait(trait_item) => {
                for method in &trait_item.methods {
                    self.function(method);
                }
            }
            Item::Inst(instance) => {
                for method in &instance.methods {
                    self.function(method);
                }
            }
            Item::Test(test) => {
                self.local_decls.push(local_names(&test.body));
                self.stmts(&test.body);
                self.local_decls.pop();
            }
            Item::TopIf(top) => {
                for (_, block) in &top.branches {
                    self.block(block);
                }
                if let Some(block) = &top.else_body {
                    self.block(block);
                }
            }
            Item::Const(_) | Item::Struct(_) | Item::Enum(_) | Item::Use(_) | Item::Extern(_) => {}
        }
    }

    fn block(&mut self, block: &TopBlock) {
        for item in &block.items {
            self.item(item);
        }
        if !block.stmts.is_empty() {
            self.local_decls.push(local_names(&block.stmts));
            self.stmts(&block.stmts);
            self.local_decls.pop();
        }
    }

    fn function(&mut self, function: &FnItem) {
        self.void_return(function);
        if let Some(body) = &function.body {
            self.local_decls.push(local_names(body));
            self.stmts(body);
            self.local_decls.pop();
        }
    }

    fn stmts(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Match { value, arms, span } => {
                self.match_stmt(value, arms, *span);
                for arm in arms {
                    self.stmts(&arm.body);
                }
            }
            Stmt::Var { else_body, .. } => {
                if let Some(body) = else_body {
                    self.stmts(body);
                }
            }
            Stmt::If {
                branches,
                else_body,
                ..
            }
            | Stmt::StaticIf {
                branches,
                else_body,
                ..
            } => {
                for (_, body) in branches {
                    self.stmts(body);
                }
                if let Some(body) = else_body {
                    self.stmts(body);
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ParFor { body, .. }
            | Stmt::With { body, .. }
            | Stmt::Defer { body, .. }
            | Stmt::StaticFor { body, .. } => self.stmts(body),
            Stmt::Assign { .. }
            | Stmt::Expr(_)
            | Stmt::Return { .. }
            | Stmt::ParBlock { .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. }
            | Stmt::Pass { .. }
            | Stmt::Assert { .. }
            | Stmt::StaticAssert { .. } => {}
        }
    }

    fn void_return(&mut self, function: &FnItem) {
        let Some(ret) = &function.ret else {
            return;
        };
        let TypeExprKind::Name(name, args) = &ret.kind else {
            return;
        };
        if name != "void" || !args.is_empty() {
            return;
        }
        let line_index = line_of(&self.lines, ret.span.start);
        let line_start = self.lines[line_index].start;
        let bytes = self.text.as_bytes();
        let mut start = ret.span.start as usize;
        while start > line_start && matches!(bytes[start - 1], b' ' | b'\t') {
            start -= 1;
        }
        if start == line_start {
            start = ret.span.start as usize;
        }
        let (line, column) = position(&self.lines, ret.span.start);
        self.items.push(LintItem {
            finding: Finding {
                code: LINT_VOID,
                message: format!(
                    "redundant `void` return type on `{}`; omit it",
                    function.name
                ),
                line,
                column,
            },
            edit: Edit {
                start: start as u32,
                end: ret.span.end,
                replacement: String::new(),
            },
        });
    }

    fn match_stmt(&mut self, value: &Expr, arms: &[MatchArm], span: Span) {
        let (code, message, edit) = if let Some(edit) = self.unwrap_match_edit(value, arms, span) {
            (
                LINT_UNWRAP,
                "nested Option/Result `match` can use guard-style unwrapping",
                edit,
            )
        } else if let Some(edit) = self.match_edit(value, arms, span) {
            (
                LINT_MATCH,
                "verbose `match` can be replaced with an `if ... is ...` chain",
                edit,
            )
        } else {
            return;
        };
        let (line, column) = position(&self.lines, span.start);
        self.items.push(LintItem {
            finding: Finding {
                code,
                message: message.into(),
                line,
                column,
            },
            edit,
        });
    }

    fn unwrap_match_edit(&self, value: &Expr, arms: &[MatchArm], span: Span) -> Option<Edit> {
        if arms.len() != 2 {
            return None;
        }
        let start = span.start as usize;
        if !self.text.get(start..)?.starts_with("match") {
            return None;
        }
        if self.text[start + 5..]
            .chars()
            .next()
            .map(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            .unwrap_or(false)
        {
            return None;
        }
        let match_line = line_of(&self.lines, span.start);
        let line = &self.lines[match_line];
        if !self.text[line.start..start].trim().is_empty() {
            return None;
        }
        let match_indent = line.indent;
        let value_text = match_value_text(&self.text[line.start..line.end])?;

        let mut header_lines = Vec::new();
        let mut header_indent = None;
        for arm in arms {
            let pattern = pattern_span(&arm.pattern);
            let pattern_line = line_of(&self.lines, pattern.start);
            if pattern_line != line_of(&self.lines, pattern.end.saturating_sub(1)) {
                return None;
            }
            let indent = self.lines[pattern_line].indent;
            if indent <= match_indent {
                return None;
            }
            if let Some(previous) = header_indent {
                if previous != indent {
                    return None;
                }
            } else {
                header_indent = Some(indent);
            }
            if !self.text[self.lines[pattern_line].start..pattern.start as usize]
                .trim()
                .is_empty()
            {
                return None;
            }
            if trailing_comment(
                &self.text[self.lines[pattern_line].start..self.lines[pattern_line].end],
            )
            .is_some()
            {
                return None;
            }
            if arm.body.is_empty() {
                return None;
            }
            header_lines.push(pattern_line);
        }
        let header_indent = header_indent?;
        let unit = header_indent.checked_sub(match_indent)?;
        if unit == 0 {
            return None;
        }
        let block_end = self.block_end(match_line, match_indent);
        if block_end <= match_line + 1 {
            return None;
        }
        let mut previous = match_line;
        for &header in &header_lines {
            if header <= previous || header >= block_end {
                return None;
            }
            previous = header;
        }

        let mut result_kind = None;
        let mut success: Option<(usize, Option<String>)> = None;
        let mut failure: Option<(usize, Pattern)> = None;
        for (index, arm) in arms.iter().enumerate() {
            let Some((is_result, role)) = classify_unwrap_arm(&arm.pattern) else {
                return None;
            };
            match result_kind {
                Some(previous) if previous != is_result => return None,
                _ => result_kind = Some(is_result),
            }
            match role {
                UnwrapRole::Success(binding) => {
                    if success.is_some() {
                        return None;
                    }
                    success = Some((index, binding));
                }
                UnwrapRole::Failure => {
                    if failure.is_some() {
                        return None;
                    }
                    failure = Some((index, arm.pattern.clone()));
                }
            }
        }
        let (success_index, binding) = success?;
        let (failure_index, failure_pattern) = failure?;
        if !body_diverges(&arms[failure_index].body) {
            return None;
        }
        if let Some(binding) = &binding {
            if self
                .local_decls
                .last()
                .map(|names| names.contains(binding))
                .unwrap_or(false)
            {
                return None;
            }
        }

        let mut bodies = Vec::new();
        for index in 0..arms.len() {
            let body_start = header_lines[index] + 1;
            let body_end = if index + 1 < arms.len() {
                header_lines[index + 1]
            } else {
                block_end
            };
            if body_start >= body_end {
                return None;
            }
            bodies.push((body_start, body_end));
        }
        let (success_start, success_end) = bodies[success_index];
        let (failure_start, failure_end) = bodies[failure_index];

        let value_text = if needs_parens(value) {
            format!("({})", value_text)
        } else {
            value_text.to_string()
        };

        let mut out = String::new();
        if let Some(comment) = trailing_comment(self.text[line.start..line.end].trim_end()) {
            out.push_str(&" ".repeat(match_indent));
            out.push_str(comment);
            out.push_str(self.newline);
        }
        out.push_str(&" ".repeat(match_indent));
        if let Some(binding) = &binding {
            out.push_str("var ");
            out.push_str(binding);
            out.push_str(" = ");
            out.push_str(&value_text);
            out.push_str(" else:");
        } else {
            out.push_str("if ");
            out.push_str(&value_text);
            out.push_str(" is ");
            out.push_str(&render_pattern(&failure_pattern, false));
            out.push(':');
        }
        out.push_str(self.newline);
        self.dedent_into(&mut out, failure_start, failure_end, unit);
        self.dedent_into(&mut out, success_start, success_end, unit * 2);

        let edit_start = line.start;
        let edit_end = if block_end < self.lines.len() {
            self.lines[block_end].start
        } else {
            self.text.len()
        };
        Some(Edit {
            start: edit_start as u32,
            end: edit_end as u32,
            replacement: out,
        })
    }

    fn match_edit(&self, value: &Expr, arms: &[MatchArm], span: Span) -> Option<Edit> {
        let start = span.start as usize;
        if !self.text.get(start..)?.starts_with("match") {
            return None;
        }
        if self.text[start + 5..]
            .chars()
            .next()
            .map(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            .unwrap_or(false)
        {
            return None;
        }
        if arms.is_empty() {
            return None;
        }
        let match_line = line_of(&self.lines, span.start);
        let line = &self.lines[match_line];
        if !self.text[line.start..start].trim().is_empty() {
            return None;
        }
        let match_indent = line.indent;
        let value_text = match_value_text(&self.text[line.start..line.end])?;

        let mut variant_count = 0usize;
        let mut header_indent = None;
        let mut header_lines = Vec::new();
        for (index, arm) in arms.iter().enumerate() {
            let span = pattern_span(&arm.pattern);
            let pattern_line = line_of(&self.lines, span.start);
            if pattern_line != line_of(&self.lines, span.end.saturating_sub(1)) {
                return None;
            }
            let indent = self.lines[pattern_line].indent;
            if indent <= match_indent {
                return None;
            }
            if let Some(previous) = header_indent {
                if previous != indent {
                    return None;
                }
            } else {
                header_indent = Some(indent);
            }
            if !self.text[self.lines[pattern_line].start..span.start as usize]
                .trim()
                .is_empty()
            {
                return None;
            }
            match &arm.pattern {
                Pattern::Wildcard { .. } => {
                    if index + 1 != arms.len() {
                        return None;
                    }
                }
                Pattern::Variant { .. } => {
                    variant_count += 1;
                    let raw = &self.text[span.start as usize..span.end as usize];
                    if raw.contains('.') {
                        return None;
                    }
                }
            }
            if arm.body.is_empty() {
                return None;
            }
            header_lines.push(pattern_line);
        }
        if variant_count == 0 {
            return None;
        }
        if variant_count > 1 && !expr_is_pure(value) {
            return None;
        }
        let header_indent = header_indent?;
        let unit = header_indent.checked_sub(match_indent)?;
        if unit == 0 {
            return None;
        }
        let block_end = self.block_end(match_line, match_indent);
        if block_end <= match_line + 1 {
            return None;
        }
        let mut previous = match_line;
        for &header in &header_lines {
            if header <= previous || header >= block_end {
                return None;
            }
            previous = header;
        }

        let value_text = if needs_parens(value) {
            format!("({})", value_text)
        } else {
            value_text.to_string()
        };

        let mut out = String::new();
        if let Some(comment) = trailing_comment(self.text[line.start..line.end].trim_end()) {
            out.push_str(&" ".repeat(match_indent));
            out.push_str(comment);
            out.push_str(self.newline);
        }
        for (index, arm) in arms.iter().enumerate() {
            let body_start = header_lines[index] + 1;
            let body_end = if index + 1 < arms.len() {
                header_lines[index + 1]
            } else {
                block_end
            };
            if body_start >= body_end {
                return None;
            }
            let wildcard = matches!(arm.pattern, Pattern::Wildcard { .. });
            let keyword = if index == 0 {
                "if"
            } else if wildcard {
                "else"
            } else {
                "elif"
            };
            out.push_str(&" ".repeat(match_indent));
            out.push_str(keyword);
            if !wildcard {
                out.push(' ');
                out.push_str(&value_text);
                out.push_str(" is ");
                out.push_str(&render_pattern(&arm.pattern, false));
            }
            out.push(':');
            let header = &self.lines[header_lines[index]];
            if let Some(comment) = trailing_comment(self.text[header.start..header.end].trim_end())
            {
                out.push(' ');
                out.push_str(comment);
            }
            out.push_str(self.newline);
            self.dedent_into(&mut out, body_start, body_end, unit);
        }

        let edit_start = line.start;
        let edit_end = if block_end < self.lines.len() {
            self.lines[block_end].start
        } else {
            self.text.len()
        };
        Some(Edit {
            start: edit_start as u32,
            end: edit_end as u32,
            replacement: out,
        })
    }

    fn block_end(&self, start_line: usize, indent: usize) -> usize {
        let mut end = start_line + 1;
        let mut index = start_line + 1;
        while index < self.lines.len() {
            let line = &self.lines[index];
            let raw = &self.text[line.start..line.end];
            if raw.trim().is_empty() {
                index += 1;
                continue;
            }
            if line.indent <= indent {
                break;
            }
            end = index + 1;
            index += 1;
        }
        end
    }

    fn dedent_into(&self, out: &mut String, start: usize, end: usize, unit: usize) {
        for index in start..end {
            let line = &self.lines[index];
            let raw = &self.text[line.start..line.end];
            if raw.trim().is_empty() {
                out.push_str(self.newline);
            } else {
                let remove = unit.min(line.indent);
                out.push_str(&raw[remove..]);
                out.push_str(self.newline);
            }
        }
    }
}

fn parse_module(file: FileId, text: &str) -> Result<Module, Diagnostics> {
    let mut diags = Diagnostics::default();
    let tokens = crate::lex::lex(file, text, &mut diags);
    let module = crate::parse::parse(tokens, &mut diags);
    if diags.has_errors() {
        Err(diags)
    } else {
        Ok(module)
    }
}

fn collect_items(text: &str, module: &Module) -> Vec<LintItem> {
    Collector::new(text).collect(module)
}

pub fn check(file: FileId, text: &str) -> Result<Vec<Finding>, Diagnostics> {
    let module = parse_module(file, text)?;
    let mut findings: Vec<Finding> = collect_items(text, &module)
        .into_iter()
        .map(|item| item.finding)
        .collect();
    findings.sort_by_key(|finding| (finding.line, finding.column));
    Ok(findings)
}

pub fn fix(file: FileId, text: &str) -> Result<(String, Vec<Finding>), Diagnostics> {
    let mut current = text.to_string();
    let mut findings = Vec::new();
    for _ in 0..128 {
        let module = match parse_module(file, &current) {
            Ok(module) => module,
            Err(diags) => {
                if current == text {
                    return Err(diags);
                }
                break;
            }
        };
        let items = collect_items(&current, &module);
        if items.is_empty() {
            break;
        }
        let selected = select_non_overlapping(items);
        if selected.is_empty() {
            break;
        }
        let edits: Vec<Edit> = selected.iter().map(|item| item.edit.clone()).collect();
        let candidate = apply_edits(&current, &edits);
        if candidate == current || parse_module(file, &candidate).is_err() {
            break;
        }
        findings.extend(selected.into_iter().map(|item| item.finding));
        current = candidate;
    }
    findings.sort_by_key(|finding| (finding.line, finding.column));
    Ok((current, findings))
}

fn select_non_overlapping(mut items: Vec<LintItem>) -> Vec<LintItem> {
    items.sort_by(|a, b| {
        a.edit
            .start
            .cmp(&b.edit.start)
            .then(b.edit.end.cmp(&a.edit.end))
    });
    let mut selected = Vec::new();
    let mut cursor: Option<u32> = None;
    for item in items {
        let available = cursor
            .map(|cursor| item.edit.start >= cursor)
            .unwrap_or(true);
        if available {
            cursor = Some(item.edit.end);
            selected.push(item);
        }
    }
    selected
}

fn apply_edits(text: &str, edits: &[Edit]) -> String {
    let mut ordered: Vec<&Edit> = edits.iter().collect();
    ordered.sort_by_key(|edit| edit.start);
    let mut out = text.to_string();
    for edit in ordered.iter().rev() {
        out.replace_range(edit.start as usize..edit.end as usize, &edit.replacement);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(source: &str) -> String {
        fix(0, source)
            .unwrap_or_else(|_| panic!("fix should parse"))
            .0
    }

    fn findings(source: &str) -> Vec<Finding> {
        check(0, source).unwrap_or_else(|_| panic!("check should parse"))
    }

    #[test]
    fn reports_and_fixes_verbose_match() {
        let source = "enum E:\n    A\n    B\n\nfn f(e E):\n    match e:\n        A:\n            pass\n        B:\n            pass\n";
        let findings = findings(source);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, LINT_MATCH);
        let out = fixed(source);
        assert!(out.contains("if e is A:"));
        assert!(out.contains("elif e is B:"));
        assert_eq!(fixed(&out), out);
    }

    #[test]
    fn fixes_void_return() {
        let source = "fn f() void:\n    pass\n";
        let findings = findings(source);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, LINT_VOID);
        assert_eq!(fixed(source), "fn f():\n    pass\n");
    }

    #[test]
    fn keeps_nested_none_pattern_parentheses() {
        let source = "fn f(o Option(Option(i32))) i32:\n    match o:\n        Some(None()):\n            return 1\n        Some(Some(v)):\n            return v\n        None:\n            return 0\n";
        let out = fixed(source);
        assert!(out.contains("if o is Some(None()):"));
        assert!(out.contains("elif o is Some(Some(v)):"));
    }

    #[test]
    fn skips_impure_multi_arm_match() {
        let source = "enum E:\n    A\n    B\n\nfn get() E:\n    return E.A\n\nfn f():\n    match get():\n        A:\n            pass\n        B:\n            pass\n";
        let findings = findings(source);
        assert!(findings.is_empty());
        assert_eq!(fixed(source), source);
    }

    #[test]
    fn fixes_result_unwrap_match() {
        let source = "fn get() Result(i32, Err):\n    return Fine(1)\n\nfn f() Result(i32, Err):\n    match get():\n        Fine(v):\n            return v\n        Err(_):\n            return Err.Message(\"bad\")\n";
        let findings = findings(source);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, LINT_UNWRAP);
        let out = fixed(source);
        assert!(out.contains("var v = get() else:"));
        assert!(out.contains("return v"));
        assert_eq!(fixed(&out), out);
    }

    #[test]
    fn fixes_option_unwrap_match() {
        let source = "fn f(o Option(i32)) i32:\n    match o:\n        Some(v):\n            return v\n        None:\n            return 0\n";
        let findings = findings(source);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, LINT_UNWRAP);
        let out = fixed(source);
        assert!(out.contains("var v = o else:"));
        assert!(out.contains("return v"));
    }

    #[test]
    fn fixes_wildcard_success_unwrap_match() {
        let source = "fn get() Result(i32, Err):\n    return Fine(1)\n\nfn f() i32:\n    match get():\n        Fine(_):\n            return 0\n        Err(_):\n            return 1\n";
        let out = fixed(source);
        assert!(out.contains("if get() is Err(_):"));
        assert!(!out.contains("match get()"));
    }

    #[test]
    fn skips_unwrap_when_failure_does_not_diverge() {
        let source = "fn get() Result(i32, Err):\n    return Fine(1)\n\nfn f() i32:\n    match get():\n        Fine(v):\n            return v\n        Err(_):\n            print(\"bad\")\n    return 0\n";
        let findings = findings(source);
        assert!(findings.is_empty());
        assert_eq!(fixed(source), source);
    }

    #[test]
    fn skips_unwrap_when_binding_name_collides() {
        let source = "fn get() Result(i32, Err):\n    return Fine(1)\n\nfn f() i32:\n    var v = 9\n    match get():\n        Fine(v):\n            return v\n        Err(_):\n            return 0\n    return v\n";
        let findings = findings(source);
        assert!(findings.is_empty());
        assert_eq!(fixed(source), source);
    }
}
