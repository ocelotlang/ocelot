use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::diag::{Diagnostic, Diagnostics};
use crate::lex::lex;
use crate::parse::parse;
use crate::sem::types::{ConstValue, Target};
use crate::source::{SourceMap, Span};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Function,
    Type,
    Enum,
    Trait,
    Constant,
    Extern,
}

impl ItemKind {
    fn keyword(self) -> &'static str {
        match self {
            ItemKind::Function => "fn",
            ItemKind::Type => "type",
            ItemKind::Enum => "enum",
            ItemKind::Trait => "trait",
            ItemKind::Constant => "const",
            ItemKind::Extern => "extern fn",
        }
    }

    fn export_help(self, name: &str) -> String {
        if self == ItemKind::Constant {
            "constants stay private to their module".into()
        } else {
            format!(
                "add `export` before `{} {}` to make it public",
                self.keyword(),
                name
            )
        }
    }
}

struct ImportInfo {
    exported: HashMap<String, String>,
    all: HashMap<String, ItemKind>,
    failed: bool,
}

type ImportMap = HashMap<String, ImportInfo>;

#[derive(Clone, Debug)]
pub struct DepRoot {
    pub name: String,
    pub root: PathBuf,
    pub entry: Option<PathBuf>,
}

pub fn load(
    entry: &Path,
    sources: &mut SourceMap,
    diags: &mut Diagnostics,
    target: Target,
    deps: &[DepRoot],
) -> Option<Module> {
    load_with_overlay(entry, sources, diags, target, deps, &HashMap::new())
}

pub fn load_with_overlay(
    entry: &Path,
    sources: &mut SourceMap,
    diags: &mut Diagnostics,
    target: Target,
    deps: &[DepRoot],
    overlay: &HashMap<PathBuf, String>,
) -> Option<Module> {
    let mut loader = Loader {
        sources,
        diags,
        target,
        std_root: discover_std_root(),
        modules: HashMap::new(),
        aliases: HashMap::new(),
        loading: Vec::new(),
        deps,
        overlay,
    };
    loader.load_entry(entry)
}

#[derive(Clone)]
struct ModuleItems {
    items: Vec<Item>,
    exported: HashMap<String, String>,
    all: HashMap<String, ItemKind>,
    deps: Vec<PathBuf>,
}

struct Loader<'a> {
    sources: &'a mut SourceMap,
    diags: &'a mut Diagnostics,
    target: Target,
    std_root: Option<PathBuf>,
    modules: HashMap<PathBuf, ModuleItems>,
    aliases: HashMap<String, PathBuf>,
    loading: Vec<PathBuf>,
    deps: &'a [DepRoot],
    overlay: &'a HashMap<PathBuf, String>,
}

