use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::build::BuildEnv;
use crate::diag::{Diagnostic, Diagnostics};
use crate::sem::eval::Interp;
use crate::sem::program::*;
use crate::sem::typed::*;
use crate::sem::types::*;
use crate::source::{SourceMap, Span};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConstState {
    InProgress,
    Done,
}

type FnKey = (usize, Vec<Ty>, Vec<(String, Ty)>);
type StructKey = (usize, Vec<Ty>);
type EnumKey = (usize, Vec<Ty>);

#[derive(Clone)]
struct InstMethod {
    target: TypeExpr,
    generics: Vec<String>,
    where_clauses: Vec<WhereClause>,
    def_idx: usize,
}

pub struct Checker<'a> {
    ast: &'a Module,
    pub diags: &'a mut Diagnostics,
    pub program: Program,
    target: Target,
    build: Option<BuildEnv>,
    computed_cache: HashMap<String, Result<String, String>>,
    vcs_hash_cache: Option<String>,
    sources: Option<&'a SourceMap>,
    fn_defs: Vec<&'a FnItem>,
    struct_defs: Vec<&'a StructItem>,
    enum_defs: Vec<&'a EnumItem>,
    const_defs: Vec<&'a ConstItem>,
    trait_defs: Vec<&'a TraitItem>,
    inst_defs: Vec<&'a InstItem>,
    inst_methods: Vec<InstMethod>,
    extern_defs: Vec<&'a ExternItem>,
    fn_names: HashMap<String, Vec<usize>>,
    struct_names: HashMap<String, usize>,
    enum_names: HashMap<String, usize>,
    trait_names: HashMap<String, usize>,
    extern_names: HashMap<String, usize>,
    const_types: HashMap<String, Ty>,
    const_state: HashMap<String, ConstState>,
    fn_instances: HashMap<FnKey, FnInstId>,
    struct_instances: HashMap<StructKey, StructId>,
    enum_instances: HashMap<EnumKey, EnumId>,
    var_counter: u32,
    infer: Vec<Option<Ty>>,
    static_asserts: Vec<Stmt>,
}

fn add_builtin_enums(ast: &mut Module) {
    let has = |ast: &Module, name: &str| {
        ast.items.iter().any(|item| match item {
            Item::Enum(e) => e.name == name,
            Item::Struct(s) => s.name == name,
            _ => false,
        })
    };
    let span = Span::default();
    let ty = |name: &str| TypeExpr {
        kind: TypeExprKind::Name(name.into(), Vec::new()),
        span,
    };
    let generic = |name: &str| GenericParam {
        name: name.into(),
        name_span: span,
        value_ty: None,
        is_variadic: false,
        span,
    };
    let variant = |name: &str, payload: Option<TypeExpr>| EnumVariant {
        name: name.into(),
        name_span: span,
        payload,
        span,
    };
    let mut builtins = Vec::new();
    if !has(ast, "Option") {
        builtins.push(Item::Enum(EnumItem {
            name: "Option".into(),
            name_span: span,
            generics: vec![generic("T")],
            variants: vec![variant("Some", Some(ty("T"))), variant("None", None)],
            is_exported: false,
            span,
        }));
    }
    if !has(ast, "Result") {
        builtins.push(Item::Enum(EnumItem {
            name: "Result".into(),
            name_span: span,
            generics: vec![generic("T"), generic("E")],
            variants: vec![
                variant("Fine", Some(ty("T"))),
                variant("Err", Some(ty("E"))),
            ],
            is_exported: false,
            span,
        }));
    }
    if !has(ast, "Err") {
        builtins.push(Item::Enum(EnumItem {
            name: "Err".into(),
            name_span: span,
            generics: Vec::new(),
            variants: vec![variant("Message", Some(ty("str")))],
            is_exported: false,
            span,
        }));
    }
    for item in builtins.into_iter().rev() {
        ast.items.insert(0, item);
    }
}

fn add_test_runner(ast: &mut Module, color: bool) {
    let tests: Vec<(String, Vec<Stmt>, Span)> = ast
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Test(test) => Some((test.name.clone(), test.body.clone(), test.span)),
            _ => None,
        })
        .collect();
    if tests.is_empty() {
        return;
    }
    let call_stmt = |name: &str, args: Vec<Expr>, span: Span| {
        let callee = Expr {
            kind: ExprKind::Var(name.into()),
            span,
        };
        Stmt::Expr(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span,
        })
    };
    let str_expr = |text: &str, span: Span| Expr {
        kind: ExprKind::Str(text.into()),
        span,
    };

    let mut runner = Vec::new();
    for (index, (name, body, span)) in tests.into_iter().enumerate() {
        let fn_name = format!("__oc_test_{}", index);
        ast.items.push(Item::Fn(FnItem {
            name: fn_name.clone(),
            name_span: span,
            generics: Vec::new(),
            params: Vec::new(),
            ret: None,
            where_clauses: Vec::new(),
            body: Some(body),
            is_pure: false,
            is_static: false,
            is_exported: false,
            span,
        }));
        runner.push(call_stmt(
            "__ocelot_test_begin",
            vec![
                str_expr(&name, span),
                Expr {
                    kind: ExprKind::Bool(color),
                    span,
                },
            ],
            span,
        ));
        runner.push(call_stmt(&fn_name, Vec::new(), span));
        runner.push(call_stmt("__ocelot_test_ok", Vec::new(), span));
    }

    let main = ast.items.iter_mut().find_map(|item| match item {
        Item::Fn(f) if f.name == "main" => Some(f),
        _ => None,
    });
    if let Some(main) = main {
        match &mut main.body {
            Some(body) => body.extend(runner),
            None => main.body = Some(runner),
        }
    } else {
        let span = Span::default();
        ast.items.push(Item::Fn(FnItem {
            name: "main".into(),
            name_span: span,
            generics: Vec::new(),
            params: Vec::new(),
            ret: None,
            where_clauses: Vec::new(),
            body: Some(runner),
            is_pure: false,
            is_static: false,
            is_exported: false,
            span,
        }));
    }
}

pub fn check(
    ast: Module,
    module_name: &str,
    target: Target,
    diags: &mut Diagnostics,
    sources: Option<&SourceMap>,
    run_tests: bool,
    color: bool,
    build: Option<BuildEnv>,
) -> Program {
    check_impl(
        ast,
        module_name,
        target,
        diags,
        sources,
        run_tests,
        color,
        false,
        build,
    )
}

pub fn check_document(
    ast: Module,
    module_name: &str,
    target: Target,
    diags: &mut Diagnostics,
    sources: Option<&SourceMap>,
    build: Option<BuildEnv>,
) -> Program {
    check_impl(
        ast,
        module_name,
        target,
        diags,
        sources,
        true,
        false,
        true,
        build,
    )
}

fn check_impl(
    mut ast: Module,
    module_name: &str,
    target: Target,
    diags: &mut Diagnostics,
    sources: Option<&SourceMap>,
    run_tests: bool,
    color: bool,
    check_all: bool,
    build: Option<BuildEnv>,
) -> Program {
    add_builtin_enums(&mut ast);
    let has_main = ast
        .items
        .iter()
        .any(|item| matches!(item, Item::Fn(f) if f.name == "main"));
    let mut static_asserts = Vec::new();
    if has_main {
        ast.stmts.retain(|stmt| {
            if matches!(stmt, Stmt::StaticAssert { .. }) {
                static_asserts.push(stmt.clone());
                false
            } else {
                true
            }
        });
    }
    if !ast.stmts.is_empty() {
        if has_main {
            let span = ast.stmts.first().map(|s| s.span()).unwrap_or_default();
            diags.items.push(Diagnostic::error(
                "E0205",
                "top-level statements cannot be combined with an explicit `main` function",
                span,
            ));
        } else {
            let span = ast.stmts.first().map(|s| s.span()).unwrap_or_default();
            let body = std::mem::take(&mut ast.stmts);
            ast.items.push(Item::Fn(FnItem {
                name: "main".into(),
                name_span: span,
                generics: Vec::new(),
                params: Vec::new(),
                ret: None,
                where_clauses: Vec::new(),
                body: Some(body),
                is_pure: false,
                is_static: false,
                is_exported: false,
                span,
            }));
        }
    }
    if run_tests {
        add_test_runner(&mut ast, color);
    }
    let mut checker = Checker {
        ast: &ast,
        diags,
        program: Program {
            module: module_name.to_string(),
            ..Program::default()
        },
        target,
        build,
        computed_cache: HashMap::new(),
        vcs_hash_cache: None,
        sources,
        fn_defs: Vec::new(),
        struct_defs: Vec::new(),
        enum_defs: Vec::new(),
        const_defs: Vec::new(),
        trait_defs: Vec::new(),
        inst_defs: Vec::new(),
        inst_methods: Vec::new(),
        extern_defs: Vec::new(),
        fn_names: HashMap::new(),
        struct_names: HashMap::new(),
        enum_names: HashMap::new(),
        trait_names: HashMap::new(),
        extern_names: HashMap::new(),
        const_types: HashMap::new(),
        const_state: HashMap::new(),
        fn_instances: HashMap::new(),
        struct_instances: HashMap::new(),
        enum_instances: HashMap::new(),
        var_counter: 0,
        infer: Vec::new(),
        static_asserts,
    };
    checker.collect();
    checker.check_externs();
    checker.check_consts();
    checker.check_static_asserts();
    if check_all {
        checker.check_all_fns();
    } else {
        checker.check_entry();
    }
    checker.program
}

