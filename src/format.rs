use crate::diag::Diagnostics;
use crate::lex::{TokenKind, lex};
use crate::source::SourceFile;

const MAX_WIDTH: usize = 90;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Top,
    BulkConst,
    BulkVar,
    TypeBlock,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColonRole {
    Normal,
    Prefix,
    DoubleFirst,
    DoubleSecond,
    TaskSep,
}

struct Tok {
    kind: TokenKind,
    text: String,
    start: u32,
    end: u32,
    line: usize,
    unary: bool,
    colon: ColonRole,
}

struct Line {
    indent: usize,
    blank: bool,
    comment_only: bool,
    comment: Option<String>,
    tokens: Vec<usize>,
    continuation: bool,
    start_depth: usize,
    output_indent: Option<usize>,
    opens_block: bool,
    child_kind: BlockKind,
    depth: usize,
    context: BlockKind,
    content: String,
    assign_byte: Option<usize>,
    assign_col: Option<usize>,
    field_name_len: Option<usize>,
    field_name_end: Option<usize>,
    is_function: bool,
}

pub fn format_source(text: &str) -> String {
    let mut diags = Diagnostics::default();
    let raw_tokens = lex(0, text, &mut diags);
    let source = SourceFile::new("<fmt>", text.to_string());

    let mut toks: Vec<Tok> = Vec::new();
    for token in raw_tokens {
        if matches!(
            token.kind,
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
        ) {
            continue;
        }
        let start = token.span.start as usize;
        let end = token.span.end as usize;
        if start > text.len() || end > text.len() || start > end {
            continue;
        }
        let line = source.line_col(token.span.start).0 as usize - 1;
        toks.push(Tok {
            kind: token.kind,
            text: text[start..end].to_string(),
            start: token.span.start,
            end: token.span.end,
            line,
            unary: false,
            colon: ColonRole::Normal,
        });
    }

    classify_tokens(&mut toks);

    let parts: Vec<&str> = text.split('\n').collect();
    let line_count = parts.len();
    let mut by_line: Vec<Vec<usize>> = vec![Vec::new(); line_count];
    for (index, token) in toks.iter().enumerate() {
        if token.line < line_count {
            by_line[token.line].push(index);
        }
    }

    let start_depth = line_start_depths(&toks, line_count);
    let end_depth = line_end_depths(&toks, line_count);

    let mut lines: Vec<Line> = Vec::with_capacity(line_count);
    let mut previous_last: Option<usize> = None;
    let mut statement_kind = BlockKind::Other;
    for (index, part) in parts.iter().enumerate() {
        let part = part.strip_suffix('\r').unwrap_or(part);
        let blank = part.trim().is_empty();
        let hash = find_comment(part);
        let comment = hash.map(|at| part[at..].trim_end().to_string());
        let comment_only = hash.map(|at| part[..at].trim().is_empty()).unwrap_or(false) && !blank;
        let indent = leading_width(part);
        let tokens = if blank || comment_only {
            Vec::new()
        } else {
            by_line[index].clone()
        };
        let first = tokens.first().map(|&t| &toks[t]);
        let leading_continuation = first
            .map(|token| {
                start_depth[index] > 0
                    || is_continuation_operator(&token.kind, token.unary)
                    || matches!(token.kind, TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace)
            })
            .unwrap_or(false);
        let trailing_continuation = previous_last
            .map(|id| is_continuation_tail(&toks[id].kind))
            .unwrap_or(false);
        let continuation = leading_continuation || trailing_continuation;
        let last_colon = tokens
            .last()
            .map(|&t| matches!(toks[t].kind, TokenKind::Colon))
            .unwrap_or(false);
        let bulk_marker = (tokens.len() == 2
            && matches!(toks[tokens[0]].kind, TokenKind::Var | TokenKind::Const)
            && matches!(toks[tokens[1]].kind, TokenKind::Colon))
            || (tokens.len() == 3
                && matches!(toks[tokens[0]].kind, TokenKind::Export)
                && matches!(toks[tokens[1]].kind, TokenKind::Const)
                && matches!(toks[tokens[2]].kind, TokenKind::Colon));
        let opens_block = last_colon && end_depth[index] == 0;
        let line_kind = block_kind_of(&toks, &tokens, bulk_marker);
        let child_kind = if opens_block {
            if continuation {
                statement_kind
            } else {
                line_kind
            }
        } else {
            BlockKind::Other
        };
        let is_function = !continuation && is_function_line(&toks, &tokens);
        if !blank && !comment_only {
            if !continuation {
                statement_kind = line_kind;
            }
            previous_last = tokens.last().copied();
        } else if blank {
            previous_last = None;
        }
        lines.push(Line {
            indent,
            blank,
            comment_only,
            comment,
            tokens,
            continuation,
            start_depth: start_depth[index],
            output_indent: None,
            opens_block,
            child_kind,
            depth: 0,
            context: BlockKind::Top,
            content: String::new(),
            assign_byte: None,
            assign_col: None,
            field_name_len: None,
            field_name_end: None,
            is_function,
        });
    }

    assign_depths(&mut lines, &toks);
    assign_contexts(&mut lines);
    render_lines(&mut lines, &toks);
    align_assignments(&mut lines);
    align_fields(&mut lines);

    let mut out = emit_lines(&lines, &toks);
    align_signature_parameters(&mut out);
    separate_functions(&mut out);

    let mut result = String::new();
    for line in &out {
        if line.blank {
            result.push('\n');
        } else {
            result.push_str(&line.text);
            result.push('\n');
        }
    }
    result
}

struct OutLine {
    text: String,
    blank: bool,
    comment_only: bool,
    depth: usize,
    opens_block: bool,
    is_function: bool,
}

