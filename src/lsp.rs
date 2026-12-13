use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::diag::{Diagnostic, Diagnostics, Severity};
use crate::loader::DepRoot;
use crate::sem::program::Program;
use crate::sem::typed::{TExpr, TExprKind, TFunction, TStmt, VarId};
use crate::sem::types::{Target, Ty};
use crate::source::{FileId, SourceFile, SourceMap, Span};

#[derive(Clone, Debug)]
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(items) => items.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(value) => Some(value),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Json::Number(value) => Some(*value as i64),
            _ => None,
        }
    }

    fn string(value: impl Into<String>) -> Json {
        Json::String(value.into())
    }

    fn number(value: impl Into<i64>) -> Json {
        Json::Number(value.into() as f64)
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Json::Number(value) => {
                if value.fract() == 0.0 {
                    out.push_str(&format!("{}", *value as i64));
                } else {
                    out.push_str(&value.to_string());
                }
            }
            Json::String(value) => write_json_string(value, out),
            Json::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(items) => {
                out.push('{');
                for (index, (key, value)) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_json_string(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn object(items: Vec<(&str, Json)>) -> Json {
    Json::Object(
        items
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn write_json_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct JsonParser<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn parse(text: &'a str) -> Result<Json, String> {
        let mut parser = JsonParser { text, pos: 0 };
        let value = parser.value()?;
        parser.space();
        if parser.pos != text.len() {
            return Err("trailing data after JSON value".into());
        }
        Ok(value)
    }

    fn space(&mut self) {
        while let Some(ch) = self.text[self.pos..].chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.space();
        let Some(ch) = self.text[self.pos..].chars().next() else {
            return Err("unexpected end of JSON".into());
        };
        match ch {
            'n' => {
                self.literal("null")?;
                Ok(Json::Null)
            }
            't' => {
                self.literal("true")?;
                Ok(Json::Bool(true))
            }
            'f' => {
                self.literal("false")?;
                Ok(Json::Bool(false))
            }
            '"' => Ok(Json::String(self.string()?)),
            '[' => self.array(),
            '{' => self.object(),
            '-' | '0'..='9' => self.number(),
            _ => Err(format!("unexpected character `{}` in JSON", ch)),
        }
    }

    fn literal(&mut self, literal: &str) -> Result<(), String> {
        if self.text[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            Ok(())
        } else {
            Err(format!("expected `{}`", literal))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        if !self.text[self.pos..].starts_with('"') {
            return Err("expected string".into());
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(ch) = self.text[self.pos..].chars().next() else {
                return Err("unterminated string".into());
            };
            self.pos += ch.len_utf8();
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escaped) = self.text[self.pos..].chars().next() else {
                        return Err("unterminated escape".into());
                    };
                    self.pos += escaped.len_utf8();
                    match escaped {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let code = self.hex4()?;
                            if (0xd800..=0xdbff).contains(&code) {
                                if !self.text[self.pos..].starts_with("\\u") {
                                    return Err("invalid surrogate pair".into());
                                }
                                self.pos += 2;
                                let low = self.hex4()?;
                                let combined = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                                out.push(char::from_u32(combined).unwrap_or('\u{fffd}'));
                            } else {
                                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                            }
                        }
                        other => return Err(format!("invalid escape `\\{}`", other)),
                    }
                }
                other => out.push(other),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.text.len() {
            return Err("invalid unicode escape".into());
        }
        let part = &self.text[self.pos..self.pos + 4];
        self.pos += 4;
        u32::from_str_radix(part, 16).map_err(|_| "invalid unicode escape".into())
    }

    fn array(&mut self) -> Result<Json, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.space();
        if self.text[self.pos..].starts_with(']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.value()?);
            self.space();
            if self.text[self.pos..].starts_with(',') {
                self.pos += 1;
                continue;
            }
            if self.text[self.pos..].starts_with(']') {
                self.pos += 1;
                break;
            }
            return Err("expected `,` or `]`".into());
        }
        Ok(Json::Array(items))
    }

    fn object(&mut self) -> Result<Json, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.space();
        if self.text[self.pos..].starts_with('}') {
            self.pos += 1;
            return Ok(Json::Object(items));
        }
        loop {
            self.space();
            let key = self.string()?;
            self.space();
            if !self.text[self.pos..].starts_with(':') {
                return Err("expected `:`".into());
            }
            self.pos += 1;
            items.push((key, self.value()?));
            self.space();
            if self.text[self.pos..].starts_with(',') {
                self.pos += 1;
                continue;
            }
            if self.text[self.pos..].starts_with('}') {
                self.pos += 1;
                break;
            }
            return Err("expected `,` or `}`".into());
        }
        Ok(Json::Object(items))
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.text[self.pos..].starts_with('-') {
            self.pos += 1;
        }
        while let Some(ch) = self.text[self.pos..].chars().next() {
            if ch.is_ascii_digit() || matches!(ch, '.' | 'e' | 'E' | '+' | '-') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        self.text[start..self.pos]
            .parse::<f64>()
            .map(Json::Number)
            .map_err(|_| "invalid number".into())
    }
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no length"))?;
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

fn write_message(writer: &mut impl Write, value: &Json) -> io::Result<()> {
    let mut body = String::new();
    value.write(&mut body);
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn path_to_uri(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|dir| dir.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut uri = String::from("file://");
    for ch in absolute.to_string_lossy().chars() {
        match ch {
            '/' | '-' | '_' | '.' | '~' | ':' => uri.push(ch),
            ch if ch.is_ascii_alphanumeric() => uri.push(ch),
            ch => {
                let mut buf = [0u8; 4];
                for byte in ch.encode_utf8(&mut buf).bytes() {
                    uri.push_str(&format!("%{:02X}", byte));
                }
            }
        }
    }
    uri
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut bytes = Vec::new();
    let mut chars = rest.bytes();
    while let Some(byte) = chars.next() {
        if byte == b'%' {
            let high = chars.next()?;
            let low = chars.next()?;
            let text = String::from_utf8(vec![high, low]).ok()?;
            bytes.push(u8::from_str_radix(&text, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    let path = if cfg!(windows) && path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
        path[1..].to_string()
    } else {
        path
    };
    Some(PathBuf::from(path))
}

#[derive(Clone)]
struct Symbol {
    name: String,
    kind: u32,
    selection: Span,
    detail: String,
    signature: String,
    doc: Option<String>,
    container: Option<String>,
    params: Vec<String>,
}

struct Analysis {
    ast: Option<Module>,
    sources: SourceMap,
    diagnostics: Diagnostics,
    typed: TypedIndex,
    file: Option<FileId>,
}

struct Document {
    path: PathBuf,
    text: String,
    version: i64,
    analysis: Analysis,
    direct: Module,
}

struct Server {
    docs: BTreeMap<String, Document>,
    deps: HashMap<PathBuf, Vec<DepRoot>>,
    shutdown: bool,
    exit: bool,
    pending: Vec<Json>,
}

pub fn run() -> Result<i32, String> {
    let mut server = Server {
        docs: BTreeMap::new(),
        deps: HashMap::new(),
        shutdown: false,
        exit: false,
        pending: Vec::new(),
    };
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    loop {
        let Some(body) = read_message(&mut reader)
            .map_err(|error| format!("cannot read LSP message: {}", error))?
        else {
            break;
        };
        let message = JsonParser::parse(&body)?;
        let response = server.handle(message);
        for notification in server.pending.drain(..) {
            write_message(&mut writer, &notification)
                .map_err(|error| format!("cannot write LSP message: {}", error))?;
        }
        if let Some(response) = response {
            write_message(&mut writer, &response)
                .map_err(|error| format!("cannot write LSP message: {}", error))?;
        }
        if server.exit {
            break;
        }
    }
    Ok(if server.shutdown { 0 } else { 1 })
}

impl Server {
    fn handle(&mut self, message: Json) -> Option<Json> {
        let method = message.get("method")?.as_str()?.to_string();
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Json::Null);
        let mut response = None;
        match method.as_str() {
            "initialize" => {
                response = Some(self.initialize(id, &params));
            }
            "initialized" => {}
            "shutdown" => {
                self.shutdown = true;
                response = Some(object(vec![
                    ("id", id.unwrap_or(Json::Null)),
                    ("result", Json::Null),
                ]));
            }
            "exit" => {
                self.exit = true;
            }
            "textDocument/didOpen" => self.did_open(&params),
            "textDocument/didChange" => self.did_change(&params),
            "textDocument/didClose" => self.did_close(&params),
            "textDocument/didSave" => self.did_save(&params),
            "textDocument/hover" => {
                let result = self.hover(&params);
                response = Some(self.result(id, result));
            }
            "textDocument/signatureHelp" => {
                let result = self.signature_help(&params);
                response = Some(self.result(id, result));
            }
            "textDocument/definition" => {
                let result = self.definition(&params);
                response = Some(self.result(id, result));
            }
            "textDocument/documentSymbol" => {
                let result = self.document_symbols(&params);
                response = Some(self.result(id, result));
            }
            "workspace/symbol" => {
                let result = self.workspace_symbols(&params);
                response = Some(self.result(id, result));
            }
            _ => {
                if let Some(id) = id {
                    response = Some(object(vec![
                        ("id", id),
                        (
                            "error",
                            object(vec![
                                ("code", Json::number(-32601)),
                                (
                                    "message",
                                    Json::string(format!("unknown method `{}`", method)),
                                ),
                            ]),
                        ),
                    ]));
                }
            }
        }
        response
    }

    fn result(&self, id: Option<Json>, value: Json) -> Json {
        object(vec![
            ("jsonrpc", Json::string("2.0")),
            ("id", id.unwrap_or(Json::Null)),
            ("result", value),
        ])
    }

    fn initialize(&mut self, id: Option<Json>, params: &Json) -> Json {
        if let Some(root) = params
            .get("rootUri")
            .and_then(Json::as_str)
            .and_then(uri_to_path)
            .or_else(|| {
                params
                    .get("rootPath")
                    .and_then(Json::as_str)
                    .map(PathBuf::from)
            })
        {
            self.prefetch_deps(&root);
        }
        if let Some(Json::Array(folders)) = params.get("workspaceFolders") {
            for folder in folders {
                if let Some(path) = folder
                    .get("uri")
                    .and_then(Json::as_str)
                    .and_then(uri_to_path)
                {
                    self.prefetch_deps(&path);
                }
            }
        }
        object(vec![
            ("jsonrpc", Json::string("2.0")),
            ("id", id.unwrap_or(Json::Null)),
            (
                "result",
                object(vec![
                    (
                        "capabilities",
                        object(vec![
                            (
                                "textDocumentSync",
                                object(vec![
                                    ("openClose", Json::Bool(true)),
                                    ("change", Json::number(2)),
                                    ("save", object(vec![("includeText", Json::Bool(true))])),
                                ]),
                            ),
                            ("hoverProvider", Json::Bool(true)),
                            (
                                "signatureHelpProvider",
                                object(vec![(
                                    "triggerCharacters",
                                    Json::Array(vec![Json::string("("), Json::string(",")]),
                                )]),
                            ),
                            ("definitionProvider", Json::Bool(true)),
                            ("documentSymbolProvider", Json::Bool(true)),
                            ("workspaceSymbolProvider", Json::Bool(true)),
                        ]),
                    ),
                    (
                        "serverInfo",
                        object(vec![
                            ("name", Json::string("ocelot")),
                            ("version", Json::string(env!("CARGO_PKG_VERSION"))),
                        ]),
                    ),
                ]),
            ),
        ])
    }

    fn prefetch_deps(&mut self, root: &Path) {
        let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        if self.deps.contains_key(&root) {
            return;
        }
        let deps = crate::package::Project::discover(&root)
            .ok()
            .flatten()
            .map(|project| project.dep_roots())
            .unwrap_or_default();
        self.deps.insert(root, deps);
    }

    fn deps_for(&mut self, path: &Path) -> Vec<DepRoot> {
        let Some(root) = crate::package::find_root(path) else {
            return Vec::new();
        };
        let root = fs::canonicalize(&root).unwrap_or(root);
        if !self.deps.contains_key(&root) {
            self.prefetch_deps(&root);
        }
        self.deps.get(&root).cloned().unwrap_or_default()
    }

    fn did_open(&mut self, params: &Json) {
        let Some(doc) = params.get("textDocument") else {
            return;
        };
        let Some(uri) = doc.get("uri").and_then(Json::as_str) else {
            return;
        };
        let Some(path) = uri_to_path(uri) else {
            return;
        };
        let text = doc
            .get("text")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string();
        let version = doc.get("version").and_then(Json::as_i64).unwrap_or(0);
        self.update_document(uri, path, text, version);
    }

    fn did_change(&mut self, params: &Json) {
        let Some(doc) = params.get("textDocument") else {
            return;
        };
        let Some(uri) = doc.get("uri").and_then(Json::as_str) else {
            return;
        };
        let version = doc.get("version").and_then(Json::as_i64).unwrap_or(0);
        let changes = match params.get("contentChanges") {
            Some(Json::Array(items)) => items.clone(),
            _ => return,
        };
        let Some(existing) = self.docs.get(uri) else {
            return;
        };
        let mut text = existing.text.clone();
        let path = existing.path.clone();
        for change in &changes {
            if let Some(range) = change.get("range") {
                if let Some(replacement) = change.get("text").and_then(Json::as_str) {
                    if let (Some(start), Some(end)) = (
                        range
                            .get("start")
                            .and_then(|p| position_to_offset(&text, p)),
                        range.get("end").and_then(|p| position_to_offset(&text, p)),
                    ) {
                        let start = start.min(text.len());
                        let end = end.min(text.len()).max(start);
                        text.replace_range(start..end, replacement);
                    }
                }
            } else if let Some(replacement) = change.get("text").and_then(Json::as_str) {
                text = replacement.to_string();
            }
        }
        self.update_document(uri, path, text, version);
    }

    fn did_save(&mut self, params: &Json) {
        let Some(doc) = params.get("textDocument") else {
            return;
        };
        let Some(uri) = doc.get("uri").and_then(Json::as_str) else {
            return;
        };
        if let Some(text) = params.get("text").and_then(Json::as_str) {
            let Some(existing) = self.docs.get(uri) else {
                return;
            };
            let path = existing.path.clone();
            let version = existing.version;
            self.update_document(uri, path, text.to_string(), version);
        }
    }

    fn did_close(&mut self, params: &Json) {
        let Some(doc) = params.get("textDocument") else {
            return;
        };
        let Some(uri) = doc.get("uri").and_then(Json::as_str) else {
            return;
        };
        self.docs.remove(uri);
        self.publish(uri, Vec::new());
    }

    fn ensure_document(&mut self, uri: &str) {
        if self.docs.contains_key(uri) {
            return;
        }
        let Some(path) = uri_to_path(uri) else {
            return;
        };
        if let Ok(text) = fs::read_to_string(&path) {
            self.update_document(uri, path, text, 0);
        }
    }

    fn update_document(&mut self, uri: &str, path: PathBuf, text: String, version: i64) {
        let path = fs::canonicalize(&path).unwrap_or(path);
        let overlay = self.overlay_for(&path, &text);
        let deps = self.deps_for(&path);
        let mut sources = SourceMap::default();
        let mut diagnostics = Diagnostics::default();
        let ast = crate::loader::load_with_overlay(
            &path,
            &mut sources,
            &mut diagnostics,
            Target::host(),
            &deps,
            &overlay,
        );
        let file = sources
            .files
            .iter()
            .position(|source| same_path(&source.path, &path))
            .map(|index| index as FileId);
        let module = path
            .file_stem()
            .and_then(|name| name.to_str())
            .map(sanitize)
            .unwrap_or_else(|| "program".into());
        let program = match &ast {
            Some(ast) => crate::sem::check::check_document(
                ast.clone(),
                &module,
                Target::host(),
                &mut diagnostics,
            ),
            None => Program::default(),
        };
        let mut typed = build_typed_index(&program);
        let direct = parse_text(&text);
        if let Some(file) = file {
            add_declaration_hints(&mut typed, &direct, file);
        }
        let analysis = Analysis {
            ast,
            sources,
            diagnostics,
            typed,
            file,
        };
        self.docs.insert(
            uri.to_string(),
            Document {
                path,
                text,
                version,
                analysis,
                direct,
            },
        );
        self.publish_document(uri);
    }

    fn overlay_for(&self, path: &Path, text: &str) -> HashMap<PathBuf, String> {
        let mut overlay = HashMap::new();
        for doc in self.docs.values() {
            overlay.insert(doc.path.clone(), doc.text.clone());
        }
        overlay.insert(path.to_path_buf(), text.to_string());
        overlay
    }

    fn publish_document(&mut self, uri: &str) {
        let Some(doc) = self.docs.get(uri) else {
            return;
        };
        let mut by_file: BTreeMap<PathBuf, Vec<Json>> = BTreeMap::new();
        for diagnostic in &doc.analysis.diagnostics.items {
            let published = lsp_diagnostic(diagnostic, &doc.analysis.sources, &doc.path);
            by_file.entry(published.0).or_default().push(published.1);
        }
        by_file.entry(doc.path.clone()).or_default();
        let entries: Vec<(PathBuf, Vec<Json>)> = by_file.into_iter().collect();
        for (path, diagnostics) in entries {
            self.publish(&path_to_uri(&path), diagnostics);
        }
    }

    fn publish(&mut self, uri: &str, diagnostics: Vec<Json>) {
        self.pending.push(object(vec![
            ("jsonrpc", Json::string("2.0")),
            ("method", Json::string("textDocument/publishDiagnostics")),
            (
                "params",
                object(vec![
                    ("uri", Json::string(uri)),
                    ("diagnostics", Json::Array(diagnostics)),
                ]),
            ),
        ]));
    }

    fn hover(&mut self, params: &Json) -> Json {
        let Some((uri, position)) = request_position(params) else {
            return Json::Null;
        };
        self.ensure_document(&uri);
        let Some(doc) = self.docs.get(&uri) else {
            return Json::Null;
        };
        let Some(offset) = position_to_offset(&doc.text, &position) else {
            return Json::Null;
        };
        if let Some((use_item, target)) =
            use_at(&doc.direct, &doc.text, offset, &doc.path, &mut self.deps)
        {
            let mut value = format!("```ocelot\nuse {}\n```", use_item.path.join("/"));
            match target {
                Some(path) => value.push_str(&format!("\n\nModule: `{}`", path.display())),
                None => value.push_str("\n\nModule not found."),
            }
            return hover_result(&doc.text, offset, value);
        }
        let Some(token) = identifier_at(&doc.text, offset) else {
            return Json::Null;
        };
        let dotted = dotted_name(&doc.text, token.0, token.1);
        let name = dotted.as_deref().unwrap_or(&token.2);
        if let Some(hint) = typed_hover(&doc.analysis, offset) {
            return hover_result(&doc.text, offset, hint);
        }
        let symbols = symbols_for(&doc.analysis);
        if let Some(symbol) = find_symbol(&symbols, name, &doc.analysis, doc.analysis.file) {
            let mut text = format!("```ocelot\n{}\n```", symbol.signature);
            if !symbol.detail.is_empty() && symbol.detail != symbol.signature {
                text.push_str(&format!("\n\n{}", symbol.detail));
            }
            if let Some(doc_text) = &symbol.doc {
                text.push_str(&format!("\n\n{}", doc_text));
            }
            return hover_result(&doc.text, offset, text);
        }
        if let Some(help) = builtin_help(name) {
            return hover_result(&doc.text, offset, help);
        }
        Json::Null
    }

    fn definition(&mut self, params: &Json) -> Json {
        let Some((uri, position)) = request_position(params) else {
            return Json::Null;
        };
        self.ensure_document(&uri);
        let Some(doc) = self.docs.get(&uri) else {
            return Json::Null;
        };
        let Some(offset) = position_to_offset(&doc.text, &position) else {
            return Json::Null;
        };
        if let Some((_, target)) = use_at(&doc.direct, &doc.text, offset, &doc.path, &mut self.deps)
        {
            return match target {
                Some(path) => Json::Array(vec![location(&path, Span::new(0, 0, 0))]),
                None => Json::Null,
            };
        }
        let Some(token) = identifier_at(&doc.text, offset) else {
            return Json::Null;
        };
        let dotted = dotted_name(&doc.text, token.0, token.1);
        let name = dotted.as_deref().unwrap_or(&token.2);
        let symbols = symbols_for(&doc.analysis);
        if let Some(symbol) = find_symbol(&symbols, name, &doc.analysis, doc.analysis.file) {
            return Json::Array(vec![location_for_span(
                &doc.analysis.sources,
                symbol.selection,
            )]);
        }
        if let Some(span) = local_definition(&doc.direct, offset, &token.2) {
            return Json::Array(vec![location_for_span(
                &doc.analysis.sources,
                Span::new(doc.analysis.file.unwrap_or(0), span.start, span.end),
            )]);
        }
        Json::Null
    }

    fn signature_help(&mut self, params: &Json) -> Json {
        let Some((uri, position)) = request_position(params) else {
            return Json::Null;
        };
        self.ensure_document(&uri);
        let Some(doc) = self.docs.get(&uri) else {
            return Json::Null;
        };
        let Some(offset) = position_to_offset(&doc.text, &position) else {
            return Json::Null;
        };
        let Some(call) = call_at(&doc.text, offset) else {
            return Json::Null;
        };
        let symbols = symbols_for(&doc.analysis);
        let Some(symbol) = find_symbol(&symbols, &call.name, &doc.analysis, doc.analysis.file)
        else {
            return Json::Null;
        };
        if symbol.params.is_empty() && !symbol.signature.contains('(') {
            return Json::Null;
        }
        let active = call.active.min(symbol.params.len().saturating_sub(1));
        let parameters = symbol
            .params
            .iter()
            .map(|param| object(vec![("label", Json::string(param.clone()))]))
            .collect();
        let mut signature = object(vec![
            ("label", Json::string(symbol.signature.clone())),
            ("parameters", Json::Array(parameters)),
        ]);
        if let Some(doc_text) = &symbol.doc {
            signature = object(vec![
                ("label", Json::string(symbol.signature.clone())),
                (
                    "documentation",
                    object(vec![
                        ("kind", Json::string("markdown")),
                        ("value", Json::string(doc_text.clone())),
                    ]),
                ),
                (
                    "parameters",
                    signature
                        .get("parameters")
                        .cloned()
                        .unwrap_or(Json::Array(Vec::new())),
                ),
            ]);
        }
        object(vec![
            ("signatures", Json::Array(vec![signature])),
            ("activeSignature", Json::number(0)),
            ("activeParameter", Json::number(active as i64)),
        ])
    }

    fn document_symbols(&mut self, params: &Json) -> Json {
        let Some(uri) = params
            .get("textDocument")
            .and_then(|value| value.get("uri"))
            .and_then(Json::as_str)
            .map(str::to_string)
        else {
            return Json::Null;
        };
        self.ensure_document(&uri);
        let Some(document) = self.docs.get(&uri) else {
            return Json::Null;
        };
        let file = SourceFile::new(&document.path, document.text.clone());
        Json::Array(build_outline(&document.direct, &file))
    }

    fn workspace_symbols(&mut self, params: &Json) -> Json {
        let query = params
            .get("query")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut out = Vec::new();
        for doc in self.docs.values() {
            for symbol in symbols_for(&doc.analysis) {
                if !query.is_empty() && !symbol.name.to_ascii_lowercase().contains(&query) {
                    continue;
                }
                out.push(object(vec![
                    ("name", Json::string(symbol.name.clone())),
                    ("kind", Json::number(symbol.kind as i64)),
                    (
                        "location",
                        object(vec![
                            (
                                "uri",
                                Json::string(path_to_uri(
                                    &doc.analysis.sources.file(symbol.selection.file).path,
                                )),
                            ),
                            (
                                "range",
                                range_json(
                                    &doc.analysis.sources.file(symbol.selection.file),
                                    symbol.selection,
                                ),
                            ),
                        ]),
                    ),
                    (
                        "containerName",
                        Json::string(
                            symbol
                                .container
                                .clone()
                                .unwrap_or_else(|| doc.path.display().to_string()),
                        ),
                    ),
                ]));
                if out.len() >= 200 {
                    return Json::Array(out);
                }
            }
        }
        Json::Array(out)
    }
}

fn lsp_diagnostic(
    diagnostic: &Diagnostic,
    sources: &SourceMap,
    fallback: &Path,
) -> (PathBuf, Json) {
    let span = diagnostic
        .primary
        .or_else(|| diagnostic.labels.first().map(|label| label.span));
    let (path, file, range) = match span {
        Some(span) if (span.file as usize) < sources.files.len() => {
            let file = sources.file(span.file);
            (file.path.clone(), Some(file), range_json(file, span))
        }
        _ => (
            fallback.to_path_buf(),
            None,
            object(vec![
                ("start", position_json(0, 0)),
                ("end", position_json(0, 0)),
            ]),
        ),
    };
    let severity = match diagnostic.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::Note => 3,
    };
    let mut message = diagnostic.message.clone();
    for note in &diagnostic.notes {
        message.push_str(&format!("\nnote: {}", note));
    }
    if let Some(help) = &diagnostic.help {
        message.push_str(&format!("\nhelp: {}", help));
    }
    let mut related = Vec::new();
    if let Some(file) = file {
        for label in &diagnostic.labels {
            if (label.span.file as usize) >= sources.files.len() {
                continue;
            }
            let label_file = sources.file(label.span.file);
            related.push(object(vec![
                (
                    "location",
                    object(vec![
                        ("uri", Json::string(path_to_uri(&label_file.path))),
                        ("range", range_json(label_file, label.span)),
                    ]),
                ),
                ("message", Json::string(label.message.clone())),
            ]));
        }
        let _ = file;
    }
    let value = object(vec![
        ("range", range),
        ("severity", Json::number(severity)),
        ("code", Json::string(diagnostic.code)),
        ("source", Json::string("ocelot")),
        ("message", Json::string(message)),
        ("relatedInformation", Json::Array(related)),
    ]);
    (path, value)
}

fn request_position(params: &Json) -> Option<(String, Json)> {
    let uri = params
        .get("textDocument")
        .and_then(|value| value.get("uri"))
        .and_then(Json::as_str)?
        .to_string();
    let position = params.get("position")?.clone();
    Some((uri, position))
}

fn position_to_offset(text: &str, position: &Json) -> Option<usize> {
    let line = position.get("line")?.as_i64()? as usize;
    let character = position.get("character")?.as_i64()? as usize;
    let mut offset = 0;
    let mut current = 0;
    for part in text.split_inclusive('\n') {
        if current == line {
            let mut utf16 = 0;
            for (index, ch) in part.char_indices() {
                if utf16 >= character {
                    return Some(offset + index);
                }
                utf16 += ch.len_utf16();
            }
            return Some(offset + part.len());
        }
        offset += part.len();
        current += 1;
    }
    Some(text.len())
}

fn offset_to_position(text: &str, offset: usize) -> Json {
    let offset = offset.min(text.len());
    let mut line = 0;
    let mut line_start = 0;
    for (index, ch) in text.char_indices() {
        if index >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let character = text[line_start..offset].encode_utf16().count();
    position_json(line as i64, character as i64)
}

fn position_json(line: i64, character: i64) -> Json {
    object(vec![
        ("line", Json::number(line)),
        ("character", Json::number(character)),
    ])
}

fn range_json(file: &SourceFile, span: Span) -> Json {
    object(vec![
        ("start", offset_to_position(&file.text, span.start as usize)),
        ("end", offset_to_position(&file.text, span.end as usize)),
    ])
}

fn location_for_span(sources: &SourceMap, span: Span) -> Json {
    if (span.file as usize) < sources.files.len() {
        let file = sources.file(span.file);
        object(vec![
            ("uri", Json::string(path_to_uri(&file.path))),
            ("range", range_json(file, span)),
        ])
    } else {
        Json::Null
    }
}

fn location(path: &Path, span: Span) -> Json {
    let text = fs::read_to_string(path).unwrap_or_default();
    let file = SourceFile::new(path, text);
    object(vec![
        ("uri", Json::string(path_to_uri(path))),
        ("range", range_json(&file, span)),
    ])
}

fn hover_result(text: &str, offset: usize, value: String) -> Json {
    let span = identifier_span(text, offset).unwrap_or((offset, offset));
    object(vec![
        (
            "contents",
            object(vec![
                ("kind", Json::string("markdown")),
                ("value", Json::string(value)),
            ]),
        ),
        (
            "range",
            object(vec![
                ("start", offset_to_position(text, span.0)),
                ("end", offset_to_position(text, span.1)),
            ]),
        ),
    ])
}

fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let a = fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let b = fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    a == b
}

fn sanitize(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("program");
    }
    out
}

fn parse_text(text: &str) -> Module {
    let mut diagnostics = Diagnostics::default();
    let tokens = crate::lex::lex(0, text, &mut diagnostics);
    crate::parse::parse(tokens, &mut diagnostics)
}

fn identifier_span(text: &str, offset: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let offset = offset.min(bytes.len());
    let mut start = offset;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = offset;
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    if start == end {
        if offset > 0 && is_ident_byte(bytes[offset - 1]) {
            start = offset - 1;
            end = offset;
        } else {
            return None;
        }
    }
    Some((start, end))
}

fn identifier_at(text: &str, offset: usize) -> Option<(usize, usize, String)> {
    let (start, end) = identifier_span(text, offset)?;
    let token = text[start..end].to_string();
    if token.is_empty() {
        None
    } else {
        Some((start, end, token))
    }
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn dotted_name(text: &str, start: usize, end: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut left = start;
    loop {
        let mut cursor = left;
        while cursor > 0 && (bytes[cursor - 1] == b' ' || bytes[cursor - 1] == b'\t') {
            cursor -= 1;
        }
        if cursor == 0 || bytes[cursor - 1] != b'.' {
            break;
        }
        cursor -= 1;
        while cursor > 0 && (bytes[cursor - 1] == b' ' || bytes[cursor - 1] == b'\t') {
            cursor -= 1;
        }
        let mut part_start = cursor;
        while part_start > 0 && is_ident_byte(bytes[part_start - 1]) {
            part_start -= 1;
        }
        if part_start == cursor {
            break;
        }
        left = part_start;
    }
    let mut right = end;
    loop {
        let mut cursor = right;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'.' {
            break;
        }
        cursor += 1;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        let part_start = cursor;
        while cursor < bytes.len() && is_ident_byte(bytes[cursor]) {
            cursor += 1;
        }
        if cursor == part_start {
            break;
        }
        right = cursor;
    }
    if left == start && right == end {
        None
    } else {
        Some(text[left..right].trim().to_string())
    }
}

fn use_at(
    module: &Module,
    text: &str,
    offset: usize,
    path: &Path,
    deps: &mut HashMap<PathBuf, Vec<DepRoot>>,
) -> Option<(UseItem, Option<PathBuf>)> {
    for item in &module.items {
        let Item::Use(use_item) = item else {
            continue;
        };
        let start = use_item.span.start as usize;
        let line_start = text[..start.min(text.len())]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let line_end = text[start.min(text.len())..]
            .find('\n')
            .map(|index| start + index)
            .unwrap_or(text.len());
        if line_start <= offset && offset <= line_end {
            let target = resolve_use(path, use_item, deps);
            return Some((use_item.clone(), target));
        }
    }
    None
}

fn resolve_use(
    path: &Path,
    use_item: &UseItem,
    deps: &mut HashMap<PathBuf, Vec<DepRoot>>,
) -> Option<PathBuf> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    if use_item.path.first().map(String::as_str) != Some("std") {
        let relative = module_path(join_path(dir, &use_item.path));
        if relative.exists() {
            return Some(relative);
        }
        let first = use_item.path.first()?;
        let root = crate::package::find_root(path)?;
        let root = fs::canonicalize(&root).unwrap_or(root);
        if !deps.contains_key(&root) {
            let entries = crate::package::Project::discover(&root)
                .ok()
                .flatten()
                .map(|project| project.dep_roots())
                .unwrap_or_default();
            deps.insert(root.clone(), entries);
        }
        if let Some(dep) = deps
            .get(&root)
            .and_then(|items| items.iter().find(|dep| dep.name == *first))
        {
            if use_item.path.len() == 1 {
                if let Some(entry) = &dep.entry {
                    return Some(entry.clone());
                }
                return Some(module_path(dep.root.clone()));
            }
            let mut target = dep.root.clone();
            for part in &use_item.path[1..] {
                target.push(part);
            }
            return Some(module_path(target));
        }
        return Some(relative);
    }
    let (root, _) = crate::loader::std_root_with_source()?;
    let mut target = root;
    for part in &use_item.path[1..] {
        target.push(part);
    }
    Some(module_path(target))
}

fn join_path(dir: &Path, parts: &[String]) -> PathBuf {
    let mut out = dir.to_path_buf();
    for part in parts {
        out.push(part);
    }
    out
}

fn module_path(mut path: PathBuf) -> PathBuf {
    if path.is_dir() {
        return path.join("mod.oc");
    }
    if path.extension().is_none_or(|ext| ext != "oc") {
        path.set_extension("oc");
    }
    path
}

fn symbols_for(analysis: &Analysis) -> Vec<Symbol> {
    let Some(ast) = &analysis.ast else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_symbols(ast, &analysis.sources, &mut out);
    out
}

fn collect_symbols(module: &Module, sources: &SourceMap, out: &mut Vec<Symbol>) {
    for item in &module.items {
        match item {
            Item::Fn(function) => {
                let params = function
                    .params
                    .iter()
                    .map(|param| {
                        let variadic = if param.is_variadic { "..." } else { "" };
                        format!("{}{} {}", param.name, variadic, type_expr_text(&param.ty))
                    })
                    .collect::<Vec<_>>();
                let ret = function
                    .ret
                    .as_ref()
                    .map(|ty| format!(" {}", type_expr_text(ty)))
                    .unwrap_or_default();
                let prefix = if function.is_pure { "pure " } else { "" };
                let signature = format!(
                    "{}fn {}({}){}",
                    prefix,
                    function.name,
                    params.join(", "),
                    ret
                );
                out.push(Symbol {
                    name: function.name.clone(),
                    kind: 12,
                    selection: function.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: doc_comment(sources, function.name_span),
                    container: None,
                    params,
                });
            }
            Item::Const(constant) => {
                let ty = constant
                    .ty
                    .as_ref()
                    .map(|ty| format!(": {}", type_expr_text(ty)))
                    .unwrap_or_default();
                let signature = format!("const {}{}", constant.name, ty);
                out.push(Symbol {
                    name: constant.name.clone(),
                    kind: 14,
                    selection: constant.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: doc_comment(sources, constant.name_span),
                    container: None,
                    params: Vec::new(),
                });
            }
            Item::Struct(structure) => {
                let signature = format!("type {}", structure.name);
                out.push(Symbol {
                    name: structure.name.clone(),
                    kind: 23,
                    selection: structure.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: doc_comment(sources, structure.name_span),
                    container: None,
                    params: Vec::new(),
                });
                for field in &structure.fields {
                    let signature = format!("{}: {}", field.name, type_expr_text(&field.ty));
                    out.push(Symbol {
                        name: format!("{}.{}", structure.name, field.name),
                        kind: 8,
                        selection: field.name_span,
                        detail: signature.clone(),
                        signature,
                        doc: None,
                        container: Some(structure.name.clone()),
                        params: Vec::new(),
                    });
                }
            }
            Item::Enum(enumeration) => {
                let signature = format!("enum {}", enumeration.name);
                out.push(Symbol {
                    name: enumeration.name.clone(),
                    kind: 10,
                    selection: enumeration.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: doc_comment(sources, enumeration.name_span),
                    container: None,
                    params: Vec::new(),
                });
                for variant in &enumeration.variants {
                    let payload = variant
                        .payload
                        .as_ref()
                        .map(|ty| format!("({})", type_expr_text(ty)))
                        .unwrap_or_default();
                    let signature = format!("{}{}", variant.name, payload);
                    out.push(Symbol {
                        name: format!("{}.{}", enumeration.name, variant.name),
                        kind: 22,
                        selection: variant.name_span,
                        detail: signature.clone(),
                        signature,
                        doc: None,
                        container: Some(enumeration.name.clone()),
                        params: Vec::new(),
                    });
                }
            }
            Item::Trait(trait_item) => {
                let signature = format!("trait {}", trait_item.name);
                out.push(Symbol {
                    name: trait_item.name.clone(),
                    kind: 11,
                    selection: trait_item.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: doc_comment(sources, trait_item.name_span),
                    container: None,
                    params: Vec::new(),
                });
                for method in &trait_item.methods {
                    collect_method(method, sources, Some(trait_item.name.clone()), out);
                }
            }
            Item::Inst(inst) => {
                for method in &inst.methods {
                    collect_method(method, sources, Some(inst.trait_name.clone()), out);
                }
            }
            Item::Extern(extern_item) => {
                let params = extern_item
                    .params
                    .iter()
                    .map(|param| format!("{} {}", param.name, type_expr_text(&param.ty)))
                    .collect::<Vec<_>>();
                let ret = extern_item
                    .ret
                    .as_ref()
                    .map(|ty| format!(" {}", type_expr_text(ty)))
                    .unwrap_or_default();
                let signature = format!(
                    "extern fn {}({}){}",
                    extern_item.name,
                    params.join(", "),
                    ret
                );
                out.push(Symbol {
                    name: extern_item.name.clone(),
                    kind: 12,
                    selection: extern_item.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: doc_comment(sources, extern_item.name_span),
                    container: None,
                    params,
                });
            }
            Item::Test(test) => {
                let signature = format!("test {}", test.name);
                out.push(Symbol {
                    name: test.name.clone(),
                    kind: 12,
                    selection: test.name_span,
                    detail: signature.clone(),
                    signature,
                    doc: None,
                    container: None,
                    params: Vec::new(),
                });
            }
            Item::Use(_) | Item::TopIf(_) => {}
        }
    }
}

fn collect_method(
    function: &FnItem,
    sources: &SourceMap,
    container: Option<String>,
    out: &mut Vec<Symbol>,
) {
    let params = function
        .params
        .iter()
        .map(|param| format!("{} {}", param.name, type_expr_text(&param.ty)))
        .collect::<Vec<_>>();
    let ret = function
        .ret
        .as_ref()
        .map(|ty| format!(" {}", type_expr_text(ty)))
        .unwrap_or_default();
    let signature = format!("fn {}({}){}", function.name, params.join(", "), ret);
    out.push(Symbol {
        name: function.name.clone(),
        kind: 6,
        selection: function.name_span,
        detail: signature.clone(),
        signature,
        doc: doc_comment(sources, function.name_span),
        container,
        params,
    });
}

fn doc_comment(sources: &SourceMap, span: Span) -> Option<String> {
    if (span.file as usize) >= sources.files.len() {
        return None;
    }
    let file = sources.file(span.file);
    let (line, _) = file.line_col(span.start);
    let mut lines = Vec::new();
    for index in 1..=32 {
        let text = file.line_text(line + index).trim();
        if let Some(rest) = text.strip_prefix("##") {
            lines.push(rest.trim().to_string());
        } else {
            break;
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn type_expr_text(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeExprKind::Name(name, args) => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{}({})",
                    name,
                    args.iter()
                        .map(type_expr_text)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        TypeExprKind::Ref(inner) => format!("ref {}", type_expr_text(inner)),
        TypeExprKind::Slice(inner) => format!("[]{}", type_expr_text(inner)),
        TypeExprKind::Fn(params, ret) => {
            let params = params
                .iter()
                .map(type_expr_text)
                .collect::<Vec<_>>()
                .join(", ");
            match ret {
                Some(ret) => format!("fn({}) -> {}", params, type_expr_text(ret)),
                None => format!("fn({})", params),
            }
        }
        TypeExprKind::Infer => "_".into(),
        TypeExprKind::Value(value) => value.to_string(),
    }
}

fn find_symbol<'a>(
    symbols: &'a [Symbol],
    name: &str,
    analysis: &Analysis,
    file: Option<FileId>,
) -> Option<&'a Symbol> {
    let mut matches: Vec<&Symbol> = symbols
        .iter()
        .filter(|symbol| symbol.name == name)
        .collect();
    if matches.is_empty() {
        let last = name.rsplit('.').next().unwrap_or(name);
        matches = symbols
            .iter()
            .filter(|symbol| symbol.name == last || symbol.name.rsplit('.').next() == Some(last))
            .collect();
    }
    if matches.is_empty() {
        return None;
    }
    if let Some(file) = file {
        if let Some(found) = matches
            .iter()
            .copied()
            .find(|symbol| symbol.selection.file == file)
        {
            return Some(found);
        }
    }
    let _ = analysis;
    matches.into_iter().next()
}

fn builtin_help(name: &str) -> Option<String> {
    let text = match name {
        "i8" | "i16" | "i32" | "i64" | "isize" => {
            format!("`{}` is a signed integer type", name)
        }
        "u8" | "u16" | "u32" | "u64" | "usize" => {
            format!("`{}` is an unsigned integer type", name)
        }
        "f32" | "f64" => format!("`{}` is a floating-point type", name),
        "bool" => "`bool` is `true` or `false`".into(),
        "str" => "`str` is an immutable, garbage-collected string".into(),
        "rune" => "`rune` is a Unicode scalar value".into(),
        "void" => "`void` is the empty return type".into(),
        "vec" => "`vec(T)` is a growable vector".into(),
        "atomic" => "`atomic(T)` is a concurrently accessible cell".into(),
        "lock" => "`lock(T)` is a mutex-protected value".into(),
        "chan" => "`chan(T)` is a bounded channel".into(),
        "Future" => "`Future(T)` is the result of a spawned task".into(),
        "Option" => "`Option(T)` is `Some(value)` or `None`".into(),
        "Result" => "`Result(T, E)` is `Fine(value)` or `Err(error)`".into(),
        "print" => return Some("```ocelot\nfn print(value T)\n```\n\nPrint a value to standard output.".into()),
        "sqrt" => return Some("```ocelot\nfn sqrt(value f64) f64\n```\n\nSquare root.".into()),
        "abs" => return Some("```ocelot\nfn abs(value T) T\n```\n\nAbsolute value.".into()),
        "floor" => return Some("```ocelot\nfn floor(value f64) f64\n```\n\nRound down.".into()),
        "ceil" => return Some("```ocelot\nfn ceil(value f64) f64\n```\n\nRound up.".into()),
        "min" => return Some("```ocelot\nfn min(a T, b T) T\n```\n\nSmaller of two values.".into()),
        "max" => return Some("```ocelot\nfn max(a T, b T) T\n```\n\nLarger of two values.".into()),
        "panic" => return Some("```ocelot\nfn panic(message str) never\n```\n\nAbort with a message.".into()),
        "range" => return Some("```ocelot\nrange(end usize)\nrange(start usize, end usize)\n```\n\nLoop over a range of indices.".into()),
        _ => return None,
    };
    Some(format!("```ocelot\n{}\n```\n\n{}", name, text))
}

#[derive(Default)]
struct TypedIndex {
    vars: HashMap<VarId, (String, Ty)>,
    decls: HashMap<(FileId, u32, u32), String>,
    hints: Vec<Hint>,
}

#[derive(Clone)]
struct Hint {
    span: Span,
    text: String,
}

fn build_typed_index(program: &Program) -> TypedIndex {
    let mut index = TypedIndex::default();
    for function in &program.funcs {
        collect_typed_function(function, program, &mut index);
    }
    index
}

fn add_declaration_hints(index: &mut TypedIndex, module: &Module, file: FileId) {
    for item in &module.items {
        match item {
            Item::Fn(function) => {
                if let Some(body) = &function.body {
                    add_decl_stmts(index, body, file);
                }
            }
            Item::Test(test) => add_decl_stmts(index, &test.body, file),
            Item::TopIf(top) => {
                for (_, block) in &top.branches {
                    add_decl_stmts(index, &block.stmts, file);
                }
                if let Some(block) = &top.else_body {
                    add_decl_stmts(index, &block.stmts, file);
                }
            }
            _ => {}
        }
    }
    add_decl_stmts(index, &module.stmts, file);
}

fn add_decl_stmts(index: &mut TypedIndex, stmts: &[Stmt], file: FileId) {
    for stmt in stmts {
        match stmt {
            Stmt::Var {
                name,
                name_span,
                span,
                ..
            } => {
                if let Some(ty) = index.decls.get(&(file, span.start, span.end)).cloned() {
                    index.hints.push(Hint {
                        span: *name_span,
                        text: format!("```ocelot\n{}: {}\n```\n\nLocal variable", name, ty),
                    });
                }
            }
            Stmt::For {
                var,
                var_span,
                body,
                span,
                ..
            }
            | Stmt::ParFor {
                var,
                var_span,
                body,
                span,
                ..
            } => {
                if let Some(ty) = index.decls.get(&(file, span.start, span.end)).cloned() {
                    index.hints.push(Hint {
                        span: *var_span,
                        text: format!("```ocelot\n{}: {}\n```\n\nLoop variable", var, ty),
                    });
                }
                add_decl_stmts(index, body, file);
            }
            Stmt::StaticFor {
                var,
                var_span,
                body,
                ..
            } => {
                if let Some(ty) = index
                    .decls
                    .get(&(file, var_span.start, var_span.end))
                    .cloned()
                {
                    index.hints.push(Hint {
                        span: *var_span,
                        text: format!("```ocelot\n{}: {}\n```\n\nLoop variable", var, ty),
                    });
                }
                add_decl_stmts(index, body, file);
            }
            Stmt::With {
                name,
                name_span,
                body,
                span,
                ..
            } => {
                if let Some(ty) = index.decls.get(&(file, span.start, span.end)).cloned() {
                    index.hints.push(Hint {
                        span: *name_span,
                        text: format!("```ocelot\n{}: {}\n```\n\nLocked value", name, ty),
                    });
                }
                add_decl_stmts(index, body, file);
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
                    add_decl_stmts(index, body, file);
                }
                if let Some(body) = else_body {
                    add_decl_stmts(index, body, file);
                }
            }
            Stmt::While { body, .. } | Stmt::Defer { body, .. } => {
                add_decl_stmts(index, body, file);
            }
            Stmt::Match { arms, .. } => {
                for arm in arms {
                    add_decl_stmts(index, &arm.body, file);
                }
            }
            _ => {}
        }
    }
}

fn collect_typed_function(function: &TFunction, program: &Program, index: &mut TypedIndex) {
    for param in &function.params {
        index
            .vars
            .insert(param.var, (param.name.clone(), param.ty.clone()));
        index.hints.push(Hint {
            span: param.span,
            text: format!(
                "```ocelot\n{}: {}\n```\n\nParameter of `{}`",
                param.name,
                ty_text(&param.ty, program),
                function.name
            ),
        });
    }
    for stmt in &function.body {
        walk_typed_stmt(stmt, program, index);
    }
}

fn walk_typed_stmt(stmt: &TStmt, program: &Program, index: &mut TypedIndex) {
    match stmt {
        TStmt::Var {
            var,
            name,
            ty,
            value,
            unwrap,
            span,
        } => {
            if let Some(value) = value {
                walk_typed_expr(value, program, index);
            }
            if let Some(unwrap) = unwrap {
                for stmt in &unwrap.else_body {
                    walk_typed_stmt(stmt, program, index);
                }
            }
            index.vars.insert(*var, (name.clone(), ty.clone()));
            index
                .decls
                .insert((span.file, span.start, span.end), ty_text(ty, program));
        }
        TStmt::Assign { target, value, .. } => {
            walk_typed_expr(target, program, index);
            walk_typed_expr(value, program, index);
        }
        TStmt::Expr(expr) => walk_typed_expr(expr, program, index),
        TStmt::Return { value, .. } => {
            if let Some(value) = value {
                walk_typed_expr(value, program, index);
            }
        }
        TStmt::If {
            cond,
            then_body,
            else_body,
            ..
        } => {
            walk_typed_expr(cond, program, index);
            for stmt in then_body.iter().chain(else_body) {
                walk_typed_stmt(stmt, program, index);
            }
        }
        TStmt::While { cond, body, .. } => {
            walk_typed_expr(cond, program, index);
            for stmt in body {
                walk_typed_stmt(stmt, program, index);
            }
        }
        TStmt::ForRange {
            var,
            lo,
            hi,
            body,
            span,
        } => {
            walk_typed_expr(lo, program, index);
            walk_typed_expr(hi, program, index);
            index.vars.insert(*var, ("i".into(), Ty::usize()));
            index
                .decls
                .insert((span.file, span.start, span.end), "usize".into());
            for stmt in body {
                walk_typed_stmt(stmt, program, index);
            }
        }
        TStmt::Match { value, arms, .. } => {
            walk_typed_expr(value, program, index);
            for arm in arms {
                for (var, ty) in &arm.bindings {
                    index.vars.insert(*var, (format!("v{}", var), ty.clone()));
                }
                for stmt in &arm.body {
                    walk_typed_stmt(stmt, program, index);
                }
            }
        }
        TStmt::ParFor {
            var,
            lo,
            hi,
            body,
            span,
            ..
        } => {
            walk_typed_expr(lo, program, index);
            walk_typed_expr(hi, program, index);
            index.vars.insert(*var, ("i".into(), Ty::usize()));
            index
                .decls
                .insert((span.file, span.start, span.end), "usize".into());
            for stmt in body {
                walk_typed_stmt(stmt, program, index);
            }
        }
        TStmt::ParBlock { tasks, .. } => {
            for task in tasks {
                walk_typed_expr(task, program, index);
            }
        }
        TStmt::With {
            lock,
            var,
            name,
            ty,
            body,
            span,
        } => {
            walk_typed_expr(lock, program, index);
            index.vars.insert(*var, (name.clone(), ty.clone()));
            index
                .decls
                .insert((span.file, span.start, span.end), ty_text(ty, program));
            for stmt in body {
                walk_typed_stmt(stmt, program, index);
            }
        }
        TStmt::Defer { body, .. } => {
            for stmt in body {
                walk_typed_stmt(stmt, program, index);
            }
        }
        TStmt::Assert { cond, .. } => walk_typed_expr(cond, program, index),
        TStmt::Break { .. } | TStmt::Continue { .. } => {}
    }
}

fn walk_typed_expr(expr: &TExpr, program: &Program, index: &mut TypedIndex) {
    match &expr.kind {
        TExprKind::Local(var) => {
            if let Some((name, ty)) = index.vars.get(var) {
                index.hints.push(Hint {
                    span: expr.span,
                    text: format!("```ocelot\n{}: {}\n```", name, ty_text(ty, program)),
                });
            }
        }
        TExprKind::Field {
            base,
            struct_id,
            field,
            ..
        } => {
            if let Some(info) = program
                .structs
                .get(*struct_id as usize)
                .and_then(|info| info.fields.get(*field))
            {
                index.hints.push(Hint {
                    span: expr.span,
                    text: format!(
                        "```ocelot\n{}: {}\n```\n\nField of `{}`",
                        info.name,
                        ty_text(&info.ty, program),
                        program
                            .structs
                            .get(*struct_id as usize)
                            .map(|value| value.name.as_str())
                            .unwrap_or("struct")
                    ),
                });
            }
            walk_typed_expr(base, program, index);
        }
        TExprKind::Tuple(items)
        | TExprKind::List(items)
        | TExprKind::StructNew { args: items, .. }
        | TExprKind::NewStruct { args: items, .. } => {
            for item in items {
                walk_typed_expr(item, program, index);
            }
        }
        TExprKind::VectorLiteral { values, .. } => {
            for value in values {
                walk_typed_expr(value, program, index);
            }
        }
        TExprKind::Unary(_, value)
        | TExprKind::Cast { value, .. }
        | TExprKind::Deref { value }
        | TExprKind::NewEnum { value, .. }
        | TExprKind::EnumTag { value, .. }
        | TExprKind::EnumPayload { value, .. }
        | TExprKind::Try { value, .. }
        | TExprKind::VectorNew { cap: value, .. }
        | TExprKind::VectorPop { vec: value, .. }
        | TExprKind::VectorLen { vec: value, .. }
        | TExprKind::VectorClear { vec: value, .. }
        | TExprKind::SliceNew { vec: value, .. }
        | TExprKind::SliceLen { slice: value, .. }
        | TExprKind::StrLen { value }
        | TExprKind::AtomicNew { value, .. }
        | TExprKind::AtomicLoad { cell: value, .. }
        | TExprKind::LockNew { value, .. }
        | TExprKind::LockGet { lock: value, .. }
        | TExprKind::ChanNew { cap: value, .. }
        | TExprKind::ChanRecv { chan: value, .. }
        | TExprKind::BufAlloc { count: value, .. }
        | TExprKind::BufLen { base: value }
        | TExprKind::IoFile { path: value }
        | TExprKind::ChanClose { chan: value }
        | TExprKind::ChanLen { chan: value }
        | TExprKind::Spawn(value)
        | TExprKind::Join { value } => walk_typed_expr(value, program, index),
        TExprKind::Binary(_, left, right)
        | TExprKind::Index {
            base: left,
            index: right,
        }
        | TExprKind::GetOption {
            base: left,
            index: right,
            ..
        }
        | TExprKind::VectorGet {
            vec: left,
            index: right,
            ..
        }
        | TExprKind::SliceGet {
            slice: left,
            index: right,
            ..
        }
        | TExprKind::AtomicStore {
            cell: left,
            value: right,
            ..
        }
        | TExprKind::LockSet {
            lock: left,
            value: right,
            ..
        }
        | TExprKind::ChanSend {
            chan: left,
            value: right,
            ..
        }
        | TExprKind::BufIndex {
            base: left,
            index: right,
            ..
        } => {
            walk_typed_expr(left, program, index);
            walk_typed_expr(right, program, index);
        }
        TExprKind::Call { args, .. } | TExprKind::IndirectCall { args, .. } => {
            for arg in args {
                walk_typed_expr(arg, program, index);
            }
        }
        TExprKind::EnumNew { payload, .. } => {
            if let Some(payload) = payload {
                walk_typed_expr(payload, program, index);
            }
        }
        TExprKind::VectorPush { vec, value, .. } => {
            walk_typed_expr(vec, program, index);
            walk_typed_expr(value, program, index);
        }
        TExprKind::VectorSet {
            vec,
            index: position,
            value,
            ..
        } => {
            walk_typed_expr(vec, program, index);
            walk_typed_expr(position, program, index);
            walk_typed_expr(value, program, index);
        }
        TExprKind::LockUpdate { lock, func, .. } => {
            walk_typed_expr(lock, program, index);
            walk_typed_expr(func, program, index);
        }
        TExprKind::Const(_)
        | TExprKind::FnRef(_)
        | TExprKind::IoArgv
        | TExprKind::IoStdin
        | TExprKind::Void => {}
    }
}

fn typed_hover(analysis: &Analysis, offset: usize) -> Option<String> {
    let file = analysis.file?;
    let mut best: Option<&Hint> = None;
    for hint in &analysis.typed.hints {
        if hint.span.file != file {
            continue;
        }
        if hint.span.start as usize <= offset && offset <= hint.span.end as usize {
            let better = match best {
                Some(current) => {
                    let current_len = current.span.end.saturating_sub(current.span.start);
                    let hint_len = hint.span.end.saturating_sub(hint.span.start);
                    hint_len < current_len
                }
                None => true,
            };
            if better {
                best = Some(hint);
            }
        }
    }
    best.map(|hint| hint.text.clone())
}

fn ty_text(ty: &Ty, program: &Program) -> String {
    match ty {
        Ty::Struct(id) => program
            .structs
            .get(*id as usize)
            .map(|info| {
                if info.args.is_empty() {
                    info.name.clone()
                } else {
                    format!(
                        "{}({})",
                        info.name,
                        info.args
                            .iter()
                            .map(|arg| ty_text(arg, program))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            })
            .unwrap_or_else(|| ty.to_string()),
        Ty::Enum(id) => program
            .enums
            .get(*id as usize)
            .map(|info| {
                if info.args.is_empty() {
                    info.name.clone()
                } else {
                    format!(
                        "{}({})",
                        info.name,
                        info.args
                            .iter()
                            .map(|arg| ty_text(arg, program))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            })
            .unwrap_or_else(|| ty.to_string()),
        Ty::Ref(inner) => format!("ref {}", ty_text(inner, program)),
        Ty::Ptr(inner) => format!("ptr({})", ty_text(inner, program)),
        Ty::Vector(inner) => format!("vec({})", ty_text(inner, program)),
        Ty::Future(inner) => format!("Future({})", ty_text(inner, program)),
        Ty::Slice(inner) => format!("[]{}", ty_text(inner, program)),
        Ty::Chan(inner) => format!("chan({})", ty_text(inner, program)),
        Ty::Atomic(inner) => format!("atomic({})", ty_text(inner, program)),
        Ty::Lock(inner) => format!("lock({})", ty_text(inner, program)),
        Ty::Fn(params, ret) => format!(
            "fn({}) {}",
            params
                .iter()
                .map(|param| ty_text(param, program))
                .collect::<Vec<_>>()
                .join(", "),
            ty_text(ret, program)
        ),
        Ty::Array(inner, size) => format!("[{}; {}]", ty_text(inner, program), size),
        Ty::Tuple(items) => format!(
            "({})",
            items
                .iter()
                .map(|item| ty_text(item, program))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => ty.to_string(),
    }
}

fn local_definition(module: &Module, offset: usize, name: &str) -> Option<Span> {
    let mut best = None;
    for item in &module.items {
        match item {
            Item::Fn(function) => {
                let Some(body) = &function.body else {
                    continue;
                };
                if !block_contains(body, offset) {
                    continue;
                }
                for param in &function.params {
                    if param.name == name {
                        best = Some(param.name_span);
                    }
                }
                local_in_stmts(body, offset, name, &mut best);
            }
            Item::Test(test) => {
                if block_contains(&test.body, offset) {
                    local_in_stmts(&test.body, offset, name, &mut best);
                }
            }
            Item::TopIf(top) => {
                for (_, block) in &top.branches {
                    if block_contains(&block.stmts, offset) {
                        local_in_stmts(&block.stmts, offset, name, &mut best);
                    }
                }
                if let Some(block) = &top.else_body {
                    if block_contains(&block.stmts, offset) {
                        local_in_stmts(&block.stmts, offset, name, &mut best);
                    }
                }
            }
            _ => {}
        }
    }
    local_in_stmts(&module.stmts, offset, name, &mut best);
    best
}

fn block_contains(stmts: &[Stmt], offset: usize) -> bool {
    match (stmts.first(), stmts.last()) {
        (Some(first), Some(last)) => {
            first.span().start as usize <= offset && offset <= last.span().end as usize
        }
        _ => false,
    }
}

fn local_in_stmts(stmts: &[Stmt], offset: usize, name: &str, best: &mut Option<Span>) {
    for stmt in stmts {
        if stmt.span().start as usize > offset {
            break;
        }
        match stmt {
            Stmt::Var {
                name: var_name,
                name_span,
                ..
            } => {
                if var_name == name && name_span.start as usize <= offset {
                    *best = Some(*name_span);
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
                let mut entered = false;
                for (_, body) in branches {
                    if block_contains(body, offset) {
                        local_in_stmts(body, offset, name, best);
                        entered = true;
                    }
                }
                if !entered {
                    if let Some(body) = else_body {
                        local_in_stmts(body, offset, name, best);
                    }
                }
            }
            Stmt::While { body, .. } | Stmt::Defer { body, .. } => {
                if block_contains(body, offset) {
                    local_in_stmts(body, offset, name, best);
                }
            }
            Stmt::For {
                var,
                var_span,
                body,
                ..
            }
            | Stmt::StaticFor {
                var,
                var_span,
                body,
                ..
            }
            | Stmt::ParFor {
                var,
                var_span,
                body,
                ..
            } => {
                if block_contains(body, offset) {
                    if var == name && var_span.start as usize <= offset {
                        *best = Some(*var_span);
                    }
                    local_in_stmts(body, offset, name, best);
                }
            }
            Stmt::With {
                name: var_name,
                name_span,
                body,
                ..
            } => {
                if block_contains(body, offset) {
                    if var_name == name && name_span.start as usize <= offset {
                        *best = Some(*name_span);
                    }
                    local_in_stmts(body, offset, name, best);
                }
            }
            Stmt::Match { arms, .. } => {
                for arm in arms {
                    if block_contains(&arm.body, offset) {
                        if let Pattern::Variant { bindings, .. } = &arm.pattern {
                            for (binding, span) in bindings {
                                if binding == name && span.start as usize <= offset {
                                    *best = Some(*span);
                                }
                            }
                        }
                        local_in_stmts(&arm.body, offset, name, best);
                    }
                }
            }
            _ => {}
        }
    }
}

struct CallSite {
    name: String,
    active: usize,
}

fn call_at(text: &str, offset: usize) -> Option<CallSite> {
    let bytes = text.as_bytes();
    let offset = offset.min(bytes.len());
    let mut depth = 0usize;
    let mut open = None;
    let mut index = offset;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b')' | b']' | b'}' => depth += 1,
            b'(' => {
                if depth == 0 {
                    open = Some(index);
                    break;
                }
                depth = depth.saturating_sub(1);
            }
            b'[' | b'{' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let open = open?;
    let mut cursor = open;
    while cursor > 0 && (bytes[cursor - 1] == b' ' || bytes[cursor - 1] == b'\t') {
        cursor -= 1;
    }
    let end = cursor;
    while cursor > 0 && (is_ident_byte(bytes[cursor - 1]) || bytes[cursor - 1] == b'.') {
        cursor -= 1;
    }
    if cursor == end {
        return None;
    }
    let name = text[cursor..end].to_string();
    if name.is_empty() {
        return None;
    }
    let active = count_arguments(text, open + 1, offset);
    Some(CallSite { name, active })
}

fn count_arguments(text: &str, start: usize, end: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut count = 0usize;
    let mut in_string = false;
    let mut in_char = false;
    let mut escaped = false;
    let mut index = start;
    while index < end.min(bytes.len()) {
        let byte = bytes[index];
        if in_string || in_char {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if (in_string && byte == b'"') || (in_char && byte == b'\'') {
                in_string = false;
                in_char = false;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'\'' => in_char = true,
            b'#' => {
                while index < end.min(bytes.len()) && bytes[index] != b'\n' {
                    index += 1;
                }
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => count += 1,
            _ => {}
        }
        index += 1;
    }
    count
}

fn build_outline(module: &Module, file: &SourceFile) -> Vec<Json> {
    let mut out = Vec::new();
    for item in &module.items {
        out.push(outline_item(item, file));
    }
    for stmt in &module.stmts {
        if let Stmt::Var {
            name, name_span, ..
        } = stmt
        {
            out.push(outline_symbol(
                name,
                13,
                *name_span,
                *name_span,
                String::new(),
                file,
                Vec::new(),
            ));
        }
    }
    out
}

fn span_through(start: Span, parts: impl IntoIterator<Item = Span>) -> Span {
    let mut end = start.end;
    for part in parts {
        if part.file == start.file {
            end = end.max(part.end);
        }
    }
    Span::new(start.file, start.start, end)
}

fn block_end(stmts: &[Stmt]) -> Option<Span> {
    stmts.last().map(Stmt::span)
}

fn function_span(function: &FnItem) -> Span {
    let mut span = span_through(function.span, [function.name_span]);
    if let Some(ret) = &function.ret {
        span = span_through(span, [ret.span]);
    }
    for param in &function.params {
        span = span_through(span, [param.name_span, param.ty.span]);
    }
    if let Some(body) = &function.body {
        if let Some(end) = block_end(body) {
            span = span_through(span, [end]);
        }
    }
    span
}

fn item_span(item: &Item) -> Span {
    match item {
        Item::Fn(function) => function_span(function),
        Item::Const(constant) => {
            let mut span = span_through(constant.span, [constant.name_span, constant.value.span]);
            if let Some(ty) = &constant.ty {
                span = span_through(span, [ty.span]);
            }
            span
        }
        Item::Struct(structure) => {
            let parts = structure
                .fields
                .iter()
                .flat_map(|field| [field.name_span, field.ty.span]);
            span_through(
                structure.span,
                std::iter::once(structure.name_span).chain(parts),
            )
        }
        Item::Enum(enumeration) => {
            let parts = enumeration.variants.iter().flat_map(|variant| {
                let mut spans = vec![variant.name_span];
                if let Some(payload) = &variant.payload {
                    spans.push(payload.span);
                }
                spans
            });
            span_through(
                enumeration.span,
                std::iter::once(enumeration.name_span).chain(parts),
            )
        }
        Item::Trait(trait_item) => {
            let parts = trait_item.methods.iter().map(function_span);
            span_through(
                trait_item.span,
                std::iter::once(trait_item.name_span).chain(parts),
            )
        }
        Item::Inst(inst) => {
            let parts = inst.methods.iter().map(function_span);
            span_through(
                inst.span,
                [inst.trait_span, inst.target.span].into_iter().chain(parts),
            )
        }
        Item::Test(test) => {
            let mut span = span_through(test.span, [test.name_span]);
            if let Some(end) = block_end(&test.body) {
                span = span_through(span, [end]);
            }
            span
        }
        Item::Use(use_item) => use_item.span,
        Item::Extern(extern_item) => {
            let mut span = span_through(extern_item.span, [extern_item.name_span]);
            for param in &extern_item.params {
                span = span_through(span, [param.name_span, param.ty.span]);
            }
            if let Some(ret) = &extern_item.ret {
                span = span_through(span, [ret.span]);
            }
            span
        }
        Item::TopIf(top) => top.span,
    }
}

fn outline_item(item: &Item, file: &SourceFile) -> Json {
    let full = item_span(item);
    match item {
        Item::Fn(function) => {
            let params = function
                .params
                .iter()
                .map(|param| {
                    outline_symbol(
                        &param.name,
                        13,
                        span_through(param.span, [param.name_span, param.ty.span]),
                        param.name_span,
                        type_expr_text(&param.ty),
                        file,
                        Vec::new(),
                    )
                })
                .collect();
            let detail = function
                .ret
                .as_ref()
                .map(|ty| format!(" -> {}", type_expr_text(ty)))
                .unwrap_or_default();
            outline_symbol(
                &function.name,
                12,
                full,
                function.name_span,
                detail,
                file,
                params,
            )
        }
        Item::Const(constant) => outline_symbol(
            &constant.name,
            14,
            full,
            constant.name_span,
            constant
                .ty
                .as_ref()
                .map(|ty| type_expr_text(ty))
                .unwrap_or_default(),
            file,
            Vec::new(),
        ),
        Item::Struct(structure) => {
            let children = structure
                .fields
                .iter()
                .map(|field| {
                    outline_symbol(
                        &field.name,
                        8,
                        span_through(field.span, [field.name_span, field.ty.span]),
                        field.name_span,
                        type_expr_text(&field.ty),
                        file,
                        Vec::new(),
                    )
                })
                .collect();
            outline_symbol(
                &structure.name,
                23,
                full,
                structure.name_span,
                String::new(),
                file,
                children,
            )
        }
        Item::Enum(enumeration) => {
            let children = enumeration
                .variants
                .iter()
                .map(|variant| {
                    let mut span = span_through(variant.span, [variant.name_span]);
                    if let Some(payload) = &variant.payload {
                        span = span_through(span, [payload.span]);
                    }
                    outline_symbol(
                        &variant.name,
                        22,
                        span,
                        variant.name_span,
                        variant
                            .payload
                            .as_ref()
                            .map(type_expr_text)
                            .unwrap_or_default(),
                        file,
                        Vec::new(),
                    )
                })
                .collect();
            outline_symbol(
                &enumeration.name,
                10,
                full,
                enumeration.name_span,
                String::new(),
                file,
                children,
            )
        }
        Item::Trait(trait_item) => {
            let children = trait_item
                .methods
                .iter()
                .map(|method| {
                    outline_symbol(
                        &method.name,
                        6,
                        function_span(method),
                        method.name_span,
                        String::new(),
                        file,
                        Vec::new(),
                    )
                })
                .collect();
            outline_symbol(
                &trait_item.name,
                11,
                full,
                trait_item.name_span,
                String::new(),
                file,
                children,
            )
        }
        Item::Inst(inst) => outline_symbol(
            &inst.trait_name,
            11,
            full,
            inst.trait_span,
            format!("for {}", type_expr_text(&inst.target)),
            file,
            inst.methods
                .iter()
                .map(|method| {
                    outline_symbol(
                        &method.name,
                        6,
                        function_span(method),
                        method.name_span,
                        String::new(),
                        file,
                        Vec::new(),
                    )
                })
                .collect(),
        ),
        Item::Test(test) => outline_symbol(
            &test.name,
            12,
            full,
            test.name_span,
            "test".into(),
            file,
            Vec::new(),
        ),
        Item::Use(use_item) => {
            let start = use_item.span.start as usize;
            let line_end = file.text[start.min(file.text.len())..]
                .find('\n')
                .map(|index| start + index)
                .unwrap_or(file.text.len());
            let span = Span::new(use_item.span.file, use_item.span.start, line_end as u32);
            outline_symbol(
                &use_item.display_path(),
                2,
                span,
                span,
                "module".into(),
                file,
                Vec::new(),
            )
        }
        Item::Extern(extern_item) => outline_symbol(
            &extern_item.name,
            12,
            full,
            extern_item.name_span,
            format!("extern {}", extern_item.abi),
            file,
            Vec::new(),
        ),
        Item::TopIf(top) => outline_symbol(
            "static if",
            2,
            full,
            top.span,
            String::new(),
            file,
            Vec::new(),
        ),
    }
}

fn outline_symbol(
    name: &str,
    kind: u32,
    span: Span,
    selection: Span,
    detail: String,
    file: &SourceFile,
    children: Vec<Json>,
) -> Json {
    let mut items = vec![
        ("name", Json::string(name)),
        ("kind", Json::number(kind as i64)),
        ("range", range_json(file, span)),
        ("selectionRange", range_json(file, selection)),
    ];
    if !detail.is_empty() {
        items.push(("detail", Json::string(detail)));
    }
    if !children.is_empty() {
        items.push(("children", Json::Array(children)));
    }
    object(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_json_with_escapes() {
        let value = JsonParser::parse(r#"{"text":"a\nb","items":[1,true]}"#).unwrap();
        assert_eq!(value.get("text").and_then(Json::as_str), Some("a\nb"));
        match value.get("items") {
            Some(Json::Array(items)) => assert_eq!(items.len(), 2),
            _ => panic!("items should be an array"),
        }
    }

    #[test]
    fn converts_file_uris_round_trip() {
        let path = Path::new("/tmp/a b.oc");
        let uri = path_to_uri(path);
        assert_eq!(uri_to_path(&uri).as_deref(), Some(path));
    }

    #[test]
    fn counts_arguments_at_the_call_position() {
        let call = call_at("foo(1, 2)", 8).unwrap();
        assert_eq!(call.name, "foo");
        assert_eq!(call.active, 1);
    }
}