impl<'a> Checker<'a> {
    fn collect(&mut self) {
        for item in &self.ast.items {
            match item {
                Item::Fn(f) => {
                    let idx = self.fn_defs.len();
                    self.fn_defs.push(f);
                    self.fn_names.entry(f.name.clone()).or_default().push(idx);
                }
                Item::Struct(s) => {
                    let idx = self.struct_defs.len();
                    self.struct_defs.push(s);
                    if self.struct_names.insert(s.name.clone(), idx).is_some() {
                        self.diags.items.push(Diagnostic::error(
                            "E0200",
                            format!("type `{}` is defined more than once", s.name),
                            s.name_span,
                        ));
                    }
                }
                Item::Enum(e) => {
                    let idx = self.enum_defs.len();
                    self.enum_defs.push(e);
                    if self.enum_names.insert(e.name.clone(), idx).is_some() {
                        self.diags.items.push(Diagnostic::error(
                            "E0200",
                            format!("enum `{}` is defined more than once", e.name),
                            e.name_span,
                        ));
                    }
                }
                Item::Const(c) => {
                    if self.const_defs.iter().any(|d| d.name == c.name) {
                        self.diags.items.push(Diagnostic::error(
                            "E0200",
                            format!("constant `{}` is defined more than once", c.name),
                            c.name_span,
                        ));
                    }
                    self.const_defs.push(c);
                }
                Item::Trait(t) => {
                    let idx = self.trait_defs.len();
                    self.trait_defs.push(t);
                    self.trait_names.insert(t.name.clone(), idx);
                }
                Item::Extern(e) => {
                    let idx = self.extern_defs.len();
                    self.extern_defs.push(e);
                    self.extern_names.insert(e.name.clone(), idx);
                }
                Item::Test(_) | Item::Use(_) | Item::TopIf(_) | Item::Inst(_) => {}
            }
        }
        let insts: Vec<&InstItem> = self
            .ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Inst(i) => Some(i),
                _ => None,
            })
            .collect();
        for inst in insts {
            self.inst_defs.push(inst);
            let generics = self.inst_generics(&inst.target);
            for method in &inst.methods {
                let def_idx = self.fn_defs.len();
                self.fn_defs.push(method);
                self.inst_methods.push(InstMethod {
                    target: inst.target.clone(),
                    generics: generics.clone(),
                    where_clauses: inst.where_clauses.clone(),
                    def_idx,
                });
            }
        }
    }

    fn inst_generics(&self, target: &TypeExpr) -> Vec<String> {
        fn walk(ck: &Checker, te: &TypeExpr, out: &mut Vec<String>) {
            match &te.kind {
                TypeExprKind::Name(name, args) => {
                    let known = matches!(
                        name.as_str(),
                        "bool"
                            | "str"
                            | "rune"
                            | "void"
                            | "vec"
                            | "Future"
                            | "ptr"
                            | "chan"
                            | "atomic"
                            | "lock"
                            | "Self"
                    ) || IntKind::from_name(name).is_some()
                        || FloatKind::from_name(name).is_some()
                        || ck.struct_names.contains_key(name)
                        || ck.enum_names.contains_key(name)
                        || ck.trait_names.contains_key(name);
                    if !known && args.is_empty() && !out.iter().any(|n| n == name) {
                        out.push(name.clone());
                    }
                    for arg in args {
                        walk(ck, arg, out);
                    }
                }
                TypeExprKind::Ref(inner) | TypeExprKind::Slice(inner) => walk(ck, inner, out),
                TypeExprKind::Fn(params, ret) => {
                    for p in params {
                        walk(ck, p, out);
                    }
                    if let Some(ret) = ret {
                        walk(ck, ret, out);
                    }
                }
                TypeExprKind::Infer | TypeExprKind::Value(_) => {}
            }
        }
        let mut out = Vec::new();
        walk(self, target, &mut out);
        out
    }

    fn check_externs(&mut self) {
        for def in self.extern_defs.clone() {
            let mut params = Vec::new();
            for p in &def.params {
                params.push(self.resolve_type_expr(&p.ty, &HashMap::new()));
            }
            let ret = def
                .ret
                .as_ref()
                .map(|t| self.resolve_type_expr(t, &HashMap::new()))
                .unwrap_or(Ty::Void);
            self.program.externs.push(ExternInfo {
                name: def.name.clone(),
                symbol: def.symbol.clone(),
                abi: def.abi.clone(),
                library: def.library.clone(),
                params,
                variadic: def.variadic,
                ret,
                span: def.span,
            });
        }
    }

    fn check_consts(&mut self) {
        let names: Vec<String> = self.const_defs.iter().map(|c| c.name.clone()).collect();
        for name in names {
            self.check_const_named(&name, Span::default());
        }
    }

    fn check_static_asserts(&mut self) {
        if self.static_asserts.is_empty() {
            return;
        }
        let asserts = std::mem::take(&mut self.static_asserts);
        let mut fc = FnChecker::new(self, HashMap::new(), Ty::Void, true);
        let _ = fc.check_stmts(&asserts);
    }

    fn check_all_fns(&mut self) {
        let defs: Vec<usize> = self
            .fn_defs
            .iter()
            .enumerate()
            .filter(|(_, def)| def.generics.is_empty())
            .map(|(index, _)| index)
            .collect();
        for def in defs {
            let _ = self.instantiate_fn(def, Vec::new());
        }
    }

    fn check_entry(&mut self) {
        let indices = match self.fn_names.get("main") {
            Some(v) => v.clone(),
            None => {
                let span = self.ast.items.first().map(|item| match item {
                    Item::Fn(f) => f.span,
                    Item::Const(c) => c.span,
                    Item::Struct(s) => s.span,
                    Item::Enum(e) => e.span,
                    Item::Trait(t) => t.span,
                    Item::Inst(i) => i.span,
                    Item::Test(t) => t.span,
                    Item::Use(u) => u.span,
                    Item::Extern(e) => e.span,
                    Item::TopIf(t) => t.span,
                });
                let mut diag = Diagnostic::error(
                    "E0205",
                    "no `main` function found",
                    span.unwrap_or_default(),
                );
                if span.is_none() {
                    diag.primary = None;
                }
                self.diags.items.push(diag);
                return;
            }
        };
        let mut found = false;
        for idx in &indices {
            if self.fn_defs[*idx].params.is_empty() && self.fn_defs[*idx].generics.is_empty() {
                found = true;
                match self.instantiate_fn(*idx, Vec::new()) {
                    Ok(id) => {
                        let ret = self.program.fn_by_id(id).ret.clone();
                        if !matches!(ret, Ty::Void | Ty::Int(_)) {
                            self.diags.items.push(Diagnostic::error(
                                "E0206",
                                "`main` must return nothing or an integer",
                                self.fn_defs[*idx].name_span,
                            ));
                        }
                    }
                    Err(()) => {}
                }
                break;
            }
        }
        if !found {
            self.diags.items.push(Diagnostic::error(
                "E0205",
                "`main` must be a non-generic function with no parameters",
                self.fn_defs[indices[0]].name_span,
            ));
        }
    }

    fn check_const_named(&mut self, name: &str, use_span: Span) -> Option<(Ty, ConstValue)> {
        if let (Some(ty), Some(value)) = (
            self.const_types.get(name).cloned(),
            self.program.consts.get(name).cloned(),
        ) {
            return Some((ty, value));
        }
        if self.const_state.get(name) == Some(&ConstState::Done) {
            return None;
        }
        let def_idx = self.const_defs.iter().position(|c| c.name == name)?;
        if self.const_state.get(name) == Some(&ConstState::InProgress) {
            self.diags.items.push(Diagnostic::error(
                "E0207",
                format!("constant `{}` depends on itself", name),
                use_span,
            ));
            return None;
        }
        self.const_state
            .insert(name.to_string(), ConstState::InProgress);
        let def = self.const_defs[def_idx];
        let mut fc = FnChecker::new(self, HashMap::new(), Ty::Void, false);
        let mut expr = fc.check_expr(&def.value);
        if let Some(t) = &def.ty {
            let t = fc.resolve_type(t);
            expr = fc.coerce(expr, &t, def.value.span);
        }
        let ty = expr.ty.clone();
        let value = expr.constant.clone();
        match value {
            Some(v) => {
                let ty = self.resolve_ty(&ty);
                self.const_types.insert(name.to_string(), ty.clone());
                self.program.consts.insert(name.to_string(), v.clone());
                self.const_state.insert(name.to_string(), ConstState::Done);
                Some((ty, v))
            }
            None => {
                self.diags.items.push(Diagnostic::error(
                    "E0208",
                    format!("`{}` is not a compile-time constant", name),
                    def.value.span,
                ));
                self.const_state.insert(name.to_string(), ConstState::Done);
                None
            }
        }
    }

    fn new_var(&mut self) -> VarId {
        let id = self.var_counter;
        self.var_counter += 1;
        id
    }

    fn fresh_infer(&mut self) -> Ty {
        let id = self.infer.len() as u32;
        self.infer.push(None);
        Ty::Infer(id)
    }

    pub fn resolve_ty(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Infer(id) => match self.infer.get(*id as usize).and_then(|v| v.clone()) {
                Some(t) => self.resolve_ty(&t),
                None => ty.clone(),
            },
            Ty::Ref(t) => Ty::Ref(Box::new(self.resolve_ty(t))),
            Ty::Ptr(t) => Ty::Ptr(Box::new(self.resolve_ty(t))),
            Ty::Vector(t) => Ty::Vector(Box::new(self.resolve_ty(t))),
            Ty::Future(t) => Ty::Future(Box::new(self.resolve_ty(t))),
            Ty::Slice(t) => Ty::Slice(Box::new(self.resolve_ty(t))),
            Ty::Chan(t) => Ty::Chan(Box::new(self.resolve_ty(t))),
            Ty::Atomic(t) => Ty::Atomic(Box::new(self.resolve_ty(t))),
            Ty::Lock(t) => Ty::Lock(Box::new(self.resolve_ty(t))),
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|p| self.resolve_ty(p)).collect(),
                Box::new(self.resolve_ty(ret)),
            ),
            Ty::Array(t, n) => Ty::Array(Box::new(self.resolve_ty(t)), *n),
            Ty::Tuple(items) => Ty::Tuple(items.iter().map(|t| self.resolve_ty(t)).collect()),
            _ => ty.clone(),
        }
    }

    fn occurs(&self, id: u32, ty: &Ty) -> bool {
        match self.resolve_ty(ty) {
            Ty::Infer(other) => other == id,
            Ty::Ref(t)
            | Ty::Vector(t)
            | Ty::Future(t)
            | Ty::Slice(t)
            | Ty::Ptr(t)
            | Ty::Chan(t)
            | Ty::Atomic(t)
            | Ty::Lock(t) => self.occurs(id, &t),
            Ty::Fn(params, ret) => {
                params.iter().any(|p| self.occurs(id, p)) || self.occurs(id, &ret)
            }
            Ty::Array(t, _) => self.occurs(id, &t),
            Ty::Tuple(items) => items.iter().any(|t| self.occurs(id, t)),
            _ => false,
        }
    }

    fn bind_infer(&mut self, id: u32, ty: Ty) -> bool {
        let ty = self.resolve_ty(&ty);
        if let Ty::Infer(other) = ty {
            if other == id {
                return true;
            }
        }
        if self.occurs(id, &ty) {
            return false;
        }
        self.infer[id as usize] = Some(ty);
        true
    }

    fn unify(&mut self, a: &Ty, b: &Ty, span: Span) -> bool {
        let a = self.resolve_ty(a);
        let b = self.resolve_ty(b);
        match (&a, &b) {
            (Ty::Infer(x), _) => self.bind_infer(*x, b.clone()),
            (_, Ty::Infer(y)) => self.bind_infer(*y, a.clone()),
            (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Ref(x), Ty::Ref(y)) => self.unify(x, y, span),
            (Ty::Ptr(x), Ty::Ptr(y)) => self.unify(x, y, span),
            (Ty::Vector(x), Ty::Vector(y)) => self.unify(x, y, span),
            (Ty::Future(x), Ty::Future(y)) => self.unify(x, y, span),
            (Ty::Slice(x), Ty::Slice(y)) => self.unify(x, y, span),
            (Ty::Chan(x), Ty::Chan(y)) => self.unify(x, y, span),
            (Ty::Atomic(x), Ty::Atomic(y)) => self.unify(x, y, span),
            (Ty::Lock(x), Ty::Lock(y)) => self.unify(x, y, span),
            (Ty::Fn(px, rx), Ty::Fn(py, ry)) if px.len() == py.len() => {
                let mut ok = true;
                for (x, y) in px.iter().zip(py.iter()) {
                    ok &= self.unify(x, y, span);
                }
                ok && self.unify(rx, ry, span)
            }
            (Ty::Array(x, n), Ty::Array(y, m)) if n == m => self.unify(x, y, span),
            (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => {
                let mut ok = true;
                for (x, y) in xs.iter().zip(ys.iter()) {
                    ok &= self.unify(x, y, span);
                }
                ok
            }
            (Ty::Struct(x), Ty::Struct(y)) if x == y => true,
            (Ty::Struct(x), Ty::Struct(y)) => {
                let sx = self.program.struct_by_id(*x).clone();
                let sy = self.program.struct_by_id(*y).clone();
                if sx.def_index != sy.def_index || sx.args.len() != sy.args.len() {
                    false
                } else {
                    let mut ok = true;
                    for (ax, ay) in sx.args.iter().zip(sy.args.iter()) {
                        ok &= self.unify(ax, ay, span);
                    }
                    ok
                }
            }
            (Ty::Enum(x), Ty::Enum(y)) if x == y => true,
            (Ty::Enum(x), Ty::Enum(y)) => {
                let ex = self.program.enum_by_id(*x).clone();
                let ey = self.program.enum_by_id(*y).clone();
                if ex.def_index != ey.def_index || ex.args.len() != ey.args.len() {
                    false
                } else {
                    let mut ok = true;
                    for (ax, ay) in ex.args.iter().zip(ey.args.iter()) {
                        ok &= self.unify(ax, ay, span);
                    }
                    ok
                }
            }
            _ => a == b,
        }
    }

    fn resolve_type_expr(&mut self, te: &TypeExpr, subst: &HashMap<String, Ty>) -> Ty {
        match &te.kind {
            TypeExprKind::Infer => self.fresh_infer(),
            TypeExprKind::Value(v) => Ty::Value(*v),
            TypeExprKind::Ref(inner) => Ty::Ref(Box::new(self.resolve_type_expr(inner, subst))),
            TypeExprKind::Slice(inner) => Ty::Slice(Box::new(self.resolve_type_expr(inner, subst))),
            TypeExprKind::Fn(params, ret) => {
                let params = params
                    .iter()
                    .map(|p| self.resolve_type_expr(p, subst))
                    .collect();
                let ret = ret
                    .as_ref()
                    .map(|r| self.resolve_type_expr(r, subst))
                    .unwrap_or(Ty::Void);
                Ty::Fn(params, Box::new(ret))
            }
            TypeExprKind::Name(name, args) => {
                if let Some(ty) = subst.get(name) {
                    if args.is_empty() {
                        return ty.clone();
                    }
                }
                if let Some(t) = IntKind::from_name(name) {
                    return Ty::Int(t);
                }
                if let Some(t) = FloatKind::from_name(name) {
                    return Ty::Float(t);
                }
                match name.as_str() {
                    "bool" => return Ty::Bool,
                    "str" => return Ty::Str,
                    "rune" => return Ty::Rune,
                    "void" => return Ty::Void,
                    "vec" => {
                        if args.len() != 1 {
                            self.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`vec` expects exactly one type argument",
                                te.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.resolve_type_expr(&args[0], subst);
                        return Ty::Vector(Box::new(inner));
                    }
                    "Future" => {
                        if args.len() != 1 {
                            self.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`Future` expects exactly one type argument",
                                te.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.resolve_type_expr(&args[0], subst);
                        return Ty::Future(Box::new(inner));
                    }
                    "ptr" => {
                        if args.len() != 1 {
                            self.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`ptr` expects exactly one type argument",
                                te.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.resolve_type_expr(&args[0], subst);
                        return Ty::Ptr(Box::new(inner));
                    }
                    "chan" => {
                        if args.len() != 1 {
                            self.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`chan` expects exactly one type argument",
                                te.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.resolve_type_expr(&args[0], subst);
                        return Ty::Chan(Box::new(inner));
                    }
                    "atomic" => {
                        if args.len() != 1 {
                            self.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`atomic` expects exactly one type argument",
                                te.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.resolve_type_expr(&args[0], subst);
                        return Ty::Atomic(Box::new(inner));
                    }
                    "lock" => {
                        if args.len() != 1 {
                            self.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`lock` expects exactly one type argument",
                                te.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.resolve_type_expr(&args[0], subst);
                        return Ty::Lock(Box::new(inner));
                    }
                    "Self" => {
                        self.diags.items.push(Diagnostic::error(
                            "E0211",
                            "`Self` is only valid inside a trait implementation",
                            te.span,
                        ));
                        return Ty::Void;
                    }
                    _ => {}
                }
                if let Some(idx) = self.struct_names.get(name).copied() {
                    let mut args_t = Vec::new();
                    for arg in args {
                        args_t.push(self.resolve_type_expr(arg, subst));
                    }
                    return self.instantiate_struct(idx, args_t);
                }
                if let Some(idx) = self.enum_names.get(name).copied() {
                    let mut args_t = Vec::new();
                    for arg in args {
                        args_t.push(self.resolve_type_expr(arg, subst));
                    }
                    return self.instantiate_enum(idx, args_t);
                }
                self.diags.items.push(Diagnostic::error(
                    "E0201",
                    format!("unknown type `{}`", name),
                    te.span,
                ));
                Ty::Void
            }
        }
    }

    fn instantiate_struct(&mut self, def_idx: usize, args: Vec<Ty>) -> Ty {
        let key = (def_idx, args.clone());
        if let Some(id) = self.struct_instances.get(&key) {
            return Ty::Struct(*id);
        }
        let def = self.struct_defs[def_idx].clone();
        if def.generics.len() != args.len() {
            self.diags.items.push(Diagnostic::error(
                "E0212",
                format!(
                    "type `{}` expects {} type argument(s), found {}",
                    def.name,
                    def.generics.len(),
                    args.len()
                ),
                def.name_span,
            ));
        }
        let id = self.program.structs.len() as StructId;
        let c_name = self.mangle_name(&def.name, &args);
        self.program.structs.push(StructInfo {
            id,
            def_index: def_idx,
            name: def.name.clone(),
            c_name,
            args: args.clone(),
            fields: Vec::new(),
            span: def.name_span,
        });
        self.struct_instances.insert(key, id);
        let mut subst = HashMap::new();
        for (i, g) in def.generics.iter().enumerate() {
            let ty = args.get(i).cloned().unwrap_or(Ty::Void);
            subst.insert(g.name.clone(), ty);
        }
        let mut fields = Vec::new();
        for (index, f) in def.fields.iter().enumerate() {
            let ty = self.resolve_type_expr(&f.ty, &subst);
            fields.push(FieldInfo {
                name: f.name.clone(),
                ty,
                index,
                span: f.name_span,
            });
        }
        self.program.structs[id as usize].fields = fields;
        Ty::Struct(id)
    }

    fn instantiate_enum(&mut self, def_idx: usize, args: Vec<Ty>) -> Ty {
        let key = (def_idx, args.clone());
        if let Some(id) = self.enum_instances.get(&key) {
            return Ty::Enum(*id);
        }
        let def = self.enum_defs[def_idx].clone();
        if def.generics.len() != args.len() {
            self.diags.items.push(Diagnostic::error(
                "E0212",
                format!(
                    "enum `{}` expects {} type argument(s), found {}",
                    def.name,
                    def.generics.len(),
                    args.len()
                ),
                def.name_span,
            ));
        }
        let id = self.program.enums.len() as EnumId;
        let c_name = self.mangle_name(&def.name, &args);
        self.program.enums.push(EnumInfo {
            id,
            def_index: def_idx,
            name: def.name.clone(),
            c_name,
            args: args.clone(),
            variants: Vec::new(),
            span: def.name_span,
        });
        self.enum_instances.insert(key, id);
        let mut subst = HashMap::new();
        for (i, g) in def.generics.iter().enumerate() {
            let ty = args.get(i).cloned().unwrap_or(Ty::Void);
            subst.insert(g.name.clone(), ty);
        }
        let mut variants = Vec::new();
        for (tag, v) in def.variants.iter().enumerate() {
            let payload = v
                .payload
                .as_ref()
                .map(|t| self.resolve_type_expr(t, &subst));
            variants.push(EnumVariantInfo {
                name: v.name.clone(),
                payload,
                tag,
                span: v.name_span,
            });
        }
        self.program.enums[id as usize].variants = variants;
        Ty::Enum(id)
    }

    fn mangle_name(&self, name: &str, args: &[Ty]) -> String {
        let mut out = format!("{}__", sanitize(&self.program.module));
        match name.split_once('.') {
            Some((module, item)) => {
                out.push_str("mod_");
                out.push_str(&sanitize(module));
                out.push_str("_fn_");
                out.push_str(&sanitize(item));
            }
            None => {
                out.push_str("fn_");
                out.push_str(&sanitize(name));
            }
        }
        for arg in args {
            out.push_str("__");
            out.push_str(&mangle_ty(arg, &self.program.structs, &self.program.enums));
        }
        sanitize(&out)
    }

    fn instantiate_fn(&mut self, def_idx: usize, args: Vec<Ty>) -> Result<FnInstId, ()> {
        self.instantiate_fn_extra(def_idx, args, Vec::new())
    }

    fn instantiate_fn_extra(
        &mut self,
        def_idx: usize,
        args: Vec<Ty>,
        extra: Vec<(String, Ty)>,
    ) -> Result<FnInstId, ()> {
        let mut extra = extra;
        extra.sort_by(|a, b| a.0.cmp(&b.0));
        let def = self.fn_defs[def_idx].clone();
        if def.generics.len() != args.len() {
            self.diags.items.push(Diagnostic::error(
                "E0212",
                format!(
                    "function `{}` expects {} type argument(s), found {}",
                    def.name,
                    def.generics.len(),
                    args.len()
                ),
                def.name_span,
            ));
            return Err(());
        }
        let clean_args: Vec<Ty> = args.iter().map(|t| self.resolve_ty(t)).collect();
        let clean_extra: Vec<(String, Ty)> = extra
            .iter()
            .map(|(n, t)| (n.clone(), self.resolve_ty(t)))
            .collect();
        let key = (def_idx, clean_args.clone(), clean_extra.clone());
        if let Some(id) = self.fn_instances.get(&key) {
            return Ok(*id);
        }
        if clean_args
            .iter()
            .chain(clean_extra.iter().map(|(_, t)| t))
            .any(|t| matches!(t, Ty::Infer(_) | Ty::Param(_)))
        {
            self.diags.items.push(Diagnostic::error(
                "E0213",
                format!("could not infer all type arguments for `{}`", def.name),
                def.name_span,
            ));
            return Err(());
        }
        let mut subst = HashMap::new();
        for (i, g) in def.generics.iter().enumerate() {
            subst.insert(
                g.name.clone(),
                clean_args.get(i).cloned().unwrap_or(Ty::Void),
            );
        }
        for (name, ty) in &clean_extra {
            subst.insert(name.clone(), ty.clone());
        }
        let params_tys: Vec<Ty> = def
            .params
            .iter()
            .map(|p| self.resolve_type_expr(&p.ty, &subst))
            .collect();
        let ret_ty = def
            .ret
            .as_ref()
            .map(|t| self.resolve_type_expr(t, &subst))
            .unwrap_or(Ty::Void);
        let mut params = Vec::new();
        let mut pack_bindings: Vec<(String, VarId, Ty, Vec<VarId>)> = Vec::new();
        for (p, ty) in def.params.iter().zip(params_tys.iter()) {
            if p.is_variadic {
                let elems = match self.resolve_ty(ty) {
                    Ty::Tuple(items) => items,
                    _ => {
                        self.diags.items.push(Diagnostic::error(
                            "E0328",
                            "a variadic parameter must use a variadic type parameter",
                            p.name_span,
                        ));
                        return Err(());
                    }
                };
                let pack_var = self.new_var();
                let mut elem_vars = Vec::new();
                for (index, elem_ty) in elems.iter().enumerate() {
                    let var = self.new_var();
                    elem_vars.push(var);
                    params.push(TParam {
                        var,
                        name: format!("{}_{}", p.name, index),
                        ty: elem_ty.clone(),
                        span: p.name_span,
                    });
                }
                pack_bindings.push((p.name.clone(), pack_var, Ty::Tuple(elems), elem_vars));
            } else {
                let var = self.new_var();
                params.push(TParam {
                    var,
                    name: p.name.clone(),
                    ty: ty.clone(),
                    span: p.name_span,
                });
            }
        }
        let id = self.program.funcs.len() as FnInstId;
        let mut c_name = self.mangle_name(&def.name, &clean_args);
        for (name, ty) in &clean_extra {
            c_name.push_str("__");
            c_name.push_str(&sanitize(name));
            c_name.push('_');
            c_name.push_str(&mangle_ty(ty, &self.program.structs, &self.program.enums));
        }
        let c_name = sanitize(&c_name);
        let placeholder = TFunction {
            id,
            def_index: def_idx,
            name: def.name.clone(),
            c_name,
            params: params.clone(),
            ret: ret_ty.clone(),
            body: Vec::new(),
            is_pure: def.is_pure,
            is_static: def.is_static,
            span: def.name_span,
            generic_args: clean_args.clone(),
        };
        self.program.funcs.push(placeholder);
        self.fn_instances.insert(key, id);
        let body = if let Some(body) = &def.body {
            let mut fc = FnChecker::new(self, subst, ret_ty, def.is_pure);
            for p in &params {
                fc.scopes[0].insert(p.name.clone(), p.var);
                fc.vars.insert(p.var, (p.name.clone(), p.ty.clone()));
            }
            for (name, pack_var, pack_ty, elems) in &pack_bindings {
                fc.scopes[0].insert(name.clone(), *pack_var);
                fc.vars.insert(*pack_var, (name.clone(), pack_ty.clone()));
                fc.packs.insert(*pack_var, elems.clone());
            }
            fc.check_block(body)
        } else {
            Vec::new()
        };
        self.program.funcs[id as usize].body = body;
        Ok(id)
    }

    fn trait_ok(&self, trait_name: &str, ty: &Ty, span: Span) -> bool {
        let ty = self.resolve_ty(ty);
        let builtin = match trait_name {
            "Num" => Some(ty.is_numeric()),
            "Float" => Some(matches!(ty, Ty::Float(_))),
            "Int" => Some(ty.is_int()),
            "Signed" => Some(matches!(ty, Ty::Int(k) if k.signed())),
            "Unsigned" => Some(matches!(ty, Ty::Int(k) if !k.signed())),
            "Eq" | "Ord" => Some(matches!(
                ty,
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Str | Ty::Rune
            )),
            "Any" => Some(true),
            _ => None,
        };
        if let Some(ok) = builtin {
            return ok;
        }
        if !self.trait_names.contains_key(trait_name) {
            return true;
        }
        for inst in &self.inst_defs {
            if inst.trait_name != trait_name {
                continue;
            }
            let generics = self.inst_generics(&inst.target);
            let mut bind = HashMap::new();
            if !self.match_target(&inst.target, &ty, &generics, &mut bind) {
                continue;
            }
            let mut ok = true;
            for clause in &inst.where_clauses {
                if clause.fn_sig.is_some() {
                    continue;
                }
                if let Some(t) = bind.get(&clause.param) {
                    if !self.trait_ok(&clause.trait_name, t, clause.trait_span) {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                return true;
            }
        }
        let _ = span;
        false
    }

    fn match_target(
        &self,
        target: &TypeExpr,
        ty: &Ty,
        generics: &[String],
        bind: &mut HashMap<String, Ty>,
    ) -> bool {
        match (&target.kind, ty) {
            (TypeExprKind::Ref(inner), Ty::Ref(t)) => self.match_target(inner, t, generics, bind),
            (TypeExprKind::Slice(inner), Ty::Slice(t)) => {
                self.match_target(inner, t, generics, bind)
            }
            (TypeExprKind::Value(v), Ty::Value(w)) => v == w,
            (TypeExprKind::Fn(params, ret), Ty::Fn(ty_params, ty_ret)) => {
                if params.len() != ty_params.len() {
                    return false;
                }
                if !params
                    .iter()
                    .zip(ty_params.iter())
                    .all(|(p, t)| self.match_target(p, t, generics, bind))
                {
                    return false;
                }
                match ret {
                    Some(r) => self.match_target(r, ty_ret, generics, bind),
                    None => **ty_ret == Ty::Void,
                }
            }
            (TypeExprKind::Name(name, args), Ty::Vector(inner)) => {
                name == "vec"
                    && args.len() == 1
                    && self.match_target(&args[0], inner, generics, bind)
            }
            (TypeExprKind::Name(name, args), Ty::Future(inner)) => {
                name == "Future"
                    && args.len() == 1
                    && self.match_target(&args[0], inner, generics, bind)
            }
            (TypeExprKind::Name(name, args), Ty::Chan(inner)) => {
                name == "chan"
                    && args.len() == 1
                    && self.match_target(&args[0], inner, generics, bind)
            }
            (TypeExprKind::Name(name, args), Ty::Atomic(inner)) => {
                name == "atomic"
                    && args.len() == 1
                    && self.match_target(&args[0], inner, generics, bind)
            }
            (TypeExprKind::Name(name, args), Ty::Lock(inner)) => {
                name == "lock"
                    && args.len() == 1
                    && self.match_target(&args[0], inner, generics, bind)
            }
            (TypeExprKind::Name(name, args), Ty::Ptr(inner)) => {
                name == "ptr"
                    && args.len() == 1
                    && self.match_target(&args[0], inner, generics, bind)
            }
            (TypeExprKind::Name(name, args), Ty::Struct(id)) => {
                let info = self.program.struct_by_id(*id);
                name == &info.name
                    && args.len() == info.args.len()
                    && args
                        .iter()
                        .zip(info.args.iter())
                        .all(|(a, t)| self.match_target(a, t, generics, bind))
            }
            (TypeExprKind::Name(name, args), Ty::Enum(id)) => {
                let info = self.program.enum_by_id(*id);
                name == &info.name
                    && args.len() == info.args.len()
                    && args
                        .iter()
                        .zip(info.args.iter())
                        .all(|(a, t)| self.match_target(a, t, generics, bind))
            }
            (TypeExprKind::Name(name, args), _) if args.is_empty() => {
                if generics.iter().any(|g| g == name) {
                    if let Some(prev) = bind.get(name) {
                        return prev == ty;
                    }
                    bind.insert(name.clone(), ty.clone());
                    return true;
                }
                if let Some(k) = IntKind::from_name(name) {
                    return matches!(ty, Ty::Int(t) if *t == k);
                }
                if let Some(k) = FloatKind::from_name(name) {
                    return matches!(ty, Ty::Float(t) if *t == k);
                }
                match name.as_str() {
                    "bool" => matches!(ty, Ty::Bool),
                    "str" => matches!(ty, Ty::Str),
                    "rune" => matches!(ty, Ty::Rune),
                    "void" => matches!(ty, Ty::Void),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn find_inst_method(
        &self,
        recv: &Ty,
        name: &str,
        argc: usize,
    ) -> Option<(usize, Vec<(String, Ty)>)> {
        let recv = self.resolve_ty(recv);
        for im in &self.inst_methods {
            let def = self.fn_defs[im.def_idx];
            if def.name != name || def.params.len() != argc + 1 {
                continue;
            }
            let mut bind = HashMap::new();
            if !self.match_target(&im.target, &recv, &im.generics, &mut bind) {
                continue;
            }
            let mut extra = Vec::new();
            let mut ok = true;
            for g in &im.generics {
                let Some(t) = bind.get(g) else {
                    ok = false;
                    break;
                };
                let t = self.resolve_ty(t);
                if matches!(t, Ty::Infer(_) | Ty::Param(_)) {
                    ok = false;
                    break;
                }
                extra.push((g.clone(), t));
            }
            if !ok {
                continue;
            }
            extra.push(("Self".into(), recv.clone()));
            let map: HashMap<String, Ty> = extra.iter().cloned().collect();
            let mut clauses_ok = true;
            for clause in &im.where_clauses {
                let Some(ty) = map.get(&clause.param) else {
                    continue;
                };
                if clause.fn_sig.is_some() {
                    continue;
                }
                if !self.trait_ok(&clause.trait_name, ty, clause.trait_span) {
                    clauses_ok = false;
                    break;
                }
            }
            if clauses_ok {
                return Some((im.def_idx, extra));
            }
        }
        None
    }

    fn fold(&self, expr: &TExpr) -> Option<ConstValue> {
        let mut interp = Interp::new(&self.program);
        interp.eval_expr(expr).ok()
    }
}

impl<'c, 'a> FnChecker<'c, 'a> {
    fn new(
        checker: &'c mut Checker<'a>,
        subst: HashMap<String, Ty>,
        ret: Ty,
        is_pure: bool,
    ) -> Self {
        Self {
            ck: checker,
            subst,
            scopes: vec![HashMap::new()],
            vars: HashMap::new(),
            packs: HashMap::new(),
            consts: HashMap::new(),
            ret,
            loop_depth: 0,
            is_pure,
            joined: HashSet::new(),
            future_alias: HashMap::new(),
        }
    }

    fn resolve_type(&mut self, te: &TypeExpr) -> Ty {
        self.ck.resolve_type_expr(te, &self.subst)
    }

    fn error(&mut self, code: &'static str, msg: impl Into<String>, span: Span) -> TExpr {
        self.ck.diags.items.push(Diagnostic::error(code, msg, span));
        TExpr {
            kind: TExprKind::Void,
            ty: Ty::Void,
            span,
            constant: None,
        }
    }

    fn pure_error(&mut self, message: impl Into<String>, span: Span) {
        self.ck.diags.items.push(
            Diagnostic::error("E0421", message, span)
                .note("`pure fn` may only call other `pure` functions and may not mutate shared state")
                .help("remove the operation, or drop `pure` from the declaration"),
        );
    }

    fn pure_write_allowed(&self, target: &TExpr) -> bool {
        match &target.kind {
            TExprKind::Local(_) => true,
            TExprKind::Field {
                base, through_ref, ..
            } => !*through_ref && !matches!(self.ck.resolve_ty(&base.ty), Ty::Ref(_)),
            TExprKind::Index { base, .. } | TExprKind::BufIndex { base, .. } => {
                matches!(self.ck.resolve_ty(&base.ty), Ty::Array(_, _))
            }
            _ => false,
        }
    }

    fn future_root(&self, var: VarId) -> VarId {
        let mut current = var;
        let mut guard = 0;
        while let Some(next) = self.future_alias.get(&current).copied() {
            if next == current || guard > 64 {
                break;
            }
            current = next;
            guard += 1;
        }
        current
    }

    fn lookup(&self, name: &str) -> Option<VarId> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(*v);
            }
        }
        None
    }

    fn var_ty(&self, id: VarId) -> Ty {
        self.vars
            .get(&id)
            .map(|(_, t)| self.ck.resolve_ty(t))
            .unwrap_or(Ty::Void)
    }

    fn define(&mut self, name: &str, ty: Ty) -> VarId {
        let id = self.ck.new_var();
        self.scopes.last_mut().unwrap().insert(name.to_string(), id);
        self.vars.insert(id, (name.to_string(), ty));
        id
    }

    fn coerce(&mut self, expr: TExpr, expected: &Ty, span: Span) -> TExpr {
        let actual = self.ck.resolve_ty(&expr.ty);
        let expected = self.ck.resolve_ty(expected);
        if actual == expected {
            return expr;
        }
        if let Ty::Infer(_) = expected {
            self.ck.unify(&expr.ty, &expected, span);
            return expr;
        }
        if let (Ty::Enum(actual_id), Ty::Enum(expected_id)) = (&actual, &expected) {
            if actual_id != expected_id {
                let actual_info = self.ck.program.enum_by_id(*actual_id).clone();
                let expected_info = self.ck.program.enum_by_id(*expected_id).clone();
                if actual_info.def_index == expected_info.def_index {
                    if let TExprKind::EnumNew {
                        variant, payload, ..
                    } = expr.kind.clone()
                    {
                        let payload = match (
                            payload,
                            expected_info
                                .variants
                                .get(variant)
                                .and_then(|v| v.payload.clone()),
                        ) {
                            (Some(p), Some(pty)) => Some(Box::new(self.coerce(*p, &pty, span))),
                            (p, _) => p,
                        };
                        return TExpr {
                            kind: TExprKind::EnumNew {
                                enum_id: *expected_id,
                                variant,
                                payload,
                            },
                            ty: expected,
                            span,
                            constant: None,
                        };
                    }
                }
            }
        }
        if let (Ty::Str, Ty::Ref(inner)) = (&actual, &expected) {
            if matches!(**inner, Ty::Int(IntKind::I8) | Ty::Int(IntKind::U8)) {
                return TExpr {
                    kind: TExprKind::Cast {
                        value: Box::new(expr),
                        to: expected.clone(),
                    },
                    ty: expected,
                    span,
                    constant: None,
                };
            }
        }
        if let (Ty::Str, Ty::Ptr(inner)) = (&actual, &expected) {
            if matches!(
                **inner,
                Ty::Int(IntKind::I8) | Ty::Int(IntKind::U8) | Ty::Void
            ) {
                return TExpr {
                    kind: TExprKind::Cast {
                        value: Box::new(expr),
                        to: expected.clone(),
                    },
                    ty: expected,
                    span,
                    constant: None,
                };
            }
        }
        if actual.is_numeric() && expected.is_numeric() {
            if let Some(value) = expr.constant.clone() {
                let cast = cast_const(value, &expected);
                return TExpr {
                    kind: TExprKind::Const(cast.clone()),
                    ty: expected,
                    span,
                    constant: Some(cast),
                };
            }
            return TExpr {
                kind: TExprKind::Cast {
                    value: Box::new(expr),
                    to: expected.clone(),
                },
                ty: expected,
                span,
                constant: None,
            };
        }
        if expected == Ty::Never {
            return expr;
        }
        let mut diag = Diagnostic::error(
            "E0308",
            format!("expected `{}`, found `{}`", expected, actual),
            span,
        );
        diag = diag.label(expr.span, format!("this is `{}`", actual));
        self.ck.diags.items.push(diag);
        expr
    }

    fn anchor_int_literal(
        &mut self,
        literal: &Expr,
        checked: TExpr,
        anchor: &Ty,
        span: Span,
    ) -> TExpr {
        let Some(value) = int_literal_value(literal) else {
            return checked;
        };
        let anchor = self.ck.resolve_ty(anchor);
        let Ty::Int(kind) = anchor else {
            return checked;
        };
        if !int_fits(&kind, value) {
            return checked;
        }
        self.coerce(checked, &Ty::Int(kind), span)
    }

    fn anchor_float_literal(
        &mut self,
        literal: &Expr,
        checked: TExpr,
        anchor: &Ty,
        span: Span,
    ) -> TExpr {
        if float_literal_value(literal).is_none() {
            return checked;
        }
        let anchor = self.ck.resolve_ty(anchor);
        let Ty::Float(kind) = anchor else {
            return checked;
        };
        self.coerce(checked, &Ty::Float(kind), span)
    }

    fn common_expr_ty(&self, a: &TExpr, b: &TExpr) -> Option<Ty> {
        let at = self.ck.resolve_ty(&a.ty);
        let bt = self.ck.resolve_ty(&b.ty);
        let mut ty = common_numeric_ty(&at, &bt)?;
        if matches!(ty, Ty::Int(_)) {
            for value in [&a.constant, &b.constant] {
                if let Some(ConstValue::Int(v)) = value {
                    ty = widen_int_const(ty, *v);
                }
            }
        }
        Some(ty)
    }

    fn check_block(&mut self, stmts: &[Stmt]) -> Vec<TStmt> {
        self.scopes.push(HashMap::new());
        let out = self.check_stmts(stmts);
        self.scopes.pop();
        out
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) -> Vec<TStmt> {
        let mut out = Vec::new();
        for stmt in stmts {
            self.check_stmt_into(stmt, &mut out);
        }
        out
    }

    fn check_stmt_into(&mut self, stmt: &Stmt, out: &mut Vec<TStmt>) {
        match stmt {
            Stmt::Var {
                name,
                ty,
                value,
                else_body,
                span,
                ..
            } => {
                let declared = ty.as_ref().map(|t| self.resolve_type(t));
                let mut checked = value.as_ref().map(|v| self.check_expr(v));
                if let Some(else_body) = else_body {
                    let Some(checked_value) = checked.take() else {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0300",
                            "`else` unwrapping needs an initializer",
                            *span,
                        ));
                        return;
                    };
                    let value_ty = self.ck.resolve_ty(&checked_value.ty);
                    let Ty::Enum(id) = value_ty else {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0324",
                            "`else` unwrapping expects an `Option(T)` or `Result(T, E)` value",
                            *span,
                        ));
                        return;
                    };
                    let info = self.ck.program.enum_by_id(id).clone();
                    let (ok_name, err_name) = match info.name.as_str() {
                        "Option" => ("Some", "None"),
                        "Result" => ("Fine", "Err"),
                        _ => {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0324",
                                "`else` unwrapping expects an `Option(T)` or `Result(T, E)` value",
                                *span,
                            ));
                            return;
                        }
                    };
                    let Some(ok_variant) = info.variants.iter().find(|v| v.name == ok_name) else {
                        return;
                    };
                    let Some(err_variant) = info.variants.iter().find(|v| v.name == err_name) else {
                        return;
                    };
                    let payload_ty = ok_variant.payload.clone().unwrap_or(Ty::Void);
                    let final_ty = if let Some(t) = &declared {
                        self.ck.unify(t, &payload_ty, *span);
                        self.ck.resolve_ty(t)
                    } else {
                        self.ck.resolve_ty(&payload_ty)
                    };
                    let else_checked = self.check_block(else_body);
                    let var = self.define(name, final_ty.clone());
                    let checked_value = self.coerce(checked_value, &Ty::Enum(id), *span);
                    out.push(TStmt::Var {
                        var,
                        name: name.clone(),
                        ty: final_ty,
                        value: Some(checked_value),
                        unwrap: Some(TUnwrap {
                            enum_id: id,
                            ok_variant: ok_variant.tag,
                            err_variant: err_variant.tag,
                            payload_ty,
                            else_body: else_checked,
                        }),
                        span: *span,
                    });
                    return;
                }
                let final_ty = match (&declared, &checked) {
                    (Some(t), Some(v)) => {
                        self.ck.unify(t, &v.ty, *span);
                        t.clone()
                    }
                    (Some(t), None) => t.clone(),
                    (None, Some(v)) => v.ty.clone(),
                    (None, None) => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0300",
                            "`var` needs a type or an initializer",
                            *span,
                        ));
                        Ty::Void
                    }
                };
                let final_ty = self.ck.resolve_ty(&final_ty);
                let var = self.define(name, final_ty.clone());
                let value = match (declared, checked.take()) {
                    (Some(t), Some(v)) => Some(self.coerce(v, &t, *span)),
                    (None, Some(v)) => Some(self.coerce(v, &final_ty, *span)),
                    _ => None,
                };
                if matches!(self.ck.resolve_ty(&final_ty), Ty::Future(_)) {
                    if let Some(value) = &value {
                        if let TExprKind::Local(root) = value.kind {
                            let root = self.future_root(root);
                            self.future_alias.insert(var, root);
                        }
                    }
                }
                out.push(TStmt::Var {
                    var,
                    name: name.clone(),
                    ty: final_ty,
                    value,
                    unwrap: None,
                    span: *span,
                });
            }
            Stmt::Assign {
                target,
                op,
                value,
                span,
            } => self.check_assign(target, *op, value, *span, out),
            Stmt::Expr(e) => {
                let e = self.check_expr(e);
                out.push(TStmt::Expr(e));
            }
            Stmt::Return { value, span } => {
                let checked = value.as_ref().map(|v| self.check_expr(v));
                let value = match checked {
                    Some(v) => {
                        let ret = self.ret.clone();
                        Some(self.coerce(v, &ret, *span))
                    }
                    None => None,
                };
                if !matches!(self.ck.resolve_ty(&self.ret), Ty::Void | Ty::Never) && value.is_none()
                {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0301",
                        "missing return value",
                        *span,
                    ));
                }
                out.push(TStmt::Return { value, span: *span });
            }
            Stmt::If {
                branches,
                else_body,
                span,
            } => {
                let mut else_body = else_body
                    .as_ref()
                    .map(|b| self.check_block(b))
                    .unwrap_or_default();
                for (cond, body) in branches.iter().rev() {
                    let cond_span = cond.span;
                    let cond = self.check_expr(cond);
                    let cond = self.coerce(cond, &Ty::Bool, cond_span);
                    let then_body = self.check_block(body);
                    else_body = vec![TStmt::If {
                        cond,
                        then_body,
                        else_body,
                        span: *span,
                    }];
                }
                out.extend(else_body);
            }
            Stmt::While { cond, body, span } => {
                let cond_span = cond.span;
                let cond = self.check_expr(cond);
                let cond = self.coerce(cond, &Ty::Bool, cond_span);
                self.loop_depth += 1;
                let body = self.check_block(body);
                self.loop_depth -= 1;
                out.push(TStmt::While {
                    cond,
                    body,
                    span: *span,
                });
            }
            Stmt::For {
                var,
                var_span,
                iter,
                body,
                span,
            } => {
                let (lo, hi) = self.check_range(iter);
                let lo = lo.map(|e| self.coerce(e, &Ty::usize(), *var_span));
                let hi = hi.map(|e| self.coerce(e, &Ty::usize(), *var_span));
                let (Some(lo), Some(hi)) = (lo, hi) else {
                    return;
                };
                self.scopes.push(HashMap::new());
                let vid = self.define(var, Ty::usize());
                self.loop_depth += 1;
                let body = self.check_stmts(body);
                self.loop_depth -= 1;
                self.scopes.pop();
                out.push(TStmt::ForRange {
                    var: vid,
                    lo,
                    hi,
                    body,
                    span: *span,
                });
            }
            Stmt::ParFor {
                var,
                var_span,
                iter,
                reduce,
                body,
                span,
            } => {
                let (lo, hi) = self.check_range(iter);
                let lo = lo.map(|e| self.coerce(e, &Ty::usize(), *var_span));
                let hi = hi.map(|e| self.coerce(e, &Ty::usize(), *var_span));
                let (Some(lo), Some(hi)) = (lo, hi) else {
                    return;
                };
                self.scopes.push(HashMap::new());
                let vid = self.define(var, Ty::usize());
                let reduce_var = reduce.as_ref().and_then(|r| self.lookup(&r.var));
                if let (Some(r), None) = (reduce, reduce_var) {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0413",
                        format!("reduction variable `{}` is not defined", r.var),
                        r.var_span,
                    ));
                }
                self.loop_depth += 1;
                let body = self.check_stmts(body);
                self.loop_depth -= 1;
                self.scopes.pop();
                let diags = crate::sem::race::check_par_for(
                    &body,
                    vid,
                    reduce_var,
                    &self.vars,
                    &self.ck.program,
                    *span,
                );
                self.ck.diags.items.extend(diags);
                out.push(TStmt::ParFor {
                    var: vid,
                    lo,
                    hi,
                    body,
                    span: *span,
                    reduce: reduce.as_ref().map(|r| (r.op, reduce_var.unwrap_or(0))),
                });
            }
            Stmt::ParBlock { tasks, span } => {
                let mut exprs = Vec::new();
                for t in tasks {
                    exprs.push(self.check_expr(t));
                }
                let diags =
                    crate::sem::race::check_par_block(&exprs, &self.vars, &self.ck.program, *span);
                self.ck.diags.items.extend(diags);
                out.push(TStmt::ParBlock {
                    tasks: exprs,
                    span: *span,
                });
            }
            Stmt::With {
                lock,
                name,
                name_span: _,
                body,
                span,
            } => {
                if self.is_pure {
                    self.pure_error("`with` is not allowed in a `pure` function", *span);
                }
                let lock = self.check_expr(lock);
                let lock_ty = self.ck.resolve_ty(&lock.ty);
                let Ty::Lock(elem) = lock_ty else {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0424",
                        format!("`with` expects a `lock`, found `{}`", lock.ty),
                        lock.span,
                    ));
                    return;
                };
                let elem = (*elem).clone();
                self.scopes.push(HashMap::new());
                let var = self.define(name, elem.clone());
                let body = self.check_stmts(body);
                self.scopes.pop();
                let mut escapes = Vec::new();
                scan_with_escapes(&body, 0, &mut escapes);
                for (escape_span, text) in escapes {
                    self.ck.diags.items.push(
                        Diagnostic::error(
                            "E0425",
                            format!("`{}` cannot escape a `with` block", text),
                            escape_span,
                        )
                        .note("a `with` block holds a lock until its end")
                        .help("move the control flow outside the block"),
                    );
                }
                out.push(TStmt::With {
                    lock,
                    var,
                    name: name.clone(),
                    ty: elem,
                    body,
                    span: *span,
                });
            }
            Stmt::Defer { body, span } => {
                let body = self.check_block(body);
                let mut escapes = Vec::new();
                scan_with_escapes(&body, 0, &mut escapes);
                for (escape_span, text) in escapes {
                    self.ck.diags.items.push(
                        Diagnostic::error(
                            "E0426",
                            format!("`{}` cannot escape a `defer` block", text),
                            escape_span,
                        )
                        .note("deferred statements run when the enclosing block exits")
                        .help("move the control flow outside the deferred statement"),
                    );
                }
                out.push(TStmt::Defer {
                    body,
                    span: *span,
                });
            }
            Stmt::StaticIf {
                branches,
                else_body,
                span,
            } => {
                let mut chosen: Option<&Vec<Stmt>> = None;
                let mut selected = false;
                for (cond, body) in branches {
                    let cond = self.check_expr(cond);
                    match cond.constant {
                        Some(ConstValue::Bool(true)) => {
                            chosen = Some(body);
                            selected = true;
                            break;
                        }
                        Some(ConstValue::Bool(false)) => {}
                        _ => {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0900",
                                "`static if` condition is not a compile-time constant",
                                cond.span,
                            ));
                            selected = true;
                            break;
                        }
                    }
                }
                if !selected {
                    if let Some(else_body) = else_body {
                        chosen = Some(else_body);
                    }
                }
                if let Some(body) = chosen {
                    let stmts = self.check_stmts(body);
                    out.extend(stmts);
                }
                let _ = span;
            }
            Stmt::StaticFor {
                var,
                var_span,
                iter,
                body,
                span,
            } => {
                let (lo, hi) = self.check_range(iter);
                let lo = lo.and_then(|e| e.constant.clone());
                let hi = hi.and_then(|e| e.constant.clone());
                let (Some(ConstValue::Int(lo)), Some(ConstValue::Int(hi))) = (lo, hi) else {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0902",
                        "`static for` requires a constant range",
                        *span,
                    ));
                    return;
                };
                for i in lo..hi {
                    self.scopes.push(HashMap::new());
                    let vid = self.define(var, Ty::i32());
                    self.consts.insert(vid, ConstValue::Int(i));
                    out.push(TStmt::Var {
                        var: vid,
                        name: var.clone(),
                        ty: Ty::i32(),
                        value: Some(TExpr {
                            kind: TExprKind::Const(ConstValue::Int(i)),
                            ty: Ty::i32(),
                            span: *var_span,
                            constant: Some(ConstValue::Int(i)),
                        }),
                        unwrap: None,
                        span: *var_span,
                    });
                    let stmts = self.check_stmts(body);
                    out.extend(stmts);
                    self.scopes.pop();
                }
            }
            Stmt::Match { value, arms, span } => {
                let mut value = self.check_expr(value);
                let mut ty = self.ck.resolve_ty(&value.ty);
                if let Ty::Ref(inner) = &ty {
                    if matches!(**inner, Ty::Enum(_)) {
                        let inner = (**inner).clone();
                        let value_span = value.span;
                        value = TExpr {
                            kind: TExprKind::Deref {
                                value: Box::new(value),
                            },
                            ty: inner.clone(),
                            span: value_span,
                            constant: None,
                        };
                        ty = inner;
                    }
                }
                let Ty::Enum(id) = ty else {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0325",
                        "`match` expects an enum value",
                        *span,
                    ));
                    return;
                };
                let info = self.ck.program.enum_by_id(id).clone();
                let mut groups: Vec<(String, Vec<&MatchArm>)> = Vec::new();
                let mut wildcard: Option<&MatchArm> = None;
                for arm in arms {
                    match &arm.pattern {
                        Pattern::Wildcard { .. } => {
                            wildcard = Some(arm);
                            break;
                        }
                        Pattern::Variant { name, .. } => {
                            if let Some(group) = groups.iter_mut().find(|(n, _)| n == name) {
                                group.1.push(arm);
                            } else {
                                groups.push((name.clone(), vec![arm]));
                            }
                        }
                    }
                }
                let mut checked_arms = Vec::new();
                for (variant_name, group_arms) in groups {
                    let first = group_arms[0];
                    let name_span = match &first.pattern {
                        Pattern::Variant { name_span, .. } => *name_span,
                        _ => first.span,
                    };
                    let Some(v) = info
                        .variants
                        .iter()
                        .find(|v| v.name == variant_name)
                        .cloned()
                    else {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0326",
                            format!("`{}` has no variant `{}`", info.name, variant_name),
                            name_span,
                        ));
                        continue;
                    };
                    let has_nested = group_arms.iter().any(|arm| {
                        matches!(
                            &arm.pattern,
                            Pattern::Variant {
                                nested: Some(_),
                                ..
                            }
                        )
                    });
                    let payload_is_enum = v
                        .payload
                        .as_ref()
                        .map(|t| matches!(self.ck.resolve_ty(t), Ty::Enum(_)))
                        .unwrap_or(false);
                    if has_nested && !payload_is_enum {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0327",
                            "nested patterns require an enum payload",
                            name_span,
                        ));
                        continue;
                    }
                    let needs_inner = has_nested || (group_arms.len() > 1 && payload_is_enum);
                    if !needs_inner {
                        for arm in group_arms {
                            let Pattern::Variant { bindings, .. } = &arm.pattern else {
                                continue;
                            };
                            let bound = match &v.payload {
                                Some(payload_ty) => {
                                    if bindings.len() != 1 {
                                        self.ck.diags.items.push(Diagnostic::error(
                                            "E0327",
                                            format!(
                                                "variant `{}` binds one value, found {}",
                                                variant_name,
                                                bindings.len()
                                            ),
                                            name_span,
                                        ));
                                        continue;
                                    }
                                    self.scopes.push(HashMap::new());
                                    let var = self.define(&bindings[0].0, payload_ty.clone());
                                    vec![(var, payload_ty.clone())]
                                }
                                None => {
                                    if !bindings.is_empty() {
                                        self.ck.diags.items.push(Diagnostic::error(
                                            "E0327",
                                            format!(
                                                "variant `{}` does not bind a value",
                                                variant_name
                                            ),
                                            name_span,
                                        ));
                                    }
                                    Vec::new()
                                }
                            };
                            let body = self.check_stmts(&arm.body);
                            if v.payload.is_some() {
                                self.scopes.pop();
                            }
                            checked_arms.push(TMatchArm {
                                variant: Some(v.tag),
                                bindings: bound,
                                body,
                                span: arm.span,
                            });
                        }
                        continue;
                    }
                    let Some(payload_ty) = v.payload.clone() else {
                        for arm in group_arms {
                            let Pattern::Variant { bindings, .. } = &arm.pattern else {
                                continue;
                            };
                            if !bindings.is_empty() {
                                self.ck.diags.items.push(Diagnostic::error(
                                    "E0327",
                                    format!("variant `{}` does not bind a value", variant_name),
                                    name_span,
                                ));
                                continue;
                            }
                            let body = self.check_stmts(&arm.body);
                            checked_arms.push(TMatchArm {
                                variant: Some(v.tag),
                                bindings: Vec::new(),
                                body,
                                span: arm.span,
                            });
                        }
                        continue;
                    };
                    self.scopes.push(HashMap::new());
                    let temp_name = format!("__oc_match_{}", self.ck.new_var());
                    let var = self.define(&temp_name, payload_ty.clone());
                    let mut inner_arms = Vec::new();
                    for arm in group_arms {
                        match &arm.pattern {
                            Pattern::Variant {
                                bindings,
                                nested: Some(inner_pattern),
                                ..
                            } => {
                                if !bindings.is_empty() {
                                    self.ck.diags.items.push(Diagnostic::error(
                                        "E0327",
                                        "a nested pattern cannot bind the outer payload",
                                        name_span,
                                    ));
                                    continue;
                                }
                                inner_arms.push(MatchArm {
                                    pattern: (**inner_pattern).clone(),
                                    body: arm.body.clone(),
                                    span: arm.span,
                                });
                            }
                            Pattern::Variant {
                                bindings,
                                nested: None,
                                ..
                            } => {
                                if bindings.len() != 1 {
                                    self.ck.diags.items.push(Diagnostic::error(
                                        "E0327",
                                        format!(
                                            "variant `{}` binds one value, found {}",
                                            variant_name,
                                            bindings.len()
                                        ),
                                        name_span,
                                    ));
                                    continue;
                                }
                                let mut body = Vec::new();
                                body.push(Stmt::Var {
                                    name: bindings[0].0.clone(),
                                    name_span: bindings[0].1,
                                    ty: None,
                                    value: Some(Expr {
                                        kind: ExprKind::Var(temp_name.clone()),
                                        span: bindings[0].1,
                                    }),
                                    else_body: None,
                                    span: bindings[0].1,
                                });
                                body.extend(arm.body.iter().cloned());
                                inner_arms.push(MatchArm {
                                    pattern: Pattern::Wildcard { span: arm.span },
                                    body,
                                    span: arm.span,
                                });
                            }
                            Pattern::Wildcard { .. } => {}
                        }
                    }
                    inner_arms.push(MatchArm {
                        pattern: Pattern::Wildcard { span: first.span },
                        body: wildcard
                            .map(|arm| arm.body.clone())
                            .unwrap_or_else(|| vec![Stmt::Pass { span: first.span }]),
                        span: first.span,
                    });
                    let inner_stmt = Stmt::Match {
                        value: Expr {
                            kind: ExprKind::Var(temp_name),
                            span: first.span,
                        },
                        arms: inner_arms,
                        span: first.span,
                    };
                    let body = self.check_stmts(&[inner_stmt]);
                    self.scopes.pop();
                    checked_arms.push(TMatchArm {
                        variant: Some(v.tag),
                        bindings: vec![(var, payload_ty)],
                        body,
                        span: first.span,
                    });
                }
                if let Some(arm) = wildcard {
                    let body = self.check_stmts(&arm.body);
                    checked_arms.push(TMatchArm {
                        variant: None,
                        bindings: Vec::new(),
                        body,
                        span: arm.span,
                    });
                }
                out.push(TStmt::Match {
                    value,
                    enum_id: id,
                    arms: checked_arms,
                    span: *span,
                });
            }
            Stmt::Break { span } => {
                if self.loop_depth == 0 {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0303",
                        "`break` outside of a loop",
                        *span,
                    ));
                }
                out.push(TStmt::Break { span: *span });
            }
            Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0303",
                        "`continue` outside of a loop",
                        *span,
                    ));
                }
                out.push(TStmt::Continue { span: *span });
            }
            Stmt::Pass { .. } => {}
            Stmt::Assert { cond, span } => {
                let cond = self.check_expr(cond);
                let cond = self.coerce(cond, &Ty::Bool, *span);
                out.push(TStmt::Assert { cond, span: *span });
            }
            Stmt::StaticAssert { cond, span } => {
                let cond_span = cond.span;
                let checked = self.check_expr(cond);
                let checked = self.coerce(checked, &Ty::Bool, *span);
                if self.ck.resolve_ty(&checked.ty) != Ty::Bool {
                    return;
                }
                match checked.constant {
                    Some(ConstValue::Bool(true)) => {}
                    Some(ConstValue::Bool(false)) => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0903",
                            "static assertion failed",
                            cond_span,
                        ));
                    }
                    _ => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0903",
                            "`static assert` condition is not a compile-time constant",
                            cond_span,
                        ));
                    }
                }
            }
        }
    }

    fn check_assign(
        &mut self,
        target: &Expr,
        op: AssignOp,
        value: &Expr,
        span: Span,
        out: &mut Vec<TStmt>,
    ) {
        if let ExprKind::Var(name) = &target.kind {
            if let Some(var) = self.lookup(name) {
                let ty = self.var_ty(var);
                self.consts.remove(&var);
                let rhs = self.check_expr(value);
                let rhs = self.coerce(rhs, &ty, span);
                if matches!(self.ck.resolve_ty(&ty), Ty::Future(_)) {
                    let root = self.future_root(var);
                    self.joined.remove(&root);
                    self.future_alias.remove(&var);
                    if let TExprKind::Local(source) = &rhs.kind {
                        let source = self.future_root(*source);
                        self.future_alias.insert(var, source);
                    }
                }
                out.push(TStmt::Assign {
                    target: TExpr {
                        kind: TExprKind::Local(var),
                        ty: ty.clone(),
                        span: target.span,
                        constant: None,
                    },
                    op,
                    value: rhs,
                    span,
                });
                return;
            }
            self.ck.diags.items.push(
                Diagnostic::error("E0304", format!("unknown variable `{}`", name), target.span)
                    .help(format!("declare it with `var {} = ...`", name)),
            );
            return;
        }
        if let ExprKind::Index { base, index } = &target.kind {
            let base = self.check_expr(base);
            let index = self.check_expr(index);
            let base_ty = deref_vec(&self.ck.resolve_ty(&base.ty));
            let elem_ty = match &base_ty {
                Ty::Vector(elem) => (**elem).clone(),
                Ty::Array(elem, _) => (**elem).clone(),
                Ty::Slice(elem) => (**elem).clone(),
                Ty::Ptr(elem) => (**elem).clone(),
                Ty::Ref(elem) => (**elem).clone(),
                other => {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0308",
                        format!("cannot index a value of type `{}`", other),
                        target.span,
                    ));
                    Ty::Void
                }
            };
            let index = self.coerce(index, &Ty::usize(), span);
            let lvalue = match &base_ty {
                Ty::Slice(_) => TExpr {
                    kind: TExprKind::SliceGet {
                        slice: Box::new(base),
                        index: Box::new(index),
                        elem: elem_ty.clone(),
                    },
                    ty: elem_ty.clone(),
                    span: target.span,
                    constant: None,
                },
                Ty::Ref(_) => TExpr {
                    kind: TExprKind::BufIndex {
                        base: Box::new(base),
                        index: Box::new(index),
                        elem: elem_ty.clone(),
                    },
                    ty: elem_ty.clone(),
                    span: target.span,
                    constant: None,
                },
                _ => TExpr {
                    kind: TExprKind::Index {
                        base: Box::new(base),
                        index: Box::new(index),
                    },
                    ty: elem_ty.clone(),
                    span: target.span,
                    constant: None,
                },
            };
            let rhs = self.check_expr(value);
            let rhs = self.coerce(rhs, &elem_ty, span);
            if self.is_pure && !self.pure_write_allowed(&lvalue) {
                self.pure_error(
                    "`pure` function cannot mutate through a reference or vector",
                    span,
                );
            }
            out.push(TStmt::Assign {
                target: lvalue,
                op,
                value: rhs,
                span,
            });
            return;
        }
        let lvalue = self.check_expr(target);
        let ty = self.ck.resolve_ty(&lvalue.ty);
        let rhs = self.check_expr(value);
        let rhs = self.coerce(rhs, &ty, span);
        if self.is_pure && !self.pure_write_allowed(&lvalue) {
            self.pure_error("`pure` function cannot mutate shared state", span);
        }
        out.push(TStmt::Assign {
            target: lvalue,
            op,
            value: rhs,
            span,
        });
    }

    fn check_range(&mut self, iter: &Expr) -> (Option<TExpr>, Option<TExpr>) {
        if let ExprKind::Call { callee, args } = &iter.kind {
            if let ExprKind::Var(name) = &callee.kind {
                if name == "range" {
                    match args.len() {
                        1 => {
                            let hi = self.check_expr(&args[0]);
                            let zero = TExpr {
                                kind: TExprKind::Const(ConstValue::Int(0)),
                                ty: hi.ty.clone(),
                                span: args[0].span,
                                constant: Some(ConstValue::Int(0)),
                            };
                            return (Some(zero), Some(hi));
                        }
                        2 => {
                            let lo = self.check_expr(&args[0]);
                            let hi = self.check_expr(&args[1]);
                            return (Some(lo), Some(hi));
                        }
                        _ => {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0305",
                                "`range` expects one or two arguments",
                                iter.span,
                            ));
                            return (None, None);
                        }
                    }
                }
            }
        }
        self.ck.diags.items.push(Diagnostic::error(
            "E0306",
            "loops currently require `range(...)`",
            iter.span,
        ));
        (None, None)
    }

    fn check_expr(&mut self, expr: &Expr) -> TExpr {
        match &expr.kind {
            ExprKind::Int(v) => {
                let c = ConstValue::Int(*v);
                let ty = match default_int_ty(*v) {
                    Some(ty) => ty,
                    None => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0308",
                            "integer literal is out of range",
                            expr.span,
                        ));
                        Ty::Int(IntKind::I64)
                    }
                };
                TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty,
                    span: expr.span,
                    constant: Some(c),
                }
            }
            ExprKind::Float(v) => {
                let c = ConstValue::Float(*v);
                TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty: Ty::f64(),
                    span: expr.span,
                    constant: Some(c),
                }
            }
            ExprKind::Str(v) => {
                let c = ConstValue::Str(v.clone());
                TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty: Ty::Str,
                    span: expr.span,
                    constant: Some(c),
                }
            }
            ExprKind::Rune(v) => {
                let c = ConstValue::Rune(*v);
                TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty: Ty::Rune,
                    span: expr.span,
                    constant: Some(c),
                }
            }
            ExprKind::Bool(v) => {
                let c = ConstValue::Bool(*v);
                TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty: Ty::Bool,
                    span: expr.span,
                    constant: Some(c),
                }
            }
            ExprKind::Var(name) => self.check_var(name, expr.span),
            ExprKind::Unary(op, value) => {
                if *op == UnOp::Neg {
                    if let ExprKind::Int(raw) = &value.kind {
                        let negated = -raw;
                        let ty = match default_int_ty(negated) {
                            Some(ty) => ty,
                            None => {
                                self.ck.diags.items.push(Diagnostic::error(
                                    "E0308",
                                    "integer literal is out of range",
                                    expr.span,
                                ));
                                Ty::Int(IntKind::I64)
                            }
                        };
                        let c = ConstValue::Int(negated);
                        return TExpr {
                            kind: TExprKind::Const(c.clone()),
                            ty,
                            span: expr.span,
                            constant: Some(c),
                        };
                    }
                }
                let value = self.check_expr(value);
                let ty = match op {
                    UnOp::Neg => value.ty.clone(),
                    UnOp::Not => Ty::Bool,
                    UnOp::BitNot => value.ty.clone(),
                };
                let out = TExpr {
                    kind: TExprKind::Unary(*op, Box::new(value)),
                    ty,
                    span: expr.span,
                    constant: None,
                };
                let constant = self.ck.fold(&out);
                TExpr { constant, ..out }
            }
            ExprKind::Binary(op, lhs, rhs) => self.check_binary(*op, lhs, rhs, expr.span),
            ExprKind::Call { callee, args } => self.check_call(callee, args, expr.span),
            ExprKind::Index { base, index } => {
                let base = self.check_expr(base);
                let index = self.check_expr(index);
                let base_ty = self.ck.resolve_ty(&base.ty);
                let base_ty = deref_vec(&base_ty);
                match base_ty {
                    Ty::Tuple(items) => {
                        let Some(ConstValue::Int(i)) = index.constant else {
                            return self.error(
                                "E0327",
                                "variadic pack indices must be compile-time constants",
                                index.span,
                            );
                        };
                        if i < 0 || i as usize >= items.len() {
                            return self.error(
                                "E0307",
                                "variadic pack index is out of bounds",
                                index.span,
                            );
                        }
                        match &base.kind {
                            TExprKind::Tuple(values) => values[i as usize].clone(),
                            _ => self.error(
                                "E0327",
                                "variadic pack value is not available here",
                                base.span,
                            ),
                        }
                    }
                    Ty::Vector(elem) => {
                        let index = self.coerce(index, &Ty::usize(), expr.span);
                        TExpr {
                            kind: TExprKind::VectorGet {
                                elem: (*elem).clone(),
                                vec: Box::new(base),
                                index: Box::new(index),
                            },
                            ty: (*elem).clone(),
                            span: expr.span,
                            constant: None,
                        }
                    }
                    Ty::Array(elem, len) => {
                        if let Some(ConstValue::Int(i)) = index.constant {
                            if i < 0 || i as usize >= len {
                                self.ck.diags.items.push(Diagnostic::error(
                                    "E0307",
                                    "array index is out of bounds",
                                    index.span,
                                ));
                            }
                        }
                        TExpr {
                            kind: TExprKind::Index {
                                base: Box::new(base),
                                index: Box::new(index),
                            },
                            ty: (*elem).clone(),
                            span: expr.span,
                            constant: None,
                        }
                    }
                    Ty::Slice(elem) => {
                        let index = self.coerce(index, &Ty::usize(), expr.span);
                        TExpr {
                            kind: TExprKind::SliceGet {
                                slice: Box::new(base),
                                index: Box::new(index),
                                elem: (*elem).clone(),
                            },
                            ty: (*elem).clone(),
                            span: expr.span,
                            constant: None,
                        }
                    }
                    Ty::Ptr(elem) => {
                        let index = self.coerce(index, &Ty::usize(), expr.span);
                        TExpr {
                            kind: TExprKind::Index {
                                base: Box::new(base),
                                index: Box::new(index),
                            },
                            ty: (*elem).clone(),
                            span: expr.span,
                            constant: None,
                        }
                    }
                    Ty::Ref(elem) => {
                        let index = self.coerce(index, &Ty::usize(), expr.span);
                        TExpr {
                            kind: TExprKind::BufIndex {
                                base: Box::new(base),
                                index: Box::new(index),
                                elem: (*elem).clone(),
                            },
                            ty: (*elem).clone(),
                            span: expr.span,
                            constant: None,
                        }
                    }
                    other => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0308",
                            format!("cannot index a value of type `{}`", other),
                            expr.span,
                        ));
                        TExpr {
                            kind: TExprKind::Void,
                            ty: Ty::Void,
                            span: expr.span,
                            constant: None,
                        }
                    }
                }
            }
            ExprKind::Member {
                base,
                name,
                name_span,
            } => self.check_member(base, name, *name_span, expr.span),
            ExprKind::Cast { value, ty } => {
                let to = self.resolve_type(ty);
                let value = self.check_expr(value);
                let out = TExpr {
                    kind: TExprKind::Cast {
                        value: Box::new(value),
                        to: to.clone(),
                    },
                    ty: to,
                    span: expr.span,
                    constant: None,
                };
                let constant = self.ck.fold(&out);
                TExpr { constant, ..out }
            }
            ExprKind::Make { ty, args, span } => self.check_make(ty, args, *span),
            ExprKind::List(values) => self.check_list(values, expr.span),
            ExprKind::VecLiteral { elem, values } => {
                self.check_vec_literal(elem, values, expr.span)
            }
            ExprKind::ListComp {
                value,
                var,
                var_span,
                iter,
            } => self.check_list_comp(value, var, *var_span, iter, expr.span),
            ExprKind::Spawn(inner) => {
                if self.is_pure {
                    self.pure_error("`spawn` is not allowed in a `pure` function", expr.span);
                }
                let inner = self.check_expr(inner);
                let ty = Ty::Future(Box::new(inner.ty.clone()));
                TExpr {
                    kind: TExprKind::Spawn(Box::new(inner)),
                    ty,
                    span: expr.span,
                    constant: None,
                }
            }
            ExprKind::Try(inner) => {
                let value = self.check_expr(inner);
                let ty = self.ck.resolve_ty(&value.ty);
                let Ty::Enum(id) = ty else {
                    return self.error("E0323", "`?` expects a `Result(T, E)` value", expr.span);
                };
                let info = self.ck.program.enum_by_id(id).clone();
                if info.name != "Result" {
                    return self.error("E0323", "`?` expects a `Result(T, E)` value", expr.span);
                }
                let Some(ok) = info.variants.iter().find(|v| v.name == "Fine") else {
                    return self.error("E0323", "`Result` has no `Fine` variant", expr.span);
                };
                let Some(err) = info.variants.iter().find(|v| v.name == "Err") else {
                    return self.error("E0323", "`Result` has no `Err` variant", expr.span);
                };
                let ok_ty = ok.payload.clone().unwrap_or(Ty::Void);
                let err_ty = err.payload.clone().unwrap_or(Ty::Void);
                let ret = self.ck.resolve_ty(&self.ret);
                let mut ret_enum_id = id;
                let mut ret_err_variant = err.tag;
                let mut ok_result = false;
                if let Ty::Enum(ret_id) = ret {
                    let ret_info = self.ck.program.enum_by_id(ret_id).clone();
                    if ret_info.name == "Result" {
                        if let Some(ret_err) = ret_info.variants.iter().find(|v| v.name == "Err") {
                            let ret_err_ty = ret_err.payload.clone().unwrap_or(Ty::Void);
                            if self.ck.unify(&err_ty, &ret_err_ty, expr.span) {
                                ret_enum_id = ret_id;
                                ret_err_variant = ret_err.tag;
                                ok_result = true;
                            }
                        }
                    }
                }
                if !ok_result {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0323",
                        "`?` can only be used in a function returning a `Result` with the same error type",
                        expr.span,
                    ));
                }
                TExpr {
                    kind: TExprKind::Try {
                        value: Box::new(value),
                        enum_id: id,
                        ok_variant: ok.tag,
                        err_variant: err.tag,
                        ret_enum_id,
                        ret_err_variant,
                        err_ty,
                    },
                    ty: ok_ty,
                    span: expr.span,
                    constant: None,
                }
            }
            ExprKind::Static(inner) => self.check_expr(inner),
            ExprKind::Spread(inner) => {
                let _ = self.check_expr(inner);
                self.error(
                    "E0326",
                    "`...` can only expand a variadic pack in a call argument list",
                    expr.span,
                )
            }
        }
    }

    fn check_var(&mut self, name: &str, span: Span) -> TExpr {
        if let Some(var) = self.lookup(name) {
            if let Some(elems) = self.packs.get(&var).cloned() {
                let mut items = Vec::new();
                let mut tys = Vec::new();
                for elem in elems {
                    let ty = self.var_ty(elem);
                    tys.push(ty.clone());
                    items.push(TExpr {
                        kind: TExprKind::Local(elem),
                        ty,
                        span,
                        constant: None,
                    });
                }
                return TExpr {
                    kind: TExprKind::Tuple(items),
                    ty: Ty::Tuple(tys),
                    span,
                    constant: None,
                };
            }
            let ty = self.var_ty(var);
            let root = self.future_root(var);
            if self.joined.contains(&root) {
                self.ck.diags.items.push(
                    Diagnostic::error(
                        "E0423",
                        format!("future `{}` was used after it was joined", name),
                        span,
                    )
                    .label(span, "this future has already been consumed")
                    .help("store the result of `join()` in a variable instead"),
                );
            }
            let constant = self.consts.get(&var).cloned();
            return TExpr {
                kind: TExprKind::Local(var),
                ty,
                span,
                constant,
            };
        }
        if name == "None" {
            if let Some(ctor) = self.check_variant_ctor(name, &[], span) {
                return ctor;
            }
        }
        if let Some((ty, value)) = self.ck.check_const_named(name, span) {
            return TExpr {
                kind: TExprKind::Const(value.clone()),
                ty,
                span,
                constant: Some(value),
            };
        }
        if self.ck.fn_names.contains_key(name) {
            return self.check_fn_value(name, span);
        }
        if self.subst.contains_key(name) {
            let ty = self.subst.get(name).cloned().unwrap();
            return TExpr {
                kind: TExprKind::Const(ConstValue::Unit),
                ty,
                span,
                constant: None,
            };
        }
        self.ck.diags.items.push(
            Diagnostic::error("E0202", format!("unknown name `{}`", name), span)
                .help("declare it with `var` or check the spelling"),
        );
        TExpr {
            kind: TExprKind::Void,
            ty: Ty::Void,
            span,
            constant: None,
        }
    }

    fn check_fn_value(&mut self, name: &str, span: Span) -> TExpr {
        let candidates = self.ck.fn_names.get(name).cloned().unwrap_or_default();
        let Some(def_idx) = candidates
            .iter()
            .copied()
            .find(|idx| self.ck.fn_defs[*idx].generics.is_empty())
        else {
            return self.error(
                "E0311",
                format!("generic function `{}` cannot be used as a value", name),
                span,
            );
        };
        let id = match self.ck.instantiate_fn(def_idx, Vec::new()) {
            Ok(id) => id,
            Err(()) => {
                return TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                };
            }
        };
        let func = self.ck.program.fn_by_id(id).clone();
        let ty = Ty::Fn(
            func.params.iter().map(|p| p.ty.clone()).collect(),
            Box::new(func.ret.clone()),
        );
        TExpr {
            kind: TExprKind::FnRef(id),
            ty,
            span,
            constant: None,
        }
    }

    fn check_err_message(&mut self, args: &[Expr], span: Span) -> TExpr {
        let Some(error_idx) = self.ck.enum_names.get("Err").copied() else {
            return self.error("E0328", "builtin `Error` is not available", span);
        };
        let Some(payload) = self.check_enum_variant(error_idx, "Message", args, span) else {
            return self.error("E0321", "invalid `Err.Message` constructor", span);
        };
        let Some(result_idx) = self.ck.enum_names.get("Result").copied() else {
            return self.error("E0328", "`Result` is not available", span);
        };
        let success = self.ck.fresh_infer();
        let ty = self.ck.instantiate_enum(result_idx, vec![success, payload.ty.clone()]);
        let Ty::Enum(id) = self.ck.resolve_ty(&ty) else {
            return self.error("E0321", "invalid `Err.Message` constructor", span);
        };
        let info = self.ck.program.enum_by_id(id).clone();
        let Some(variant) = info.variants.iter().find(|v| v.name == "Err").cloned() else {
            return self.error("E0328", "`Result` has no `Err` variant", span);
        };
        TExpr {
            kind: TExprKind::EnumNew {
                enum_id: id,
                variant: variant.tag,
                payload: Some(Box::new(payload)),
            },
            ty: Ty::Enum(id),
            span,
            constant: None,
        }
    }

    fn check_variant_ctor(&mut self, name: &str, args: &[Expr], span: Span) -> Option<TExpr> {
        let (enum_name, variant_name, needs_payload) = match name {
            "Some" => ("Option", "Some", true),
            "None" => ("Option", "None", false),
            "Fine" => ("Result", "Fine", true),
            "Err" => ("Result", "Err", true),
            _ => return None,
        };
        let def_idx = self.ck.enum_names.get(enum_name).copied()?;
        if needs_payload && args.len() != 1 {
            self.ck.diags.items.push(Diagnostic::error(
                "E0321",
                format!("`{}` expects 1 argument, found {}", name, args.len()),
                span,
            ));
            return Some(self.error("E0321", "invalid enum constructor", span));
        }
        if !needs_payload && !args.is_empty() {
            self.ck.diags.items.push(Diagnostic::error(
                "E0321",
                format!("`{}` takes no arguments", name),
                span,
            ));
            return Some(self.error("E0321", "invalid enum constructor", span));
        }
        let checked = if let Some(arg) = args.first() {
            Some(self.check_expr(arg))
        } else {
            None
        };
        let type_args = match name {
            "Some" => vec![checked.as_ref().map(|e| e.ty.clone()).unwrap_or(Ty::Void)],
            "None" => vec![self.ck.fresh_infer()],
            "Fine" => vec![
                checked.as_ref().map(|e| e.ty.clone()).unwrap_or(Ty::Void),
                self.ck.fresh_infer(),
            ],
            "Err" => vec![
                self.ck.fresh_infer(),
                checked.as_ref().map(|e| e.ty.clone()).unwrap_or(Ty::Void),
            ],
            _ => return None,
        };
        let ty = self.ck.instantiate_enum(def_idx, type_args);
        let Ty::Enum(id) = self.ck.resolve_ty(&ty) else {
            return Some(self.error("E0321", "invalid enum constructor", span));
        };
        let info = self.ck.program.enum_by_id(id).clone();
        let Some(variant) = info
            .variants
            .iter()
            .find(|v| v.name == variant_name)
            .cloned()
        else {
            return Some(self.error("E0321", "invalid enum constructor", span));
        };
        let payload = match (checked, variant.payload.clone()) {
            (Some(value), Some(payload_ty)) => {
                Some(Box::new(self.coerce(value, &payload_ty, span)))
            }
            (None, None) => None,
            (value, _) => value.map(Box::new),
        };
        Some(TExpr {
            kind: TExprKind::EnumNew {
                enum_id: id,
                variant: variant.tag,
                payload,
            },
            ty: Ty::Enum(id),
            span,
            constant: None,
        })
    }

    fn check_enum_variant(
        &mut self,
        def_idx: usize,
        variant_name: &str,
        args: &[Expr],
        span: Span,
    ) -> Option<TExpr> {
        let def = self.ck.enum_defs.get(def_idx).cloned()?;
        let targs: Vec<Ty> = (0..def.generics.len())
            .map(|_| self.ck.fresh_infer())
            .collect();
        let ty = self.ck.instantiate_enum(def_idx, targs);
        let Ty::Enum(id) = self.ck.resolve_ty(&ty) else {
            return Some(self.error("E0321", "invalid enum constructor", span));
        };
        let info = self.ck.program.enum_by_id(id).clone();
        let Some(variant) = info
            .variants
            .iter()
            .find(|v| v.name == variant_name)
            .cloned()
        else {
            return None;
        };
        let payload = match variant.payload.clone() {
            Some(payload_ty) => {
                if args.len() != 1 {
                    return Some(self.error(
                        "E0321",
                        format!(
                            "`{}.{}` expects 1 argument, found {}",
                            info.name,
                            variant_name,
                            args.len()
                        ),
                        span,
                    ));
                }
                let value = self.check_expr(&args[0]);
                self.ck.unify(&payload_ty, &value.ty, span);
                Some(Box::new(self.coerce(value, &payload_ty, span)))
            }
            None => {
                if !args.is_empty() {
                    return Some(self.error(
                        "E0321",
                        format!("`{}.{}` takes no arguments", info.name, variant_name),
                        span,
                    ));
                }
                None
            }
        };
        Some(TExpr {
            kind: TExprKind::EnumNew {
                enum_id: id,
                variant: variant.tag,
                payload,
            },
            ty: Ty::Enum(id),
            span,
            constant: None,
        })
    }

    fn check_binary(&mut self, op: BinOp, lhs: &Expr, rhs: &Expr, span: Span) -> TExpr {
        if op == BinOp::Is {
            let a = self.expr_to_ty(lhs);
            let b = self.expr_to_ty(rhs);
            let c = ConstValue::Bool(self.ck.resolve_ty(&a) == self.ck.resolve_ty(&b));
            return TExpr {
                kind: TExprKind::Const(c.clone()),
                ty: Ty::Bool,
                span,
                constant: Some(c),
            };
        }
        let mut a = self.check_expr(lhs);
        let mut b = self.check_expr(rhs);
        if int_literal_value(rhs).is_some() {
            let anchor = a.ty.clone();
            b = self.anchor_int_literal(rhs, b, &anchor, span);
        }
        if int_literal_value(lhs).is_some() {
            let anchor = b.ty.clone();
            a = self.anchor_int_literal(lhs, a, &anchor, span);
        }
        if float_literal_value(rhs).is_some() {
            let anchor = a.ty.clone();
            b = self.anchor_float_literal(rhs, b, &anchor, span);
        }
        if float_literal_value(lhs).is_some() {
            let anchor = b.ty.clone();
            a = self.anchor_float_literal(lhs, a, &anchor, span);
        }
        let at = self.ck.resolve_ty(&a.ty);
        let bt = self.ck.resolve_ty(&b.ty);
        if matches!(at, Ty::Ptr(_)) && bt.is_int() && matches!(op, BinOp::Add | BinOp::Sub) {
            return TExpr {
                kind: TExprKind::Binary(op, Box::new(a), Box::new(b)),
                ty: at,
                span,
                constant: None,
            };
        }
        if at.is_int() && matches!(bt, Ty::Ptr(_)) && op == BinOp::Add {
            return TExpr {
                kind: TExprKind::Binary(op, Box::new(a), Box::new(b)),
                ty: bt,
                span,
                constant: None,
            };
        }
        let (a, b, result_ty) = match op {
            BinOp::And | BinOp::Or => {
                let a = self.coerce(a, &Ty::Bool, span);
                let b = self.coerce(b, &Ty::Bool, span);
                (a, b, Ty::Bool)
            }
            BinOp::Eq | BinOp::Ne => {
                let t = self
                    .common_expr_ty(&a, &b)
                    .unwrap_or_else(|| self.ck.resolve_ty(&at));
                let a = self.coerce(a, &t, span);
                let b = self.coerce(b, &t, span);
                (a, b, Ty::Bool)
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let t = self
                    .common_expr_ty(&a, &b)
                    .unwrap_or_else(|| self.ck.resolve_ty(&at));
                let a = self.coerce(a, &t, span);
                let b = self.coerce(b, &t, span);
                (a, b, Ty::Bool)
            }
            BinOp::Add if at == Ty::Str && bt == Ty::Str => (a, b, Ty::Str),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                let t = self
                    .common_expr_ty(&a, &b)
                    .unwrap_or_else(|| self.ck.resolve_ty(&at));
                let a = self.coerce(a, &t, span);
                let b = self.coerce(b, &t, span);
                (a, b, t)
            }
            BinOp::Shl | BinOp::Shr => {
                let t = if at == Ty::Infer(0) {
                    bt.clone()
                } else {
                    at.clone()
                };
                let a = self.coerce(a, &t, span);
                let b = self.coerce(b, &t, span);
                (a, b, t)
            }
            _ => {
                let t = self
                    .common_expr_ty(&a, &b)
                    .unwrap_or_else(|| self.ck.resolve_ty(&at));
                let a = self.coerce(a, &t, span);
                let b = self.coerce(b, &t, span);
                (a, b, t)
            }
        };
        let out = TExpr {
            kind: TExprKind::Binary(op, Box::new(a), Box::new(b)),
            ty: result_ty,
            span,
            constant: None,
        };
        let constant = self.ck.fold(&out);
        TExpr { constant, ..out }
    }

    fn check_member(&mut self, base: &Expr, name: &str, name_span: Span, span: Span) -> TExpr {
        if let ExprKind::Var(root) = &base.kind {
            if root == "target" {
                let value = match name {
                    "os" => Some(self.ck.target.os.clone()),
                    "arch" => Some(self.ck.target.arch.clone()),
                    _ => None,
                };
                if let Some(value) = value {
                    let c = ConstValue::Str(value);
                    return TExpr {
                        kind: TExprKind::Const(c.clone()),
                        ty: Ty::Str,
                        span,
                        constant: Some(c),
                    };
                }
            }
            if let Some(def_idx) = self.ck.enum_names.get(root).copied() {
                if !self.ck.enum_defs[def_idx].generics.is_empty() {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0214",
                        format!("enum `{}` requires type arguments", root),
                        base.span,
                    ));
                    return TExpr {
                        kind: TExprKind::Void,
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                let ty = self.ck.instantiate_enum(def_idx, Vec::new());
                let Ty::Enum(id) = self.ck.resolve_ty(&ty) else {
                    return TExpr {
                        kind: TExprKind::Void,
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                };
                let variant = self
                    .ck
                    .program
                    .enum_by_id(id)
                    .variants
                    .iter()
                    .find(|v| v.name == name)
                    .cloned();
                let Some(variant) = variant else {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0215",
                        format!("enum `{}` has no variant `{}`", root, name),
                        name_span,
                    ));
                    return TExpr {
                        kind: TExprKind::Void,
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                };
                if variant.payload.is_some() {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0216",
                        format!(
                            "enum variant `{}` has a payload, which is not supported yet",
                            name
                        ),
                        name_span,
                    ));
                    return TExpr {
                        kind: TExprKind::Void,
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                let c = ConstValue::Int(variant.tag as i128);
                return TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty: Ty::Enum(id),
                    span,
                    constant: Some(c),
                };
            }
        }
        let base = self.check_expr(base);
        let ty = self.ck.resolve_ty(&base.ty);
        match ty {
            Ty::Vector(_) if name == "len" => TExpr {
                kind: TExprKind::VectorLen {
                    vec: Box::new(base),
                },
                ty: Ty::usize(),
                span,
                constant: None,
            },
            Ty::Str if name == "len" => TExpr {
                kind: TExprKind::StrLen {
                    value: Box::new(base),
                },
                ty: Ty::usize(),
                span,
                constant: None,
            },
            Ty::Slice(_) if name == "len" => TExpr {
                kind: TExprKind::SliceLen {
                    slice: Box::new(base),
                },
                ty: Ty::usize(),
                span,
                constant: None,
            },
            Ty::Chan(_) if name == "len" => TExpr {
                kind: TExprKind::ChanLen {
                    chan: Box::new(base),
                },
                ty: Ty::usize(),
                span,
                constant: None,
            },
            Ty::Tuple(items) if name == "len" => {
                let c = ConstValue::Int(items.len() as i128);
                TExpr {
                    kind: TExprKind::Const(c.clone()),
                    ty: Ty::usize(),
                    span,
                    constant: Some(c),
                }
            }
            Ty::Struct(id) => {
                let info = self.ck.program.struct_by_id(id).clone();
                if let Some(field) = info.fields.iter().find(|f| f.name == name) {
                    TExpr {
                        kind: TExprKind::Field {
                            base: Box::new(base),
                            struct_id: id,
                            field: field.index,
                            through_ref: false,
                        },
                        ty: field.ty.clone(),
                        span,
                        constant: None,
                    }
                } else {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0309",
                        format!("type `{}` has no field `{}`", info.name, name),
                        name_span,
                    ));
                    TExpr {
                        kind: TExprKind::Void,
                        ty: Ty::Void,
                        span,
                        constant: None,
                    }
                }
            }
            Ty::Ref(ref inner) => match **inner {
                Ty::Struct(id) => {
                    let info = self.ck.program.struct_by_id(id).clone();
                    if let Some(field) = info.fields.iter().find(|f| f.name == name) {
                        TExpr {
                            kind: TExprKind::Field {
                                base: Box::new(base),
                                struct_id: id,
                                field: field.index,
                                through_ref: true,
                            },
                            ty: field.ty.clone(),
                            span,
                            constant: None,
                        }
                    } else {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0309",
                            format!("type `{}` has no field `{}`", info.name, name),
                            name_span,
                        ));
                        TExpr {
                            kind: TExprKind::Void,
                            ty: Ty::Void,
                            span,
                            constant: None,
                        }
                    }
                }
                Ty::Vector(_) if name == "len" => TExpr {
                    kind: TExprKind::VectorLen {
                        vec: Box::new(base),
                    },
                    ty: Ty::usize(),
                    span,
                    constant: None,
                },
                _ if name == "len" => TExpr {
                    kind: TExprKind::BufLen {
                        base: Box::new(base),
                    },
                    ty: Ty::usize(),
                    span,
                    constant: None,
                },
                _ => {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0309",
                        format!("type `{}` has no member `{}`", ty, name),
                        name_span,
                    ));
                    TExpr {
                        kind: TExprKind::Void,
                        ty: Ty::Void,
                        span,
                        constant: None,
                    }
                }
            },
            _ => {
                self.ck.diags.items.push(Diagnostic::error(
                    "E0309",
                    format!("type `{}` has no member `{}`", ty, name),
                    name_span,
                ));
                TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                }
            }
        }
    }

    fn check_call(&mut self, callee: &Expr, args: &[Expr], span: Span) -> TExpr {
        if let ExprKind::Member { base, name, .. } = &callee.kind {
            if let ExprKind::Var(root) = &base.kind {
                if root == "Err" && name == "Message" {
                    return self.check_err_message(args, span);
                }
                if let Some(def_idx) = self.ck.enum_names.get(root).copied() {
                    if let Some(ctor) = self.check_enum_variant(def_idx, name, args, span) {
                        return ctor;
                    }
                }
            }
            let base = self.check_expr(base);
            return self.check_method(base, name, args, span);
        }
        if let ExprKind::Call {
            callee: inner,
            args: targs,
        } = &callee.kind
        {
            if let ExprKind::Var(name) = &inner.kind {
                if name == "vec" {
                    let tys = self.resolve_type_args(targs);
                    if tys.len() == 1 {
                        return self.check_vec_ctor(tys[0].clone(), args, span);
                    }
                    return self.error("E0209", "`vec` expects exactly one type argument", span);
                }
                if name == "atomic" || name == "lock" || name == "chan" {
                    let tys = self.resolve_type_args(targs);
                    if tys.len() != 1 {
                        return self.error(
                            "E0209",
                            format!("`{}` expects exactly one type argument", name),
                            span,
                        );
                    }
                    return match name.as_str() {
                        "atomic" => self.check_atomic_ctor(tys[0].clone(), args, span),
                        "lock" => self.check_lock_ctor(tys[0].clone(), args, span),
                        _ => self.check_chan_ctor(tys[0].clone(), args, span),
                    };
                }
                if name == ":mem.alloc" || name == ":mem.allocu" {
                    let tys = self.resolve_type_args(targs);
                    if tys.len() != 1 {
                        return self.error(
                            "E0209",
                            format!("`{}` expects exactly one type argument", name),
                            span,
                        );
                    }
                    let zero = name == ":mem.alloc";
                    return self.check_buf_alloc(tys[0].clone(), args, zero, span);
                }
                if self.ck.fn_names.contains_key(name) {
                    let def_idx = self.pick_fn(name, args.len());
                    if !self.ck.fn_defs[def_idx].generics.is_empty() {
                        let tys = self.resolve_type_args(targs);
                        return self.instantiate_call(def_idx, Some(tys), args, span);
                    }
                }
                if let Some(sidx) = self.ck.struct_names.get(name).copied() {
                    if !self.ck.struct_defs[sidx].generics.is_empty() {
                        let tys = self.resolve_type_args(targs);
                        return self.construct_struct(sidx, Some(tys), args, span, false);
                    }
                }
            }
        }
        match &callee.kind {
            ExprKind::Var(name) => {
                if name.starts_with(':') {
                    return self.check_ns_call(name, args, span);
                }
                if name == "__ocelot_test_begin" {
                    if args.len() != 2 {
                        return self.error("E0313", "internal test runner error", span);
                    }
                    let label = self.check_expr(&args[0]);
                    let label = self.coerce(label, &Ty::Str, span);
                    let colored = self.check_expr(&args[1]);
                    let colored = self.coerce(colored, &Ty::Bool, span);
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_test_begin".into()),
                            args: vec![label, colored],
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                if name == "__ocelot_test_ok" {
                    if !args.is_empty() {
                        return self.error("E0313", "internal test runner error", span);
                    }
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_test_ok".into()),
                            args: Vec::new(),
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                if let Some(var) = self.lookup(name) {
                    let ty = self.ck.resolve_ty(&self.var_ty(var));
                    if let Ty::Fn(params, ret) = ty {
                        if args.len() != params.len() {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0321",
                                format!(
                                    "function value expects {} argument(s), found {}",
                                    params.len(),
                                    args.len()
                                ),
                                span,
                            ));
                            return TExpr {
                                kind: TExprKind::Void,
                                ty: Ty::Void,
                                span,
                                constant: None,
                            };
                        }
                        let callee = TExpr {
                            kind: TExprKind::Local(var),
                            ty: Ty::Fn(params.clone(), ret.clone()),
                            span: callee.span,
                            constant: None,
                        };
                        let mut checked = Vec::new();
                        for (arg, param) in args.iter().zip(params.iter()) {
                            let a = self.check_expr(arg);
                            checked.push(self.coerce(a, param, span));
                        }
                        if self.is_pure {
                            self.pure_error("`pure` function cannot call a function value", span);
                        }
                        return TExpr {
                            kind: TExprKind::IndirectCall {
                                callee: Box::new(callee),
                                args: checked,
                                params,
                                ret: (*ret).clone(),
                            },
                            ty: (*ret).clone(),
                            span,
                            constant: None,
                        };
                    }
                }
                if let Some(ctor) = self.check_variant_ctor(name, args, span) {
                    return ctor;
                }
                if self.ck.fn_names.contains_key(name) {
                    let def_idx = self.pick_fn(name, args.len());
                    return self.instantiate_call(def_idx, None, args, span);
                }
                if let Some(sidx) = self.ck.struct_names.get(name).copied() {
                    return self.construct_struct(sidx, None, args, span, false);
                }
                if let Some(idx) = self.ck.extern_names.get(name).copied() {
                    return self.check_extern_call(idx, args, span);
                }
                if let Some(b) = builtin(name) {
                    return self.check_builtin(b, args, span);
                }
                if name == "alloc" || name == "alloc_uninit" {
                    return self.error(
                        "E0310",
                        "`alloc` was replaced by `:mem.alloc`; `alloc_uninit` by `:mem.allocu`",
                        span,
                    );
                }
                if self.lookup(name).is_some() {
                    return self.error("E0311", "value is not callable", span);
                }
                self.error("E0202", format!("unknown function `{}`", name), span)
            }
            _ => {
                let f = self.check_expr(callee);
                self.error(
                    "E0311",
                    format!("value of type `{}` is not callable", f.ty),
                    span,
                )
            }
        }
    }

    fn check_extern_call(&mut self, idx: usize, args: &[Expr], span: Span) -> TExpr {
        if self.is_pure {
            self.pure_error("`pure` function cannot call an external function", span);
        }
        let Some(info) = self.ck.program.externs.get(idx).cloned() else {
            return self.error("E0202", "unknown external function", span);
        };
        if info.variadic {
            if args.len() < info.params.len() {
                self.ck.diags.items.push(Diagnostic::error(
                    "E0321",
                    format!(
                        "`{}` expects at least {} argument(s), found {}",
                        info.name,
                        info.params.len(),
                        args.len()
                    ),
                    span,
                ));
                return TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                };
            }
        } else if info.params.len() != args.len() {
            self.ck.diags.items.push(Diagnostic::error(
                "E0321",
                format!(
                    "`{}` expects {} argument(s), found {}",
                    info.name,
                    info.params.len(),
                    args.len()
                ),
                span,
            ));
            return TExpr {
                kind: TExprKind::Void,
                ty: Ty::Void,
                span,
                constant: None,
            };
        }
        let mut checked = Vec::new();
        for (arg, param) in args.iter().zip(info.params.iter()) {
            let a = self.check_expr(arg);
            checked.push(self.coerce(a, param, span));
        }
        if info.variadic {
            for arg in args.iter().skip(info.params.len()) {
                checked.push(self.check_expr(arg));
            }
        }
        TExpr {
            kind: TExprKind::Call {
                target: CallTarget::Runtime(info.symbol.clone()),
                args: checked,
            },
            ty: info.ret.clone(),
            span,
            constant: None,
        }
    }

    fn check_builtin(&mut self, b: Builtin, args: &[Expr], span: Span) -> TExpr {
        if self.is_pure && matches!(b, Builtin::Print | Builtin::Panic) {
            let name = if b == Builtin::Print {
                "print"
            } else {
                "panic"
            };
            self.pure_error(
                format!("`{}` is not allowed in a `pure` function", name),
                span,
            );
        }
        match b {
            Builtin::Print => {
                if args.is_empty() {
                    return self.error("E0313", "`print` expects an argument", span);
                }
                let mut checked = Vec::new();
                for a in args {
                    checked.push(self.check_expr(a));
                }
                TExpr {
                    kind: TExprKind::Call {
                        target: CallTarget::Builtin(Builtin::Print),
                        args: checked,
                    },
                    ty: Ty::Void,
                    span,
                    constant: None,
                }
            }
            Builtin::Sqrt | Builtin::Floor | Builtin::Ceil => {
                if args.len() != 1 {
                    return self.error("E0313", "expected one argument", span);
                }
                let a = self.check_expr(&args[0]);
                let a = self.coerce(a, &Ty::f64(), span);
                let out = TExpr {
                    kind: TExprKind::Call {
                        target: CallTarget::Builtin(b),
                        args: vec![a],
                    },
                    ty: Ty::f64(),
                    span,
                    constant: None,
                };
                let constant = self.ck.fold(&out);
                TExpr { constant, ..out }
            }
            Builtin::Abs => {
                if args.len() != 1 {
                    return self.error("E0313", "expected one argument", span);
                }
                let a = self.check_expr(&args[0]);
                let ty = a.ty.clone();
                let out = TExpr {
                    kind: TExprKind::Call {
                        target: CallTarget::Builtin(b),
                        args: vec![a],
                    },
                    ty,
                    span,
                    constant: None,
                };
                let constant = self.ck.fold(&out);
                TExpr { constant, ..out }
            }
            Builtin::Min | Builtin::Max => {
                if args.len() != 2 {
                    return self.error("E0313", "expected two arguments", span);
                }
                let arg_a = self.check_expr(&args[0]);
                let arg_b = self.check_expr(&args[1]);
                let ty = if matches!(arg_a.ty, Ty::Float(_)) {
                    arg_a.ty.clone()
                } else {
                    arg_b.ty.clone()
                };
                let arg_a = self.coerce(arg_a, &ty, span);
                let arg_b = self.coerce(arg_b, &ty, span);
                let out = TExpr {
                    kind: TExprKind::Call {
                        target: CallTarget::Builtin(b),
                        args: vec![arg_a, arg_b],
                    },
                    ty,
                    span,
                    constant: None,
                };
                let constant = self.ck.fold(&out);
                TExpr { constant, ..out }
            }
            Builtin::Panic => TExpr {
                kind: TExprKind::Call {
                    target: CallTarget::Builtin(Builtin::Panic),
                    args: Vec::new(),
                },
                ty: Ty::Never,
                span,
                constant: None,
            },
        }
    }

    fn check_vec_ctor(&mut self, elem: Ty, args: &[Expr], span: Span) -> TExpr {
        if args.len() > 1 {
            return self.error(
                "E0314",
                "vec construction expects zero or one argument",
                span,
            );
        }
        let cap = if let Some(a) = args.first() {
            let a = self.check_expr(a);
            self.coerce(a, &Ty::usize(), span)
        } else {
            TExpr {
                kind: TExprKind::Const(ConstValue::Int(0)),
                ty: Ty::usize(),
                span,
                constant: Some(ConstValue::Int(0)),
            }
        };
        TExpr {
            kind: TExprKind::VectorNew {
                elem: elem.clone(),
                cap: Box::new(cap),
            },
            ty: Ty::Vector(Box::new(elem)),
            span,
            constant: None,
        }
    }

    fn check_buf_alloc(&mut self, elem: Ty, args: &[Expr], zero: bool, span: Span) -> TExpr {
        if args.len() != 1 {
            return self.error("E0314", "`alloc` expects a count", span);
        }
        if !zero && elem.contains_refs(&self.ck.program.structs) {
            return self.error(
                "E0314",
                "`allocu` requires a pointer-free element type",
                span,
            );
        }
        let count = self.check_expr(&args[0]);
        let count = self.coerce(count, &Ty::usize(), span);
        TExpr {
            kind: TExprKind::BufAlloc {
                elem: elem.clone(),
                count: Box::new(count),
                zero,
            },
            ty: Ty::Ref(Box::new(elem)),
            span,
            constant: None,
        }
    }

    fn check_embed(&mut self, args: &[Expr], span: Span) -> TExpr {
        if args.len() != 1 {
            return self.error("E0316", "`embed` expects a path", span);
        }
        let ExprKind::Str(path) = &args[0].kind else {
            return self.error(
                "E0904",
                "`embed` expects a string literal path",
                args[0].span,
            );
        };
        let Some(sources) = self.ck.sources else {
            return self.error(
                "E0904",
                "cannot resolve the source file for `embed`",
                span,
            );
        };
        let Some(source) = sources.files.get(span.file as usize) else {
            return self.error(
                "E0904",
                "cannot resolve the source file for `embed`",
                span,
            );
        };
        let base = source.path.parent().unwrap_or_else(|| std::path::Path::new("."));
        let full = base.join(path);
        let text = match std::fs::read_to_string(&full) {
            Ok(text) => text,
            Err(error) => {
                return self.error(
                    "E0904",
                    format!("cannot embed `{}`: {}", full.display(), error),
                    span,
                );
            }
        };
        let value = ConstValue::Str(text);
        TExpr {
            kind: TExprKind::Const(value.clone()),
            ty: Ty::Str,
            span,
            constant: Some(value),
        }
    }

    fn check_build(&mut self, name: &str, args: &[Expr], span: Span) -> TExpr {
        let Some(build) = self.ck.build.as_ref() else {
            return self.error(
                "E0905",
                "`:build` is only available inside a project with an ocelot.toml",
                span,
            );
        };
        let version = build.version.clone();
        let platform = build.platform.clone();
        let root = build.root.clone();
        let computed = build.computed.clone();
        let value = match name {
            ":build.version" | ":build.platform" | ":build.vcs_hash" => {
                if !args.is_empty() {
                    return self.error(
                        "E0905",
                        format!("`{}` takes no arguments", name.trim_start_matches(':')),
                        span,
                    );
                }
                if name == ":build.version" {
                    version
                } else if name == ":build.platform" {
                    platform
                } else if let Some(hash) = &self.ck.vcs_hash_cache {
                    hash.clone()
                } else {
                    let hash = crate::build::vcs_hash(&root);
                    self.ck.vcs_hash_cache = Some(hash.clone());
                    hash
                }
            }
            ":build.computed" => {
                if args.len() != 1 {
                    return self.error(
                        "E0905",
                        "`build.computed` expects a computed field name",
                        span,
                    );
                }
                let ExprKind::Str(field) = &args[0].kind else {
                    return self.error(
                        "E0905",
                        "`build.computed` expects a string literal name",
                        args[0].span,
                    );
                };
                let Some(command) = computed.get(field).cloned() else {
                    return self.error(
                        "E0905",
                        format!("no computed field named `{}` in [computed.attribs]", field),
                        span,
                    );
                };
                let result = if let Some(result) = self.ck.computed_cache.get(field) {
                    result.clone()
                } else {
                    let result = crate::build::run_computed(&root, &command);
                    self.ck.computed_cache.insert(field.clone(), result.clone());
                    result
                };
                match result {
                    Ok(value) => value,
                    Err(message) => return self.error("E0905", message, span),
                }
            }
            _ => return self.error("E0202", format!("unknown builtin `{}`", name), span),
        };
        let value = ConstValue::Str(value);
        TExpr {
            kind: TExprKind::Const(value.clone()),
            ty: Ty::Str,
            span,
            constant: Some(value),
        }
    }

    fn check_ns_call(&mut self, name: &str, args: &[Expr], span: Span) -> TExpr {
        if name == ":embed" {
            return self.check_embed(args, span);
        }
        if name.starts_with(":build.") {
            return self.check_build(name, args, span);
        }
        if self.is_pure {
            self.pure_error(
                format!("`{}` is not allowed in a `pure` function", name),
                span,
            );
        }
        match name {
            ":immix.collect" => {
                if !args.is_empty() {
                    return self.error("E0316", "`collect` takes no arguments", span);
                }
                TExpr {
                    kind: TExprKind::Call {
                        target: CallTarget::Runtime("oc_gc_collect".into()),
                        args: Vec::new(),
                    },
                    ty: Ty::Void,
                    span,
                    constant: None,
                }
            }
            ":io.argv" => {
                if !args.is_empty() {
                    return self.error("E0316", "`argv` takes no arguments", span);
                }
                TExpr {
                    kind: TExprKind::IoArgv,
                    ty: Ty::Vector(Box::new(Ty::Str)),
                    span,
                    constant: None,
                }
            }
            ":io.stdin" => {
                if !args.is_empty() {
                    return self.error("E0316", "`stdin` takes no arguments", span);
                }
                TExpr {
                    kind: TExprKind::IoStdin,
                    ty: Ty::Str,
                    span,
                    constant: None,
                }
            }
            ":io.file" => {
                if args.len() != 1 {
                    return self.error("E0316", "`file` expects a path", span);
                }
                let path = self.check_expr(&args[0]);
                let path = self.coerce(path, &Ty::Str, span);
                TExpr {
                    kind: TExprKind::IoFile {
                        path: Box::new(path),
                    },
                    ty: Ty::Str,
                    span,
                    constant: None,
                }
            }
            ":mem.alloc" | ":mem.allocu" => {
                if args.len() != 2 {
                    return self.error(
                        "E0314",
                        format!(
                            "`{}` expects a type and a count",
                            name.trim_start_matches(':')
                        ),
                        span,
                    );
                }
                let elem = self.expr_to_ty(&args[0]);
                let zero = name == ":mem.alloc";
                self.check_buf_alloc(elem, &args[1..], zero, span)
            }
            _ => self.error("E0202", format!("unknown builtin `{}`", name), span),
        }
    }

    fn check_atomic_ctor(&mut self, elem: Ty, args: &[Expr], span: Span) -> TExpr {
        if args.len() != 1 {
            return self.error("E0314", "atomic construction expects one argument", span);
        }
        let value = self.check_expr(&args[0]);
        let value = self.coerce(value, &elem, span);
        TExpr {
            kind: TExprKind::AtomicNew {
                elem: elem.clone(),
                value: Box::new(value),
            },
            ty: Ty::Atomic(Box::new(elem)),
            span,
            constant: None,
        }
    }

    fn check_lock_ctor(&mut self, elem: Ty, args: &[Expr], span: Span) -> TExpr {
        if args.len() != 1 {
            return self.error("E0314", "lock construction expects one argument", span);
        }
        let value = self.check_expr(&args[0]);
        let value = self.coerce(value, &elem, span);
        TExpr {
            kind: TExprKind::LockNew {
                elem: elem.clone(),
                value: Box::new(value),
            },
            ty: Ty::Lock(Box::new(elem)),
            span,
            constant: None,
        }
    }

    fn check_chan_ctor(&mut self, elem: Ty, args: &[Expr], span: Span) -> TExpr {
        if args.len() != 1 {
            return self.error("E0314", "chan construction expects a capacity", span);
        }
        let cap = self.check_expr(&args[0]);
        let cap = self.coerce(cap, &Ty::usize(), span);
        TExpr {
            kind: TExprKind::ChanNew {
                elem: elem.clone(),
                cap: Box::new(cap),
            },
            ty: Ty::Chan(Box::new(elem)),
            span,
            constant: None,
        }
    }

    fn check_get_option(&mut self, base: TExpr, index: TExpr, elem: Ty, span: Span) -> TExpr {
        let Some(def_idx) = self.ck.enum_names.get("Option").copied() else {
            return self.error("E0328", "`Option` is not available", span);
        };
        let ty = self.ck.instantiate_enum(def_idx, vec![elem.clone()]);
        let Ty::Enum(id) = self.ck.resolve_ty(&ty) else {
            return self.error("E0328", "`Option` is not available", span);
        };
        let info = self.ck.program.enum_by_id(id).clone();
        let Some(some) = info.variants.iter().find(|v| v.name == "Some") else {
            return self.error("E0328", "`Option` has no `Some` variant", span);
        };
        let Some(none) = info.variants.iter().find(|v| v.name == "None") else {
            return self.error("E0328", "`Option` has no `None` variant", span);
        };
        TExpr {
            kind: TExprKind::GetOption {
                base: Box::new(base),
                index: Box::new(index),
                elem,
                option_id: id,
                some_variant: some.tag,
                none_variant: none.tag,
            },
            ty: Ty::Enum(id),
            span,
            constant: None,
        }
    }

    fn check_method(&mut self, base: TExpr, name: &str, args: &[Expr], span: Span) -> TExpr {
        let ty = self.ck.resolve_ty(&base.ty);
        if let Some(call) = self.check_field_call(&base, &ty, name, args, span) {
            return call;
        }
        if self.is_pure {
            let impure = match &ty {
                Ty::Vector(_) => matches!(name, "push" | "pop" | "clear" | "set"),
                Ty::Ref(inner) if matches!(**inner, Ty::Vector(_)) => {
                    matches!(name, "push" | "pop" | "clear" | "set")
                }
                Ty::Atomic(_) => matches!(name, "load" | "store" | "add"),
                Ty::Lock(_) => matches!(name, "get" | "set" | "update"),
                Ty::Chan(_) => matches!(name, "send" | "recv" | "close"),
                _ => false,
            };
            if impure {
                self.pure_error(format!("`{}` mutates or reads shared state", name), span);
            }
        }
        if let Ty::Future(inner) = &ty {
            if name == "join" {
                if !args.is_empty() {
                    return self.error("E0316", "`join` takes no arguments", span);
                }
                if self.is_pure {
                    self.pure_error("`join` is not allowed in a `pure` function", span);
                }
                if let TExprKind::Local(var) = base.kind {
                    let root = self.future_root(var);
                    if self.joined.contains(&root) {
                        self.ck.diags.items.push(
                            Diagnostic::error("E0423", "future joined more than once", span)
                                .label(span, "`join()` consumes a future")
                                .help("each future must be joined exactly once"),
                        );
                    } else {
                        self.joined.insert(root);
                    }
                }
                return TExpr {
                    kind: TExprKind::Join {
                        value: Box::new(base),
                    },
                    ty: (**inner).clone(),
                    span,
                    constant: None,
                };
            }
        }
        let vec_ty = match &ty {
            Ty::Vector(elem) => Some((**elem).clone()),
            Ty::Ref(inner) => match &**inner {
                Ty::Vector(elem) => Some((**elem).clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(elem) = vec_ty {
            match name {
                "push" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`push` expects one argument", span);
                    }
                    let v = self.check_expr(&args[0]);
                    let v = self.coerce(v, &elem, span);
                    return TExpr {
                        kind: TExprKind::VectorPush {
                            vec: Box::new(base),
                            value: Box::new(v),
                            elem,
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "pop" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`pop` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::VectorPop {
                            vec: Box::new(base),
                            elem: elem.clone(),
                        },
                        ty: elem,
                        span,
                        constant: None,
                    };
                }
                "len" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`len` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::VectorLen {
                            vec: Box::new(base),
                        },
                        ty: Ty::usize(),
                        span,
                        constant: None,
                    };
                }
                "get" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`get` expects one argument", span);
                    }
                    let idx = self.check_expr(&args[0]);
                    let idx = self.coerce(idx, &Ty::usize(), span);
                    return self.check_get_option(base, idx, elem, span);
                }
                "set" => {
                    if args.len() != 2 {
                        return self.error("E0316", "`set` expects two arguments", span);
                    }
                    let idx = self.check_expr(&args[0]);
                    let idx = self.coerce(idx, &Ty::usize(), span);
                    let v = self.check_expr(&args[1]);
                    let v = self.coerce(v, &elem, span);
                    return TExpr {
                        kind: TExprKind::VectorSet {
                            vec: Box::new(base),
                            index: Box::new(idx),
                            value: Box::new(v),
                            elem,
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "clear" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`clear` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::VectorClear {
                            vec: Box::new(base),
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "slice" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`slice` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::SliceNew {
                            vec: Box::new(base),
                            elem: elem.clone(),
                        },
                        ty: Ty::Slice(Box::new(elem)),
                        span,
                        constant: None,
                    };
                }
                "ptr" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`ptr` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_vec_ptr".into()),
                            args: vec![base],
                        },
                        ty: Ty::Ptr(Box::new(elem)),
                        span,
                        constant: None,
                    };
                }
                "to_str" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`to_str` takes no arguments", span);
                    }
                    if elem != Ty::Int(IntKind::U8) {
                        return self.error(
                            "E0316",
                            "`to_str` is only available on `vec(u8)`",
                            span,
                        );
                    }
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_vec_u8_to_str".into()),
                            args: vec![base],
                        },
                        ty: Ty::Str,
                        span,
                        constant: None,
                    };
                }
                _ => {}
            }
        }
        let array_ty = match &ty {
            Ty::Array(elem, _) => Some((**elem).clone()),
            Ty::Ref(inner) => match &**inner {
                Ty::Array(elem, _) => Some((**elem).clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(elem) = array_ty {
            if name == "get" {
                if args.len() != 1 {
                    return self.error("E0316", "`get` expects one argument", span);
                }
                let idx = self.check_expr(&args[0]);
                let idx = self.coerce(idx, &Ty::usize(), span);
                return self.check_get_option(base, idx, elem, span);
            }
            if name == "len" {
                if !args.is_empty() {
                    return self.error("E0316", "`len` takes no arguments", span);
                }
                if let Ty::Array(_, len) = ty {
                    let c = ConstValue::Int(len as i128);
                    return TExpr {
                        kind: TExprKind::Const(c.clone()),
                        ty: Ty::usize(),
                        span,
                        constant: Some(c),
                    };
                }
            }
        }
        if ty == Ty::Str {
            match name {
                "len" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`len` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::StrLen {
                            value: Box::new(base),
                        },
                        ty: Ty::usize(),
                        span,
                        constant: None,
                    };
                }
                "ptr" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`ptr` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_str_ptr".into()),
                            args: vec![base],
                        },
                        ty: Ty::Ptr(Box::new(Ty::Int(IntKind::U8))),
                        span,
                        constant: None,
                    };
                }
                "rune_len" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`rune_len` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_str_rune_len".into()),
                            args: vec![base],
                        },
                        ty: Ty::usize(),
                        span,
                        constant: None,
                    };
                }
                "rune_at" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`rune_at` expects one argument", span);
                    }
                    let idx = self.check_expr(&args[0]);
                    let idx = self.coerce(idx, &Ty::usize(), span);
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime("oc_str_rune_at".into()),
                            args: vec![base, idx],
                        },
                        ty: Ty::Rune,
                        span,
                        constant: None,
                    };
                }
                _ => {}
            }
        }
        if let Ty::Slice(elem) = &ty {
            match name {
                "len" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`len` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::SliceLen {
                            slice: Box::new(base),
                        },
                        ty: Ty::usize(),
                        span,
                        constant: None,
                    };
                }
                "get" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`get` expects one argument", span);
                    }
                    let idx = self.check_expr(&args[0]);
                    let idx = self.coerce(idx, &Ty::usize(), span);
                    return TExpr {
                        kind: TExprKind::SliceGet {
                            slice: Box::new(base),
                            index: Box::new(idx),
                            elem: (**elem).clone(),
                        },
                        ty: (**elem).clone(),
                        span,
                        constant: None,
                    };
                }
                _ => {}
            }
        }
        if let Some((def_idx, extra)) = self.ck.find_inst_method(&ty, name, args.len()) {
            return self.instantiate_inst_call(def_idx, extra, base.clone(), args, span);
        }
        if let Ty::Ref(inner) = &ty {
            if matches!(**inner, Ty::Struct(_) | Ty::Enum(_)) {
                if let Some((def_idx, extra)) = self.ck.find_inst_method(inner, name, args.len()) {
                    let value = TExpr {
                        kind: TExprKind::Deref {
                            value: Box::new(base.clone()),
                        },
                        ty: (**inner).clone(),
                        span: base.span,
                        constant: None,
                    };
                    return self.instantiate_inst_call(def_idx, extra, value, args, span);
                }
            }
        }
        if let Ty::Atomic(elem) = &ty {
            match name {
                "load" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`load` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::AtomicLoad {
                            cell: Box::new(base),
                            elem: (**elem).clone(),
                        },
                        ty: (**elem).clone(),
                        span,
                        constant: None,
                    };
                }
                "store" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`store` expects one argument", span);
                    }
                    let v = self.check_expr(&args[0]);
                    let v = self.coerce(v, &elem, span);
                    return TExpr {
                        kind: TExprKind::AtomicStore {
                            cell: Box::new(base),
                            value: Box::new(v),
                            elem: (**elem).clone(),
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "add" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`add` expects one argument", span);
                    }
                    let suffix = match &**elem {
                        Ty::Int(k) => k.name(),
                        Ty::Float(k) => k.name(),
                        _ => {
                            return self.error(
                                "E0316",
                                "`add` requires a numeric atomic value",
                                span,
                            );
                        }
                    };
                    let v = self.check_expr(&args[0]);
                    let v = self.coerce(v, &elem, span);
                    return TExpr {
                        kind: TExprKind::Call {
                            target: CallTarget::Runtime(format!("oc_atomic_add_{}", suffix)),
                            args: vec![base, v],
                        },
                        ty: (**elem).clone(),
                        span,
                        constant: None,
                    };
                }
                _ => {}
            }
        }
        if let Ty::Lock(elem) = &ty {
            match name {
                "get" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`get` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::LockGet {
                            lock: Box::new(base),
                            elem: (**elem).clone(),
                        },
                        ty: (**elem).clone(),
                        span,
                        constant: None,
                    };
                }
                "set" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`set` expects one argument", span);
                    }
                    let v = self.check_expr(&args[0]);
                    let v = self.coerce(v, &elem, span);
                    return TExpr {
                        kind: TExprKind::LockSet {
                            lock: Box::new(base),
                            value: Box::new(v),
                            elem: (**elem).clone(),
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "update" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`update` expects one function argument", span);
                    }
                    let func = self.check_expr(&args[0]);
                    let elem_ty = (**elem).clone();
                    let fty = self.ck.resolve_ty(&func.ty);
                    let ok = matches!(
                        &fty,
                        Ty::Fn(params, ret)
                            if params.len() == 1
                                && params[0] == elem_ty
                                && **ret == elem_ty
                    );
                    if !ok {
                        return self.error(
                            "E0316",
                            format!("`update` expects a `fn({}) {}`", elem_ty, elem_ty),
                            span,
                        );
                    }
                    return TExpr {
                        kind: TExprKind::LockUpdate {
                            lock: Box::new(base),
                            func: Box::new(func),
                            elem: elem_ty.clone(),
                        },
                        ty: elem_ty,
                        span,
                        constant: None,
                    };
                }
                _ => {}
            }
        }
        if let Ty::Chan(elem) = &ty {
            match name {
                "send" => {
                    if args.len() != 1 {
                        return self.error("E0316", "`send` expects one argument", span);
                    }
                    let v = self.check_expr(&args[0]);
                    let v = self.coerce(v, &elem, span);
                    return TExpr {
                        kind: TExprKind::ChanSend {
                            chan: Box::new(base),
                            value: Box::new(v),
                            elem: (**elem).clone(),
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "recv" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`recv` takes no arguments", span);
                    }
                    let Some(def_idx) = self.ck.enum_names.get("Option").copied() else {
                        return self.error("E0316", "`Option` is not in scope", span);
                    };
                    let ty = self.ck.instantiate_enum(def_idx, vec![(**elem).clone()]);
                    let Ty::Enum(option_id) = self.ck.resolve_ty(&ty) else {
                        return self.error("E0316", "`Option` is not an enum", span);
                    };
                    let info = self.ck.program.enum_by_id(option_id).clone();
                    let some_variant = info
                        .variants
                        .iter()
                        .find(|v| v.name == "Some")
                        .map(|v| v.tag);
                    let none_variant = info
                        .variants
                        .iter()
                        .find(|v| v.name == "None")
                        .map(|v| v.tag);
                    let (Some(some_variant), Some(none_variant)) = (some_variant, none_variant)
                    else {
                        return self.error("E0316", "`Option` is missing a variant", span);
                    };
                    return TExpr {
                        kind: TExprKind::ChanRecv {
                            chan: Box::new(base),
                            elem: (**elem).clone(),
                            option_id,
                            some_variant,
                            none_variant,
                        },
                        ty: Ty::Enum(option_id),
                        span,
                        constant: None,
                    };
                }
                "close" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`close` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::ChanClose {
                            chan: Box::new(base),
                        },
                        ty: Ty::Void,
                        span,
                        constant: None,
                    };
                }
                "len" => {
                    if !args.is_empty() {
                        return self.error("E0316", "`len` takes no arguments", span);
                    }
                    return TExpr {
                        kind: TExprKind::ChanLen {
                            chan: Box::new(base),
                        },
                        ty: Ty::usize(),
                        span,
                        constant: None,
                    };
                }
                _ => {}
            }
        }
        if let Some(call) = self.check_ufcs(base, name, args, span) {
            return call;
        }
        self.error(
            "E0315",
            format!("no method `{}` on type `{}`", name, ty),
            span,
        )
    }

    fn check_field_call(
        &mut self,
        base: &TExpr,
        ty: &Ty,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Option<TExpr> {
        let (struct_id, through_ref) = match ty {
            Ty::Struct(id) => (*id, false),
            Ty::Ref(inner) => match &**inner {
                Ty::Struct(id) => (*id, true),
                _ => return None,
            },
            _ => return None,
        };
        let info = self.ck.program.struct_by_id(struct_id).clone();
        let field = info.fields.iter().find(|field| field.name == name)?.clone();
        let Ty::Fn(params, ret) = self.ck.resolve_ty(&field.ty) else {
            return None;
        };
        if self.is_pure {
            self.pure_error("`pure` function cannot call a function value", span);
        }
        if args.len() != params.len() {
            return Some(self.error(
                "E0321",
                format!(
                    "function field expects {} argument(s), found {}",
                    params.len(),
                    args.len()
                ),
                span,
            ));
        }
        let callee = TExpr {
            kind: TExprKind::Field {
                base: Box::new(base.clone()),
                struct_id,
                field: field.index,
                through_ref,
            },
            ty: Ty::Fn(params.clone(), ret.clone()),
            span,
            constant: None,
        };
        let mut checked = Vec::new();
        for (arg, param) in args.iter().zip(params.iter()) {
            let value = self.check_expr(arg);
            checked.push(self.coerce(value, param, span));
        }
        let ret_ty = (*ret).clone();
        Some(TExpr {
            kind: TExprKind::IndirectCall {
                callee: Box::new(callee),
                args: checked,
                params,
                ret: ret_ty.clone(),
            },
            ty: ret_ty,
            span,
            constant: None,
        })
    }

    fn instantiate_inst_call(
        &mut self,
        def_idx: usize,
        extra: Vec<(String, Ty)>,
        base: TExpr,
        args: &[Expr],
        span: Span,
    ) -> TExpr {
        let def = self.ck.fn_defs[def_idx].clone();
        let total = args.len() + 1;
        if def.params.len() != total {
            return self.error(
                "E0321",
                format!(
                    "`{}` expects {} argument(s), found {}",
                    def.name,
                    def.params.len().saturating_sub(1),
                    total - 1
                ),
                span,
            );
        }
        let mut checked_args = vec![base];
        for a in args {
            checked_args.push(self.check_expr(a));
        }
        let mut subst: HashMap<String, Ty> = extra.iter().cloned().collect();
        let mut targs = Vec::new();
        for _ in &def.generics {
            targs.push(self.ck.fresh_infer());
        }
        for (i, g) in def.generics.iter().enumerate() {
            subst.insert(g.name.clone(), targs[i].clone());
        }
        let param_tys: Vec<Ty> = def
            .params
            .iter()
            .map(|p| self.ck.resolve_type_expr(&p.ty, &subst))
            .collect();
        for (param, arg) in param_tys.iter().zip(checked_args.iter()) {
            self.ck.unify(param, &arg.ty, span);
        }
        let concrete: Vec<Ty> = targs.iter().map(|t| self.ck.resolve_ty(t)).collect();
        if concrete
            .iter()
            .any(|t| matches!(t, Ty::Infer(_) | Ty::Param(_)))
        {
            return self.error(
                "E0213",
                format!("could not infer all type arguments for `{}`", def.name),
                span,
            );
        }
        let extra_concrete: Vec<(String, Ty)> = extra
            .into_iter()
            .map(|(n, t)| (n, self.ck.resolve_ty(&t)))
            .collect();
        let id = match self
            .ck
            .instantiate_fn_extra(def_idx, concrete, extra_concrete)
        {
            Ok(id) => id,
            Err(()) => {
                return TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                };
            }
        };
        let func = self.ck.program.fn_by_id(id).clone();
        if self.is_pure && !func.is_pure {
            self.pure_error(
                format!("`pure` function calls non-pure function `{}`", func.name),
                span,
            );
        }
        let mut final_args = Vec::new();
        for (arg, param) in checked_args.into_iter().zip(func.params.iter()) {
            final_args.push(self.coerce(arg, &param.ty, span));
        }
        let out = TExpr {
            kind: TExprKind::Call {
                target: CallTarget::Fn(id),
                args: final_args,
            },
            ty: func.ret.clone(),
            span,
            constant: None,
        };
        let constant = if func.is_pure || func.is_static {
            self.ck.fold(&out)
        } else {
            None
        };
        TExpr { constant, ..out }
    }

    fn check_ufcs(&mut self, base: TExpr, name: &str, args: &[Expr], span: Span) -> Option<TExpr> {
        let want = args.len() + 1;
        let mut candidates = self.ck.fn_names.get(name).cloned().unwrap_or_default();
        let mut qualified: Vec<(String, Vec<usize>)> = self
            .ck
            .fn_names
            .iter()
            .filter(|(fname, _)| fname.rsplit('.').next() == Some(name))
            .map(|(fname, idxs)| (fname.clone(), idxs.clone()))
            .collect();
        qualified.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, idxs) in qualified {
            candidates.extend(idxs);
        }
        let def_idx = candidates
            .into_iter()
            .find(|idx| self.ck.fn_defs[*idx].params.len() == want)?;
        Some(self.instantiate_call_with_base(def_idx, base, args, span))
    }

    fn check_make(&mut self, ty: &TypeExpr, args: &[Expr], span: Span) -> TExpr {
        if let TypeExprKind::Name(name, targs) = &ty.kind {
            if let Some(def_idx) = self.ck.struct_names.get(name).copied() {
                let def = self.ck.struct_defs[def_idx].clone();
                if !def.generics.is_empty() && targs.is_empty() {
                    return self.construct_struct(def_idx, None, args, span, true);
                }
                if !def.generics.is_empty() {
                    let mut tys = Vec::new();
                    for t in targs {
                        tys.push(self.resolve_type(t));
                    }
                    return self.construct_struct(def_idx, Some(tys), args, span, true);
                }
            }
        }
        let resolved = self.resolve_type(ty);
        match self.ck.resolve_ty(&resolved) {
            Ty::Struct(id) => self.check_struct_construct(id, args, span, true),
            Ty::Enum(id) => {
                if args.len() != 1 {
                    return self.error(
                        "E0317",
                        "`make` on an enum expects exactly one value argument",
                        span,
                    );
                }
                let value = self.check_expr(&args[0]);
                let value = self.coerce(value, &Ty::Enum(id), span);
                TExpr {
                    kind: TExprKind::NewEnum {
                        enum_id: id,
                        value: Box::new(value),
                    },
                    ty: Ty::Ref(Box::new(Ty::Enum(id))),
                    span,
                    constant: None,
                }
            }
            other => self.error(
                "E0318",
                format!("`make` expects a struct or enum type, found `{}`", other),
                span,
            ),
        }
    }

    fn check_struct_construct(
        &mut self,
        id: StructId,
        args: &[Expr],
        span: Span,
        is_new: bool,
    ) -> TExpr {
        let info = self.ck.program.struct_by_id(id).clone();
        if args.len() != info.fields.len() {
            return self.error(
                "E0319",
                format!(
                    "`{}` expects {} field(s), found {}",
                    info.name,
                    info.fields.len(),
                    args.len()
                ),
                span,
            );
        }
        let mut checked = Vec::new();
        for (arg, field) in args.iter().zip(info.fields.iter()) {
            let a = self.check_expr(arg);
            let a = self.coerce(a, &field.ty, span);
            checked.push(a);
        }
        let ty = if is_new {
            Ty::Ref(Box::new(Ty::Struct(id)))
        } else {
            Ty::Struct(id)
        };
        TExpr {
            kind: if is_new {
                TExprKind::NewStruct {
                    struct_id: id,
                    args: checked,
                }
            } else {
                TExprKind::StructNew {
                    struct_id: id,
                    args: checked,
                }
            },
            ty,
            span,
            constant: None,
        }
    }

    fn check_vec_literal(&mut self, elem: &TypeExpr, values: &[Expr], span: Span) -> TExpr {
        let elem_ty = self.resolve_type(elem);
        let mut checked = Vec::new();
        for value in values {
            let value = self.check_expr(value);
            checked.push(self.coerce(value, &elem_ty, span));
        }
        TExpr {
            kind: TExprKind::VectorLiteral {
                elem: elem_ty.clone(),
                values: checked,
            },
            ty: Ty::Vector(Box::new(elem_ty)),
            span,
            constant: None,
        }
    }

    fn check_list(&mut self, values: &[Expr], span: Span) -> TExpr {
        let mut checked = Vec::new();
        for v in values {
            checked.push(self.check_expr(v));
        }
        let mut elem_ty = checked.first().map(|e| e.ty.clone()).unwrap_or(Ty::Void);
        for v in &checked {
            if !self.ck.unify(&elem_ty, &v.ty, span) {
                self.ck.diags.items.push(Diagnostic::error(
                    "E0320",
                    "list elements must have the same type",
                    v.span,
                ));
            }
            elem_ty = self.ck.resolve_ty(&elem_ty);
        }
        let mut final_vals = Vec::new();
        for v in checked {
            final_vals.push(self.coerce(v, &elem_ty, span));
        }
        let all_const = final_vals.iter().all(|v| v.constant.is_some());
        let constant = if all_const {
            Some(ConstValue::List(
                final_vals
                    .iter()
                    .map(|v| v.constant.clone().unwrap())
                    .collect(),
            ))
        } else {
            None
        };
        TExpr {
            kind: TExprKind::List(final_vals),
            ty: Ty::Array(Box::new(elem_ty), values.len()),
            span,
            constant,
        }
    }

    fn check_list_comp(
        &mut self,
        value: &Expr,
        var: &str,
        var_span: Span,
        iter: &Expr,
        span: Span,
    ) -> TExpr {
        let (lo, hi) = self.check_range(iter);
        let lo = lo.and_then(|e| e.constant.clone());
        let hi = hi.and_then(|e| e.constant.clone());
        let (Some(ConstValue::Int(lo)), Some(ConstValue::Int(hi))) = (lo, hi) else {
            self.ck.diags.items.push(Diagnostic::error(
                "E0903",
                "list comprehensions require a constant range",
                span,
            ));
            return TExpr {
                kind: TExprKind::Void,
                ty: Ty::Void,
                span,
                constant: None,
            };
        };
        self.scopes.push(HashMap::new());
        let vid = self.define(var, Ty::i32());
        let checked = self.check_expr(value);
        let elem_ty = self.ck.resolve_ty(&checked.ty);
        let mut items = Vec::new();
        let mut ok = true;
        for i in lo..hi {
            let mut interp = Interp::new(&self.ck.program);
            match interp.eval_with(&checked, &[(vid, ConstValue::Int(i))]) {
                Ok(v) => items.push(v),
                Err(e) => {
                    self.ck.diags.items.push(Diagnostic::error(
                        "E0901",
                        format!("comptime evaluation failed: {}", e),
                        var_span,
                    ));
                    ok = false;
                    break;
                }
            }
        }
        self.scopes.pop();
        if !ok {
            return TExpr {
                kind: TExprKind::Void,
                ty: Ty::Void,
                span,
                constant: None,
            };
        }
        let count = items.len();
        let c = ConstValue::List(items);
        TExpr {
            kind: TExprKind::Const(c.clone()),
            ty: Ty::Array(Box::new(elem_ty), count),
            span,
            constant: Some(c),
        }
    }

    fn instantiate_call(
        &mut self,
        def_idx: usize,
        explicit: Option<Vec<Ty>>,
        args: &[Expr],
        span: Span,
    ) -> TExpr {
        self.instantiate_call_impl(def_idx, explicit, None, args, span)
    }

    fn instantiate_call_with_base(
        &mut self,
        def_idx: usize,
        base: TExpr,
        args: &[Expr],
        span: Span,
    ) -> TExpr {
        self.instantiate_call_impl(def_idx, None, Some(base), args, span)
    }

    fn check_call_args(&mut self, args: &[Expr]) -> Vec<TExpr> {
        let mut checked = Vec::new();
        for arg in args {
            if let ExprKind::Spread(inner) = &arg.kind {
                let value = self.check_expr(inner);
                let ty = self.ck.resolve_ty(&value.ty);
                match (ty, value.kind) {
                    (Ty::Tuple(elems), TExprKind::Tuple(items)) if elems.len() == items.len() => {
                        checked.extend(items);
                    }
                    (Ty::Tuple(_), _) => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0327",
                            "cannot expand this variadic pack here",
                            arg.span,
                        ));
                    }
                    _ => {
                        self.ck.diags.items.push(Diagnostic::error(
                            "E0327",
                            "`...` expects a variadic argument pack",
                            arg.span,
                        ));
                    }
                }
            } else {
                checked.push(self.check_expr(arg));
            }
        }
        checked
    }

    fn instantiate_call_impl(
        &mut self,
        def_idx: usize,
        explicit: Option<Vec<Ty>>,
        base: Option<TExpr>,
        args: &[Expr],
        span: Span,
    ) -> TExpr {
        let def = self.ck.fn_defs[def_idx].clone();
        let variadic = def.params.last().map(|p| p.is_variadic).unwrap_or(false);
        let fixed = def.params.len() - usize::from(variadic);
        let mut checked_args = Vec::new();
        if let Some(base) = base {
            checked_args.push(base);
        }
        checked_args.extend(self.check_call_args(args));
        if variadic {
            if checked_args.len() < fixed {
                self.ck.diags.items.push(Diagnostic::error(
                    "E0321",
                    format!(
                        "`{}` expects at least {} argument(s), found {}",
                        def.name,
                        fixed,
                        checked_args.len()
                    ),
                    span,
                ));
                return TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                };
            }
        } else if def.params.len() != checked_args.len() {
            self.ck.diags.items.push(Diagnostic::error(
                "E0321",
                format!(
                    "`{}` expects {} argument(s), found {}",
                    def.name,
                    def.params.len(),
                    checked_args.len()
                ),
                span,
            ));
            return TExpr {
                kind: TExprKind::Void,
                ty: Ty::Void,
                span,
                constant: None,
            };
        }
        let n = def.generics.len();
        let mut targs: Vec<Ty> = Vec::new();
        match explicit {
            Some(v) => {
                for i in 0..n {
                    targs.push(v.get(i).cloned().unwrap_or_else(|| self.ck.fresh_infer()));
                }
            }
            None => {
                for _ in 0..n {
                    targs.push(self.ck.fresh_infer());
                }
            }
        }
        let mut subst = HashMap::new();
        for (i, g) in def.generics.iter().enumerate() {
            subst.insert(g.name.clone(), targs[i].clone());
        }
        for (param, arg) in def.params.iter().take(fixed).zip(checked_args.iter()) {
            let param_ty = self.ck.resolve_type_expr(&param.ty, &subst);
            self.ck.unify(&param_ty, &arg.ty, span);
        }
        if variadic {
            let param = &def.params[def.params.len() - 1];
            let rest = &checked_args[fixed..];
            let pack_pos = match &param.ty.kind {
                TypeExprKind::Name(name, args) if args.is_empty() => def
                    .generics
                    .iter()
                    .position(|g| g.name == *name && g.is_variadic),
                _ => None,
            };
            if let Some(pos) = pack_pos {
                let pack: Vec<Ty> = rest.iter().map(|arg| self.ck.resolve_ty(&arg.ty)).collect();
                targs[pos] = Ty::Tuple(pack);
            } else {
                let param_ty = self.ck.resolve_type_expr(&param.ty, &subst);
                for arg in rest {
                    self.ck.unify(&param_ty, &arg.ty, span);
                }
            }
        }
        let concrete: Vec<Ty> = targs.iter().map(|t| self.ck.resolve_ty(t)).collect();
        let mut concrete_subst = HashMap::new();
        for (i, g) in def.generics.iter().enumerate() {
            concrete_subst.insert(g.name.clone(), concrete.get(i).cloned().unwrap_or(Ty::Void));
        }
        for clause in &def.where_clauses {
            let Some(pos) = def.generics.iter().position(|g| g.name == clause.param) else {
                continue;
            };
            let Some(ty) = concrete.get(pos) else {
                continue;
            };
            let checks: Vec<Ty> = if def.generics[pos].is_variadic {
                match ty {
                    Ty::Tuple(items) => items.clone(),
                    _ => vec![ty.clone()],
                }
            } else {
                vec![ty.clone()]
            };
            for check_ty in checks {
                if let Some(sig) = &clause.fn_sig {
                    let expected = self.ck.resolve_type_expr(sig, &concrete_subst);
                    if !self.ck.unify(&check_ty, &expected, span) {
                        self.ck.diags.items.push(
                            Diagnostic::error(
                                "E0277",
                                format!("`{}` does not satisfy `{}`", check_ty, expected),
                                span,
                            )
                            .note(format!("`{}` must be `{}`", clause.param, expected)),
                        );
                    }
                } else if !self
                    .ck
                    .trait_ok(&clause.trait_name, &check_ty, clause.trait_span)
                {
                    self.ck.diags.items.push(
                        Diagnostic::error(
                            "E0277",
                            format!("`{}` does not satisfy `{}`", check_ty, clause.trait_name),
                            span,
                        )
                        .note(format!(
                            "`{}` must be `{}`",
                            clause.param, clause.trait_name
                        )),
                    );
                }
            }
        }
        let id = match self.ck.instantiate_fn(def_idx, concrete.clone()) {
            Ok(id) => id,
            Err(()) => {
                return TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                };
            }
        };
        let func = self.ck.program.fn_by_id(id).clone();
        if self.is_pure && !func.is_pure {
            self.pure_error(
                format!("`pure` function calls non-pure function `{}`", func.name),
                span,
            );
        }
        let mut final_args = Vec::new();
        for (arg, param) in checked_args.into_iter().zip(func.params.iter()) {
            final_args.push(self.coerce(arg, &param.ty, span));
        }
        let out = TExpr {
            kind: TExprKind::Call {
                target: CallTarget::Fn(id),
                args: final_args,
            },
            ty: func.ret.clone(),
            span,
            constant: None,
        };
        let constant = if func.is_pure || func.is_static {
            self.ck.fold(&out)
        } else {
            None
        };
        TExpr { constant, ..out }
    }

    fn construct_struct(
        &mut self,
        def_idx: usize,
        explicit: Option<Vec<Ty>>,
        args: &[Expr],
        span: Span,
        is_new: bool,
    ) -> TExpr {
        let def = self.ck.struct_defs[def_idx].clone();
        let n = def.generics.len();
        if let Some(v) = &explicit {
            if v.len() != n {
                self.ck.diags.items.push(Diagnostic::error(
                    "E0322",
                    format!(
                        "`{}` expects {} type argument(s), found {}",
                        def.name,
                        n,
                        v.len()
                    ),
                    span,
                ));
            }
        }
        let mut targs: Vec<Ty> = match &explicit {
            Some(v) => (0..n)
                .map(|i| v.get(i).cloned().unwrap_or_else(|| self.ck.fresh_infer()))
                .collect(),
            None => (0..n).map(|_| self.ck.fresh_infer()).collect(),
        };
        let mut subst = HashMap::new();
        for (i, g) in def.generics.iter().enumerate() {
            subst.insert(g.name.clone(), targs[i].clone());
        }
        let field_tys: Vec<Ty> = def
            .fields
            .iter()
            .map(|f| self.ck.resolve_type_expr(&f.ty, &subst))
            .collect();
        let mut checked = Vec::new();
        for (arg, field_ty) in args.iter().zip(field_tys.iter()) {
            let a = self.check_expr(arg);
            self.ck.unify(field_ty, &a.ty, span);
            checked.push(a);
        }
        for t in targs.iter_mut() {
            *t = self.ck.resolve_ty(t);
        }
        let id = match self.ck.instantiate_struct(def_idx, targs.clone()) {
            Ty::Struct(id) => id,
            _ => {
                return TExpr {
                    kind: TExprKind::Void,
                    ty: Ty::Void,
                    span,
                    constant: None,
                };
            }
        };
        let info = self.ck.program.struct_by_id(id).clone();
        let mut final_args = Vec::new();
        for (arg, field) in checked.into_iter().zip(info.fields.iter()) {
            final_args.push(self.coerce(arg, &field.ty, span));
        }
        let ty = if is_new {
            Ty::Ref(Box::new(Ty::Struct(id)))
        } else {
            Ty::Struct(id)
        };
        TExpr {
            kind: if is_new {
                TExprKind::NewStruct {
                    struct_id: id,
                    args: final_args,
                }
            } else {
                TExprKind::StructNew {
                    struct_id: id,
                    args: final_args,
                }
            },
            ty,
            span,
            constant: None,
        }
    }

    fn pick_fn(&mut self, name: &str, argc: usize) -> usize {
        let candidates = self.ck.fn_names.get(name).cloned().unwrap_or_default();
        if let Some(idx) = candidates.iter().find(|idx| {
            let def = &self.ck.fn_defs[**idx];
            !def.params.last().map(|p| p.is_variadic).unwrap_or(false) && def.params.len() == argc
        }) {
            return *idx;
        }
        if let Some(idx) = candidates.iter().find(|idx| {
            let def = &self.ck.fn_defs[**idx];
            def.params.last().map(|p| p.is_variadic).unwrap_or(false)
                && argc + 1 >= def.params.len()
        }) {
            return *idx;
        }
        *candidates.first().unwrap_or(&0)
    }

    fn resolve_type_args(&mut self, args: &[Expr]) -> Vec<Ty> {
        let mut out = Vec::new();
        for a in args {
            out.push(self.expr_to_ty(a));
        }
        out
    }

    fn expr_to_ty(&mut self, expr: &Expr) -> Ty {
        match &expr.kind {
            ExprKind::Var(name) => {
                if name == "_" {
                    return self.ck.fresh_infer();
                }
                if let Some(t) = self.subst.get(name) {
                    return t.clone();
                }
                if let Some(k) = IntKind::from_name(name) {
                    return Ty::Int(k);
                }
                if let Some(k) = FloatKind::from_name(name) {
                    return Ty::Float(k);
                }
                match name.as_str() {
                    "bool" => Ty::Bool,
                    "str" => Ty::Str,
                    "rune" => Ty::Rune,
                    "void" => Ty::Void,
                    _ => {
                        if let Some(idx) = self.ck.struct_names.get(name).copied() {
                            self.ck.instantiate_struct(idx, Vec::new())
                        } else if let Some(idx) = self.ck.enum_names.get(name).copied() {
                            self.ck.instantiate_enum(idx, Vec::new())
                        } else {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0201",
                                format!("unknown type `{}`", name),
                                expr.span,
                            ));
                            Ty::Void
                        }
                    }
                }
            }
            ExprKind::Int(v) => Ty::Value(*v),
            ExprKind::Call { callee, args } => {
                if let ExprKind::Var(name) = &callee.kind {
                    if name == "ref" {
                        if args.len() != 1 {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`ref` expects exactly one type argument",
                                expr.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.expr_to_ty(&args[0]);
                        return Ty::Ref(Box::new(inner));
                    }
                    if name == "vec" {
                        if args.len() != 1 {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`vec` expects exactly one type argument",
                                expr.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.expr_to_ty(&args[0]);
                        return Ty::Vector(Box::new(inner));
                    }
                    if name == "ptr" {
                        if args.len() != 1 {
                            self.ck.diags.items.push(Diagnostic::error(
                                "E0209",
                                "`ptr` expects exactly one type argument",
                                expr.span,
                            ));
                            return Ty::Void;
                        }
                        let inner = self.expr_to_ty(&args[0]);
                        return Ty::Ref(Box::new(inner));
                    }
                    let targs: Vec<Ty> = args.iter().map(|a| self.expr_to_ty(a)).collect();
                    if let Some(idx) = self.ck.struct_names.get(name).copied() {
                        return self.ck.instantiate_struct(idx, targs);
                    }
                    if let Some(idx) = self.ck.enum_names.get(name).copied() {
                        return self.ck.instantiate_enum(idx, targs);
                    }
                }
                self.ck
                    .diags
                    .items
                    .push(Diagnostic::error("E0201", "expected a type", expr.span));
                Ty::Void
            }
            ExprKind::Static(inner) => self.expr_to_ty(inner),
            _ => {
                self.ck
                    .diags
                    .items
                    .push(Diagnostic::error("E0201", "expected a type", expr.span));
                Ty::Void
            }
        }
    }
}