impl OutLine {
    fn blank() -> Self {
        Self {
            text: String::new(),
            blank: true,
            comment_only: false,
            depth: 0,
            opens_block: false,
            is_function: false,
        }
    }
}

fn classify_tokens(toks: &mut [Tok]) {
    let mut expect_operand = true;
    for token in toks.iter_mut() {
        match token.kind {
            TokenKind::Minus
            | TokenKind::Bang
            | TokenKind::Caret
            | TokenKind::Tilde
            | TokenKind::Not => {
                token.unary = expect_operand;
            }
            _ => {}
        }
        expect_operand = !matches!(
            token.kind,
            TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::Str(_)
                | TokenKind::Rune(_)
                | TokenKind::Ident(_)
                | TokenKind::SelfKw
                | TokenKind::Underscore
                | TokenKind::True
                | TokenKind::False
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Question
        );
    }

    for i in 0..toks.len() {
        if !matches!(toks[i].kind, TokenKind::Colon) {
            continue;
        }
        let prev = i.checked_sub(1).filter(|&p| toks[p].line == toks[i].line);
        let next = (i + 1 < toks.len())
            .then_some(i + 1)
            .filter(|&n| toks[n].line == toks[i].line);
        let role = if let Some(p) = prev {
            if matches!(toks[p].kind, TokenKind::Colon) && toks[p].colon == ColonRole::DoubleFirst {
                ColonRole::DoubleSecond
            } else if next
                .map(|n| matches!(toks[n].kind, TokenKind::Colon))
                .unwrap_or(false)
            {
                ColonRole::DoubleFirst
            } else if matches!(toks[p].kind, TokenKind::Task) {
                ColonRole::TaskSep
            } else if let Some(n) = next {
                if toks[i].end == toks[n].start && !is_atom_end(&toks[p].kind) {
                    ColonRole::Prefix
                } else {
                    ColonRole::Normal
                }
            } else {
                ColonRole::Normal
            }
        } else if next
            .map(|n| matches!(toks[n].kind, TokenKind::Colon))
            .unwrap_or(false)
        {
            ColonRole::DoubleFirst
        } else if let Some(n) = next {
            if toks[i].end == toks[n].start {
                ColonRole::Prefix
            } else {
                ColonRole::Normal
            }
        } else {
            ColonRole::Normal
        };
        toks[i].colon = role;
    }
}

fn line_start_depths(toks: &[Tok], line_count: usize) -> Vec<usize> {
    let mut depths = vec![0usize; line_count];
    let mut seen = vec![false; line_count];
    let mut depth = 0usize;
    for token in toks {
        if token.line >= line_count {
            continue;
        }
        if !seen[token.line] {
            depths[token.line] = depth;
            seen[token.line] = true;
        }
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1)
            }
            _ => {}
        }
    }
    depths
}

fn line_end_depths(toks: &[Tok], line_count: usize) -> Vec<usize> {
    let mut depths = vec![0usize; line_count];
    let mut depth = 0usize;
    for token in toks {
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1)
            }
            _ => {}
        }
        if token.line < line_count {
            depths[token.line] = depth;
        }
    }
    depths
}

fn is_continuation_operator(kind: &TokenKind, unary: bool) -> bool {
    if unary {
        return false;
    }
    matches!(
        kind,
        TokenKind::Dot
            | TokenKind::Comma
            | TokenKind::Plus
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
    )
}

fn is_continuation_tail(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Dot
            | TokenKind::Comma
            | TokenKind::Plus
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
            | TokenKind::Assign
            | TokenKind::PlusEq
            | TokenKind::MinusEq
            | TokenKind::StarEq
            | TokenKind::SlashEq
            | TokenKind::PercentEq
            | TokenKind::Arrow
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::LBrace
            | TokenKind::If
            | TokenKind::Elif
    )
}

fn depth_for_width(stack: &[(usize, usize)], width: usize) -> usize {
    for &(entry_width, entry_depth) in stack.iter().rev() {
        if entry_width <= width {
            return if entry_width == width {
                entry_depth
            } else {
                entry_depth + 1
            };
        }
    }
    0
}

fn assign_depths(lines: &mut [Line], toks: &[Tok]) {
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    let mut statement_depth = 0;
    let mut statement_width = 0;
    let mut statement_indent = 0;
    let mut pending: Option<(usize, usize)> = None;
    let mut open_indents: Vec<usize> = Vec::new();
    for line in lines.iter_mut() {
        if line.blank {
            line.depth = stack.last().map(|entry| entry.1).unwrap_or(0);
            continue;
        }
        if line.comment_only {
            let width = line.indent;
            line.depth = if let Some((parent_depth, _)) = pending {
                parent_depth + 1
            } else {
                depth_for_width(&stack, width)
            };
            continue;
        }
        let line_indent;
        if line.continuation {
            line.depth = statement_depth;
            line_indent = if line.start_depth > 0 {
                let opener = open_indents
                    .get(line.start_depth - 1)
                    .copied()
                    .unwrap_or(statement_depth * 4);
                let first_is_close = line
                    .tokens
                    .first()
                    .map(|&id| {
                        matches!(
                            toks[id].kind,
                            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
                        )
                    })
                    .unwrap_or(false);
                if first_is_close { opener } else { opener + 4 }
            } else {
                statement_indent + 4
            };
            line.output_indent = Some(line_indent);
            if line.opens_block {
                pending = Some((statement_depth, statement_width));
            }
        } else {
            let width = line.indent;
            if let Some((parent_depth, _)) = pending.take() {
                let depth = parent_depth + 1;
                if let Some(position) = stack.iter().rposition(|entry| entry.0 == width) {
                    stack.truncate(position + 1);
                    if position < depth {
                        stack.push((width, depth));
                    }
                } else {
                    while stack.len() > 1 && stack.last().unwrap().0 >= width {
                        stack.pop();
                    }
                    stack.push((width, depth));
                }
                line.depth = depth;
            } else if let Some(position) = stack.iter().rposition(|entry| entry.0 == width) {
                stack.truncate(position + 1);
                line.depth = position;
            } else if width > stack.last().unwrap().0 {
                let depth = stack.last().unwrap().1 + 1;
                stack.push((width, depth));
                line.depth = depth;
            } else {
                while stack.len() > 1 && stack.last().unwrap().0 > width {
                    stack.pop();
                }
                let last = *stack.last().unwrap();
                if last.0 == width {
                    line.depth = last.1;
                } else {
                    let depth = last.1 + 1;
                    stack.push((width, depth));
                    line.depth = depth;
                }
            }
            statement_depth = line.depth;
            statement_width = width;
            statement_indent = line.depth * 4;
            line_indent = statement_indent;
            if line.opens_block {
                pending = Some((line.depth, width));
            }
        }
        for &id in &line.tokens {
            match toks[id].kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    open_indents.push(line_indent);
                }
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    open_indents.pop();
                }
                _ => {}
            }
        }
    }
}

