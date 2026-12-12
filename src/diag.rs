use crate::source::{SourceMap, Span};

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

    pub fn render_all(&self, sources: &SourceMap, ascii: bool) -> String {
        let mut out = String::new();
        for diag in &self.items {
            out.push_str(&render(diag, sources, ascii));
            out.push('\n');
        }
        out
    }
}

pub fn render(diag: &Diagnostic, sources: &SourceMap, ascii: bool) -> String {
    let mut out = String::new();
    let header = format!("{}[{}]: {}", diag.severity.name(), diag.code, diag.message);
    out.push_str(&header);
    out.push('\n');

    let (bar, corner) = if ascii { ("|", "\\") } else { ("│", "╰") };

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
        out.push_str(&format!(
            "     {} {}{}\n",
            bar,
            " ".repeat(pad),
            "^".repeat(width)
        ));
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
        out.push_str(&format!("  {} note: {}\n", corner, note));
    }
    if let Some(help) = &diag.help {
        out.push_str(&format!("  {} help: {}\n", corner, help));
    }
    out
}