struct FnChecker<'c, 'a> {
    ck: &'c mut Checker<'a>,
    subst: HashMap<String, Ty>,
    scopes: Vec<HashMap<String, VarId>>,
    vars: HashMap<VarId, (String, Ty)>,
    packs: HashMap<VarId, Vec<VarId>>,
    consts: HashMap<VarId, ConstValue>,
    ret: Ty,
    loop_depth: usize,
    is_pure: bool,
    joined: HashSet<VarId>,
    future_alias: HashMap<VarId, VarId>,
}

fn scan_with_escapes(stmts: &[TStmt], loop_depth: usize, out: &mut Vec<(Span, &'static str)>) {
    for stmt in stmts {
        match stmt {
            TStmt::Return { span, .. } => out.push((*span, "return")),
            TStmt::Break { span } if loop_depth == 0 => out.push((*span, "break")),
            TStmt::Continue { span } if loop_depth == 0 => out.push((*span, "continue")),
            TStmt::If {
                then_body,
                else_body,
                ..
            } => {
                scan_with_escapes(then_body, loop_depth, out);
                scan_with_escapes(else_body, loop_depth, out);
            }
            TStmt::Match { arms, .. } => {
                for arm in arms {
                    scan_with_escapes(&arm.body, loop_depth, out);
                }
            }
            TStmt::While { body, .. }
            | TStmt::ForRange { body, .. }
            | TStmt::ParFor { body, .. } => {
                scan_with_escapes(body, loop_depth + 1, out);
            }
            TStmt::ParBlock { tasks, .. } => {
                let _ = tasks;
            }
            TStmt::With { body, .. } => scan_with_escapes(body, loop_depth, out),
            TStmt::Defer { body, .. } => scan_with_escapes(body, 0, out),
            TStmt::Var { unwrap, .. } => {
                if let Some(unwrap) = unwrap {
                    scan_with_escapes(&unwrap.else_body, loop_depth, out);
                }
            }
            _ => {}
        }
    }
}

fn builtin(name: &str) -> Option<Builtin> {
    Some(match name {
        "print" => Builtin::Print,
        "sqrt" => Builtin::Sqrt,
        "abs" => Builtin::Abs,
        "floor" => Builtin::Floor,
        "ceil" => Builtin::Ceil,
        "min" => Builtin::Min,
        "max" => Builtin::Max,
        "panic" => Builtin::Panic,
        _ => return None,
    })
}

fn deref_vec(ty: &Ty) -> Ty {
    match ty {
        Ty::Ref(inner) if matches!(**inner, Ty::Vector(_)) => (**inner).clone(),
        _ => ty.clone(),
    }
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
        out.push('_');
    }
    out
}