fn assign_contexts(lines: &mut [Line]) {
    let mut contexts: Vec<BlockKind> = vec![BlockKind::Top];
    for line in lines.iter_mut() {
        if line.blank {
            continue;
        }
        if line.continuation || line.comment_only {
            let depth = line.depth.min(contexts.len().saturating_sub(1));
            line.context = contexts[depth];
            if line.opens_block {
                contexts.truncate(depth + 1);
                contexts.push(line.child_kind);
            }
            continue;
        }
        let depth = line.depth;
        if depth >= contexts.len() {
            contexts.resize(depth + 1, BlockKind::Other);
        }
        line.context = contexts[depth];
        contexts.truncate(depth + 1);
        if line.opens_block {
            contexts.push(line.child_kind);
        }
    }
}

fn render_lines(lines: &mut [Line], toks: &[Tok]) {
    for line in lines.iter_mut() {
        if line.blank || line.comment_only {
            continue;
        }
        render_line(line, toks);
    }
}

fn render_line(line: &mut Line, toks: &[Tok]) {
    let path_mode = line
        .tokens
        .first()
        .map(|&t| matches!(toks[t].kind, TokenKind::Use | TokenKind::Import))
        .unwrap_or(false);
    let mut out = String::new();
    let mut paren = 0usize;
    let mut prev: Option<usize> = None;
    let mut assign_byte = None;
    let mut assign_col = None;
    for &id in &line.tokens {
        let token = &toks[id];
        if let Some(p) = prev {
            let slash =
                matches!(token.kind, TokenKind::Slash) || matches!(toks[p].kind, TokenKind::Slash);
            let keyword = path_mode && matches!(toks[p].kind, TokenKind::Use | TokenKind::Import);
            if keyword || (!(path_mode && slash) && space_between(toks, p, id)) {
                out.push(' ');
            }
        }
        if paren == 0 && matches!(token.kind, TokenKind::Assign) && assign_byte.is_none() {
            assign_byte = Some(out.len());
            assign_col = Some(out.chars().count());
        }
        out.push_str(&token.text);
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => paren += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                paren = paren.saturating_sub(1)
            }
            _ => {}
        }
        prev = Some(id);
    }
    let first = line.tokens.first().map(|&t| &toks[t]);
    let field_name_len = if line.tokens.len() > 1 {
        first.map(|t| t.text.chars().count())
    } else {
        None
    };
    let field_name_end = if field_name_len.is_some() {
        first.map(|t| t.text.len())
    } else {
        None
    };
    line.content = out;
    line.assign_byte = assign_byte;
    line.assign_col = assign_col;
    line.field_name_len = field_name_len;
    line.field_name_end = field_name_end;
}

fn space_between(toks: &[Tok], prev_index: usize, cur_index: usize) -> bool {
    let prev = &toks[prev_index];
    let cur = &toks[cur_index];
    if is_open(&prev.kind) || matches!(prev.kind, TokenKind::Dot) {
        return false;
    }
    if matches!(prev.kind, TokenKind::RBracket)
        && prev_index > 0
        && matches!(toks[prev_index - 1].kind, TokenKind::LBracket)
    {
        return false;
    }
    match cur.kind {
        TokenKind::Comma
        | TokenKind::RParen
        | TokenKind::RBracket
        | TokenKind::RBrace
        | TokenKind::Semicolon
        | TokenKind::Question
        | TokenKind::Dot => return false,
        TokenKind::Colon => {
            return match cur.colon {
                ColonRole::DoubleFirst => !is_open(&prev.kind),
                ColonRole::DoubleSecond => false,
                ColonRole::Prefix => !is_open(&prev.kind),
                ColonRole::TaskSep => false,
                ColonRole::Normal => false,
            };
        }
        TokenKind::LParen => {
            if prev.unary
                && matches!(
                    prev.kind,
                    TokenKind::Minus | TokenKind::Bang | TokenKind::Caret | TokenKind::Tilde
                )
            {
                return false;
            }
            if is_atom_end(&prev.kind)
                || matches!(
                    prev.kind,
                    TokenKind::Fn | TokenKind::Reduce | TokenKind::Alloc | TokenKind::AllocUninit
                )
            {
                return false;
            }
            return true;
        }
        TokenKind::LBracket => {
            if is_atom_end(&prev.kind) {
                return cur.start > prev.end;
            }
            return true;
        }
        _ => {}
    }
    match prev.kind {
        TokenKind::Colon => {
            return match prev.colon {
                ColonRole::Prefix | ColonRole::DoubleFirst => false,
                _ => true,
            };
        }
        TokenKind::Comma | TokenKind::Semicolon => return true,
        _ => {}
    }
    if prev.unary
        && matches!(
            prev.kind,
            TokenKind::Minus | TokenKind::Bang | TokenKind::Caret | TokenKind::Tilde
        )
    {
        return false;
    }
    true
}