impl Loader<'_> {
    fn load_entry(&mut self, path: &Path) -> Option<Module> {
        let mut ast = match self.parse_file(path) {
            Some(ast) => ast,
            None => {
                let mut diag = Diagnostic::error(
                    "E0401",
                    format!("cannot read {}", path.display()),
                    Span::default(),
                );
                diag.primary = None;
                self.diags.items.push(diag);
                return None;
            }
        };
        let (imports, deps) = self.resolve_uses(&ast, &parent_dir(path));
        let mut renamer = Renamer::new(self.diags, HashMap::new(), imports);
        for item in &mut ast.items {
            renamer.item(item);
        }
        for stmt in &mut ast.stmts {
            renamer.stmt(stmt);
        }
        ast.items.retain(|item| !matches!(item, Item::Use(_)));

        let mut merged = ast.items;
        for dep in deps {
            if let Some(module) = self.modules.get(&dep) {
                merged.extend(module.items.iter().cloned());
            }
        }
        Some(Module {
            items: merged,
            stmts: ast.stmts,
        })
    }

    fn resolve_uses(&mut self, ast: &Module, dir: &Path) -> (ImportMap, Vec<PathBuf>) {
        let mut imports = HashMap::new();
        let mut deps: Vec<PathBuf> = Vec::new();
        let mut seen = HashSet::new();
        for item in &ast.items {
            let Item::Use(use_item) = item else {
                continue;
            };
            let Some(alias) = use_item.path.last().cloned() else {
                continue;
            };
            if !seen.insert(alias.clone()) {
                self.diags.items.push(Diagnostic::error(
                    "E0403",
                    format!("module `{}` is imported more than once", alias),
                    use_item.span,
                ));
                continue;
            }
            let target = match self.use_target(dir, use_item) {
                Some(target) => target,
                None => {
                    imports.insert(
                        alias,
                        ImportInfo {
                            exported: HashMap::new(),
                            all: HashMap::new(),
                            failed: true,
                        },
                    );
                    continue;
                }
            };
            let Some(module) = self.load_module(&target, &alias, use_item.span) else {
                imports.insert(
                    alias,
                    ImportInfo {
                        exported: HashMap::new(),
                        all: HashMap::new(),
                        failed: true,
                    },
                );
                continue;
            };
            for dep in &module.deps {
                if !deps.contains(dep) {
                    deps.push(dep.clone());
                }
            }
            imports.insert(
                alias,
                ImportInfo {
                    exported: module.exported,
                    all: module.all,
                    failed: false,
                },
            );
        }
        (imports, deps)
    }

    fn use_target(&mut self, dir: &Path, use_item: &UseItem) -> Option<PathBuf> {
        if use_item.path.first().map(String::as_str) != Some("std") {
            let relative = resolve_module_path(dir, &use_item.path);
            if relative.exists() {
                return Some(relative);
            }
            if let Some(first) = use_item.path.first() {
                if let Some(dep) = self.deps.iter().find(|dep| dep.name == *first) {
                    if use_item.path.len() == 1 {
                        if let Some(entry) = &dep.entry {
                            return Some(entry.clone());
                        }
                        return Some(module_path(dep.root.clone()));
                    }
                    let mut path = dep.root.clone();
                    for part in &use_item.path[1..] {
                        path.push(part);
                    }
                    return Some(module_path(path));
                }
            }
            return Some(relative);
        }
        if use_item.path.len() < 2 {
            self.diags.items.push(
                Diagnostic::error(
                    "E0406",
                    "`std` is reserved and must name a standard library module",
                    use_item.span,
                )
                .help("write `use std/stdio`, `use std/json`, and so on"),
            );
            return None;
        }
        let Some(root) = &self.std_root else {
            self.diags.items.push(
                Diagnostic::error(
                    "E0407",
                    "cannot find the standard library",
                    use_item.span,
                )
                .note("the compiler expects an `ocelib` directory beside its executable")
                .help("set `OCELIB` to the standard library directory if it is installed elsewhere"),
            );
            return None;
        };
        let mut path = root.clone();
        for part in &use_item.path[1..] {
            path.push(part);
        }
        Some(module_path(path))
    }

    fn load_module(&mut self, path: &Path, alias: &str, use_span: Span) -> Option<ModuleItems> {
        let key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(module) = self.modules.get(&key) {
            return Some(module.clone());
        }
        if let Some(existing) = self.aliases.get(alias) {
            if existing != &key {
                self.diags.items.push(Diagnostic::error(
                    "E0405",
                    format!(
                        "module name `{}` refers to both {} and {}",
                        alias,
                        existing.display(),
                        path.display()
                    ),
                    use_span,
                ));
                return None;
            }
        }
        if self.loading.contains(&key) {
            self.diags.items.push(Diagnostic::error(
                "E0404",
                format!("module `{}` imports itself", alias),
                use_span,
            ));
            return None;
        }
        let mut ast = match self.parse_file(path) {
            Some(ast) => ast,
            None => {
                self.diags.items.push(
                    Diagnostic::error(
                        "E0401",
                        format!("cannot load module `{}` from {}", alias, path.display()),
                        use_span,
                    )
                    .note("module paths are resolved relative to the importing file")
                    .help("check the path and the file name"),
                );
                return None;
            }
        };
        self.loading.push(key.clone());
        self.aliases.insert(alias.to_string(), key.clone());
        let (imports, mut deps) = self.resolve_uses(&ast, &parent_dir(path));

        let mut renames = HashMap::new();
        let mut exported = HashMap::new();
        let mut all = HashMap::new();
        for item in &ast.items {
            if let Some((name, kind, is_exported)) = top_level_name(item) {
                let qualified = format!("{}.{}", alias, name);
                renames.insert(name.to_string(), qualified.clone());
                all.insert(name.to_string(), kind);
                if is_exported {
                    exported.insert(name.to_string(), qualified);
                }
            }
        }

        let mut renamer = Renamer::new(self.diags, renames, imports);
        for item in &mut ast.items {
            renamer.item(item);
        }
        self.loading.pop();

        deps.push(key.clone());
        let items: Vec<Item> = ast
            .items
            .into_iter()
            .filter(|item| !matches!(item, Item::Use(_)))
            .collect();
        let module = ModuleItems {
            items,
            exported,
            all,
            deps,
        };
        self.modules.insert(key, module.clone());
        Some(module)
    }

    fn parse_file(&mut self, path: &Path) -> Option<Module> {
        let text = self.overlay_text(path)?;
        let fid = self.sources.add(path, text.clone());
        let tokens = lex(fid, &text, self.diags);
        let module = parse(tokens, self.diags);
        Some(self.expand_module(module))
    }

    fn overlay_text(&self, path: &Path) -> Option<String> {
        if let Some(text) = self.overlay.get(path) {
            return Some(text.clone());
        }
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(text) = self.overlay.get(&canonical) {
            return Some(text.clone());
        }
        fs::read_to_string(path).ok()
    }

    fn expand_module(&mut self, module: Module) -> Module {
        let mut out = Module {
            items: Vec::new(),
            stmts: module.stmts,
        };
        self.expand_items(module.items, &mut out);
        out
    }

    fn expand_items(&mut self, items: Vec<Item>, out: &mut Module) {
        for item in items {
            match item {
                Item::TopIf(top) => {
                    let mut chosen = None;
                    let mut selected = false;
                    for (cond, block) in top.branches {
                        match eval_top_bool(&cond, &self.target) {
                            Some(true) => {
                                chosen = Some(block);
                                selected = true;
                                break;
                            }
                            Some(false) => {}
                            None => {
                                self.diags.items.push(Diagnostic::error(
                                    "E0900",
                                    "top-level `static if` condition is not a compile-time constant",
                                    cond.span,
                                ));
                                selected = true;
                                break;
                            }
                        }
                    }
                    if !selected {
                        chosen = top.else_body;
                    }
                    if let Some(block) = chosen {
                        self.expand_items(block.items, out);
                        out.stmts.extend(block.stmts);
                    }
                }
                other => out.items.push(other),
            }
        }
    }
}

