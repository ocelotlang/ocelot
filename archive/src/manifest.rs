use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::sem::types::Target;

#[derive(Clone, Debug, PartialEq)]
pub enum TomlValue {
    String(String),
    Integer(i64),
    Bool(bool),
    Array(Vec<TomlValue>),
    Table(TomlTable),
}

pub type TomlTable = BTreeMap<String, TomlValue>;

impl TomlValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            TomlValue::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_table(&self) -> Option<&TomlTable> {
        match self {
            TomlValue::Table(table) => Some(table),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[TomlValue]> {
        match self {
            TomlValue::Array(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            TomlValue::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            TomlValue::Bool(value) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TomlError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl std::fmt::Display for TomlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

impl std::error::Error for TomlError {}

pub fn parse_toml(text: &str) -> Result<TomlTable, TomlError> {
    let text = text.replace("\r\n", "\n");
    let mut parser = Parser {
        chars: text.chars().collect(),
        pos: 0,
        line: 1,
        column: 1,
    };
    parser.parse_document()
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    column: usize,
}

impl Parser {
    fn parse_document(&mut self) -> Result<TomlTable, TomlError> {
        let mut root = TomlTable::new();
        let mut current: Vec<String> = Vec::new();
        loop {
            self.skip_whitespace();
            if self.eof() {
                break;
            }
            if self.peek() == Some('[') {
                self.bump();
                if self.peek() == Some('[') {
                    return Err(self.error("arrays of tables are not supported"));
                }
                let path = self.parse_key_path()?;
                self.skip_inline_whitespace();
                self.expect(']')?;
                self.skip_inline_whitespace();
                self.skip_comment();
                self.expect_line_end()?;
                ensure_table(&mut root, &path, self)?;
                current = path;
            } else {
                let key = self.parse_key_path()?;
                self.skip_inline_whitespace();
                self.expect('=')?;
                self.skip_inline_whitespace();
                let value = self.parse_value()?;
                self.skip_inline_whitespace();
                self.skip_comment();
                self.expect_line_end()?;
                insert_value(&mut root, &current, key, value, self)?;
            }
        }
        Ok(root)
    }

    fn parse_key_path(&mut self) -> Result<Vec<String>, TomlError> {
        let mut path = Vec::new();
        loop {
            path.push(self.parse_key()?);
            self.skip_inline_whitespace();
            if self.peek() == Some('.') {
                self.bump();
                self.skip_inline_whitespace();
                continue;
            }
            break;
        }
        Ok(path)
    }

    fn parse_key(&mut self) -> Result<String, TomlError> {
        match self.peek() {
            Some('"') => self.parse_basic_string(),
            Some('\'') => self.parse_literal_string(),
            _ => {
                let mut key = String::new();
                while let Some(ch) = self.peek() {
                    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                        key.push(ch);
                        self.bump();
                    } else {
                        break;
                    }
                }
                if key.is_empty() {
                    return Err(self.error("expected a key"));
                }
                Ok(key)
            }
        }
    }

    fn parse_value(&mut self) -> Result<TomlValue, TomlError> {
        match self.peek() {
            Some('"') => Ok(TomlValue::String(self.parse_basic_string()?)),
            Some('\'') => Ok(TomlValue::String(self.parse_literal_string()?)),
            Some('[') => self.parse_array(),
            Some('{') => self.parse_inline_table(),
            Some('t') | Some('f') => self.parse_bool(),
            Some('+') | Some('-') => self.parse_integer(),
            Some(ch) if ch.is_ascii_digit() => self.parse_integer(),
            Some(_) => Err(self.error("unsupported value")),
            None => Err(self.error("expected a value")),
        }
    }

    fn parse_bool(&mut self) -> Result<TomlValue, TomlError> {
        if self.consume_literal("true") {
            Ok(TomlValue::Bool(true))
        } else if self.consume_literal("false") {
            Ok(TomlValue::Bool(false))
        } else {
            Err(self.error("expected `true` or `false`"))
        }
    }

    fn parse_integer(&mut self) -> Result<TomlValue, TomlError> {
        let mut raw = String::new();
        if matches!(self.peek(), Some('+') | Some('-')) {
            raw.push(self.bump().unwrap());
        }
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() || ch == '_' {
                if ch != '_' {
                    raw.push(ch);
                }
                self.bump();
            } else if ch == '.' || ch == 'e' || ch == 'E' {
                return Err(self.error("floating-point values are not supported"));
            } else {
                break;
            }
        }
        raw.parse::<i64>()
            .map(TomlValue::Integer)
            .map_err(|_| self.error("invalid integer"))
    }

    fn parse_array(&mut self) -> Result<TomlValue, TomlError> {
        self.expect('[')?;
        let mut values = Vec::new();
        loop {
            self.skip_whitespace();
            if self.peek() == Some(']') {
                self.bump();
                break;
            }
            values.push(self.parse_value()?);
            self.skip_whitespace();
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some(']') => {
                    self.bump();
                    break;
                }
                _ => return Err(self.error("expected `,` or `]` in array")),
            }
        }
        Ok(TomlValue::Array(values))
    }

    fn parse_inline_table(&mut self) -> Result<TomlValue, TomlError> {
        self.expect('{')?;
        let mut table = TomlTable::new();
        loop {
            self.skip_whitespace();
            if self.peek() == Some('}') {
                self.bump();
                break;
            }
            let key = self.parse_key_path()?;
            self.skip_inline_whitespace();
            self.expect('=')?;
            self.skip_inline_whitespace();
            let value = self.parse_value()?;
            insert_value(&mut table, &[], key, value, self)?;
            self.skip_whitespace();
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some('}') => {
                    self.bump();
                    break;
                }
                _ => return Err(self.error("expected `,` or `}` in inline table")),
            }
        }
        Ok(TomlValue::Table(table))
    }

    fn parse_basic_string(&mut self) -> Result<String, TomlError> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated string"));
            };
            match ch {
                '"' => break,
                '\\' => {
                    let Some(escape) = self.bump() else {
                        return Err(self.error("unterminated escape sequence"));
                    };
                    match escape {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'b' => out.push('\u{0008}'),
                        't' => out.push('\t'),
                        'n' => out.push('\n'),
                        'f' => out.push('\u{000c}'),
                        'r' => out.push('\r'),
                        'u' => out.push(self.parse_unicode_escape(4)?),
                        'U' => out.push(self.parse_unicode_escape(8)?),
                        _ => return Err(self.error("invalid escape sequence")),
                    }
                }
                other => out.push(other),
            }
        }
        Ok(out)
    }

    fn parse_literal_string(&mut self) -> Result<String, TomlError> {
        self.expect('\'')?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated string"));
            };
            if ch == '\'' {
                break;
            }
            out.push(ch);
        }
        Ok(out)
    }

    fn parse_unicode_escape(&mut self, digits: usize) -> Result<char, TomlError> {
        let mut raw = String::new();
        for _ in 0..digits {
            let Some(ch) = self.bump() else {
                return Err(self.error("incomplete unicode escape"));
            };
            if !ch.is_ascii_hexdigit() {
                return Err(self.error("invalid unicode escape"));
            }
            raw.push(ch);
        }
        let value =
            u32::from_str_radix(&raw, 16).map_err(|_| self.error("invalid unicode escape"))?;
        char::from_u32(value).ok_or_else(|| self.error("invalid unicode scalar value"))
    }

    fn skip_whitespace(&mut self) {
        loop {
            self.skip_inline_whitespace();
            match self.peek() {
                Some('\n') => {
                    self.bump();
                }
                Some('#') => {
                    self.skip_comment();
                }
                _ => break,
            }
        }
    }

    fn skip_inline_whitespace(&mut self) {
        while matches!(self.peek(), Some(' ') | Some('\t')) {
            self.bump();
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some('#') {
            while let Some(ch) = self.peek() {
                if ch == '\n' {
                    break;
                }
                self.bump();
            }
        }
    }

    fn expect_line_end(&mut self) -> Result<(), TomlError> {
        self.skip_inline_whitespace();
        match self.peek() {
            None | Some('\n') => {
                if self.peek() == Some('\n') {
                    self.bump();
                }
                Ok(())
            }
            Some(_) => Err(self.error("expected the end of the line")),
        }
    }

    fn expect(&mut self, ch: char) -> Result<(), TomlError> {
        if self.peek() == Some(ch) {
            self.bump();
            Ok(())
        } else {
            Err(self.error(&format!("expected `{}`", ch)))
        }
    }

    fn consume_literal(&mut self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        if self.chars.len() < self.pos + chars.len() {
            return false;
        }
        for (index, ch) in chars.iter().enumerate() {
            if self.chars[self.pos + index] != *ch {
                return false;
            }
        }
        for _ in 0..chars.len() {
            self.bump();
        }
        true
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(ch)
    }

    fn eof(&self) -> bool {
        self.pos >= self.chars.len()
    }

    fn error(&self, message: &str) -> TomlError {
        TomlError {
            line: self.line,
            column: self.column,
            message: message.to_string(),
        }
    }
}