fn emit_lines(lines: &[Line], toks: &[Tok]) -> Vec<OutLine> {
    let mut out: Vec<OutLine> = Vec::new();
    for line in lines {
        if line.blank {
            if out.is_empty() || out.last().map(|l| l.blank).unwrap_or(false) {
                continue;
            }
            out.push(OutLine::blank());
            continue;
        }
        let indent = line.output_indent.unwrap_or(line.depth * 4);
        if line.comment_only {
            let mut text = " ".repeat(indent);
            if let Some(comment) = &line.comment {
                text.push_str(comment);
            }
            out.push(OutLine {
                text,
                blank: false,
                comment_only: true,
                depth: line.depth,
                opens_block: false,
                is_function: false,
            });
            continue;
        }
        let comment_width = line
            .comment
            .as_ref()
            .map(|comment| comment.chars().count() + 1)
            .unwrap_or(0);
        let content_width = line.content.chars().count();
        let rendered = if indent + content_width + comment_width > MAX_WIDTH {
            wrap_line_tokens(&line.tokens, toks, indent)
        } else {
            vec![format!("{}{}", " ".repeat(indent), line.content)]
        };
        let last = rendered.len().saturating_sub(1);
        for (index, mut text) in rendered.into_iter().enumerate() {
            if index == last {
                if let Some(comment) = &line.comment {
                    if !text.trim_end().is_empty() {
                        text.push(' ');
                    }
                    text.push_str(comment);
                }
            }
            out.push(OutLine {
                text,
                blank: false,
                comment_only: false,
                depth: line.depth,
                opens_block: index == last && line.opens_block,
                is_function: index == 0 && line.is_function,
            });
        }
    }
    while out.last().map(|l| l.blank).unwrap_or(false) {
        out.pop();
    }
    out
}

fn wrap_line_tokens(tokens: &[usize], toks: &[Tok], indent: usize) -> Vec<String> {
    if tokens.is_empty() {
        return vec![" ".repeat(indent)];
    }
    let path_mode = matches!(
        toks[tokens[0]].kind,
        TokenKind::Use | TokenKind::Import
    );
    layout_ids(toks, tokens, indent, MAX_WIDTH, path_mode)
}

fn layout_ids(
    toks: &[Tok],
    ids: &[usize],
    indent: usize,
    max: usize,
    path_mode: bool,
) -> Vec<String> {
    if ids.is_empty() {
        return vec![" ".repeat(indent)];
    }
    let text = render_ids(toks, ids, path_mode);
    if indent + text.chars().count() <= max || ids.len() == 1 {
        return vec![format!("{}{}", " ".repeat(indent), text)];
    }
    let operators = split_operator_positions(toks, ids);
    if !operators.is_empty() {
        let chunks = split_ids_at(ids, &operators);
        return layout_chunks(
            toks,
            &chunks,
            indent,
            max,
            path_mode,
            starts_statement_like(toks, ids),
        );
    }
    if let Some((open, close)) = choose_delimiter_pair(toks, ids) {
        return layout_delimited(toks, ids, open, close, indent, max, path_mode);
    }
    vec![format!("{}{}", " ".repeat(indent), text)]
}

fn layout_chunks(
    toks: &[Tok],
    chunks: &[Vec<usize>],
    indent: usize,
    max: usize,
    path_mode: bool,
    statement_like: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_indent = indent;
    let continuation_indent = if statement_like { indent + 4 } else { indent };
    for chunk in chunks {
        if current.is_empty() {
            current.extend_from_slice(chunk);
        } else {
            let mut candidate = current.clone();
            candidate.extend_from_slice(chunk);
            let candidate_text = render_ids(toks, &candidate, path_mode);
            if current_indent + candidate_text.chars().count() <= max {
                current = candidate;
            } else {
                flush_chunk(&mut lines, toks, &mut current, current_indent, max, path_mode);
                current_indent = continuation_indent;
                current.extend_from_slice(chunk);
            }
        }
        if !current.is_empty()
            && current_indent + render_ids(toks, &current, path_mode).chars().count() > max
        {
            let sub = layout_ids(toks, &current, current_indent, max, path_mode);
            lines.extend(sub);
            current.clear();
            current_indent = continuation_indent;
        }
    }
    flush_chunk(&mut lines, toks, &mut current, current_indent, max, path_mode);
    lines
}

fn flush_chunk(
    lines: &mut Vec<String>,
    toks: &[Tok],
    current: &mut Vec<usize>,
    indent: usize,
    max: usize,
    path_mode: bool,
) {
    if current.is_empty() {
        return;
    }
    if indent + render_ids(toks, current, path_mode).chars().count() > max {
        lines.extend(layout_ids(toks, current, indent, max, path_mode));
    } else {
        lines.push(format!(
            "{}{}",
            " ".repeat(indent),
            render_ids(toks, current, path_mode)
        ));
    }
    current.clear();
}

