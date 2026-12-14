use std::collections::HashSet;

use crate::source::{FileId, SourceMap, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

impl Severity {
    fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Label {
    pub span: Span,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub primary: Option<Span>,
    pub labels: Vec<Label>,
    pub notes: Vec<String>,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            severity: Severity::Error,
            message: message.into(),
            primary: Some(span),
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            severity: Severity::Warning,
            message: message.into(),
            primary: Some(span),
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        }
    }

    pub fn label(mut self, span: Span, message: impl Into<String>) -> Self {
        self.labels.push(Label {
            span,
            message: message.into(),
        });
        self
    }

    pub fn note(mut self, message: impl Into<String>) -> Self {
        self.notes.push(message.into());
        self
    }

    pub fn help(mut self, message: impl Into<String>) -> Self {
        self.help = Some(message.into());
        self
    }
}

#[derive(Default)]
pub struct Diagnostics {
    pub items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub fn push(&mut self, diag: Diagnostic) {
        self.items.push(diag);
    }

    pub fn error(
        &mut self,
        code: &'static str,
        message: impl Into<String>,
        span: Span,
    ) -> &mut Diagnostic {
        self.items.push(Diagnostic::error(code, message, span));
        self.items.last_mut().unwrap()
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(|d| d.severity == Severity::Error)
    }

    pub fn render_all(&self, sources: &SourceMap, ascii: bool, color: bool) -> String {
        let mut out = String::new();
        for diag in &self.items {
            out.push_str(&render(diag, sources, ascii, color));
            out.push('\n');
        }
        out
    }
}

const RESET: &str = "\x1b[0m";
const BOLD_RED: &str = "\x1b[1;31m";
const CYAN: &str = "\x1b[36m";

fn paint(color: bool, style: &str, text: &str) -> String {
    if color {
        format!("{}{}{}", style, text, RESET)
    } else {
        text.to_string()
    }
}

pub fn render(diag: &Diagnostic, sources: &SourceMap, ascii: bool, color: bool) -> String {
    let mut out = String::new();
    let name = diag.severity.name();
    let name = match diag.severity {
        Severity::Error => paint(color, BOLD_RED, name),
        _ => name.to_string(),
    };
    let header = format!("{}[{}]: {}", name, diag.code, diag.message);
    out.push_str(&header);
    out.push('\n');

    let (bar, corner) = if ascii { ("|", "\\") } else { ("│", "╰") };
    let mut quoted: HashSet<(FileId, u32)> = HashSet::new();

    if let Some(span) = diag.primary {
        let file = sources.file(span.file);
        let (line, col) = file.line_col(span.start);
        out.push_str(&format!(
            "  {} {}:{}:{}\n",
            corner,
            file.path.display(),
            line,
            col
        ));
        let text = file.line_text(line);
        out.push_str(&format!("{:>4} {} {}\n", line, bar, text));
        let width = span
            .end
            .saturating_sub(span.start)
            .max(1)
            .min(text.len() as u32) as usize;
        let pad = (col.saturating_sub(1) as usize).min(text.len());
        let carets = "^".repeat(width);
        let carets = match diag.severity {
            Severity::Error => paint(color, BOLD_RED, &carets),
            _ => carets,
        };
        out.push_str(&format!(
            "     {} {}{}\n",
            bar,
            " ".repeat(pad),
            carets
        ));
        quoted.insert((span.file, line));
    }

    for label in &diag.labels {
        let file = sources.file(label.span.file);
        let (line, col) = file.line_col(label.span.start);
        out.push_str(&format!(
            "  {} {}:{}:{}: {}\n",
            corner,
            file.path.display(),
            line,
            col,
            label.message
        ));
        if !quoted.insert((label.span.file, line)) {
            continue;
        }
        let text = file.line_text(line);
        out.push_str(&format!("{:>4} {} {}\n", line, bar, text));
        let width = label
            .span
            .end
            .saturating_sub(label.span.start)
            .max(1)
            .min(text.len() as u32) as usize;
        let pad = (col.saturating_sub(1) as usize).min(text.len());
        out.push_str(&format!(
            "     {} {}{}\n",
            bar,
            " ".repeat(pad),
            "-".repeat(width)
        ));
    }

    for note in &diag.notes {
        out.push_str(&format!(
            "  {} {} {}\n",
            corner,
            paint(color, CYAN, "note:"),
            note
        ));
    }
    if let Some(help) = &diag.help {
        out.push_str(&format!(
            "  {} {} {}\n",
            corner,
            paint(color, CYAN, "help:"),
            help
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_on_the_primary_line_do_not_repeat_the_source() {
        let text = "fn main():\n    total += xs[i]\n";
        let mut sources = SourceMap::default();
        let file = sources.add("error.oc", text.to_string());
        let start = text.find("total").unwrap() as u32;
        let end = start + "total += xs[i]".len() as u32;
        let span = Span::new(file, start, end);
        let diagnostic = Diagnostic::error("E0412", "par for body writes to shared state", span)
            .label(span, "every iteration accesses the same location");
        let rendered = render(&diagnostic, &sources, true, false);
        assert_eq!(rendered.matches("total += xs[i]").count(), 1);
        assert!(rendered.contains("every iteration accesses the same location"));
        assert!(!rendered.contains("-----"));
    }
}
