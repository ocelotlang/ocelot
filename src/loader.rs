use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::diag::{Diagnostic, Diagnostics};
use crate::lex::lex;
use crate::parse::parse;
use crate::source::{SourceMap, Span};

struct ImportInfo {
    exported: HashMap<String, String>,
    all: HashMap<String, bool>,
    failed: bool,
}

type ImportMap = HashMap<String, ImportInfo>;

pub fn load(entry: &Path, sources: &mut SourceMap, diags: &mut Diagnostics) -> Option<Module> {
    let mut loader = Loader {
        sources,
        diags,
        modules: HashMap::new(),
        aliases: HashMap::new(),
        loading: Vec::new(),
    };
    loader.load_entry(entry)
}

#[derive(Clone)]
struct ModuleItems {
    items: Vec<Item>,
    exported: HashMap<String, String>,
    all: HashMap<String, bool>,
    deps: Vec<PathBuf>,
}

struct Loader<'a> {
    sources: &'a mut SourceMap,
    diags: &'a mut Diagnostics,
    modules: HashMap<PathBuf, ModuleItems>,
    aliases: HashMap<String, PathBuf>,
    loading: Vec<PathBuf>,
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
        ast.items.retain(|item| !matches!(item, Item::Use(_)));

        let mut merged = Vec::new();
        for dep in deps {
            if let Some(module) = self.modules.get(&dep) {
                merged.extend(module.items.iter().cloned());
            }
        }
        merged.extend(ast.items);
        Some(Module { items: merged })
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
            let target = resolve_module_path(dir, &use_item.path);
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
            if let Some((name, is_exported)) = top_level_name(item) {
                let qualified = format!("{}.{}", alias, name);
                renames.insert(name.to_string(), qualified.clone());
                all.insert(name.to_string(), matches!(item, Item::Fn(_)));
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
        let text = fs::read_to_string(path).ok()?;
        let fid = self.sources.add(path, text.clone());
        let tokens = lex(fid, &text, self.diags);
        Some(parse(tokens, self.diags))
    }
}

fn top_level_name(item: &Item) -> Option<(&str, bool)> {
    match item {
        Item::Fn(f) => Some((&f.name, f.is_exported)),
        Item::Const(c) => Some((&c.name, false)),
        Item::Struct(s) => Some((&s.name, false)),
        Item::Enum(e) => Some((&e.name, false)),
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
    if out.extension().is_none_or(|ext| ext != "oc") {
        out.set_extension("oc");
    }
    out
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
                self.generics(&mut t.generics);
                for method in &mut t.methods {
                    self.fn_item(method);
                }
            }
            Item::Inst(i) => {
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
                *name = self.var_name(name);
                for arg in args {
                    self.type_expr(arg);
                }
            }
            TypeExprKind::Ref(inner) | TypeExprKind::Slice(inner) => self.type_expr(inner),
            TypeExprKind::Infer | TypeExprKind::Value(_) => {}
        }
    }

    fn stmts(&mut self, stmts: &mut [Stmt]) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Let {
                name, ty, value, ..
            } => {
                if let Some(v) = value {
                    self.expr(v);
                }
                if let Some(ty) = ty {
                    self.type_expr(ty);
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
            Stmt::Assert { cond, .. } => self.expr(cond),
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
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
                        let (message, help) = match kind {
                            Some(true) => (
                                format!("`{}` is private to module `{}`", name, root),
                                format!("add `export` before `fn {}` to make it public", name),
                            ),
                            Some(false) => (
                                format!("`{}` is not exported by module `{}`", name, root),
                                "only `export fn` items are visible outside their module".into(),
                            ),
                            None => (
                                format!("module `{}` has no item `{}`", root, name),
                                format!("check the spelling, or add `fn {}` to the module", name),
                            ),
                        };
                        self.diags
                            .items
                            .push(Diagnostic::error("E0402", message, span).help(help));
                        let gc = Expr {
                            kind: ExprKind::Var("gc".into()),
                            span,
                        };
                        e.kind = ExprKind::Call {
                            callee: Box::new(gc),
                            args: Vec::new(),
                        };
                    }
                }
                return;
            }
        }
        if let ExprKind::Member { base, name, .. } = &e.kind {
            if let ExprKind::Var(root) = &base.kind {
                if !self.is_local(root) {
                    if let Some(info) = self.imports.get(root) {
                        if let Some(qualified) = info.exported.get(name) {
                            e.kind = ExprKind::Var(qualified.clone());
                            return;
                        }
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
            ExprKind::ListComp {
                value, var, iter, ..
            } => {
                self.expr(iter);
                self.push();
                self.define(var);
                self.expr(value);
                self.pop();
            }
            ExprKind::Spawn(inner) | ExprKind::Static(inner) => self.expr(inner),
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) => {}
        }
    }
}