fn layout_delimited(
    toks: &[Tok],
    ids: &[usize],
    open: usize,
    close: usize,
    indent: usize,
    max: usize,
    path_mode: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    let prefix = &ids[..=open];
    let prefix_text = render_ids(toks, prefix, path_mode);
    if indent + prefix_text.chars().count() > max && prefix.len() > 1 {
        lines.extend(layout_ids(toks, prefix, indent, max, path_mode));
    } else {
        lines.push(format!("{}{}", " ".repeat(indent), prefix_text));
    }
    let inner = &ids[open + 1..close];
    for (start, end) in comma_ranges(toks, inner) {
        lines.extend(layout_ids(
            toks,
            &inner[start..end],
            indent + 4,
            max,
            path_mode,
        ));
    }
    let suffix = &ids[close..];
    if indent + render_ids(toks, suffix, path_mode).chars().count() > max {
        lines.extend(layout_ids(toks, suffix, indent, max, path_mode));
    } else {
        lines.push(format!(
            "{}{}",
            " ".repeat(indent),
            render_ids(toks, suffix, path_mode)
        ));
    }
    lines
}

fn split_operator_positions(toks: &[Tok], ids: &[usize]) -> Vec<usize> {
    let mut depth = 0usize;
    let mut logical = Vec::new();
    let mut binary = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        let token = &toks[id];
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        if depth != 0 || index == 0 || token.unary {
            continue;
        }
        if matches!(token.kind, TokenKind::And | TokenKind::Or) {
            logical.push(index);
        } else if is_binary_operator(&token.kind) {
            binary.push(index);
        }
    }
    if logical.is_empty() { binary } else { logical }
}

fn is_binary_operator(kind: &TokenKind) -> bool {
    matches!(
        kind,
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
    )
}

fn starts_statement_like(toks: &[Tok], ids: &[usize]) -> bool {
    if let Some(&first) = ids.first() {
        if matches!(
            toks[first].kind,
            TokenKind::Return
                | TokenKind::If
                | TokenKind::Elif
                | TokenKind::Var
                | TokenKind::Const
                | TokenKind::Type
                | TokenKind::Enum
                | TokenKind::Trait
                | TokenKind::Inst
                | TokenKind::Test
                | TokenKind::Use
                | TokenKind::Import
                | TokenKind::Export
                | TokenKind::Extern
                | TokenKind::Fn
                | TokenKind::Pure
                | TokenKind::Static
                | TokenKind::For
                | TokenKind::Match
                | TokenKind::Assert
                | TokenKind::Par
                | TokenKind::With
                | TokenKind::Defer
                | TokenKind::Spawn
        ) {
            return true;
        }
    }
    let mut depth = 0usize;
    for &id in ids {
        match toks[id].kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::Assign
            | TokenKind::PlusEq
            | TokenKind::MinusEq
            | TokenKind::StarEq
            | TokenKind::SlashEq
            | TokenKind::PercentEq
                if depth == 0 =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn split_ids_at(ids: &[usize], positions: &[usize]) -> Vec<Vec<usize>> {
    let mut chunks = Vec::new();
    let mut start = 0;
    for &position in positions {
        if position > start {
            chunks.push(ids[start..position].to_vec());
            start = position;
        }
    }
    if start < ids.len() {
        chunks.push(ids[start..].to_vec());
    }
    chunks
}

fn comma_ranges(toks: &[Tok], ids: &[usize]) -> Vec<(usize, usize)> {
    if ids.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, &id) in ids.iter().enumerate() {
        match toks[id].kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
            }
            TokenKind::Comma if depth == 0 => {
                ranges.push((start, index + 1));
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < ids.len() {
        ranges.push((start, ids.len()));
    }
    ranges
}

fn choose_delimiter_pair(toks: &[Tok], ids: &[usize]) -> Option<(usize, usize)> {
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        match toks[id].kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => stack.push(index),
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if let Some(open) = stack.pop() {
                    if stack.is_empty() {
                        let commas = comma_ranges(toks, &ids[open + 1..index]).len();
                        let nonempty = index > open + 1;
                        pairs.push((open, index, commas, nonempty));
                    }
                }
            }
            _ => {}
        }
    }
    pairs
        .iter()
        .find(|(_, _, commas, _)| *commas > 1)
        .or_else(|| pairs.iter().find(|(_, _, commas, _)| *commas == 1))
        .or_else(|| pairs.iter().find(|(_, _, _, nonempty)| *nonempty))
        .map(|(open, close, _, _)| (*open, *close))
}

fn render_ids(toks: &[Tok], ids: &[usize], path_mode: bool) -> String {
    let mut out = String::new();
    let mut prev: Option<usize> = None;
    for &id in ids {
        let token = &toks[id];
        if let Some(p) = prev {
            let slash =
                matches!(token.kind, TokenKind::Slash) || matches!(toks[p].kind, TokenKind::Slash);
            let keyword = path_mode && matches!(toks[p].kind, TokenKind::Use | TokenKind::Import);
            if keyword || (!(path_mode && slash) && space_between(toks, p, id)) {
                out.push(' ');
            }
        }
        out.push_str(&token.text);
        prev = Some(id);
    }
    out
}

fn align_assignments(lines: &mut [Line]) {
    let mut i = 0;
    while i < lines.len() {
        if !is_assign_group_line(&lines[i]) {
            i += 1;
            continue;
        }
        let context = lines[i].context;
        let depth = lines[i].depth;
        let mut j = i;
        let mut target = 0;
        while j < lines.len() {
            let line = &lines[j];
            if !is_assign_group_line(line) || line.context != context || line.depth != depth {
                break;
            }
            target = target.max(line.assign_col.unwrap());
            j += 1;
        }
        for line in &mut lines[i..j] {
            let column = line.assign_col.unwrap();
            if column < target {
                let padding = " ".repeat(target - column);
                line.content.insert_str(line.assign_byte.unwrap(), &padding);
            }
        }
        i = j;
    }
}

