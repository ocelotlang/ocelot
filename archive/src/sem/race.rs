use std::collections::{HashMap, HashSet};

use crate::ast::{AssignOp, BinOp, UnOp};
use crate::diag::Diagnostic;
use crate::sem::program::Program;
use crate::sem::typed::*;
use crate::sem::types::*;
use crate::source::Span;

#[derive(Clone)]
struct Write {
    root: VarId,
    affine: (i64, i64),
    span: Span,
}

#[derive(Clone)]
struct Read {
    root: VarId,
    affine: Option<(i64, i64)>,
    span: Span,
}

struct Analysis<'a> {
    program: &'a Program,
    vars: &'a HashMap<VarId, (String, Ty)>,
    loop_var: Option<VarId>,
    reduce_var: Option<VarId>,
    alias: HashMap<VarId, VarId>,
    fresh: HashSet<VarId>,
    writes: Vec<Write>,
    reads: Vec<Read>,
    diags: Vec<Diagnostic>,
}

pub fn check_par_for(
    body: &[TStmt],
    loop_var: VarId,
    reduce_var: Option<VarId>,
    vars: &HashMap<VarId, (String, Ty)>,
    program: &Program,
    span: Span,
) -> Vec<Diagnostic> {
    let mut analysis = Analysis {
        program,
        vars,
        loop_var: Some(loop_var),
        reduce_var,
        alias: HashMap::new(),
        fresh: HashSet::new(),
        writes: Vec::new(),
        reads: Vec::new(),
        diags: Vec::new(),
    };
    analysis.stmts(body);
    analysis.finish(span);
    analysis.diags
}

pub fn check_par_block(
    tasks: &[TExpr],
    vars: &HashMap<VarId, (String, Ty)>,
    program: &Program,
    span: Span,
) -> Vec<Diagnostic> {
    let mut analysis = Analysis {
        program,
        vars,
        loop_var: None,
        reduce_var: None,
        alias: HashMap::new(),
        fresh: HashSet::new(),
        writes: Vec::new(),
        reads: Vec::new(),
        diags: Vec::new(),
    };
    for task in tasks {
        analysis.expr(task);
    }
    analysis.finish(span);
    analysis.diags
}