fn ensure_table(root: &mut TomlTable, path: &[String], parser: &Parser) -> Result<(), TomlError> {
    let mut table = root;
    for part in path {
        let entry = table
            .entry(part.clone())
            .or_insert_with(|| TomlValue::Table(TomlTable::new()));
        table = match entry {
            TomlValue::Table(table) => table,
            _ => {
                return Err(parser.error(&format!(
                    "`{}` is already defined as a value",
                    path.join(".")
                )));
            }
        };
    }
    Ok(())
}

fn insert_value(
    root: &mut TomlTable,
    current: &[String],
    key: Vec<String>,
    value: TomlValue,
    parser: &Parser,
) -> Result<(), TomlError> {
    let mut table = root;
    for part in current {
        let entry = table
            .entry(part.clone())
            .or_insert_with(|| TomlValue::Table(TomlTable::new()));
        table = match entry {
            TomlValue::Table(table) => table,
            _ => {
                return Err(parser.error(&format!(
                    "`{}` is already defined as a value",
                    current.join(".")
                )));
            }
        };
    }
    let (last, parents) = key.split_last().expect("key path is never empty");
    for part in parents {
        let entry = table
            .entry(part.clone())
            .or_insert_with(|| TomlValue::Table(TomlTable::new()));
        table = match entry {
            TomlValue::Table(table) => table,
            _ => return Err(parser.error("cannot nest a value inside a value")),
        };
    }
    if table.contains_key(last) {
        return Err(parser.error(&format!("duplicate key `{}`", last)));
    }
    table.insert(last.clone(), value);
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub source: String,
    pub package: PackageInfo,
    pub bin: BinInfo,
    pub build: BuildInfo,
    pub profiles: BTreeMap<String, Profile>,
    pub dependencies: BTreeMap<String, Dependency>,
    pub external: BTreeMap<String, ExternalDependency>,
    pub computed: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
    pub kind: PackageKind,
    pub authors: Vec<String>,
    pub license: String,
    pub ocelot: Option<String>,
    pub ocelot_min: Option<String>,
    pub entry: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PackageKind {
    #[default]
    Binary,
    Library,
}

impl PackageKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "binary" | "bin" => Some(Self::Binary),
            "library" | "lib" => Some(Self::Library),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::Library => "library",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BinInfo {
    pub default: Option<String>,
    pub by_os: BTreeMap<String, String>,
}

impl BinInfo {
    pub fn name_for(&self, target: &Target) -> String {
        self.name_for_os(&target.os)
    }

    pub fn name_for_os(&self, os: &str) -> String {
        if let Some(name) = self.by_os.get(os) {
            return name.clone();
        }
        let family = if os == "windows" { "windows" } else { "posix" };
        if let Some(name) = self.by_os.get(family) {
            return name.clone();
        }
        if let Some(name) = &self.default {
            return with_windows_extension(name.clone(), os);
        }
        String::new()
    }
}

fn with_windows_extension(name: String, os: &str) -> String {
    if os == "windows" && !name.ends_with(".exe") {
        format!("{}.exe", name)
    } else {
        name
    }
}

impl Manifest {
    pub fn executable_name(&self, target: &Target) -> String {
        let explicit = self.bin.name_for(target);
        if !explicit.is_empty() {
            return explicit;
        }
        let name = if self.package.name.is_empty() {
            "ocelot-out".to_string()
        } else {
            self.package.name.clone()
        };
        with_windows_extension(name, &target.os)
    }

    pub fn entry_path(&self, root: &Path) -> Option<PathBuf> {
        if let Some(entry) = &self.package.entry {
            return Some(root.join(entry));
        }
        let src = root.join("src/main.oc");
        if src.is_file() {
            return Some(src);
        }
        let main = root.join("main.oc");
        if main.is_file() {
            return Some(main);
        }
        None
    }

    pub fn check_ocelot_version(&self) -> Result<(), String> {
        let current = parse_version(crate::version::VERSION)
            .ok_or_else(|| "the compiler version is not a valid version".to_string())?;
        if let Some(pin) = &self.package.ocelot {
            let required =
                parse_version(pin).ok_or_else(|| format!("invalid ocelot version `{}`", pin))?;
            if current != required {
                return Err(format!(
                    "this project pins ocelot {}, but this is ocelot {}",
                    pin,
                    crate::version::VERSION
                ));
            }
        } else if let Some(minimum) = &self.package.ocelot_min {
            let required = parse_version(minimum)
                .ok_or_else(|| format!("invalid minimum ocelot version `{}`", minimum))?;
            if current < required {
                return Err(format!(
                    "this project requires ocelot {} or newer, but this is ocelot {}",
                    minimum,
                    crate::version::VERSION
                ));
            }
        }
        Ok(())
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let root = parse_toml(text).map_err(|error| error.to_string())?;
        let mut manifest = Manifest {
            source: text.to_string(),
            ..Default::default()
        };

        if let Some(package) = root.get("package").and_then(TomlValue::as_table) {
            manifest.package.name = get_string(package, "name")?.unwrap_or_default();
            manifest.package.version = get_string(package, "version")?.unwrap_or_default();
            if let Some(kind) = get_string(package, "type")? {
                manifest.package.kind = PackageKind::parse(&kind)
                    .ok_or_else(|| format!("[package] `type` must be `binary` or `library`"))?;
            }
            manifest.package.authors = get_strings(package, "authors")?;
            manifest.package.license = get_string(package, "license")?.unwrap_or_default();
            manifest.package.entry = get_string(package, "entry")?;
            manifest.package.ocelot_min = get_string(package, "ocelot-min")?;
            if !manifest.package.name.is_empty() {
                validate_package_name(&manifest.package.name)?;
            }
            if let Some(entry) = &manifest.package.entry {
                validate_entry_path(entry).map_err(|error| format!("[package] {}", error))?;
            }
            if let Some(value) = package.get("ocelot") {
                match value {
                    TomlValue::String(pin) => manifest.package.ocelot = Some(pin.clone()),
                    TomlValue::Table(table) => {
                        if let Some(version) = get_string(table, "version")? {
                            manifest.package.ocelot = Some(version);
                        }
                        if let Some(minimum) = get_string(table, "min")? {
                            manifest.package.ocelot_min = Some(minimum);
                        } else if let Some(minimum) = get_string(table, "minimum")? {
                            manifest.package.ocelot_min = Some(minimum);
                        }
                    }
                    _ => return Err("[package] `ocelot` must be a string or a table".into()),
                }
            }
        }

        if let Some(bin) = root.get("bin").and_then(TomlValue::as_table) {
            for (key, value) in bin {
                let TomlValue::String(name) = value else {
                    return Err(format!("[bin] `{}` must be a string", key));
                };
                validate_output_name(name)?;
                if key == "default" || key == "name" {
                    manifest.bin.default = Some(name.clone());
                } else {
                    manifest.bin.by_os.insert(key.clone(), name.clone());
                }
            }
        }

        if let Some(build) = root.get("build").and_then(TomlValue::as_table) {
            manifest.build = parse_build(build)?;
        }

        if let Some(profiles) = root.get("profile").and_then(TomlValue::as_table) {
            for (name, value) in profiles {
                let Some(table) = value.as_table() else {
                    return Err(format!("[profile] `{}` must be a table", name));
                };
                manifest
                    .profiles
                    .insert(name.clone(), parse_profile(table)?);
            }
        }

        if let Some(deps) = root.get("dependencies").and_then(TomlValue::as_table) {
            for (name, value) in deps {
                validate_package_name(name)?;
                manifest
                    .dependencies
                    .insert(name.clone(), parse_dependency(value)?);
            }
        }

        for section in ["external", "external-dependencies"] {
            if let Some(deps) = root.get(section).and_then(TomlValue::as_table) {
                for (name, value) in deps {
                    validate_package_name(name)?;
                    if manifest.external.contains_key(name) {
                        return Err(format!("external dependency `{}` is defined twice", name));
                    }
                    manifest
                        .external
                        .insert(name.clone(), parse_external(value)?);
                }
            }
        }

        if let Some(deps) = root.get("external-deps").and_then(TomlValue::as_table) {
            for (name, value) in deps {
                validate_package_name(name)?;
                manifest
                    .external
                    .insert(name.clone(), parse_external(value)?);
            }
        }

        if let Some(computed) = root.get("computed").and_then(TomlValue::as_table) {
            if let Some(attribs) = computed.get("attribs").and_then(TomlValue::as_table) {
                for (name, value) in attribs {
                    let TomlValue::String(command) = value else {
                        return Err(format!(
                            "[computed.attribs] `{}` must be a command string",
                            name
                        ));
                    };
                    manifest.computed.insert(name.clone(), command.clone());
                }
            }
        }

        Ok(manifest)
    }
}

fn parse_build(table: &TomlTable) -> Result<BuildInfo, String> {
    Ok(BuildInfo {
        cc: get_string(table, "cc")?,
        cxx: get_string(table, "cxx")?,
        objc: get_string(table, "objc")?,
        objcxx: get_string(table, "objcxx")?,
        cflags: get_strings(table, "cflags")?,
        ldflags: get_strings(table, "ldflags")?,
        native: get_bool(table, "native")?,
        opt: parse_opt(table)?,
    })
}

fn parse_profile(table: &TomlTable) -> Result<Profile, String> {
    Ok(Profile {
        opt: parse_opt(table)?,
        cflags: get_strings(table, "cflags")?,
        ldflags: get_strings(table, "ldflags")?,
        native: get_bool(table, "native")?,
    })
}

fn parse_opt(table: &TomlTable) -> Result<Option<u8>, String> {
    let Some(value) = get_int(table, "opt")? else {
        return Ok(None);
    };
    if !(0..=255).contains(&value) {
        return Err(format!("`opt` is out of range: {}", value));
    }
    Ok(Some(value as u8))
}

fn parse_dependency(value: &TomlValue) -> Result<Dependency, String> {
    match value {
        TomlValue::String(url) => Ok(Dependency {
            url: url.clone(),
            ..Default::default()
        }),
        TomlValue::Table(table) => {
            let url = get_string(table, "url")?
                .or(get_string(table, "git")?)
                .ok_or_else(|| "dependency is missing `url`".to_string())?;
            Ok(Dependency {
                url,
                rev: get_string(table, "rev")?.or(get_string(table, "branch")?),
                tag: get_string(table, "tag")?,
                vcs: get_string(table, "vcs")?,
            })
        }
        _ => Err("dependency must be a URL string or an inline table".into()),
    }
}

fn parse_external(value: &TomlValue) -> Result<ExternalDependency, String> {
    let table = value
        .as_table()
        .ok_or_else(|| "external dependency must be a table".to_string())?;
    let url = get_string(table, "url")?
        .or(get_string(table, "git")?)
        .ok_or_else(|| "external dependency is missing `url`".to_string())?;
    let external = ExternalDependency {
        url,
        rev: get_string(table, "rev")?.or(get_string(table, "branch")?),
        tag: get_string(table, "tag")?,
        vcs: get_string(table, "vcs")?,
        cc: get_string(table, "cc")?,
        cxx: get_string(table, "cxx")?,
        objc: get_string(table, "objc")?,
        objcxx: get_string(table, "objcxx")?,
        cflags: get_strings(table, "cflags")?,
        sources: get_strings(table, "sources")?,
        include: get_strings(table, "include")?,
        build: get_string(table, "build")?,
        ldflags: get_strings(table, "ldflags")?,
        lib: get_string(table, "lib")?,
    };
    if let Some(lib) = &external.lib {
        if lib.is_empty() || lib == "." || lib == ".." || lib.contains(['/', '\\', ':']) {
            return Err("external dependency `lib` must be a simple library name".into());
        }
    }
    Ok(external)
}

#[derive(Clone, Debug, Default)]
pub struct BuildInfo {
    pub cc: Option<String>,
    pub cxx: Option<String>,
    pub objc: Option<String>,
    pub objcxx: Option<String>,
    pub cflags: Vec<String>,
    pub ldflags: Vec<String>,
    pub native: Option<bool>,
    pub opt: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub opt: Option<u8>,
    pub cflags: Vec<String>,
    pub ldflags: Vec<String>,
    pub native: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dependency {
    pub url: String,
    pub rev: Option<String>,
    pub tag: Option<String>,
    pub vcs: Option<String>,
}

impl Dependency {
    pub fn revspec(&self) -> Option<&str> {
        self.rev.as_deref().or(self.tag.as_deref())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalDependency {
    pub url: String,
    pub rev: Option<String>,
    pub tag: Option<String>,
    pub vcs: Option<String>,
    pub cc: Option<String>,
    pub cxx: Option<String>,
    pub objc: Option<String>,
    pub objcxx: Option<String>,
    pub cflags: Vec<String>,
    pub sources: Vec<String>,
    pub include: Vec<String>,
    pub build: Option<String>,
    pub ldflags: Vec<String>,
    pub lib: Option<String>,
}

impl ExternalDependency {
    pub fn revspec(&self) -> Option<&str> {
        self.rev.as_deref().or(self.tag.as_deref())
    }

    pub fn link_name(&self, fallback: &str) -> String {
        self.lib.clone().unwrap_or_else(|| fallback.to_string())
    }
}

fn get_string(table: &TomlTable, key: &str) -> Result<Option<String>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(TomlValue::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("`{}` must be a string", key)),
    }
}

fn get_strings(table: &TomlTable, key: &str) -> Result<Vec<String>, String> {
    match table.get(key) {
        None => Ok(Vec::new()),
        Some(TomlValue::String(value)) => Ok(vec![value.clone()]),
        Some(TomlValue::Array(values)) => {
            let mut out = Vec::new();
            for value in values {
                let Some(text) = value.as_str() else {
                    return Err(format!("`{}` must be an array of strings", key));
                };
                out.push(text.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(format!("`{}` must be an array of strings", key)),
    }
}

fn get_bool(table: &TomlTable, key: &str) -> Result<Option<bool>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(TomlValue::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("`{}` must be a boolean", key)),
    }
}

fn get_int(table: &TomlTable, key: &str) -> Result<Option<i64>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(TomlValue::Integer(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("`{}` must be an integer", key)),
    }
}

pub fn validate_entry_path(entry: &str) -> Result<(), String> {
    if entry.trim().is_empty() {
        return Err("`entry` cannot be empty".into());
    }
    let path = Path::new(entry);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("`entry` must be a relative path inside the project".into());
    }
    Ok(())
}

pub fn validate_package_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("package name cannot be empty".into());
    }
    if name == "." || name == ".." {
        return Err("package name cannot be `.` or `..`".into());
    }
    for ch in name.chars() {
        if !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')) {
            return Err(format!(
                "invalid package name `{}`; use letters, digits, `-`, or `_`",
                name
            ));
        }
    }
    Ok(())
}