fn is_assign_group_line(line: &Line) -> bool {
    !line.blank
        && !line.comment_only
        && !line.continuation
        && matches!(line.context, BlockKind::BulkConst | BlockKind::BulkVar)
        && line.assign_byte.is_some()
}

fn align_fields(lines: &mut [Line]) {
    let mut i = 0;
    while i < lines.len() {
        if !is_field_group_line(&lines[i]) {
            i += 1;
            continue;
        }
        let depth = lines[i].depth;
        let mut j = i;
        let mut target = 0;
        while j < lines.len() {
            let line = &lines[j];
            if !is_field_group_line(line) || line.depth != depth {
                break;
            }
            target = target.max(line.field_name_len.unwrap());
            j += 1;
        }
        for line in &mut lines[i..j] {
            let length = line.field_name_len.unwrap();
            if length < target {
                let padding = " ".repeat(target - length);
                line.content
                    .insert_str(line.field_name_end.unwrap(), &padding);
            }
        }
        i = j;
    }
}

fn is_field_group_line(line: &Line) -> bool {
    !line.blank
        && !line.comment_only
        && !line.continuation
        && line.context == BlockKind::TypeBlock
        && line.field_name_len.is_some()
        && line.assign_byte.is_none()
}

fn align_signature_parameters(out: &mut [OutLine]) {
    let mut index = 0;
    while index < out.len() {
        if !is_signature_opener(&out[index].text) {
            index += 1;
            continue;
        }
        let opener_indent = leading_width(&out[index].text);
        let mut params = Vec::new();
        let mut parameter_indent = None;
        let mut end = index + 1;
        while end < out.len() {
            if out[end].blank || out[end].comment_only {
                end += 1;
                continue;
            }
            let indent = leading_width(&out[end].text);
            if indent <= opener_indent {
                break;
            }
            let indent = parameter_indent.get_or_insert(indent);
            if indent == &leading_width(&out[end].text) {
                if let Some((name_len, name_end)) = parameter_name(&out[end].text) {
                    params.push((end, name_len, name_end));
                }
            }
            end += 1;
        }
        if let Some(target) = params.iter().map(|(_, name_len, _)| *name_len).max() {
            for (line_index, name_len, name_end) in params {
                if name_len < target {
                    let line = &mut out[line_index];
                    let indent = " ".repeat(leading_width(&line.text));
                    let trimmed = line.text.trim_start();
                    let rest = trimmed[name_end..].trim_start();
                    line.text = format!(
                        "{}{}{}{}",
                        indent,
                        &trimmed[..name_end],
                        " ".repeat(target - name_len + 1),
                        rest
                    );
                }
            }
        }
        index = end.max(index + 1);
    }
}

fn is_signature_opener(text: &str) -> bool {
    let trimmed = text.trim_start();
    if trimmed.starts_with(")(") && trimmed.ends_with('(') {
        return true;
    }
    if !trimmed.ends_with('(') {
        return false;
    }
    let mut words = trimmed.split_whitespace();
    loop {
        match words.next() {
            Some("export" | "pure" | "static") => continue,
            Some("fn") => return true,
            _ => return false,
        }
    }
}

fn parameter_name(text: &str) -> Option<(usize, usize)> {
    let trimmed = text.trim_start();
    let bytes = trimmed.as_bytes();
    let mut end = 0;
    while let Some(&byte) = bytes.get(end) {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            end += 1;
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    let after = trimmed.get(end..)?;
    if !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let rest = after.trim_start();
    if rest.is_empty() || rest.starts_with(',') || rest.starts_with('#') {
        return None;
    }
    Some((trimmed[..end].chars().count(), end))
}

fn separate_functions(out: &mut Vec<OutLine>) {
    let indices: Vec<usize> = out
        .iter()
        .enumerate()
        .filter(|(_, line)| line.is_function)
        .map(|(index, _)| index)
        .collect();
    for index in indices.into_iter().rev() {
        let depth = out[index].depth;
        let mut anchor = index;
        while anchor > 0 && out[anchor - 1].comment_only && out[anchor - 1].depth == depth {
            anchor -= 1;
        }
        if anchor == 0 {
            continue;
        }
        let mut blank_start = anchor;
        while blank_start > 0 && out[blank_start - 1].blank {
            blank_start -= 1;
        }
        if blank_start == 0 {
            out.drain(0..anchor);
            continue;
        }
        let previous = blank_start - 1;
        let blanks = anchor - blank_start;
        let first_in_block = out[previous].depth + 1 == depth && out[previous].opens_block;
        if first_in_block {
            if blanks > 0 {
                out.drain(blank_start..anchor);
            }
        } else if blanks == 0 {
            out.insert(anchor, OutLine::blank());
        } else if blanks > 1 {
            out.drain(blank_start + 1..anchor);
        }
    }
}

fn block_kind_of(toks: &[Tok], tokens: &[usize], bulk_marker: bool) -> BlockKind {
    let Some(&first) = tokens.first() else {
        return BlockKind::Other;
    };
    if bulk_marker {
        let marker = if matches!(toks[first].kind, TokenKind::Export) {
            1
        } else {
            0
        };
        return match toks[tokens[marker]].kind {
            TokenKind::Const => BlockKind::BulkConst,
            _ => BlockKind::BulkVar,
        };
    }
    let mut index = 0;
    if matches!(toks[first].kind, TokenKind::Export) {
        index = 1;
    }
    if let Some(&id) = tokens.get(index) {
        if matches!(toks[id].kind, TokenKind::Type) {
            return BlockKind::TypeBlock;
        }
    }
    BlockKind::Other
}

fn is_function_line(toks: &[Tok], tokens: &[usize]) -> bool {
    let Some(&first) = tokens.first() else {
        return false;
    };
    match toks[first].kind {
        TokenKind::Fn => true,
        TokenKind::Pure | TokenKind::Static | TokenKind::Export => tokens
            .get(1)
            .map(|&id| matches!(toks[id].kind, TokenKind::Fn))
            .unwrap_or(false),
        _ => false,
    }
}

fn is_atom_end(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::Str(_)
            | TokenKind::Rune(_)
            | TokenKind::Ident(_)
            | TokenKind::SelfKw
            | TokenKind::Underscore
            | TokenKind::True
            | TokenKind::False
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::Question
    )
}