fn eval_top_bool(expr: &Expr, target: &Target) -> Option<bool> {
    match &expr.kind {
        ExprKind::Bool(v) => Some(*v),
        ExprKind::Unary(UnOp::Not, value) => Some(!eval_top_bool(value, target)?),
        ExprKind::Binary(BinOp::And, lhs, rhs) => {
            Some(eval_top_bool(lhs, target)? && eval_top_bool(rhs, target)?)
        }
        ExprKind::Binary(BinOp::Or, lhs, rhs) => {
            Some(eval_top_bool(lhs, target)? || eval_top_bool(rhs, target)?)
        }
        ExprKind::Binary(op, lhs, rhs) => {
            let a = eval_top_value(lhs, target)?;
            let b = eval_top_value(rhs, target)?;
            match op {
                BinOp::Eq => Some(a == b),
                BinOp::Ne => Some(a != b),
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => match (a, b) {
                    (ConstValue::Int(a), ConstValue::Int(b)) => Some(match op {
                        BinOp::Lt => a < b,
                        BinOp::Le => a <= b,
                        BinOp::Gt => a > b,
                        _ => a >= b,
                    }),
                    (ConstValue::Str(a), ConstValue::Str(b)) => Some(match op {
                        BinOp::Lt => a < b,
                        BinOp::Le => a <= b,
                        BinOp::Gt => a > b,
                        _ => a >= b,
                    }),
                    _ => None,
                },
                _ => None,
            }
        }
        _ => None,
    }
}