impl<'a> Analysis<'a> {
    fn finish(&mut self, span: Span) {
        let mut emitted: HashSet<Span> = HashSet::new();
        for write in self.writes.clone() {
            for read in self.reads.clone() {
                if read.root != write.root {
                    continue;
                }
                if read.affine == Some(write.affine) {
                    continue;
                }
                if !emitted.insert(read.span) {
                    continue;
                }
                let name = self
                    .vars
                    .get(&read.root)
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| format!("v{}", read.root));
                self.diags.push(
                    Diagnostic::error(
                        "E0412",
                        "par for body reads state written by another iteration",
                        read.span,
                    )
                    .label(read.span, format!("this read of `{}` may race", name))
                    .label(write.span, "another iteration writes here")
                    .note(
                        "each iteration must read and write the same element, or disjoint elements",
                    )
                    .help("restructure the loop so iterations do not depend on each other"),
                );
            }
        }
        let _ = span;
    }

    fn resolve(&self, var: VarId) -> VarId {
        let mut current = var;
        let mut guard = 0;
        while let Some(next) = self.alias.get(&current).copied() {
            if next == current || guard > 64 {
                break;
            }
            current = next;
            guard += 1;
        }
        current
    }

    fn is_safe_root(&self, root: VarId) -> bool {
        let root = self.resolve(root);
        self.fresh.contains(&root) || self.reduce_var == Some(root)
    }

    fn var_name(&self, root: VarId) -> String {
        self.vars
            .get(&root)
            .map(|(name, _)| name.clone())
            .unwrap_or_else(|| format!("v{}", root))
    }

    fn type_has_refs(&self, ty: &Ty) -> bool {
        self.ck_has_shared_mutable(ty)
    }

    fn ck_has_shared_mutable(&self, ty: &Ty) -> bool {
        !self.is_safe_handle(ty, 0)
    }

    fn is_safe_handle(&self, ty: &Ty, depth: usize) -> bool {
        if depth > 16 {
            return false;
        }
        match ty {
            Ty::Void
            | Ty::Bool
            | Ty::Str
            | Ty::Rune
            | Ty::Int(_)
            | Ty::Float(_)
            | Ty::Atomic(_)
            | Ty::Lock(_)
            | Ty::Chan(_)
            | Ty::Fn(_, _)
            | Ty::Never => true,
            Ty::Struct(id) => self
                .program
                .structs
                .get(*id as usize)
                .map(|info| {
                    info.fields
                        .iter()
                        .all(|field| self.is_safe_handle(&field.ty, depth + 1))
                })
                .unwrap_or(false),
            Ty::Enum(id) => self
                .program
                .enums
                .get(*id as usize)
                .map(|info| {
                    info.variants.iter().all(|variant| {
                        variant
                            .payload
                            .as_ref()
                            .map(|payload| self.is_safe_handle(payload, depth + 1))
                            .unwrap_or(true)
                    })
                })
                .unwrap_or(false),
            Ty::Array(inner, _) => self.is_safe_handle(inner, depth + 1),
            Ty::Tuple(items) => items
                .iter()
                .all(|item| self.is_safe_handle(item, depth + 1)),
            Ty::Ref(inner) => {
                matches!(&**inner, Ty::Struct(_) | Ty::Enum(_))
                    && self.is_safe_handle(inner, depth + 1)
            }
            _ => false,
        }
    }

    fn affine(&self, expr: &TExpr) -> Option<(i64, i64)> {
        let loop_var = self.loop_var?;
        match &expr.kind {
            TExprKind::Local(var) if *var == loop_var => Some((1, 0)),
            TExprKind::Const(ConstValue::Int(value)) => Some((0, *value as i64)),
            TExprKind::Cast { value, .. } => self.affine(value),
            TExprKind::Unary(UnOp::Neg, value) => {
                let (a, b) = self.affine(value)?;
                Some((-a, -b))
            }
            TExprKind::Binary(op, lhs, rhs) => {
                let (a, b) = self.affine(lhs)?;
                let (c, d) = self.affine(rhs)?;
                match op {
                    BinOp::Add => Some((a + c, b + d)),
                    BinOp::Sub => Some((a - c, b - d)),
                    BinOp::Mul => {
                        if a == 0 {
                            Some((0, b * d))
                        } else if c == 0 {
                            Some((a * d, b * d))
                        } else {
                            None
                        }
                    }
                    BinOp::Div => {
                        if c == 0 && d != 0 {
                            Some((a / d, b / d))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn access(&self, expr: &TExpr) -> Option<(VarId, Option<(i64, i64)>)> {
        match &expr.kind {
            TExprKind::Local(var) => Some((*var, None)),
            TExprKind::Field { base, .. } => self.access(base),
            TExprKind::Deref { value } => self.access(value),
            TExprKind::Index { base, index }
            | TExprKind::BufIndex { base, index, .. }
            | TExprKind::SliceGet {
                slice: base, index, ..
            } => {
                let (root, affine) = self.access(base)?;
                Some((
                    root,
                    affine.or_else(|| self.affine(index).filter(|(a, _)| *a != 0)),
                ))
            }
            _ => None,
        }
    }

    fn resolved_access(&self, expr: &TExpr) -> Option<(VarId, Option<(i64, i64)>)> {
        let (root, affine) = self.access(expr)?;
        Some((self.resolve(root), affine))
    }

    fn record_read(&mut self, expr: &TExpr) {
        let span = expr.span;
        if let Some((root, affine)) = self.resolved_access(expr) {
            if !self.is_safe_root(root) {
                self.reads.push(Read { root, affine, span });
            }
        }
        self.index_reads(expr);
    }

    fn index_reads(&mut self, expr: &TExpr) {
        match &expr.kind {
            TExprKind::Index { index, .. }
            | TExprKind::BufIndex { index, .. }
            | TExprKind::SliceGet { index, .. } => {
                self.expr(index);
            }
            TExprKind::Field { base, .. } | TExprKind::Deref { value: base } => {
                self.index_reads(base);
            }
            _ => {}
        }
    }

    fn write_place(&mut self, expr: &TExpr, span: Span, mutating_call: bool) {
        self.index_reads(expr);
        let Some((root, affine)) = self.resolved_access(expr) else {
            self.diags.push(
                Diagnostic::error(
                    "E0412",
                    "par for body writes to a location the compiler cannot analyse",
                    span,
                )
                .note("writes in a parallel loop must go through the loop index, a reduce variable, or an atomic/lock"),
            );
            return;
        };
        if self.is_safe_root(root) {
            return;
        }
        let name = self.var_name(root);
        match affine {
            Some(affine) => {
                self.writes.push(Write { root, affine, span });
            }
            None => {
                let message = if mutating_call {
                    format!("par for body mutates `{}` from every iteration", name)
                } else {
                    "par for body writes to shared state".to_string()
                };
                self.diags.push(
                    Diagnostic::error("E0412", message, span)
                        .label(span, "every iteration accesses the same location")
                        .note("a `par for` body may only write through the loop index, to a `reduce` variable, or through `atomic`/`lock`")
                        .help("index the write with the loop variable, or make it a reduction"),
                );
            }
        }
    }

    fn write_indexed(&mut self, base: &TExpr, index: &TExpr, span: Span) {
        self.expr(index);
        let Some((root, affine)) = self.resolved_access(base) else {
            self.write_place(base, span, true);
            return;
        };
        let root = self.resolve(root);
        if self.is_safe_root(root) {
            return;
        }
        let affine = affine.or_else(|| self.affine(index).filter(|(a, _)| *a != 0));
        if let Some(affine) = affine {
            self.writes.push(Write { root, affine, span });
        } else {
            self.write_place(base, span, true);
        }
    }

    fn stmts(&mut self, stmts: &[TStmt]) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &TStmt) {
        match stmt {
            TStmt::Var {
                var,
                ty,
                value,
                unwrap,
                ..
            } => {
                if let Some(value) = value {
                    self.expr(value);
                    self.bind_alias(*var, value, ty);
                } else {
                    self.fresh.insert(*var);
                }
                if let Some(unwrap) = unwrap {
                    self.stmts(&unwrap.else_body);
                    self.fresh.insert(*var);
                }
            }
            TStmt::Assign {
                target,
                op,
                value,
                span,
            } => {
                self.expr(value);
                self.index_reads(target);
                self.write_place(target, *span, false);
                if *op != AssignOp::Assign {
                    if let Some((root, affine)) = self.resolved_access(target) {
                        if !self.is_safe_root(root) {
                            self.reads.push(Read {
                                root,
                                affine,
                                span: target.span,
                            });
                        }
                    }
                }
                if let TExprKind::Local(var) = target.kind {
                    if self.type_has_refs(&target.ty) {
                        self.bind_alias(var, value, &target.ty);
                    }
                }
            }
            TStmt::Expr(expr) => self.expr(expr),
            TStmt::Return { value, .. } => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            TStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                self.expr(cond);
                self.stmts(then_body);
                self.stmts(else_body);
            }
            TStmt::While { cond, body, .. } => {
                self.expr(cond);
                self.stmts(body);
            }
            TStmt::ForRange {
                var, lo, hi, body, ..
            } => {
                self.expr(lo);
                self.expr(hi);
                self.fresh.insert(*var);
                self.stmts(body);
            }
            TStmt::Match { value, arms, .. } => {
                self.expr(value);
                for arm in arms {
                    for (var, ty) in &arm.bindings {
                        if self.type_has_refs(ty) {
                            self.fresh.remove(var);
                        } else {
                            self.fresh.insert(*var);
                        }
                    }
                    self.stmts(&arm.body);
                }
            }
            TStmt::ParFor {
                lo, hi, body, span, ..
            } => {
                self.diags.push(
                    Diagnostic::error("E0416", "nested `par for` is not supported", *span)
                        .note("a parallel loop cannot contain another parallel loop"),
                );
                self.expr(lo);
                self.expr(hi);
                self.stmts(body);
            }
            TStmt::ParBlock { tasks, span } => {
                self.diags.push(
                    Diagnostic::error("E0416", "nested `par` block is not supported", *span)
                        .note("a parallel loop cannot contain another parallel block"),
                );
                for task in tasks {
                    self.expr(task);
                }
            }
            TStmt::With {
                lock, var, body, ..
            } => {
                self.expr(lock);
                self.fresh.insert(*var);
                self.stmts(body);
            }
            TStmt::Defer { body, .. } => self.stmts(body),
            TStmt::Assert { cond, .. } => self.expr(cond),
            TStmt::Break { .. } | TStmt::Continue { .. } => {}
        }
    }

    fn bind_alias(&mut self, var: VarId, value: &TExpr, ty: &Ty) {
        if !self.type_has_refs(ty) {
            self.fresh.insert(var);
            return;
        }
        if let Some((root, _)) = self.resolved_access(value) {
            self.alias.insert(var, root);
            return;
        }
        match &value.kind {
            TExprKind::VectorNew { .. }
            | TExprKind::VectorLiteral { .. }
            | TExprKind::List(_)
            | TExprKind::StructNew { .. }
            | TExprKind::NewStruct { .. }
            | TExprKind::EnumNew { .. }
            | TExprKind::NewEnum { .. } => {
                self.fresh.insert(var);
            }
            TExprKind::Cast { value, .. } => self.bind_alias(var, value, ty),
            _ => {}
        }
    }

    fn expr(&mut self, expr: &TExpr) {
        match &expr.kind {
            TExprKind::Const(_) | TExprKind::Void | TExprKind::FnRef(_) => {}
            TExprKind::Local(_) => self.record_read(expr),
            TExprKind::Tuple(items) | TExprKind::List(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            TExprKind::Unary(_, value) => self.expr(value),
            TExprKind::Binary(_, lhs, rhs) => {
                self.expr(lhs);
                self.expr(rhs);
            }
            TExprKind::Call { target, args } => {
                for arg in args {
                    self.expr(arg);
                }
                match target {
                    CallTarget::Fn(id) => {
                        let pure = self
                            .program
                            .funcs
                            .get(*id as usize)
                            .map(|f| f.is_pure)
                            .unwrap_or(false);
                        if !pure {
                            for arg in args {
                                self.call_write(arg, expr.span);
                            }
                        }
                    }
                    CallTarget::Builtin(_) => {}
                    CallTarget::Runtime(name) => {
                        if !name.starts_with("oc_atomic_add") {
                            self.diags.push(
                                Diagnostic::error(
                                    "E0417",
                                    "runtime or external call in a `par for` body",
                                    expr.span,
                                )
                                .note("the compiler cannot prove that this call is free of shared writes"),
                            );
                        }
                    }
                }
            }
            TExprKind::IndirectCall { callee, args, .. } => {
                self.expr(callee);
                for arg in args {
                    self.expr(arg);
                }
                for arg in args {
                    self.call_write(arg, expr.span);
                }
            }
            TExprKind::Field { base, .. } | TExprKind::Deref { value: base } => {
                if self.access(expr).is_some() {
                    self.record_read(expr);
                } else {
                    self.expr(base);
                }
            }
            TExprKind::Index { base, index }
            | TExprKind::BufIndex { base, index, .. }
            | TExprKind::SliceGet {
                slice: base, index, ..
            } => {
                if self.access(expr).is_some() {
                    self.record_read(expr);
                } else {
                    self.expr(base);
                    self.expr(index);
                }
            }
            TExprKind::Cast { value, .. } => self.expr(value),
            TExprKind::StructNew { args, .. } | TExprKind::NewStruct { args, .. } => {
                for arg in args {
                    self.expr(arg);
                }
            }
            TExprKind::NewEnum { value, .. } => self.expr(value),
            TExprKind::EnumNew { payload, .. } => {
                if let Some(payload) = payload {
                    self.expr(payload);
                }
            }
            TExprKind::EnumTag { value, .. } => self.expr(value),
            TExprKind::EnumPayload { value, .. } => self.expr(value),
            TExprKind::GetOption { base, index, .. } => {
                self.expr(base);
                self.expr(index);
            }
            TExprKind::Try { value, .. } => self.expr(value),
            TExprKind::VectorNew { cap, .. } => self.expr(cap),
            TExprKind::VectorLiteral { values, .. } => {
                for value in values {
                    self.expr(value);
                }
            }
            TExprKind::VectorPush { vec, value, .. } => {
                self.expr(value);
                self.write_place(vec, expr.span, true);
            }
            TExprKind::VectorPop { vec, .. } | TExprKind::VectorClear { vec } => {
                self.write_place(vec, expr.span, true);
            }
            TExprKind::VectorLen { vec } => {
                let _ = vec;
            }
            TExprKind::VectorGet { vec, index, .. } => {
                self.index_reads(vec);
                self.expr(index);
                if let Some((root, affine)) = self.resolved_access(vec) {
                    let root = self.resolve(root);
                    if !self.is_safe_root(root) {
                        self.reads.push(Read {
                            root,
                            affine: affine.or_else(|| self.affine(index).filter(|(a, _)| *a != 0)),
                            span: expr.span,
                        });
                    }
                }
            }
            TExprKind::VectorSet {
                vec, index, value, ..
            } => {
                self.expr(value);
                self.write_indexed(vec, index, expr.span);
            }
            TExprKind::SliceNew { vec, .. } => {
                let _ = vec;
            }
            TExprKind::SliceLen { .. } => {}
            TExprKind::StrLen { value } => self.expr(value),
            TExprKind::AtomicNew { value, .. } => self.expr(value),
            TExprKind::AtomicLoad { .. } => {}
            TExprKind::AtomicStore { value, .. } => self.expr(value),
            TExprKind::LockNew { value, .. } => self.expr(value),
            TExprKind::LockGet { .. } => {}
            TExprKind::LockSet { value, .. } => self.expr(value),
            TExprKind::LockUpdate { func, .. } => self.expr(func),
            TExprKind::ChanNew { cap, .. } => self.expr(cap),
            TExprKind::ChanSend { value, .. } => self.expr(value),
            TExprKind::ChanRecv { .. } => {}
            TExprKind::ChanClose { .. } => {}
            TExprKind::ChanLen { .. } => {}
            TExprKind::BufAlloc { count, .. } => self.expr(count),
            TExprKind::BufLen { .. } => {}
            TExprKind::IoArgv | TExprKind::IoStdin => {}
            TExprKind::IoFile { path } => self.expr(path),
            TExprKind::Spawn(inner) => {
                self.diags.push(
                    Diagnostic::error(
                        "E0414",
                        "`spawn` is not allowed inside a parallel loop",
                        expr.span,
                    )
                    .label(expr.span, "this task is created by every iteration")
                    .note("a spawned task inside `par for` creates unbounded nested parallelism")
                    .help("move the `spawn` outside the loop"),
                );
                self.expr(inner);
            }
            TExprKind::Join { value } => {
                self.diags.push(
                    Diagnostic::error(
                        "E0415",
                        "`join` is not allowed inside a parallel loop",
                        expr.span,
                    )
                    .note("joining a future from several iterations is a shared read"),
                );
                self.expr(value);
            }
        }
    }

    fn call_write(&mut self, arg: &TExpr, span: Span) {
        if !self.type_has_refs(&arg.ty) {
            return;
        }
        if let Some((root, affine)) = self.resolved_access(arg) {
            let root = self.resolve(root);
            if self.is_safe_root(root) {
                return;
            }
            if let Some(affine) = affine {
                self.writes.push(Write { root, affine, span });
            } else {
                self.write_place(arg, span, true);
            }
        }
    }
}