fn validate_output_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("[bin] output names cannot be empty".into());
    }
    if name == "." || name == ".." || name.contains(['/', '\\', ':']) {
        return Err(format!("invalid output name `{}`", name));
    }
    Ok(())
}

pub fn sanitize_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("dep");
    }
    let valid_start = out
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_');
    if !valid_start {
        out.insert(0, '_');
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct BuildSettings {
    pub cc: String,
    pub cxx: String,
    pub objc: String,
    pub objcxx: String,
    pub cflags: Vec<String>,
    pub ldflags: Vec<String>,
    pub opt: Option<u8>,
    pub native: bool,
}

pub fn resolve_build_settings(
    manifest: Option<&Manifest>,
    profile: &str,
    cc_override: Option<&str>,
    opt_override: Option<u8>,
    native_flag: bool,
    profile_explicit: bool,
) -> Result<BuildSettings, String> {
    if profile.is_empty()
        || !profile
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(format!("invalid build profile `{}`", profile));
    }
    if let Some(level) = opt_override {
        if level > 3 {
            return Err(format!(
                "optimization level `{}` must be between 0 and 3",
                level
            ));
        }
    }

    let env_cc = std::env::var("CC").ok();
    let mut settings = BuildSettings {
        cc: cc_override
            .map(str::to_string)
            .or_else(|| env_cc.clone())
            .unwrap_or_else(|| "cc".into()),
        ..Default::default()
    };

    let Some(manifest) = manifest else {
        if profile_explicit && profile != "dev" && profile != "release" {
            return Err(format!(
                "unknown build profile `{}`; only `dev` and `release` exist without ocelot.toml",
                profile
            ));
        }
        settings.cxx = "c++".into();
        settings.objc = settings.cc.clone();
        settings.objcxx = settings.cxx.clone();
        let opt = opt_override.unwrap_or(0);
        settings.opt = Some(opt);
        settings.cflags.push(format!("-O{}", opt));
        if profile == "dev" {
            settings.cflags.push("-g".into());
        }
        settings.native = native_flag;
        if settings.native {
            settings.cflags.push("-march=native".into());
        }
        return Ok(settings);
    };

    if profile_explicit
        && !manifest.profiles.contains_key(profile)
        && profile != "dev"
        && profile != "release"
    {
        return Err(format!("unknown build profile `{}`", profile));
    }

    let profile_cfg = manifest.profiles.get(profile);
    settings.cc = cc_override
        .map(str::to_string)
        .or_else(|| manifest.build.cc.clone())
        .or(env_cc)
        .unwrap_or_else(|| "cc".into());
    settings.cxx = manifest.build.cxx.clone().unwrap_or_else(|| "c++".into());
    settings.objc = manifest
        .build
        .objc
        .clone()
        .unwrap_or_else(|| settings.cc.clone());
    settings.objcxx = manifest
        .build
        .objcxx
        .clone()
        .unwrap_or_else(|| settings.cxx.clone());
    settings
        .cflags
        .extend(manifest.build.cflags.iter().cloned());
    if let Some(profile_cfg) = profile_cfg {
        settings.cflags.extend(profile_cfg.cflags.iter().cloned());
        settings.ldflags.extend(profile_cfg.ldflags.iter().cloned());
    }
    settings
        .ldflags
        .splice(0..0, manifest.build.ldflags.iter().cloned());

    let explicit_opt = opt_override
        .or(profile_cfg.and_then(|profile| profile.opt))
        .or(manifest.build.opt);
    if let Some(level) = explicit_opt {
        if level > 3 {
            return Err(format!(
                "optimization level `{}` must be between 0 and 3",
                level
            ));
        }
        settings.cflags.retain(|flag| !is_optimization_flag(flag));
        settings.cflags.push(format!("-O{}", level));
        settings.opt = Some(level);
    } else if !settings
        .cflags
        .iter()
        .any(|flag| is_optimization_flag(flag))
    {
        let level = 0;
        settings.cflags.push(format!("-O{}", level));
        settings.opt = Some(level);
    }

    if profile == "dev"
        && !settings
            .cflags
            .iter()
            .any(|flag| flag == "-g" || flag.starts_with("-g0"))
    {
        settings.cflags.push("-g".into());
    }

    settings.native = if native_flag {
        true
    } else {
        profile_cfg
            .and_then(|profile| profile.native)
            .or(manifest.build.native)
            .unwrap_or(false)
    };
    if settings.native {
        settings.cflags.retain(|flag| !flag.starts_with("-march="));
        settings.cflags.push("-march=native".into());
    }

    Ok(settings)
}