fn int_literal_value(expr: &Expr) -> Option<i128> {
    match &expr.kind {
        ExprKind::Int(value) => Some(*value),
        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
            ExprKind::Int(value) => value.checked_neg(),
            _ => None,
        },
        _ => None,
    }
}

fn float_literal_value(expr: &Expr) -> Option<f64> {
    match &expr.kind {
        ExprKind::Float(value) => Some(*value),
        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
            ExprKind::Float(value) => Some(-*value),
            _ => None,
        },
        _ => None,
    }
}

fn default_int_ty(value: i128) -> Option<Ty> {
    let i32_ty = Ty::Int(IntKind::I32);
    let i64_ty = Ty::Int(IntKind::I64);
    let u64_ty = Ty::Int(IntKind::U64);
    if int_fits(&IntKind::I32, value) {
        Some(i32_ty)
    } else if int_fits(&IntKind::I64, value) {
        Some(i64_ty)
    } else if int_fits(&IntKind::U64, value) {
        Some(u64_ty)
    } else {
        None
    }
}

fn int_fits(kind: &IntKind, value: i128) -> bool {
    let bits = kind.bits() as u32;
    if kind.signed() {
        let bound = 1i128 << (bits - 1);
        value >= -bound && value < bound
    } else {
        value >= 0 && (bits >= 128 || value < (1i128 << bits))
    }
}

