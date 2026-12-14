use std::collections::HashMap;

use crate::ast::{BinOp, UnOp};
use crate::sem::program::Program;
use crate::sem::typed::*;
use crate::sem::types::*;

pub struct Interp<'a> {
    pub program: &'a Program,
    locals: HashMap<VarId, ConstValue>,
    fuel: u64,
    depth: usize,
}

pub fn eval_function(
    program: &Program,
    id: FnInstId,
    args: Vec<ConstValue>,
) -> Result<ConstValue, String> {
    let mut interp = Interp::new(program);
    interp.call(id, args)
}

impl<'a> Interp<'a> {
    pub fn new(program: &'a Program) -> Self {
        Self {
            program,
            locals: HashMap::new(),
            fuel: 4_000_000,
            depth: 0,
        }
    }

    fn tick(&mut self) -> Result<(), String> {
        if self.fuel == 0 {
            return Err("comptime evaluation limit reached".into());
        }
        self.fuel -= 1;
        Ok(())
    }

    pub fn call(&mut self, id: FnInstId, args: Vec<ConstValue>) -> Result<ConstValue, String> {
        if self.depth > 512 {
            return Err("comptime recursion limit reached".into());
        }
        self.depth += 1;
        let func = self.program.fn_by_id(id).clone();
        if !func.is_pure && !func.is_static {
            self.depth -= 1;
            return Err(format!("`{}` is not pure", func.name));
        }
        if args.len() != func.params.len() {
            self.depth -= 1;
            return Err(format!("wrong argument count for `{}`", func.name));
        }
        let saved = self.locals.clone();
        for (param, arg) in func.params.iter().zip(args) {
            self.locals.insert(param.var, arg);
        }
        let result = self.eval_body(&func.body);
        self.locals = saved;
        self.depth -= 1;
        match result? {
            Some(v) => Ok(v),
            None => Ok(ConstValue::Unit),
        }
    }