fn is_optimization_flag(flag: &str) -> bool {
    let Some(rest) = flag.strip_prefix("-O") else {
        return false;
    };
    rest.is_empty()
        || rest.chars().next().is_some_and(|ch| ch.is_ascii_digit())
        || matches!(rest, "fast" | "g" | "s" | "z")
}

fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let value = value.trim().trim_start_matches('v');
    let value = value.split(['-', '+']).next().unwrap_or(value);
    let mut parts = value.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn version_is_valid(value: &str) -> bool {
    parse_version(value).is_some()
}

#[derive(Clone, Debug, Default)]
pub struct Lockfile {
    pub version: u32,
    pub ocelot: Option<String>,
    pub dependencies: BTreeMap<String, LockDep>,
    pub external: BTreeMap<String, LockDep>,
}

#[derive(Clone, Debug, Default)]
pub struct LockDep {
    pub url: String,
    pub vcs: String,
    pub rev: Option<String>,
    pub tag: Option<String>,
    pub commit: String,
}

impl Lockfile {
    pub fn parse(text: &str) -> Result<Self, String> {
        let root = parse_toml(text).map_err(|error| error.to_string())?;
        let mut lock = Lockfile {
            version: get_int(&root, "version")?.unwrap_or(1) as u32,
            ocelot: get_string(&root, "ocelot")?,
            ..Default::default()
        };
        for (section, external) in [("dependencies", false), ("external", true)] {
            let Some(table) = root.get(section).and_then(TomlValue::as_table) else {
                continue;
            };
            for (name, value) in table {
                let Some(dep_table) = value.as_table() else {
                    return Err(format!("[{}] `{}` must be a table", section, name));
                };
                let dep = LockDep {
                    url: get_string(dep_table, "url")?
                        .ok_or_else(|| format!("[{}] `{}` is missing `url`", section, name))?,
                    vcs: get_string(dep_table, "vcs")?
                        .ok_or_else(|| format!("[{}] `{}` is missing `vcs`", section, name))?,
                    rev: get_string(dep_table, "rev")?,
                    tag: get_string(dep_table, "tag")?,
                    commit: get_string(dep_table, "commit")?
                        .ok_or_else(|| format!("[{}] `{}` is missing `commit`", section, name))?,
                };
                if external {
                    lock.external.insert(name.clone(), dep);
                } else {
                    lock.dependencies.insert(name.clone(), dep);
                }
            }
        }
        Ok(lock)
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str("# This file is generated by ocelot. Do not edit it manually.\n");
        out.push_str(&format!("version = {}\n", self.version.max(1)));
        if let Some(ocelot) = &self.ocelot {
            out.push_str(&format!("ocelot = {}\n", quote(ocelot)));
        }
        render_lock_section(&mut out, "dependencies", &self.dependencies);
        render_lock_section(&mut out, "external", &self.external);
        out
    }