fn is_open(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace
    )
}

fn leading_width(line: &str) -> usize {
    let mut width = 0;
    for byte in line.bytes() {
        match byte {
            b' ' => width += 1,
            b'\t' => width += 4,
            _ => break,
        }
    }
    width
}

fn find_comment(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    let mut in_char = false;
    let mut escaped = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if in_char {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'\'' {
                in_char = false;
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b'\'' => in_char = true,
                b'#' => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::format_source;

    #[test]
    fn aligns_bulk_var_assignments() {
        let source = "fn main():\n    var:\n        x = 1\n        whatever = 2\n";
        let expected = "fn main():\n    var:\n        x        = 1\n        whatever = 2\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn aligns_type_fields() {
        let source = "type Pair(A, B):\n    first A\n    second B\n";
        let expected = "type Pair(A, B):\n    first  A\n    second B\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn strips_trailing_whitespace_and_normalizes_blank_lines() {
        let source = "\n\nfn a():   \n    return 1\n\n\n\nfn b():\n    return 2\n\n\n";
        let expected = "fn a():\n    return 1\n\nfn b():\n    return 2\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn inserts_blank_line_between_functions() {
        let source = "fn a():\n    return 1\nfn b():\n    return 2\n";
        let expected = "fn a():\n    return 1\n\nfn b():\n    return 2\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn keeps_first_method_attached_to_trait() {
        let source = "trait Show:\n    fn show(x Self) str\n";
        assert_eq!(format_source(source), source);
    }

    #[test]
    fn preserves_comments_and_strings() {
        let source = "fn main():\n    var s = \"a # b\"   # tail\n    # note\n    print(s)\n";
        let expected = "fn main():\n    var s = \"a # b\" # tail\n    # note\n    print(s)\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn keeps_builtin_prefixes_and_slice_types() {
        let source = "fn take(xs []i32) []i32:\n    var b = :mem.alloc(i32)(3)\n    :immix.collect()\n    return xs\n";
        assert_eq!(format_source(source), source);
    }

    #[test]
    fn keeps_bitwise_not_attached_to_operand() {
        let source = "fn f(d i32, b i32, c i32) i32:\n    return (d & b) | ((~d) & c)\n";
        let expected = "fn f(d i32, b i32, c i32) i32:\n    return (d & b) | ((~d) & c)\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn normalizes_indentation() {
        let source = "var:\n   x = 10\n   y = 20\n";
        let expected = "var:\n    x = 10\n    y = 20\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn keeps_unary_operator_attached_to_parentheses() {
        let source = "fn main():\n    if !(a == b):\n        print(\"x\")\n";
        assert_eq!(format_source(source), source);
    }

    #[test]
    fn folds_long_conditions() {
        let source = "fn main():\n    if xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx or yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy or zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz or aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa or bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:\n        print(\"do some stuff\")\n";
        let expected = "fn main():\n    if xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx or yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy\n        or zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz or aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n        or bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:\n        print(\"do some stuff\")\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn folds_long_calls() {
        let source = "fn main():\n    return make Whatever(asdf, asdfg, asdf, asdf, asdoiasdoiasjdosiad, more_asdf, another_arg, yet_another_arg)\n";
        let expected = "fn main():\n    return make Whatever(\n        asdf,\n        asdfg,\n        asdf,\n        asdf,\n        asdoiasdoiasjdosiad,\n        more_asdf,\n        another_arg,\n        yet_another_arg\n    )\n";
        assert_eq!(format_source(source), expected);
    }

    #[test]
    fn aligns_exported_bulk_const_assignments() {
        let source = "export const:\n    x = 1\n    whatever = 2\n";
        let expected = "export const:\n    x        = 1\n    whatever = 2\n";
        assert_eq!(format_source(source), expected);
    }

    fn assert_format(source: &str, expected: &str) {
        assert_eq!(format_source(source), expected);
        assert_idempotent(source);
    }

    fn assert_idempotent(source: &str) {
        let once = format_source(source);
        let twice = format_source(&once);
        assert_eq!(twice, once, "formatter is not idempotent for:\n{}", source);
    }

    #[test]
    fn keeps_doc_comments_indented() {
        let source = "fn hello():\n    ## hi\n    pass\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_multiple_doc_comment_lines_indented() {
        let source = "fn hello():\n    ## first line\n    ## second line\n    pass\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_doc_comments_in_nested_blocks() {
        let source = "fn outer():\n    if true:\n        ## nested\n        pass\n    ## after\n    pass\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_doc_comments_on_type_fields() {
        let source =
            "type Pair:\n    ## first\n    first i32\n    ## second\n    second i32\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_comments_before_declarations() {
        let source = "## module docs\n# note\nfn hello():\n    pass\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_blank_lines_between_doc_comment_groups() {
        let source = "fn main():\n    ## first group\n\n    ## second group\n    pass\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_standalone_comments_at_block_depth() {
        let source = "fn main():\n    # note\n    var x = 1\n    # tail\n    print(x)\n";
        assert_format(source, source);
    }

    #[test]
    fn folds_long_function_signatures() {
        let source = "fn checker_new(d ref diag.Diags, ts ref types.TypeStore, module str, os str, arch str, run_tests bool, color bool) ref Checker:\n    return 0\n";
        let expected = "fn checker_new(\n    d         ref diag.Diags,\n    ts        ref types.TypeStore,\n    module    str,\n    os        str,\n    arch      str,\n    run_tests bool,\n    color     bool\n) ref Checker:\n    return 0\n";
        assert_format(source, expected);
    }

    #[test]
    fn aligns_folded_function_signature_parameters() {
        let source = "export fn compare_and_swap(T)(cell ref Cell(T), expected T, desired T, equal fn(T, T) bool) bool:\n    ## Reports whether `compare_and_swap` holds.\n    take(cell.guard)\n    var current = cell.value.get()\n    var matched = equal(current, expected)\n    if matched:\n        cell.value.set(desired)\n    give(cell.guard)\n    return matched\n";
        let expected = "export fn compare_and_swap(T)(\n    cell     ref Cell(T),\n    expected T,\n    desired  T,\n    equal    fn(T, T) bool\n) bool:\n    ## Reports whether `compare_and_swap` holds.\n    take(cell.guard)\n    var current = cell.value.get()\n    var matched = equal(current, expected)\n    if matched:\n        cell.value.set(desired)\n    give(cell.guard)\n    return matched\n";
        assert_format(source, expected);
    }

    #[test]
    fn aligns_parameters_after_folded_generic_lists() {
        let source = "export fn map_reduce(T, R, F, G)(items vec(T), identity R, f F, combine G, workers usize) R where F: fn(T) R, G: fn(R, R) R:\n    return identity\n";
        let expected = "export fn map_reduce(\n    T,\n    R,\n    F,\n    G\n)(\n    items    vec(T),\n    identity R,\n    f        F,\n    combine  G,\n    workers  usize\n) R where F: fn(T) R, G: fn(R, R) R:\n    return identity\n";
        assert_format(source, expected);
    }

    #[test]
    fn does_not_align_call_arguments_like_parameters() {
        let source = "fn main():\n    print(some_function(\n        first,\n        second\n    ))\n";
        assert_format(source, source);
    }

    #[test]
    fn folds_long_bracket_literals() {
        let source = "fn main():\n    var order = vec(i32)[16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15, 99]\n";
        let expected = "fn main():\n    var order = vec(i32)[\n        16,\n        17,\n        18,\n        0,\n        8,\n        7,\n        9,\n        6,\n        10,\n        5,\n        11,\n        4,\n        12,\n        3,\n        13,\n        2,\n        14,\n        1,\n        15,\n        99\n    ]\n";
        assert_format(source, expected);
    }

    #[test]
    fn folds_long_binary_expressions() {
        let source = "fn main():\n    var total = first_long_variable_name + second_long_variable_name + third_long_variable_name + fourth_long_variable_name\n";
        let expected = "fn main():\n    var total = first_long_variable_name + second_long_variable_name\n        + third_long_variable_name + fourth_long_variable_name\n";
        assert_format(source, expected);
    }

    #[test]
    fn folds_nested_calls() {
        let source = "fn main():\n    print(make Whatever(asdf, asdfg, asdf, asdf, asdoiasdoiasjdosiad, more_asdf, another_arg)) # trailing note\n";
        let expected = "fn main():\n    print(\n        make Whatever(\n            asdf,\n            asdfg,\n            asdf,\n            asdf,\n            asdoiasdoiasjdosiad,\n            more_asdf,\n            another_arg\n        )\n    ) # trailing note\n";
        assert_format(source, expected);
    }

    #[test]
    fn does_not_split_string_literals() {
        let source = "fn main():\n    print(\"abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij\")\n";
        let expected = "fn main():\n    print(\n        \"abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij\"\n    )\n";
        assert_format(source, expected);
    }

    #[test]
    fn keeps_unary_minus_and_tilde_attached_to_parentheses() {
        let source = "fn main():\n    if !(a == b):\n        print(-(x + y))\n    if ~(a & b) == 0:\n        print(\"ok\")\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_exported_const_declarations() {
        let source = "export const ANSWER = 42\nexport const GREETING str = \"hello\"\n";
        assert_format(source, source);
    }

    #[test]
    fn keeps_relative_imports_quoteless_and_spaced() {
        let source = "use ../frontend/ast\nuse ../../util\nuse ./local\nuse std/stdio\n";
        assert_eq!(format_source(source), source);
    }

    #[test]
    fn already_folded_code_is_stable() {
        let source = "fn add(\n    a i32,\n    b i32,\n    c i32\n) i32:\n    return a + b\n        + c\n\nfn main():\n    print(add(\n        1,\n        2,\n        3\n    ))\n";
        assert_idempotent(source);
    }

    #[test]
    fn formatter_is_idempotent_across_representative_cases() {
        let cases = [
            "fn hello():\n    ## hi\n    pass\n",
            "fn outer():\n    if true:\n        ## nested\n        pass\n",
            "type Pair:\n    ## first\n    first i32\n    ## second\n    second i32\n",
            "fn main():\n    var total = first_long_variable_name + second_long_variable_name + third_long_variable_name + fourth_long_variable_name\n",
            "fn main():\n    print(make Whatever(asdf, asdfg, asdf, asdf, asdoiasdoiasjdosiad, more_asdf, another_arg))\n",
            "fn checker_new(d ref diag.Diags, ts ref types.TypeStore, module str, os str, arch str, run_tests bool, color bool) ref Checker:\n    return 0\n",
            "export const:\n    x = 1\n    whatever = 2\n",
        ];
        for source in cases {
            assert_idempotent(source);
        }
    }
}