fn eval_top_value(expr: &Expr, target: &Target) -> Option<ConstValue> {
    match &expr.kind {
        ExprKind::Bool(v) => Some(ConstValue::Bool(*v)),
        ExprKind::Int(v) => Some(ConstValue::Int(*v)),
        ExprKind::Str(v) => Some(ConstValue::Str(v.clone())),
        ExprKind::Rune(v) => Some(ConstValue::Rune(*v)),
        ExprKind::Var(name) if name == "os" => Some(ConstValue::Str(target.os.clone())),
        ExprKind::Var(name) if name == "arch" => Some(ConstValue::Str(target.arch.clone())),
        ExprKind::Member { base, name, .. } => match &base.kind {
            ExprKind::Var(root) if root == "target" && name == "os" => {
                Some(ConstValue::Str(target.os.clone()))
            }
            ExprKind::Var(root) if root == "target" && name == "arch" => {
                Some(ConstValue::Str(target.arch.clone()))
            }
            _ => None,
        },
        _ => None,
    }
}

fn top_level_name(item: &Item) -> Option<(&str, ItemKind, bool)> {
    match item {
        Item::Fn(f) => Some((&f.name, ItemKind::Function, f.is_exported)),
        Item::Const(c) => Some((&c.name, ItemKind::Constant, false)),
        Item::Struct(s) => Some((&s.name, ItemKind::Type, s.is_exported)),
        Item::Enum(e) => Some((&e.name, ItemKind::Enum, e.is_exported)),
        Item::Trait(t) => Some((&t.name, ItemKind::Trait, t.is_exported)),
        Item::Extern(e) => Some((&e.name, ItemKind::Extern, e.is_exported)),
        _ => None,
    }
}

fn parent_dir(path: &Path) -> PathBuf {
    path.parent().map(|p| p.to_path_buf()).unwrap_or_default()
}