    pub fn is_empty(&self) -> bool {
        self.dependencies.is_empty() && self.external.is_empty()
    }
}

fn render_lock_section(out: &mut String, section: &str, deps: &BTreeMap<String, LockDep>) {
    for (name, dep) in deps {
        out.push('\n');
        out.push_str(&format!("[{}.{}]\n", section, key(name)));
        out.push_str(&format!("url = {}\n", quote(&dep.url)));
        out.push_str(&format!("vcs = {}\n", quote(&dep.vcs)));
        if let Some(rev) = &dep.rev {
            out.push_str(&format!("rev = {}\n", quote(rev)));
        }
        if let Some(tag) = &dep.tag {
            out.push_str(&format!("tag = {}\n", quote(tag)));
        }
        out.push_str(&format!("commit = {}\n", quote(&dep.commit)));
    }
}

pub fn template(
    name: &str,
    version: &str,
    kind: PackageKind,
    authors: &[String],
    license: &str,
    ocelot: &str,
    ocelot_min: Option<&str>,
    entry: &str,
) -> String {
    let exe = with_windows_extension(name.to_string(), "windows");
    let authors = authors
        .iter()
        .map(|author| quote(author))
        .collect::<Vec<_>>()
        .join(", ");
    let ocelot_line = match ocelot_min {
        Some(minimum) => format!("ocelot-min = {}", quote(minimum)),
        None => format!("ocelot = {}", quote(ocelot)),
    };
    format!(
        r#"[package]
name = {name}
version = {version}
type = {kind}
authors = [{authors}]
license = {license}
{ocelot_line}
entry = {entry}

[bin]
default = {default}
windows = {windows}

[build]
# cc = "cc"
cflags = []
ldflags = []

[profile.dev]
opt = 0
cflags = []

[profile.release]
cflags = []

[dependencies]
# tiny-json = {{ url = "https://github.com/asdf/tiny-json.git", tag = "v1.0.0" }}

[external]
# some-c-library = {{ url = "https://github.com/acme/some-c-library.git", sources = ["src/*.c"] }}
"#,
        name = quote(name),
        version = quote(version),
        kind = quote(kind.as_str()),
        authors = authors,
        license = quote(license),
        ocelot_line = ocelot_line,
        entry = quote(entry),
        default = quote(name),
        windows = quote(&exe),
    )
}