fn common_numeric_ty(a: &Ty, b: &Ty) -> Option<Ty> {
    if a == b {
        return Some(a.clone());
    }
    match (a, b) {
        (Ty::Float(x), Ty::Float(y)) => Some(Ty::Float(if *x == FloatKind::F64 || *y == FloatKind::F64 {
            FloatKind::F64
        } else {
            FloatKind::F32
        })),
        (Ty::Float(k), Ty::Int(_)) | (Ty::Int(_), Ty::Float(k)) => Some(Ty::Float(*k)),
        (Ty::Int(x), Ty::Int(y)) => Some(Ty::Int(promote_int(*x, *y))),
        _ => None,
    }
}

fn promote_int(a: IntKind, b: IntKind) -> IntKind {
    if a == b {
        return a;
    }
    if a.signed() == b.signed() {
        return if a.bits() >= b.bits() { a } else { b };
    }
    let signed = if a.signed() { a } else { b };
    let unsigned = if a.signed() { b } else { a };
    if signed.bits() > unsigned.bits() {
        signed
    } else {
        unsigned
    }
}

fn widen_int_const(ty: Ty, value: i128) -> Ty {
    let Ty::Int(kind) = ty else {
        return ty;
    };
    if int_fits(&kind, value) {
        return ty;
    }
    if int_fits(&IntKind::I64, value) {
        Ty::Int(IntKind::I64)
    } else if int_fits(&IntKind::U64, value) {
        Ty::Int(IntKind::U64)
    } else {
        ty
    }
}

fn cast_const(value: ConstValue, to: &Ty) -> ConstValue {
    match (value, to) {
        (ConstValue::Int(v), Ty::Int(k)) => {
            let bits = k.bits();
            let mask = if bits >= 128 {
                i128::MAX
            } else {
                (1i128 << bits) - 1
            };
            let mut v = v & mask;
            if k.signed() && bits < 128 && (v & (1i128 << (bits - 1))) != 0 {
                v -= 1i128 << bits;
            }
            ConstValue::Int(v)
        }
        (ConstValue::Int(v), Ty::Float(_)) => ConstValue::Float(v as f64),
        (ConstValue::Float(v), Ty::Float(_)) => ConstValue::Float(v),
        (ConstValue::Float(v), Ty::Int(_)) => ConstValue::Int(v as i128),
        (ConstValue::Int(v), Ty::Rune) => ConstValue::Rune(v as u32),
        (ConstValue::Rune(v), Ty::Int(_)) => ConstValue::Int(v as i128),
        (v, _) => v,
    }
}