fn resolve_module_path(dir: &Path, path: &[String]) -> PathBuf {
    let mut out = dir.to_path_buf();
    for part in path {
        out.push(part);
    }
    module_path(out)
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

fn discover_std_root() -> Option<PathBuf> {
    std_root_with_source().map(|(path, _)| path)
}

pub(crate) fn std_root_with_source() -> Option<(PathBuf, &'static str)> {
    if let Some(dir) = std::env::var_os("OCELIB") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some((canonical(path), "OCELIB environment variable"));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let path = parent.join("ocelib");
            if path.is_dir() {
                return Some((canonical(path), "beside the executable"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let path = cwd.join("ocelib");
        if path.is_dir() {
            return Some((canonical(path), "working directory"));
        }
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ocelib");
    path.is_dir()
        .then(|| (canonical(path), "compiler build tree"))
}

fn canonical(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

struct Renamer<'d> {
    diags: &'d mut Diagnostics,
    renames: HashMap<String, String>,
    imports: ImportMap,
    scopes: Vec<HashSet<String>>,
}

impl<'d> Renamer<'d> {
    fn new(
        diags: &'d mut Diagnostics,
        renames: HashMap<String, String>,
        imports: ImportMap,
    ) -> Self {
        Self {
            diags,
            renames,
            imports,
            scopes: vec![HashSet::new()],
        }
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|scope| scope.contains(name))
    }

    fn define(&mut self, name: &str) {
        self.scopes.last_mut().unwrap().insert(name.to_string());
    }

    fn push(&mut self) {
        self.scopes.push(HashSet::new());
    }

    fn pop(&mut self) {
        self.scopes.pop();
    }

    fn var_name(&self, name: &str) -> String {
        if self.is_local(name) {
            return name.to_string();
        }
        self.renames
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_string())
    }

    fn trait_name(&mut self, name: &str, span: Span) -> String {
        let renamed = self.var_name(name);
        if self.check_qualified(&renamed, span) {
            renamed
        } else {
            "Any".into()
        }
    }

    fn check_qualified(&mut self, name: &str, span: Span) -> bool {
        let Some((alias, item)) = name.split_once('.') else {
            return true;
        };
        let Some(info) = self.imports.get(alias) else {
            return true;
        };
        if info.failed {
            return false;
        }
        if info.exported.contains_key(item) {
            return true;
        }
        let kind = info.all.get(item).copied();
        let alias = alias.to_string();
        let item = item.to_string();
        self.report_member(&alias, &item, kind, span);
        false
    }

    fn report_member(&mut self, alias: &str, item: &str, kind: Option<ItemKind>, span: Span) {
        let (message, help) = match kind {
            Some(kind) => (
                format!("`{}` is private to module `{}`", item, alias),
                kind.export_help(item),
            ),
            None => (
                format!("module `{}` has no item `{}`", alias, item),
                "check the spelling, or add the item to the module".into(),
            ),
        };
        self.diags
            .items
            .push(Diagnostic::error("E0402", message, span).help(help));
    }

    fn item(&mut self, item: &mut Item) {
        match item {
            Item::Fn(f) => {
                f.name = self.var_name(&f.name);
                self.fn_item(f);
            }
            Item::Const(c) => {
                c.name = self.var_name(&c.name);
                if let Some(ty) = &mut c.ty {
                    self.type_expr(ty);
                }
                self.expr(&mut c.value);
            }
            Item::Struct(s) => {
                s.name = self.var_name(&s.name);
                self.generics(&mut s.generics);
                for field in &mut s.fields {
                    self.type_expr(&mut field.ty);
                }
            }
            Item::Enum(e) => {
                e.name = self.var_name(&e.name);
                self.generics(&mut e.generics);
                for variant in &mut e.variants {
                    if let Some(payload) = &mut variant.payload {
                        self.type_expr(payload);
                    }
                }
            }
            Item::Trait(t) => {
                t.name = self.var_name(&t.name);
                self.generics(&mut t.generics);
                for method in &mut t.methods {
                    self.fn_item(method);
                }
            }
            Item::Inst(i) => {
                i.trait_name = self.trait_name(&i.trait_name, i.trait_span);
                self.generics(&mut i.generics);
                self.type_expr(&mut i.target);
                for method in &mut i.methods {
                    self.fn_item(method);
                }
            }
            Item::Test(t) => {
                self.push();
                self.stmts(&mut t.body);
                self.pop();
            }
            Item::Extern(e) => {
                e.name = self.var_name(&e.name);
                for p in &mut e.params {
                    self.type_expr(&mut p.ty);
                }
                if let Some(ret) = &mut e.ret {
                    self.type_expr(ret);
                }
            }
            Item::TopIf(top) => {
                for (cond, block) in &mut top.branches {
                    self.expr(cond);
                    for item in &mut block.items {
                        self.item(item);
                    }
                    self.stmts(&mut block.stmts);
                }
                if let Some(block) = &mut top.else_body {
                    for item in &mut block.items {
                        self.item(item);
                    }
                    self.stmts(&mut block.stmts);
                }
            }
            Item::Use(_) => {}
        }
    }

    fn generics(&mut self, generics: &mut [GenericParam]) {
        for g in generics {
            if let Some(ty) = &mut g.value_ty {
                self.type_expr(ty);
            }
        }
    }

    fn fn_item(&mut self, f: &mut FnItem) {
        self.push();
        for g in &f.generics {
            self.define(&g.name);
        }
        self.generics(&mut f.generics);
        for p in &mut f.params {
            self.type_expr(&mut p.ty);
            self.define(&p.name);
        }
        if let Some(ret) = &mut f.ret {
            self.type_expr(ret);
        }
        for clause in &mut f.where_clauses {
            if let Some(sig) = &mut clause.fn_sig {
                self.type_expr(sig);
            } else {
                clause.trait_name = self.trait_name(&clause.trait_name, clause.trait_span);
            }
        }
        if let Some(body) = &mut f.body {
            let mut body = std::mem::take(body);
            self.stmts(&mut body);
            f.body = Some(body);
        }
        self.pop();
    }

    fn type_expr(&mut self, te: &mut TypeExpr) {
        match &mut te.kind {
            TypeExprKind::Name(name, args) => {
                let renamed = self.var_name(name);
                *name = if self.check_qualified(&renamed, te.span) {
                    renamed
                } else {
                    "i32".into()
                };
                for arg in args {
                    self.type_expr(arg);
                }
            }
            TypeExprKind::Ref(inner) | TypeExprKind::Slice(inner) => self.type_expr(inner),
            TypeExprKind::Fn(params, ret) => {
                for param in params {
                    self.type_expr(param);
                }
                if let Some(ret) = ret {
                    self.type_expr(ret);
                }
            }
            TypeExprKind::Infer | TypeExprKind::Value(_) => {}
        }
    }

    fn stmts(&mut self, stmts: &mut [Stmt]) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn define_pattern(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Variant {
                bindings, nested, ..
            } => {
                for (name, _) in bindings {
                    self.define(name);
                }
                if let Some(inner) = nested {
                    self.define_pattern(inner);
                }
            }
            Pattern::Wildcard { .. } => {}
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Var {
                name,
                ty,
                value,
                else_body,
                ..
            } => {
                if let Some(v) = value {
                    self.expr(v);
                }
                if let Some(ty) = ty {
                    self.type_expr(ty);
                }
                if let Some(body) = else_body {
                    self.push();
                    self.stmts(body);
                    self.pop();
                }
                self.define(name);
            }
            Stmt::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            Stmt::Expr(e) => self.expr(e),
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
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
                for (cond, body) in branches {
                    self.expr(cond);
                    self.push();
                    self.stmts(body);
                    self.pop();
                }
                if let Some(body) = else_body {
                    self.push();
                    self.stmts(body);
                    self.pop();
                }
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.push();
                self.stmts(body);
                self.pop();
            }
            Stmt::For {
                var, iter, body, ..
            }
            | Stmt::StaticFor {
                var, iter, body, ..
            } => {
                self.expr(iter);
                self.push();
                self.define(var);
                self.stmts(body);
                self.pop();
            }
            Stmt::Match { value, arms, .. } => {
                self.expr(value);
                for arm in arms {
                    self.push();
                    self.define_pattern(&arm.pattern);
                    self.stmts(&mut arm.body);
                    self.pop();
                }
            }
            Stmt::ParFor {
                var,
                iter,
                reduce,
                body,
                ..
            } => {
                self.expr(iter);
                self.push();
                self.define(var);
                if let Some(reduce) = reduce {
                    self.define(&reduce.var);
                }
                self.stmts(body);
                self.pop();
            }
            Stmt::ParBlock { tasks, .. } => {
                for task in tasks {
                    self.expr(task);
                }
            }
            Stmt::With {
                lock, name, body, ..
            } => {
                self.expr(lock);
                self.push();
                self.define(name);
                self.stmts(body);
                self.pop();
            }
            Stmt::Defer { body, .. } => {
                self.push();
                self.stmts(body);
                self.pop();
            }
            Stmt::Assert { cond, .. } => self.expr(cond),
            Stmt::StaticAssert { cond, .. } => self.expr(cond),
            Stmt::Break { .. } | Stmt::Continue { .. } | Stmt::Pass { .. } => {}
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        if let ExprKind::Call { callee, .. } = &e.kind {
            let mut target = None;
            if let ExprKind::Member { base, name, .. } = &callee.kind {
                if let ExprKind::Var(root) = &base.kind {
                    if !self.is_local(root) {
                        if let Some(info) = self.imports.get(root) {
                            if info.failed {
                                let span = e.span;
                                let gc = Expr {
                                    kind: ExprKind::Var("gc".into()),
                                    span,
                                };
                                e.kind = ExprKind::Call {
                                    callee: Box::new(gc),
                                    args: Vec::new(),
                                };
                                return;
                            }
                            target = Some((
                                root.clone(),
                                name.clone(),
                                info.exported.get(name).cloned(),
                                info.all.get(name).copied(),
                            ));
                        }
                    }
                }
            }
            if let Some((root, name, exported, kind)) = target {
                match exported {
                    Some(qualified) => {
                        if let ExprKind::Call { callee, .. } = &mut e.kind {
                            **callee = Expr {
                                kind: ExprKind::Var(qualified),
                                span: callee.span,
                            };
                        }
                    }
                    None => {
                        let span = e.span;
                        self.report_member(&root, &name, kind, span);
                        let gc = Expr {
                            kind: ExprKind::Var("gc".into()),
                            span,
                        };
                        e.kind = ExprKind::Call {
                            callee: Box::new(gc),
                            args: Vec::new(),
                        };
                        return;
                    }
                }
            }
        }
        if let ExprKind::Member { base, name, .. } = &e.kind {
            if let ExprKind::Var(root) = &base.kind {
                if !self.is_local(root) {
                    if let Some(info) = self.imports.get(root) {
                        let failed = info.failed;
                        let exported = info.exported.get(name).cloned();
                        let kind = info.all.get(name).copied();
                        if failed {
                            e.kind = ExprKind::Var("i32".into());
                            return;
                        }
                        if let Some(qualified) = exported {
                            e.kind = ExprKind::Var(qualified);
                            return;
                        }
                        let span = e.span;
                        let root = root.clone();
                        let name = name.clone();
                        self.report_member(&root, &name, kind, span);
                        e.kind = ExprKind::Var("i32".into());
                        return;
                    }
                }
            }
        }
        match &mut e.kind {
            ExprKind::Var(name) => *name = self.var_name(name),
            ExprKind::Unary(_, value) => self.expr(value),
            ExprKind::Binary(_, lhs, rhs) => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Call { callee, args } => {
                self.expr(callee);
                for arg in args {
                    self.expr(arg);
                }
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Member { base, .. } => self.expr(base),
            ExprKind::Cast { value, ty } => {
                self.expr(value);
                self.type_expr(ty);
            }
            ExprKind::Make { ty, args, .. } => {
                self.type_expr(ty);
                for arg in args {
                    self.expr(arg);
                }
            }
            ExprKind::List(values) => {
                for value in values {
                    self.expr(value);
                }
            }
            ExprKind::VecLiteral { elem, values } => {
                self.type_expr(elem);
                for value in values {
                    self.expr(value);
                }
            }
            ExprKind::ListComp {
                value, var, iter, ..
            } => {
                self.expr(iter);
                self.push();
                self.define(var);
                self.expr(value);
                self.pop();
            }
            ExprKind::Spawn(inner)
            | ExprKind::Static(inner)
            | ExprKind::Try(inner)
            | ExprKind::Spread(inner) => self.expr(inner),
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Rune(_)
            | ExprKind::Bool(_) => {}
        }
    }
}