pub fn quote(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn key(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    {
        value.to_string()
    } else {
        quote(value)
    }
}

pub fn find_line_col(text: &str, needle: &str) -> (u32, u32) {
    for (index, line) in text.lines().enumerate() {
        if let Some(column) = line.find(needle) {
            return (index as u32 + 1, column as u32 + 1);
        }
    }
    (1, 1)
}

#[derive(Clone, Debug)]
pub struct ManifestFinding {
    pub code: &'static str,
    pub message: String,
    pub line: u32,
    pub column: u32,
}

impl ManifestFinding {
    fn new(text: &str, needle: &str, code: &'static str, message: impl Into<String>) -> Self {
        let (line, column) = find_line_col(text, needle);
        Self {
            code,
            message: message.into(),
            line,
            column,
        }
    }
}

pub fn lint_manifest(text: &str) -> Vec<ManifestFinding> {
    let mut findings = Vec::new();
    let manifest = match Manifest::parse(text) {
        Ok(manifest) => manifest,
        Err(error) => {
            let (line, column) = error
                .split_once(':')
                .and_then(|(line, _)| line.parse::<u32>().ok())
                .map(|line| (line, 1))
                .unwrap_or((1, 1));
            findings.push(ManifestFinding {
                code: "L010",
                message: error,
                line,
                column,
            });
            return findings;
        }
    };

    if manifest.package.name.is_empty() {
        findings.push(ManifestFinding::new(
            text,
            "[package]",
            "L011",
            "[package] `name` is required",
        ));
    }
    if manifest.package.version.is_empty() {
        findings.push(ManifestFinding::new(
            text,
            "[package]",
            "L012",
            "[package] `version` is required",
        ));
    } else if !version_is_valid(&manifest.package.version) {
        findings.push(ManifestFinding::new(
            text,
            "version",
            "L013",
            format!(
                "[package] `version` must look like `major.minor.patch`, found `{}`",
                manifest.package.version
            ),
        ));
    }
    if manifest.package.license.is_empty() {
        findings.push(ManifestFinding::new(
            text,
            "[package]",
            "L014",
            "[package] `license` is required and must be a valid SPDX identifier",
        ));
    } else {
        match check_spdx(&manifest.package.license) {
            SpdxCheck::Valid => {}
            SpdxCheck::Unknown(identifier) => findings.push(ManifestFinding::new(
                text,
                "license",
                "L015",
                format!("`{}` is not a known SPDX license identifier", identifier),
            )),
            SpdxCheck::Invalid(message) => findings.push(ManifestFinding::new(
                text,
                "license",
                "L016",
                format!("invalid SPDX license expression: {}", message),
            )),
        }
    }
    if manifest.package.ocelot.is_none() && manifest.package.ocelot_min.is_none() {
        findings.push(ManifestFinding::new(
            text,
            "[package]",
            "L017",
            "[package] must pin an exact ocelot version with `ocelot = \"x.y.z\"`",
        ));
    }
    if manifest.package.ocelot.is_some() && manifest.package.ocelot_min.is_some() {
        findings.push(ManifestFinding::new(
            text,
            "ocelot-min",
            "L018",
            "`ocelot` and `ocelot-min` cannot both be set",
        ));
    }
    if manifest.package.ocelot_min.is_some() {
        let (line, column) = find_line_col(text, "ocelot-min");
        findings.push(ManifestFinding {
            code: "L019",
            message: "a minimum ocelot version is discouraged; pin an exact version instead".into(),
            line,
            column,
        });
    }
    if let Err(message) = manifest.check_ocelot_version() {
        findings.push(ManifestFinding::new(text, "ocelot", "L030", message));
    }

    for (name, dependency) in &manifest.dependencies {
        if dependency.rev.is_some() && dependency.tag.is_some() {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L020",
                format!("dependency `{}` cannot set both `rev` and `tag`", name),
            ));
        }
        if dependency.url.is_empty() {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L021",
                format!("dependency `{}` is missing a URL", name),
            ));
        }
        if let Some(vcs) = &dependency.vcs {
            if !matches!(
                vcs.as_str(),
                "git" | "hg" | "mercurial" | "svn" | "subversion" | "veins" | "vn"
            ) {
                findings.push(ManifestFinding::new(
                    text,
                    name,
                    "L022",
                    format!("dependency `{}` has unknown VCS `{}`", name, vcs),
                ));
            }
        }
    }

    for (name, dependency) in &manifest.external {
        if dependency.rev.is_some() && dependency.tag.is_some() {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L023",
                format!(
                    "external dependency `{}` cannot set both `rev` and `tag`",
                    name
                ),
            ));
        }
        if dependency.sources.is_empty() && dependency.build.is_none() {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L024",
                format!(
                    "external dependency `{}` needs `sources` or a `build` command",
                    name
                ),
            ));
        }
        if dependency.build.is_some() && !dependency.sources.is_empty() {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L025",
                format!(
                    "external dependency `{}` sets both `build` and `sources`; `build` takes precedence",
                    name
                ),
            ));
        }
        if dependency.build.is_some() && dependency.ldflags.is_empty() {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L029",
                format!(
                    "external dependency `{}` has a `build` command but no `ldflags`; add `-L` and `-l` flags to link its output",
                    name
                ),
            ));
        }
    }

    if let Some(opt) = manifest.build.opt {
        if opt > 3 {
            findings.push(ManifestFinding::new(
                text,
                "[build]",
                "L026",
                format!("[build] has invalid `opt` level {}", opt),
            ));
        }
    }
    for (name, profile) in &manifest.profiles {
        if let Some(opt) = profile.opt {
            if opt > 3 {
                findings.push(ManifestFinding::new(
                    text,
                    name,
                    "L026",
                    format!("profile `{}` has invalid `opt` level {}", name, opt),
                ));
            }
        }
    }

    if manifest.dependencies.contains_key("ext") {
        findings.push(ManifestFinding::new(
            text,
            "ext",
            "L031",
            "the native dependency name `ext` is reserved for `lib/ext`",
        ));
    }
    for name in manifest.dependencies.keys() {
        if manifest.external.contains_key(name) {
            findings.push(ManifestFinding::new(
                text,
                name,
                "L027",
                format!(
                    "`{}` is listed as both a native and an external dependency",
                    name
                ),
            ));
        }
    }
    let mut module_names: BTreeMap<String, String> = BTreeMap::new();
    for name in manifest.dependencies.keys().chain(manifest.external.keys()) {
        let module = sanitize_name(name);
        if let Some(previous) = module_names.insert(module.clone(), name.clone()) {
            if previous != *name {
                findings.push(ManifestFinding::new(
                    text,
                    name,
                    "L028",
                    format!(
                        "dependency names `{}` and `{}` both map to the module name `{}`",
                        previous, name, module
                    ),
                ));
            }
        }
    }

    findings.sort_by_key(|finding| (finding.line, finding.column));
    findings
}

pub enum SpdxCheck {
    Valid,
    Unknown(String),
    Invalid(String),
}

pub fn check_spdx(expression: &str) -> SpdxCheck {
    let tokens = match tokenize_spdx(expression) {
        Ok(tokens) => tokens,
        Err(message) => return SpdxCheck::Invalid(message),
    };
    let mut cursor = 0;
    let mut unknown = None;
    let result = parse_spdx_or(&tokens, &mut cursor, &mut unknown);
    if let Err(message) = result {
        return SpdxCheck::Invalid(message);
    }
    if cursor != tokens.len() {
        return SpdxCheck::Invalid(format!("unexpected token `{}`", tokens[cursor]));
    }
    match unknown {
        Some(identifier) => SpdxCheck::Unknown(identifier),
        None => SpdxCheck::Valid,
    }
}

fn tokenize_spdx(expression: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in expression.chars() {
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else if ch == '(' || ch == ')' {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            tokens.push(ch.to_string());
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '+' | '-') {
            current.push(ch);
        } else {
            return Err(format!("unexpected character `{}`", ch));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return Err("expression is empty".into());
    }
    Ok(tokens)
}

fn parse_spdx_or(
    tokens: &[String],
    cursor: &mut usize,
    unknown: &mut Option<String>,
) -> Result<(), String> {
    parse_spdx_and(tokens, cursor, unknown)?;
    while tokens.get(*cursor).map(String::as_str) == Some("OR") {
        *cursor += 1;
        parse_spdx_and(tokens, cursor, unknown)?;
    }
    Ok(())
}

fn parse_spdx_and(
    tokens: &[String],
    cursor: &mut usize,
    unknown: &mut Option<String>,
) -> Result<(), String> {
    parse_spdx_factor(tokens, cursor, unknown)?;
    while tokens.get(*cursor).map(String::as_str) == Some("AND") {
        *cursor += 1;
        parse_spdx_factor(tokens, cursor, unknown)?;
    }
    Ok(())
}

fn parse_spdx_factor(
    tokens: &[String],
    cursor: &mut usize,
    unknown: &mut Option<String>,
) -> Result<(), String> {
    let Some(token) = tokens.get(*cursor) else {
        return Err("unexpected end of expression".into());
    };
    if token == "(" {
        *cursor += 1;
        parse_spdx_or(tokens, cursor, unknown)?;
        if tokens.get(*cursor).map(String::as_str) != Some(")") {
            return Err("missing `)`".into());
        }
        *cursor += 1;
        return Ok(());
    }
    if token == ")" {
        return Err("unexpected `)`".into());
    }
    if !is_license_token(token) {
        return Err(format!("invalid license identifier `{}`", token));
    }
    if !is_known_license(token) && !token.starts_with("LicenseRef-") {
        *unknown = Some(token.clone());
    }
    *cursor += 1;
    if tokens.get(*cursor).map(String::as_str) == Some("WITH") {
        *cursor += 1;
        let Some(exception) = tokens.get(*cursor) else {
            return Err("expected a license exception after `WITH`".into());
        };
        if !is_license_token(exception) {
            return Err(format!("invalid license exception `{}`", exception));
        }
        if !is_known_exception(exception) && !exception.starts_with("LicenseRef-") {
            *unknown = Some(exception.clone());
        }
        *cursor += 1;
    }
    Ok(())
}

fn is_license_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '+' | '-'))
}

