use crate::diag::Diagnostics;
use crate::lex::{TokenKind, lex};
use crate::source::SourceFile;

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
    continuation_base: usize,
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

    let mut lines: Vec<Line> = Vec::with_capacity(line_count);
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
        let continuation = tokens
            .first()
            .map(|&t| start_depth[index] > 0 || matches!(toks[t].kind, TokenKind::Dot))
            .unwrap_or(false);
        let last_colon = tokens
            .last()
            .map(|&t| matches!(toks[t].kind, TokenKind::Colon))
            .unwrap_or(false);
        let bulk_marker = tokens.len() == 2
            && matches!(toks[tokens[0]].kind, TokenKind::Var | TokenKind::Const)
            && matches!(toks[tokens[1]].kind, TokenKind::Colon);
        let opens_block = last_colon && !continuation;
        let child_kind = if opens_block {
            block_kind_of(&toks, &tokens, bulk_marker)
        } else {
            BlockKind::Other
        };
        let is_function = !continuation && is_function_line(&toks, &tokens);
        lines.push(Line {
            indent,
            blank,
            comment_only,
            comment,
            tokens,
            continuation,
            continuation_base: 0,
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

    assign_depths(&mut lines);
    assign_contexts(&mut lines);
    render_lines(&mut lines, &toks);
    align_assignments(&mut lines);
    align_fields(&mut lines);

    let mut out: Vec<OutLine> = Vec::new();
    for line in &lines {
        if line.blank {
            if out.is_empty() || out.last().map(|l| l.blank).unwrap_or(false) {
                continue;
            }
            out.push(OutLine::blank());
            continue;
        }
        let mut text = String::new();
        let indent = if line.continuation {
            line.depth * 4 + line.indent.saturating_sub(line.continuation_base)
        } else {
            line.depth * 4
        };
        text.push_str(&" ".repeat(indent));
        text.push_str(&line.content);
        if let Some(comment) = &line.comment {
            if !line.content.is_empty() {
                text.push(' ');
            }
            text.push_str(comment);
        }
        out.push(OutLine {
            text,
            blank: false,
            comment_only: line.comment_only,
            depth: line.depth,
            opens_block: line.opens_block,
            is_function: line.is_function,
        });
    }
    while out.last().map(|l| l.blank).unwrap_or(false) {
        out.pop();
    }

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
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depths
}

fn assign_depths(lines: &mut [Line]) {
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    for line in lines.iter_mut() {
        if line.blank {
            line.depth = stack.last().map(|entry| entry.1).unwrap_or(0);
            continue;
        }
        if line.continuation {
            let (width, depth) = *stack.last().unwrap();
            line.depth = depth;
            line.continuation_base = width;
            continue;
        }
        let width = line.indent;
        if let Some(position) = stack.iter().rposition(|entry| entry.0 == width) {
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
            if !(path_mode && slash) && space_between(toks, p, id) {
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
    if bulk_marker {
        return match toks[tokens[0]].kind {
            TokenKind::Const => BlockKind::BulkConst,
            _ => BlockKind::BulkVar,
        };
    }
    let mut index = 0;
    if matches!(toks[tokens[0]].kind, TokenKind::Export) {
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
}