    fn eval_body(&mut self, body: &[TStmt]) -> Result<Option<ConstValue>, String> {
        for stmt in body {
            match stmt {
                TStmt::Var { var, value, .. } => {
                    let v = match value {
                        Some(e) => self.eval_expr(e)?,
                        None => ConstValue::Unit,
                    };
                    self.locals.insert(*var, v);
                }
                TStmt::Assign {
                    target, op, value, ..
                } => {
                    let rhs = self.eval_expr(value)?;
                    if let TExprKind::Local(var) = target.kind {
                        let new = if *op == crate::ast::AssignOp::Assign {
                            rhs
                        } else {
                            let lhs = self
                                .locals
                                .get(&var)
                                .cloned()
                                .ok_or_else(|| "uninitialized variable".to_string())?;
                            let bin = match op {
                                crate::ast::AssignOp::Add => BinOp::Add,
                                crate::ast::AssignOp::Sub => BinOp::Sub,
                                crate::ast::AssignOp::Mul => BinOp::Mul,
                                crate::ast::AssignOp::Div => BinOp::Div,
                                crate::ast::AssignOp::Rem => BinOp::Rem,
                                crate::ast::AssignOp::Assign => BinOp::Add,
                            };
                            self.binary(bin, lhs, rhs, &target.ty)?
                        };
                        self.locals.insert(var, new);
                    }
                }
                TStmt::Expr(e) => {
                    self.eval_expr(e)?;
                }
                TStmt::Return { value, .. } => {
                    let v = match value {
                        Some(e) => Some(self.eval_expr(e)?),
                        None => Some(ConstValue::Unit),
                    };
                    return Ok(v);
                }
                TStmt::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let c = self.eval_cond(cond)?;
                    let result = if c {
                        self.eval_body(then_body)?
                    } else {
                        self.eval_body(else_body)?
                    };
                    if result.is_some() {
                        return Ok(result);
                    }
                }
                TStmt::While { cond, body, .. } => loop {
                    if !self.eval_cond(cond)? {
                        break;
                    }
                    if let Some(v) = self.eval_body(body)? {
                        return Ok(Some(v));
                    }
                },
                TStmt::ForRange {
                    var, lo, hi, body, ..
                } => {
                    let lo = self.eval_int(lo)?;
                    let hi = self.eval_int(hi)?;
                    let mut i = lo;
                    while i < hi {
                        self.locals.insert(*var, ConstValue::Int(i as i128));
                        if let Some(v) = self.eval_body(body)? {
                            return Ok(Some(v));
                        }
                        i += 1;
                    }
                }
                TStmt::ParFor {
                    var, lo, hi, body, ..
                } => {
                    let lo = self.eval_int(lo)?;
                    let hi = self.eval_int(hi)?;
                    let mut i = lo;
                    while i < hi {
                        self.locals.insert(*var, ConstValue::Int(i as i128));
                        if let Some(v) = self.eval_body(body)? {
                            return Ok(Some(v));
                        }
                        i += 1;
                    }
                }
                TStmt::ParBlock { tasks, .. } => {
                    for task in tasks {
                        self.eval_expr(task)?;
                    }
                }
                TStmt::With { .. } => {
                    return Err("`with` is not supported at comptime".into());
                }
                TStmt::Defer { .. } => {
                    return Err("`defer` is not supported at comptime".into());
                }
                TStmt::Assert { cond, .. } => {
                    if !self.eval_cond(cond)? {
                        return Err("assertion failed during comptime evaluation".into());
                    }
                }
                TStmt::Match { .. } => {
                    return Err("match is not supported at comptime".into());
                }
                TStmt::Break { .. } | TStmt::Continue { .. } => {}
            }
        }
        Ok(None)
    }

    fn eval_cond(&mut self, expr: &TExpr) -> Result<bool, String> {
        match self.eval_expr(expr)? {
            ConstValue::Bool(b) => Ok(b),
            other => Err(format!("expected bool, found {:?}", other)),
        }
    }

    fn eval_int(&mut self, expr: &TExpr) -> Result<i64, String> {
        match self.eval_expr(expr)? {
            ConstValue::Int(v) => Ok(v as i64),
            ConstValue::Float(v) => Ok(v as i64),
            other => Err(format!("expected integer, found {:?}", other)),
        }
    }

    pub fn eval_with(
        &mut self,
        expr: &TExpr,
        bindings: &[(VarId, ConstValue)],
    ) -> Result<ConstValue, String> {
        let mut saved = Vec::new();
        for (var, value) in bindings {
            saved.push((*var, self.locals.insert(*var, value.clone())));
        }
        let result = self.eval_expr(expr);
        for (var, old) in saved.into_iter().rev() {
            match old {
                Some(v) => {
                    self.locals.insert(var, v);
                }
                None => {
                    self.locals.remove(&var);
                }
            }
        }
        result
    }

    pub fn eval_expr(&mut self, expr: &TExpr) -> Result<ConstValue, String> {
        self.tick()?;
        if let Some(c) = &expr.constant {
            return Ok(c.clone());
        }
        match &expr.kind {
            TExprKind::Const(v) => Ok(v.clone()),
            TExprKind::Local(var) => self
                .locals
                .get(var)
                .cloned()
                .ok_or_else(|| "comptime read of uninitialized variable".into()),
            TExprKind::Unary(op, value) => {
                let v = self.eval_expr(value)?;
                self.unary(*op, v, &expr.ty)
            }
            TExprKind::Binary(op, lhs, rhs) => {
                let a = self.eval_expr(lhs)?;
                let b = self.eval_expr(rhs)?;
                self.binary(*op, a, b, &expr.ty)
            }
            TExprKind::Cast { value, to } => {
                let v = self.eval_expr(value)?;
                self.cast(v, to)
            }
            TExprKind::Call { target, args } => {
                let mut vals = Vec::new();
                for arg in args {
                    vals.push(self.eval_expr(arg)?);
                }
                match target {
                    CallTarget::Fn(id) => self.call(*id, vals),
                    CallTarget::Builtin(b) => self.builtin(*b, vals, &expr.ty),
                    CallTarget::Runtime(name) => {
                        Err(format!("`{}` is not available at comptime", name))
                    }
                }
            }
            TExprKind::List(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(self.eval_expr(item)?);
                }
                Ok(ConstValue::List(out))
            }
            TExprKind::Void => Ok(ConstValue::Unit),
            _ => Err("expression is not comptime evaluable".into()),
        }
    }

    fn normalize(&self, ty: &Ty, value: i128) -> ConstValue {
        match ty {
            Ty::Int(k) => {
                let bits = k.bits();
                let mask = if bits >= 128 {
                    i128::MAX
                } else {
                    (1i128 << bits) - 1
                };
                let mut v = value & mask;
                if k.signed() && bits < 128 && (v & (1i128 << (bits - 1))) != 0 {
                    v -= 1i128 << bits;
                }
                ConstValue::Int(v)
            }
            Ty::Float(FloatKind::F32) => match value {
                _ => ConstValue::Int(value),
            },
            _ => ConstValue::Int(value),
        }
    }

    fn unary(&self, op: UnOp, value: ConstValue, ty: &Ty) -> Result<ConstValue, String> {
        match (op, value) {
            (UnOp::Neg, ConstValue::Int(v)) => Ok(self.normalize(ty, -v)),
            (UnOp::Neg, ConstValue::Float(v)) => Ok(ConstValue::Float(-v)),
            (UnOp::Not, ConstValue::Bool(v)) => Ok(ConstValue::Bool(!v)),
            (UnOp::BitNot, ConstValue::Int(v)) => Ok(self.normalize(ty, !v)),
            _ => Err("invalid unary operation at comptime".into()),
        }
    }

    fn binary(
        &self,
        op: BinOp,
        a: ConstValue,
        b: ConstValue,
        ty: &Ty,
    ) -> Result<ConstValue, String> {
        match (op, &a, &b) {
            (BinOp::Add, ConstValue::Int(x), ConstValue::Int(y)) => Ok(self.normalize(ty, x + y)),
            (BinOp::Sub, ConstValue::Int(x), ConstValue::Int(y)) => Ok(self.normalize(ty, x - y)),
            (BinOp::Mul, ConstValue::Int(x), ConstValue::Int(y)) => Ok(self.normalize(ty, x * y)),
            (BinOp::Div, ConstValue::Int(x), ConstValue::Int(y)) => {
                if *y == 0 {
                    return Err("division by zero at comptime".into());
                }
                Ok(self.normalize(ty, x / y))
            }
            (BinOp::Rem, ConstValue::Int(x), ConstValue::Int(y)) => {
                if *y == 0 {
                    return Err("remainder by zero at comptime".into());
                }
                Ok(self.normalize(ty, x % y))
            }
            (BinOp::BitAnd, ConstValue::Int(x), ConstValue::Int(y)) => {
                Ok(self.normalize(ty, x & y))
            }
            (BinOp::BitOr, ConstValue::Int(x), ConstValue::Int(y)) => Ok(self.normalize(ty, x | y)),
            (BinOp::BitXor, ConstValue::Int(x), ConstValue::Int(y)) => {
                Ok(self.normalize(ty, x ^ y))
            }
            (BinOp::Shl, ConstValue::Int(x), ConstValue::Int(y)) => {
                Ok(self.normalize(ty, x << (*y as u32).min(127)))
            }
            (BinOp::Shr, ConstValue::Int(x), ConstValue::Int(y)) => {
                Ok(self.normalize(ty, x >> (*y as u32).min(127)))
            }
            (BinOp::Add, ConstValue::Float(x), ConstValue::Float(y)) => {
                Ok(ConstValue::Float(x + y))
            }
            (BinOp::Sub, ConstValue::Float(x), ConstValue::Float(y)) => {
                Ok(ConstValue::Float(x - y))
            }
            (BinOp::Mul, ConstValue::Float(x), ConstValue::Float(y)) => {
                Ok(ConstValue::Float(x * y))
            }
            (BinOp::Div, ConstValue::Float(x), ConstValue::Float(y)) => {
                Ok(ConstValue::Float(x / y))
            }
            (BinOp::Rem, ConstValue::Float(x), ConstValue::Float(y)) => {
                Ok(ConstValue::Float(x % y))
            }
            (BinOp::And, ConstValue::Bool(x), ConstValue::Bool(y)) => {
                Ok(ConstValue::Bool(*x && *y))
            }
            (BinOp::Or, ConstValue::Bool(x), ConstValue::Bool(y)) => Ok(ConstValue::Bool(*x || *y)),
            (BinOp::Eq, _, _) => Ok(ConstValue::Bool(self.equal(&a, &b))),
            (BinOp::Ne, _, _) => Ok(ConstValue::Bool(!self.equal(&a, &b))),
            (BinOp::Lt, ConstValue::Int(x), ConstValue::Int(y)) => Ok(ConstValue::Bool(x < y)),
            (BinOp::Le, ConstValue::Int(x), ConstValue::Int(y)) => Ok(ConstValue::Bool(x <= y)),
            (BinOp::Gt, ConstValue::Int(x), ConstValue::Int(y)) => Ok(ConstValue::Bool(x > y)),
            (BinOp::Ge, ConstValue::Int(x), ConstValue::Int(y)) => Ok(ConstValue::Bool(x >= y)),
            (BinOp::Lt, ConstValue::Float(x), ConstValue::Float(y)) => Ok(ConstValue::Bool(x < y)),
            (BinOp::Le, ConstValue::Float(x), ConstValue::Float(y)) => Ok(ConstValue::Bool(x <= y)),
            (BinOp::Gt, ConstValue::Float(x), ConstValue::Float(y)) => Ok(ConstValue::Bool(x > y)),
            (BinOp::Ge, ConstValue::Float(x), ConstValue::Float(y)) => Ok(ConstValue::Bool(x >= y)),
            (BinOp::Lt, ConstValue::Rune(x), ConstValue::Rune(y)) => Ok(ConstValue::Bool(x < y)),
            (BinOp::Le, ConstValue::Rune(x), ConstValue::Rune(y)) => Ok(ConstValue::Bool(x <= y)),
            (BinOp::Gt, ConstValue::Rune(x), ConstValue::Rune(y)) => Ok(ConstValue::Bool(x > y)),
            (BinOp::Ge, ConstValue::Rune(x), ConstValue::Rune(y)) => Ok(ConstValue::Bool(x >= y)),
            (BinOp::Add, ConstValue::Str(x), ConstValue::Str(y)) => {
                Ok(ConstValue::Str(format!("{}{}", x, y)))
            }
            _ => Err("invalid binary operation at comptime".into()),
        }
    }

    fn equal(&self, a: &ConstValue, b: &ConstValue) -> bool {
        match (a, b) {
            (ConstValue::Int(x), ConstValue::Int(y)) => x == y,
            (ConstValue::Float(x), ConstValue::Float(y)) => x == y,
            (ConstValue::Bool(x), ConstValue::Bool(y)) => x == y,
            (ConstValue::Str(x), ConstValue::Str(y)) => x == y,
            (ConstValue::Rune(x), ConstValue::Rune(y)) => x == y,
            (ConstValue::Unit, ConstValue::Unit) => true,
            (ConstValue::List(x), ConstValue::List(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(a, b)| self.equal(a, b))
            }
            _ => false,
        }
    }

    fn cast(&self, value: ConstValue, to: &Ty) -> Result<ConstValue, String> {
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
                Ok(ConstValue::Int(v))
            }
            (ConstValue::Int(v), Ty::Float(_)) => Ok(ConstValue::Float(v as f64)),
            (ConstValue::Float(v), Ty::Float(_)) => Ok(ConstValue::Float(v)),
            (ConstValue::Float(v), Ty::Int(_)) => Ok(ConstValue::Int(v as i128)),
            (ConstValue::Bool(v), Ty::Int(_)) => Ok(ConstValue::Int(v as i128)),
            (ConstValue::Int(v), Ty::Bool) => Ok(ConstValue::Bool(v != 0)),
            (ConstValue::Str(v), Ty::Str) => Ok(ConstValue::Str(v)),
            (ConstValue::Int(v), Ty::Rune) => Ok(ConstValue::Rune(v as u32)),
            (ConstValue::Rune(v), Ty::Int(_)) => Ok(ConstValue::Int(v as i128)),
            (ConstValue::Rune(v), Ty::Rune) => Ok(ConstValue::Rune(v)),
            (v, _) => Ok(v),
        }
    }

    fn builtin(
        &mut self,
        b: Builtin,
        args: Vec<ConstValue>,
        ty: &Ty,
    ) -> Result<ConstValue, String> {
        match b {
            Builtin::Sqrt => match args.first() {
                Some(ConstValue::Float(v)) => Ok(ConstValue::Float(v.sqrt())),
                Some(ConstValue::Int(v)) => Ok(ConstValue::Float((*v as f64).sqrt())),
                _ => Err("sqrt expects a number".into()),
            },
            Builtin::Abs => match args.first() {
                Some(ConstValue::Int(v)) => Ok(ConstValue::Int(v.abs())),
                Some(ConstValue::Float(v)) => Ok(ConstValue::Float(v.abs())),
                _ => Err("abs expects a number".into()),
            },
            Builtin::Floor => match args.first() {
                Some(ConstValue::Float(v)) => Ok(ConstValue::Float(v.floor())),
                _ => Err("floor expects a float".into()),
            },
            Builtin::Ceil => match args.first() {
                Some(ConstValue::Float(v)) => Ok(ConstValue::Float(v.ceil())),
                _ => Err("ceil expects a float".into()),
            },
            Builtin::Min | Builtin::Max => {
                if args.len() != 2 {
                    return Err("min/max expect two numbers".into());
                }
                let a = args[0].clone();
                let other = args[1].clone();
                let take_a = match (&a, &other) {
                    (ConstValue::Int(x), ConstValue::Int(y)) => x <= y,
                    (ConstValue::Float(x), ConstValue::Float(y)) => x <= y,
                    _ => true,
                };
                Ok(if b == Builtin::Min {
                    if take_a { a } else { other }
                } else if take_a {
                    other
                } else {
                    a
                })
            }
            Builtin::Print => Ok(ConstValue::Unit),
            Builtin::Panic => Err("panic during comptime evaluation".into()),
        }
        .map(|v| match (&v, ty) {
            (ConstValue::Int(x), Ty::Int(_)) => self.normalize(ty, *x),
            _ => v,
        })
    }
}