fn is_known_license(token: &str) -> bool {
    matches!(
        token,
        "0BSD"
            | "AFL-3.0"
            | "AGPL-1.0-only"
            | "AGPL-1.0-or-later"
            | "AGPL-3.0-only"
            | "AGPL-3.0-or-later"
            | "Apache-1.1"
            | "Apache-2.0"
            | "Artistic-2.0"
            | "BSD-2-Clause"
            | "BSD-3-Clause"
            | "BSD-4-Clause"
            | "BSL-1.0"
            | "CC-BY-3.0"
            | "CC-BY-4.0"
            | "CC-BY-SA-3.0"
            | "CC-BY-SA-4.0"
            | "CC0-1.0"
            | "CDDL-1.0"
            | "CDDL-1.1"
            | "EPL-1.0"
            | "EPL-2.0"
            | "EUPL-1.1"
            | "EUPL-1.2"
            | "GPL-1.0-only"
            | "GPL-1.0-or-later"
            | "GPL-2.0-only"
            | "GPL-2.0-or-later"
            | "GPL-3.0-only"
            | "GPL-3.0-or-later"
            | "ISC"
            | "LGPL-2.0-only"
            | "LGPL-2.0-or-later"
            | "LGPL-2.1-only"
            | "LGPL-2.1-or-later"
            | "LGPL-3.0-only"
            | "LGPL-3.0-or-later"
            | "MIT"
            | "MPL-1.1"
            | "MPL-2.0"
            | "MS-PL"
            | "MS-RL"
            | "NCSA"
            | "NOASSERTION"
            | "OFL-1.1"
            | "PostgreSQL"
            | "Python-2.0"
            | "Ruby"
            | "Unlicense"
            | "WTFPL"
            | "X11"
            | "Zlib"
    )
}

fn is_known_exception(token: &str) -> bool {
    matches!(
        token,
        "Autoconf-exception-3.0"
            | "Bison-exception-2.2"
            | "Classpath-exception-2.0"
            | "GCC-exception-3.1"
            | "LLVM-exception"
            | "OpenJDK-assembly-exception-1.0"
            | "Universal-FOSS-exception-1.0"
    )
}

pub fn insert_dependency(text: &str, name: &str, dep: &Dependency) -> Result<String, String> {
    let mut fields = vec![format!("url = {}", quote(&dep.url))];
    if let Some(rev) = &dep.rev {
        fields.push(format!("rev = {}", quote(rev)));
    }
    if let Some(tag) = &dep.tag {
        fields.push(format!("tag = {}", quote(tag)));
    }
    if let Some(vcs) = &dep.vcs {
        fields.push(format!("vcs = {}", quote(vcs)));
    }
    let line = format!("{} = {{ {} }}", key(name), fields.join(", "));
    insert_into_section(text, "dependencies", &line)
}

pub fn remove_dependency(text: &str, name: &str) -> Result<String, String> {
    remove_key_from_section(text, "dependencies", name)
        .or_else(|| remove_section(text, &format!("dependencies.{}", key(name))))
        .ok_or_else(|| format!("dependency `{}` is not listed in ocelot.toml", name))
}

pub fn insert_external(text: &str, name: &str, dep: &ExternalDependency) -> Result<String, String> {
    if find_section(text, &format!("external.{}", key(name))).is_some() {
        return Err(format!("external dependency `{}` already exists", name));
    }
    let mut section = String::new();
    section.push_str(&format!("[external.{}]\n", key(name)));
    section.push_str(&format!("url = {}\n", quote(&dep.url)));
    if let Some(rev) = &dep.rev {
        section.push_str(&format!("rev = {}\n", quote(rev)));
    }
    if let Some(tag) = &dep.tag {
        section.push_str(&format!("tag = {}\n", quote(tag)));
    }
    if let Some(vcs) = &dep.vcs {
        section.push_str(&format!("vcs = {}\n", quote(vcs)));
    }
    if let Some(cc) = &dep.cc {
        section.push_str(&format!("cc = {}\n", quote(cc)));
    }
    if !dep.cflags.is_empty() {
        section.push_str(&format!("cflags = {}\n", array(&dep.cflags)));
    }
    if !dep.sources.is_empty() {
        section.push_str(&format!("sources = {}\n", array(&dep.sources)));
    }
    if !dep.include.is_empty() {
        section.push_str(&format!("include = {}\n", array(&dep.include)));
    }
    if let Some(build) = &dep.build {
        section.push_str(&format!("build = {}\n", quote(build)));
    }
    if !dep.ldflags.is_empty() {
        section.push_str(&format!("ldflags = {}\n", array(&dep.ldflags)));
    }
    if let Some(lib) = &dep.lib {
        section.push_str(&format!("lib = {}\n", quote(lib)));
    }
    append_section(text, &section)
}

pub fn remove_external(text: &str, name: &str) -> Result<String, String> {
    remove_section(text, &format!("external.{}", key(name)))
        .or_else(|| remove_section(text, &format!("external-dependencies.{}", key(name))))
        .or_else(|| remove_key_from_section(text, "external", name))
        .or_else(|| remove_key_from_section(text, "external-dependencies", name))
        .ok_or_else(|| {
            format!(
                "external dependency `{}` is not listed in ocelot.toml",
                name
            )
        })
}

fn array(values: &[String]) -> String {
    let items = values
        .iter()
        .map(|value| quote(value))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{}]", items)
}

fn append_section(text: &str, section: &str) -> Result<String, String> {
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.trim().is_empty() {
        out.push('\n');
    }
    out.push_str(section.trim_end());
    out.push('\n');
    Ok(out)
}

fn insert_into_section(text: &str, section: &str, line: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let Some((header, end)) = find_section_bounds(&lines, section) else {
        return append_section(text, &format!("[{}]\n{}", section, line));
    };
    let mut insert_at = end;
    while insert_at > header + 1 && lines[insert_at - 1].trim().is_empty() {
        insert_at -= 1;
    }
    let mut out = String::new();
    for (index, current) in lines.iter().enumerate() {
        if index == insert_at {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(current);
        out.push('\n');
    }
    if insert_at >= lines.len() {
        out.push_str(line);
        out.push('\n');
    }
    Ok(out)
}

fn remove_key_from_section(text: &str, section: &str, key_name: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let (header, end) = find_section_bounds(&lines, section)?;
    let mut start = None;
    for index in header + 1..end {
        let trimmed = lines[index].trim_start();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if key_matches(trimmed, key_name) {
            start = Some(index);
            break;
        }
    }
    let start = start?;
    let mut stop = start + 1;
    while stop < end && !value_is_balanced(lines[start..stop].join("\n").as_str()) {
        stop += 1;
    }
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index >= start && index < stop {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

fn remove_section(text: &str, header: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let (start, end) = find_section_bounds(&lines, header)?;
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index >= start && index < end {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    Some(out)
}

fn find_section(text: &str, header: &str) -> Option<usize> {
    let lines: Vec<&str> = text.lines().collect();
    find_section_bounds(&lines, header).map(|(start, _)| start)
}

fn find_section_bounds(lines: &[&str], header: &str) -> Option<(usize, usize)> {
    let mut start = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('[') else {
            continue;
        };
        let Some(end) = rest.find(']') else {
            continue;
        };
        if start.is_some() {
            return Some((start.unwrap(), index));
        }
        if section_name(rest[..end].trim()) == header {
            start = Some(index);
        }
    }
    start.map(|start| (start, lines.len()))
}

fn section_name(name: &str) -> String {
    name.split('.')
        .map(|part| part.trim().trim_matches('"'))
        .collect::<Vec<_>>()
        .join(".")
}

fn key_matches(line: &str, key_name: &str) -> bool {
    let Some((left, _)) = line.split_once('=') else {
        return false;
    };
    let left = left.trim();
    left == key_name || left == quote(key_name) || left == key(key_name)
}

fn value_is_balanced(text: &str) -> bool {
    let mut braces = 0i32;
    let mut brackets = 0i32;
    let mut quotes = false;
    let mut escaped = false;
    for ch in text.chars() {
        if quotes {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quotes = false;
            }
            continue;
        }
        match ch {
            '"' => quotes = true,
            '{' => braces += 1,
            '}' => braces -= 1,
            '[' => brackets += 1,
            ']' => brackets -= 1,
            _ => {}
        }
    }
    braces <= 0 && brackets <= 0 && !quotes
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[package]
name = "fuck"
version = "0.1.0"
type = "binary"
authors = ["Navid Momtahen <navid@example.com>"]
license = "GPL-3.0-only"
ocelot = "0.1.0"
entry = "src/main.oc"

[bin]
default = "fuck"
windows = "fuck.exe"

[build]
cc = "clang"
cflags = ["-Wall"]

[profile.release]
opt = 3
cflags = ["-fomit-frame-pointer"]
native = true

[dependencies]
tiny-json = { url = "https://github.com/asdf/tiny-json.git", tag = "v0.0.2" }
prettymarkdown = { url = "veins://veinsforge.top/asdf/prettymarkdown", rev = "main" }

[external.some-c-library]
url = "https://github.com/acme/some-c-library.git"
rev = "abc"
cc = "gcc"
cflags = ["-O2", "-fPIC"]
sources = ["src/*.c"]
include = ["include"]
ldflags = ["-Lbuild", "-lsome"]

[computed.attribs]
jj_hash = "jj log --no-graph -r @ -T 'commit_id ++ \"\\n\"'"
"#;

    #[test]
    fn parses_manifest() {
        let manifest = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(manifest.package.name, "fuck");
        assert_eq!(manifest.package.kind, PackageKind::Binary);
        assert_eq!(manifest.bin.name_for_os("windows"), "fuck.exe");
        assert_eq!(manifest.bin.name_for_os("linux"), "fuck");
        assert_eq!(manifest.dependencies.len(), 2);
        assert_eq!(
            manifest.dependencies["tiny-json"].tag.as_deref(),
            Some("v0.0.2")
        );
        assert_eq!(manifest.external["some-c-library"].sources, vec!["src/*.c"]);
        assert_eq!(manifest.external["some-c-library"].revspec(), Some("abc"));
        assert_eq!(
            manifest.computed["jj_hash"],
            r#"jj log --no-graph -r @ -T 'commit_id ++ "\n"'"#
        );
    }

    #[test]
    fn resolves_build_flags() {
        let manifest = Manifest::parse(SAMPLE).unwrap();
        let settings =
            resolve_build_settings(Some(&manifest), "release", None, Some(2), true, true).unwrap();
        assert_eq!(settings.cc, "clang");
        assert!(settings.cflags.contains(&"-O2".into()));
        assert!(!settings.cflags.contains(&"-O3".into()));
        assert!(settings.cflags.contains(&"-march=native".into()));
    }

    #[test]
    fn defaults_to_unoptimized_release_builds() {
        let settings = resolve_build_settings(None, "release", None, None, false, false).unwrap();
        assert_eq!(settings.opt, Some(0));
        assert!(settings.cflags.contains(&"-O0".into()));

        let manifest = Manifest::parse("[package]\nname = \"app\"\n").unwrap();
        let settings =
            resolve_build_settings(Some(&manifest), "release", None, None, false, false).unwrap();
        assert_eq!(settings.opt, Some(0));
        assert!(settings.cflags.contains(&"-O0".into()));
    }

    #[test]
    fn explicit_optimization_level_is_used() {
        let settings =
            resolve_build_settings(None, "release", None, Some(2), false, false).unwrap();
        assert_eq!(settings.opt, Some(2));
        assert!(settings.cflags.contains(&"-O2".into()));
    }

    #[test]
    fn sanitizes_module_names() {
        assert_eq!(sanitize_name("tiny-json"), "tiny_json");
        assert_eq!(sanitize_name("2fa"), "_2fa");
        assert_eq!(sanitize_name("foo"), "foo");
    }

    #[test]
    fn optimization_flags_do_not_match_objc() {
        assert!(is_optimization_flag("-O2"));
        assert!(is_optimization_flag("-Ofast"));
        assert!(!is_optimization_flag("-ObjC"));
    }

    #[test]
    fn executable_name_falls_back_to_the_package() {
        let manifest = Manifest::parse("[package]\nname = \"fuck\"\n").unwrap();
        let target = Target {
            os: "windows".into(),
            arch: "x86_64".into(),
        };
        assert_eq!(manifest.executable_name(&target), "fuck.exe");
        let target = Target {
            os: "linux".into(),
            arch: "x86_64".into(),
        };
        assert_eq!(manifest.executable_name(&target), "fuck");
    }

    #[test]
    fn lint_rejects_bad_spdx() {
        let bad = SAMPLE.replace("GPL-3.0-only", "not a license");
        let findings = lint_manifest(&bad);
        assert!(findings.iter().any(|finding| finding.code == "L016"));
    }

    #[test]
    fn rounds_trip_lockfile() {
        let mut lock = Lockfile {
            version: 1,
            ocelot: Some("0.1.0".into()),
            ..Default::default()
        };
        lock.dependencies.insert(
            "tiny-json".into(),
            LockDep {
                url: "https://github.com/asdf/tiny-json.git".into(),
                vcs: "git".into(),
                tag: Some("v0.0.2".into()),
                commit: "deadbeef".into(),
                ..Default::default()
            },
        );
        let text = lock.render();
        let parsed = Lockfile::parse(&text).unwrap();
        assert_eq!(parsed.dependencies["tiny-json"].commit, "deadbeef");
        assert_eq!(
            parsed.dependencies["tiny-json"].tag.as_deref(),
            Some("v0.0.2")
        );
    }

    #[test]
    fn edits_dependency_section() {
        let text = "[dependencies]\n";
        let dep = Dependency {
            url: "https://github.com/asdf/tiny-json.git".into(),
            tag: Some("v1".into()),
            ..Default::default()
        };
        let text = insert_dependency(text, "tiny-json", &dep).unwrap();
        assert!(text.contains("tiny-json = { url ="));
        let text = remove_dependency(&text, "tiny-json").unwrap();
        assert!(!text.contains("tiny-json"));
    }
}
