use std::collections::{BTreeSet, HashMap};

use crate::ast::{AssignOp, BinOp, UnOp};
use crate::ir::types::*;
use crate::sem::program::Program;
use crate::sem::typed::*;
use crate::sem::types::*;

struct LoopCtx {
    exit: BlockId,
    continue_block: BlockId,
    params: Vec<(VarId, ValueId)>,
}

struct Builder {
    func: Function,
    current: BlockId,
    env: HashMap<VarId, ValueId>,
    terminated: bool,
    loops: Vec<LoopCtx>,
    outlined: Vec<Function>,
}

impl Builder {
    fn new(func: Function) -> Self {
        Self {
            func,
            current: 0,
            env: HashMap::new(),
            terminated: false,
            loops: Vec::new(),
            outlined: Vec::new(),
        }
    }

    fn value(&mut self, ty: Ty) -> ValueId {
        let id = self.func.next_value;
        self.func.next_value += 1;
        self.func.value_tys.push(ty);
        id
    }

    fn value_ty(&self, value: ValueId) -> Ty {
        self.func.value_ty(value)
    }

    fn emit(&mut self, inst: Inst) {
        if self.terminated {
            return;
        }
        self.func.blocks[self.current as usize].insts.push(inst);
    }

    fn set_term(&mut self, term: Terminator) {
        if self.terminated {
            return;
        }
        self.func.blocks[self.current as usize].term = term;
        self.terminated = true;
    }

    fn br(&mut self, target: BlockId, args: Vec<ValueId>) {
        self.set_term(Terminator::Br { target, args });
    }

    fn cond_br(
        &mut self,
        cond: ValueId,
        then_target: BlockId,
        then_args: Vec<ValueId>,
        else_target: BlockId,
        else_args: Vec<ValueId>,
    ) {
        self.set_term(Terminator::CondBr {
            cond,
            then_target,
            then_args,
            else_target,
            else_args,
        });
    }

    fn ret(&mut self, value: Option<ValueId>) {
        self.set_term(Terminator::Ret(value));
    }

    fn switch(&mut self, block: BlockId) {
        self.current = block;
        self.terminated = false;
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.func.blocks.len() as BlockId;
        self.func.blocks.push(Block::default());
        id
    }

    fn const_value(&mut self, value: ConstValue, ty: Ty) -> ValueId {
        let dst = self.value(ty.clone());
        self.emit(Inst::Const { dst, ty, value });
        dst
    }

    fn zero(&mut self, ty: &Ty) -> ValueId {
        let c = match ty {
            Ty::Bool => ConstValue::Bool(false),
            Ty::Int(_) => ConstValue::Int(0),
            Ty::Float(_) => ConstValue::Float(0.0),
            Ty::Str => ConstValue::Str(String::new()),
            _ => ConstValue::Unit,
        };
        self.const_value(c, ty.clone())
    }

    fn sorted_env_keys(env: &HashMap<VarId, ValueId>) -> Vec<VarId> {
        let set: BTreeSet<VarId> = env.keys().copied().collect();
        set.into_iter().collect()
    }

    fn make_block_params(
        &mut self,
        keys: &[VarId],
        env: &HashMap<VarId, ValueId>,
    ) -> (BlockId, HashMap<VarId, ValueId>, Vec<(VarId, ValueId)>) {
        let mut params = Vec::new();
        let mut new_env = HashMap::new();
        for key in keys {
            let ty = self.value_ty(env[key]);
            let value = self.value(ty.clone());
            params.push((value, ty));
            new_env.insert(*key, value);
        }
        let block = self.func.blocks.len() as BlockId;
        let var_params = keys
            .iter()
            .zip(params.iter())
            .map(|(k, (v, _))| (*k, *v))
            .collect();
        self.func.blocks.push(Block {
            params,
            insts: Vec::new(),
            term: Terminator::Unreachable,
        });
        (block, new_env, var_params)
    }

    fn lower_stmts(&mut self, stmts: &[TStmt]) {
        for stmt in stmts {
            if self.terminated {
                break;
            }
            self.lower_stmt(stmt);
        }
    }

    fn lower_stmt(&mut self, stmt: &TStmt) {
        match stmt {
            TStmt::Let { var, ty, value, .. } => {
                let v = match value {
                    Some(e) => self.lower_expr(e),
                    None => self.zero(ty),
                };
                self.env.insert(*var, v);
            }
            TStmt::Assign {
                target, op, value, ..
            } => self.lower_assign(target, *op, value),
            TStmt::Expr(e) => {
                self.lower_expr(e);
            }
            TStmt::Return { value, .. } => {
                let v = value.as_ref().map(|e| self.lower_expr(e));
                self.ret(v);
            }
            TStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => self.lower_if(cond, then_body, else_body),
            TStmt::While { cond, body, .. } => self.lower_while(cond, body),
            TStmt::ForRange {
                var, lo, hi, body, ..
            } => {
                let lo_v = self.lower_expr(lo);
                let hi_v = self.lower_expr(hi);
                self.env.insert(*var, lo_v);
                self.lower_loop_values(*var, lo_v, hi_v, body);
            }
            TStmt::ParFor {
                var,
                lo,
                hi,
                body,
                reduce,
                ..
            } => {
                let lo_v = self.lower_expr(lo);
                let hi_v = self.lower_expr(hi);
                if reduce.is_some() {
                    self.env.insert(*var, lo_v);
                    self.lower_loop_values(*var, lo_v, hi_v, body);
                } else {
                    self.lower_par_for(*var, lo_v, hi_v, body);
                }
            }
            TStmt::ParBlock { tasks, .. } => {
                for task in tasks {
                    self.lower_expr(task);
                }
            }
            TStmt::Assert { cond, .. } => {
                let c = self.lower_expr(cond);
                self.emit(Inst::Assert { cond: c });
            }
            TStmt::Break { .. } => {
                if let Some(ctx) = self.loops.last() {
                    let exit = ctx.exit;
                    self.br(exit, Vec::new());
                }
            }
            TStmt::Continue { .. } => {
                if let Some(ctx) = self
                    .loops
                    .last()
                    .map(|c| (c.continue_block, c.params.clone()))
                {
                    let args = ctx
                        .1
                        .iter()
                        .map(|(var, _)| self.env.get(var).copied().unwrap_or(0))
                        .collect();
                    self.br(ctx.0, args);
                }
            }
        }
    }

    fn lower_if(&mut self, cond: &TExpr, then_body: &[TStmt], else_body: &[TStmt]) {
        let cond_v = self.lower_expr(cond);
        let pre_env = self.env.clone();
        let then_block = self.new_block();
        let else_block = self.new_block();
        self.cond_br(cond_v, then_block, Vec::new(), else_block, Vec::new());

        self.switch(then_block);
        self.env = pre_env.clone();
        self.lower_stmts(then_body);
        let then_live = !self.terminated;
        let then_env = self.env.clone();
        let then_end = self.current;

        self.switch(else_block);
        self.env = pre_env.clone();
        self.lower_stmts(else_body);
        let else_live = !self.terminated;
        let else_env = self.env.clone();
        let else_end = self.current;

        if !then_live && !else_live {
            self.terminated = true;
            return;
        }

        let mut keys: BTreeSet<VarId> = BTreeSet::new();
        keys.extend(then_env.keys().copied());
        keys.extend(else_env.keys().copied());
        keys.extend(pre_env.keys().copied());

        let mut params = Vec::new();
        let mut then_args = Vec::new();
        let mut else_args = Vec::new();
        let mut join_env = HashMap::new();
        let mut var_params = Vec::new();
        for key in keys {
            let tv = then_env.get(&key).or_else(|| pre_env.get(&key)).copied();
            let ev = else_env.get(&key).or_else(|| pre_env.get(&key)).copied();
            let (tv, ev) = match (tv, ev) {
                (Some(a), Some(b)) => (a, b),
                _ => continue,
            };
            let ty = self.value_ty(tv);
            let param = self.value(ty.clone());
            params.push((param, ty));
            join_env.insert(key, param);
            var_params.push((key, param));
            then_args.push(tv);
            else_args.push(ev);
        }

        let join = self.func.blocks.len() as BlockId;
        self.func.blocks.push(Block {
            params,
            insts: Vec::new(),
            term: Terminator::Unreachable,
        });

        if then_live {
            self.switch(then_end);
            self.br(join, then_args);
        }
        if else_live {
            self.switch(else_end);
            self.br(join, else_args);
        }

        self.switch(join);
        self.env = join_env;
        let _ = var_params;
    }

    fn lower_while(&mut self, cond: &TExpr, body: &[TStmt]) {
        let pre_env = self.env.clone();
        let keys = Builder::sorted_env_keys(&pre_env);
        let (header, header_env, header_params) = self.make_block_params(&keys, &pre_env);
        let pre_args: Vec<ValueId> = keys.iter().map(|k| pre_env[k]).collect();
        self.br(header, pre_args);

        self.switch(header);
        self.env = header_env.clone();
        let cond_v = self.lower_expr(cond);
        let body_block = self.new_block();
        let exit = self.new_block();
        self.cond_br(cond_v, body_block, Vec::new(), exit, Vec::new());

        self.loops.push(LoopCtx {
            exit,
            continue_block: header,
            params: header_params.clone(),
        });
        self.switch(body_block);
        self.env = header_env.clone();
        self.lower_stmts(body);
        if !self.terminated {
            let args = keys
                .iter()
                .map(|k| self.env.get(k).copied().unwrap_or(header_env[k]))
                .collect();
            self.br(header, args);
        }
        self.loops.pop();

        self.switch(exit);
        self.env = header_env;
    }

    fn lower_loop_values(&mut self, var: VarId, lo: ValueId, hi: ValueId, body: &[TStmt]) {
        let mut pre_env = self.env.clone();
        pre_env.insert(var, lo);
        let keys = Builder::sorted_env_keys(&pre_env);
        let (header, header_env, _header_params) = self.make_block_params(&keys, &pre_env);
        let pre_args: Vec<ValueId> = keys.iter().map(|k| pre_env[k]).collect();
        self.br(header, pre_args);

        self.switch(header);
        self.env = header_env.clone();
        let var_v = header_env[&var];
        let zero = self.const_value(ConstValue::Int(0), Ty::usize());
        let one = self.const_value(ConstValue::Int(1), Ty::usize());
        let _ = zero;
        let cond = self.value(Ty::Bool);
        let var_ty = self.value_ty(var_v);
        self.emit(Inst::Cmp {
            dst: cond,
            op: BinOp::Lt,
            ty: var_ty.clone(),
            lhs: var_v,
            rhs: hi,
        });
        let body_block = self.new_block();
        let exit = self.new_block();
        self.cond_br(cond, body_block, Vec::new(), exit, Vec::new());
        let (latch, latch_env, latch_params) = self.make_block_params(&keys, &header_env);

        self.loops.push(LoopCtx {
            exit,
            continue_block: latch,
            params: latch_params.clone(),
        });
        self.switch(body_block);
        self.env = header_env.clone();
        self.lower_stmts(body);
        if !self.terminated {
            let args = keys
                .iter()
                .map(|k| self.env.get(k).copied().unwrap_or(header_env[k]))
                .collect();
            self.br(latch, args);
        }
        self.loops.pop();

        self.switch(latch);
        self.env = latch_env.clone();
        let cur_var = latch_env[&var];
        let next = self.value(var_ty.clone());
        self.emit(Inst::Bin {
            dst: next,
            op: BinOp::Add,
            ty: var_ty.clone(),
            lhs: cur_var,
            rhs: one,
        });
        let args = keys
            .iter()
            .map(|k| if *k == var { next } else { latch_env[k] })
            .collect();
        self.br(header, args);

        self.switch(exit);
        self.env = header_env;
    }

    fn lower_par_for(&mut self, var: VarId, lo: ValueId, hi: ValueId, body: &[TStmt]) {
        let keys = Builder::sorted_env_keys(&self.env);
        let ctx_len = keys.len().max(1);
        let ctx_ty = Ty::Array(Box::new(Ty::Ref(Box::new(Ty::Void))), ctx_len);
        let ctx_ptr = self.value(Ty::Ref(Box::new(ctx_ty.clone())));
        self.emit(Inst::Alloca {
            dst: ctx_ptr,
            ty: ctx_ty.clone(),
        });

        for (idx, key) in keys.iter().enumerate() {
            let value = self.env[key];
            let ty = self.value_ty(value);
            let slot_ty = Ty::Ref(Box::new(ty.clone()));
            let slot = self.value(slot_ty.clone());
            self.emit(Inst::Alloca {
                dst: slot,
                ty: ty.clone(),
            });
            self.emit(Inst::Store {
                ptr: slot,
                value,
                ty: ty.clone(),
            });
            let void_ptr = self.value(Ty::Ref(Box::new(Ty::Void)));
            self.emit(Inst::Cast {
                dst: void_ptr,
                value: slot,
                from: slot_ty,
                to: Ty::Ref(Box::new(Ty::Void)),
            });
            let index = self.const_value(ConstValue::Int(idx as i128), Ty::usize());
            let elem_ptr = self.value(Ty::Ref(Box::new(Ty::Void)));
            self.emit(Inst::ElemPtr {
                dst: elem_ptr,
                base: ctx_ptr,
                index,
                elem_ty: Ty::Ref(Box::new(Ty::Void)),
            });
            self.emit(Inst::Store {
                ptr: elem_ptr,
                value: void_ptr,
                ty: Ty::Ref(Box::new(Ty::Void)),
            });
        }

        let body_name = self.lower_outlined_par_body(var, &keys, body, ctx_len);
        self.emit(Inst::ParFor {
            lo,
            hi,
            ctx: ctx_ptr,
            body: body_name,
        });
    }

    fn lower_outlined_par_body(
        &mut self,
        var: VarId,
        keys: &[VarId],
        body: &[TStmt],
        ctx_len: usize,
    ) -> String {
        let name = format!("{}__par{}", self.func.name, self.outlined.len());
        let c_name = format!("{}_par{}", self.func.c_name, self.outlined.len());
        let mut f = Function::new(name, c_name.clone(), Ty::Void);
        let ctx_v = f.next_value;
        f.next_value += 1;
        f.value_tys.push(Ty::Ref(Box::new(Ty::Void)));
        let lo_v = f.next_value;
        f.next_value += 1;
        f.value_tys.push(Ty::usize());
        let hi_v = f.next_value;
        f.next_value += 1;
        f.value_tys.push(Ty::usize());
        f.params = vec![ctx_v, lo_v, hi_v];

        let mut b = Builder::new(f);
        let mut env = HashMap::new();
        for (idx, key) in keys.iter().enumerate() {
            let ty = self.value_ty(self.env[key]);
            let index = b.const_value(ConstValue::Int(idx as i128), Ty::usize());
            let elem_ptr = b.value(Ty::Ref(Box::new(Ty::Void)));
            b.emit(Inst::ElemPtr {
                dst: elem_ptr,
                base: ctx_v,
                index,
                elem_ty: Ty::Ref(Box::new(Ty::Void)),
            });
            let loaded = b.value(Ty::Ref(Box::new(Ty::Void)));
            b.emit(Inst::Load {
                dst: loaded,
                ptr: elem_ptr,
                ty: Ty::Ref(Box::new(Ty::Void)),
            });
            let typed = b.value(Ty::Ref(Box::new(ty.clone())));
            b.emit(Inst::Cast {
                dst: typed,
                value: loaded,
                from: Ty::Ref(Box::new(Ty::Void)),
                to: Ty::Ref(Box::new(ty.clone())),
            });
            let val = b.value(ty.clone());
            b.emit(Inst::Load {
                dst: val,
                ptr: typed,
                ty: ty.clone(),
            });
            env.insert(*key, val);
        }
        let _ = ctx_len;
        b.env = env;
        b.lower_loop_values(var, lo_v, hi_v, body);
        let (f, nested) = b.finish(&Ty::Void);
        self.outlined.push(f);
        self.outlined.extend(nested);
        c_name
    }

    fn lower_assign(&mut self, target: &TExpr, op: AssignOp, value: &TExpr) {
        match &target.kind {
            TExprKind::Local(var) => {
                let rhs = self.lower_expr(value);
                let new = if op == AssignOp::Assign {
                    rhs
                } else {
                    let old = self.env.get(var).copied().unwrap_or_else(|| {
                        let ty = target.ty.clone();
                        self.zero(&ty)
                    });
                    let op = assign_binop(op);
                    let dst = self.value(target.ty.clone());
                    self.emit(Inst::Bin {
                        dst,
                        op,
                        ty: target.ty.clone(),
                        lhs: old,
                        rhs,
                    });
                    dst
                };
                self.env.insert(*var, new);
            }
            TExprKind::Field {
                base,
                struct_id,
                field,
                through_ref,
            } => {
                if *through_ref {
                    let base_v = self.lower_expr(base);
                    let ptr = self.value(Ty::Ref(Box::new(target.ty.clone())));
                    self.emit(Inst::FieldPtr {
                        dst: ptr,
                        base: base_v,
                        struct_id: *struct_id,
                        field: *field,
                        ty: target.ty.clone(),
                    });
                    let new = if op == AssignOp::Assign {
                        self.lower_expr(value)
                    } else {
                        let old = self.value(target.ty.clone());
                        self.emit(Inst::Load {
                            dst: old,
                            ptr,
                            ty: target.ty.clone(),
                        });
                        let rhs = self.lower_expr(value);
                        let dst = self.value(target.ty.clone());
                        self.emit(Inst::Bin {
                            dst,
                            op: assign_binop(op),
                            ty: target.ty.clone(),
                            lhs: old,
                            rhs,
                        });
                        dst
                    };
                    self.emit(Inst::Store {
                        ptr,
                        value: new,
                        ty: target.ty.clone(),
                    });
                } else {
                    let base_v = self.lower_expr(base);
                    let slot = self.value(target.ty.clone());
                    let _ = slot;
                    let base_ty = self.value_ty(base_v);
                    let base_slot = self.value(Ty::Ref(Box::new(base_ty.clone())));
                    self.emit(Inst::Alloca {
                        dst: base_slot,
                        ty: base_ty.clone(),
                    });
                    self.emit(Inst::Store {
                        ptr: base_slot,
                        value: base_v,
                        ty: base_ty.clone(),
                    });
                    let ptr = self.value(Ty::Ref(Box::new(target.ty.clone())));
                    self.emit(Inst::FieldPtr {
                        dst: ptr,
                        base: base_slot,
                        struct_id: *struct_id,
                        field: *field,
                        ty: target.ty.clone(),
                    });
                    let new = if op == AssignOp::Assign {
                        self.lower_expr(value)
                    } else {
                        let old = self.value(target.ty.clone());
                        self.emit(Inst::Load {
                            dst: old,
                            ptr,
                            ty: target.ty.clone(),
                        });
                        let rhs = self.lower_expr(value);
                        let dst = self.value(target.ty.clone());
                        self.emit(Inst::Bin {
                            dst,
                            op: assign_binop(op),
                            ty: target.ty.clone(),
                            lhs: old,
                            rhs,
                        });
                        dst
                    };
                    self.emit(Inst::Store {
                        ptr,
                        value: new,
                        ty: target.ty.clone(),
                    });
                    if let TExprKind::Local(var) = &base.kind {
                        let loaded = self.value(base_ty.clone());
                        self.emit(Inst::Load {
                            dst: loaded,
                            ptr: base_slot,
                            ty: base_ty,
                        });
                        self.env.insert(*var, loaded);
                    }
                }
            }
            TExprKind::Index { base, index } => {
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let base_is_vec = matches!(base.ty, Ty::Vector(_))
                    || matches!(&base.ty, Ty::Ref(inner) if matches!(**inner, Ty::Vector(_)));
                match &target.ty {
                    _ if base_is_vec => {
                        let elem = target.ty.clone();
                        let new = if op == AssignOp::Assign {
                            self.lower_expr(value)
                        } else {
                            let old = self.value(elem.clone());
                            self.emit(Inst::VectorGet {
                                dst: old,
                                vec: base_v,
                                index: index_v,
                                elem: elem.clone(),
                            });
                            let rhs = self.lower_expr(value);
                            let dst = self.value(elem.clone());
                            self.emit(Inst::Bin {
                                dst,
                                op: assign_binop(op),
                                ty: elem.clone(),
                                lhs: old,
                                rhs,
                            });
                            dst
                        };
                        self.emit(Inst::VectorSet {
                            vec: base_v,
                            index: index_v,
                            value: new,
                            elem: target.ty.clone(),
                        });
                    }
                    _ => {
                        let ptr = self.value(Ty::Ref(Box::new(target.ty.clone())));
                        self.emit(Inst::ElemPtr {
                            dst: ptr,
                            base: base_v,
                            index: index_v,
                            elem_ty: target.ty.clone(),
                        });
                        let new = self.lower_expr(value);
                        self.emit(Inst::Store {
                            ptr,
                            value: new,
                            ty: target.ty.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn lower_expr(&mut self, expr: &TExpr) -> ValueId {
        if let Some(c) = &expr.constant {
            return self.const_value(c.clone(), expr.ty.clone());
        }
        match &expr.kind {
            TExprKind::Const(v) => self.const_value(v.clone(), expr.ty.clone()),
            TExprKind::Local(var) => self.env.get(var).copied().unwrap_or_else(|| {
                let ty = expr.ty.clone();
                self.zero(&ty)
            }),
            TExprKind::Unary(op, value) => {
                let v = self.lower_expr(value);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::Un {
                    dst,
                    op: *op,
                    ty: expr.ty.clone(),
                    value: v,
                });
                dst
            }
            TExprKind::Binary(op, lhs, rhs) => {
                let a = self.lower_expr(lhs);
                let b = self.lower_expr(rhs);
                if lhs.ty == Ty::Str && *op == BinOp::Add {
                    let dst = self.value(Ty::Str);
                    self.emit(Inst::Call {
                        dst: Some(dst),
                        target: FnRef::Runtime("oc_str_concat".into()),
                        args: vec![a, b],
                        ret: Ty::Str,
                    });
                    return dst;
                }
                if lhs.ty == Ty::Str && matches!(op, BinOp::Eq | BinOp::Ne) {
                    let eq = self.value(Ty::Bool);
                    self.emit(Inst::Call {
                        dst: Some(eq),
                        target: FnRef::Runtime("oc_str_eq".into()),
                        args: vec![a, b],
                        ret: Ty::Bool,
                    });
                    if *op == BinOp::Eq {
                        return eq;
                    }
                    let dst = self.value(Ty::Bool);
                    self.emit(Inst::Un {
                        dst,
                        op: UnOp::Not,
                        ty: Ty::Bool,
                        value: eq,
                    });
                    return dst;
                }
                let dst = self.value(expr.ty.clone());
                match op {
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => self
                        .emit(Inst::Cmp {
                            dst,
                            op: *op,
                            ty: lhs.ty.clone(),
                            lhs: a,
                            rhs: b,
                        }),
                    _ => self.emit(Inst::Bin {
                        dst,
                        op: *op,
                        ty: expr.ty.clone(),
                        lhs: a,
                        rhs: b,
                    }),
                }
                dst
            }
            TExprKind::Call { target, args } => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.lower_expr(a));
                }
                match target {
                    CallTarget::Fn(id) => {
                        let dst = if expr.ty == Ty::Void {
                            None
                        } else {
                            Some(self.value(expr.ty.clone()))
                        };
                        self.emit(Inst::Call {
                            dst,
                            target: FnRef::Local(*id),
                            args: vals,
                            ret: expr.ty.clone(),
                        });
                        dst.unwrap_or_else(|| self.const_value(ConstValue::Unit, Ty::Void))
                    }
                    CallTarget::Builtin(b) => self.lower_builtin(*b, &vals, expr),
                    CallTarget::Runtime(name) => {
                        let dst = if expr.ty == Ty::Void {
                            None
                        } else {
                            Some(self.value(expr.ty.clone()))
                        };
                        self.emit(Inst::Call {
                            dst,
                            target: FnRef::Runtime(name.clone()),
                            args: vals,
                            ret: expr.ty.clone(),
                        });
                        dst.unwrap_or_else(|| self.const_value(ConstValue::Unit, Ty::Void))
                    }
                }
            }
            TExprKind::Field {
                base,
                struct_id,
                field,
                through_ref,
            } => {
                let base_v = self.lower_expr(base);
                let dst = self.value(expr.ty.clone());
                if *through_ref {
                    let ptr = self.value(Ty::Ref(Box::new(expr.ty.clone())));
                    self.emit(Inst::FieldPtr {
                        dst: ptr,
                        base: base_v,
                        struct_id: *struct_id,
                        field: *field,
                        ty: expr.ty.clone(),
                    });
                    self.emit(Inst::Load {
                        dst,
                        ptr,
                        ty: expr.ty.clone(),
                    });
                } else {
                    self.emit(Inst::FieldGet {
                        dst,
                        base: base_v,
                        struct_id: *struct_id,
                        field: *field,
                        ty: expr.ty.clone(),
                    });
                }
                dst
            }
            TExprKind::Index { base, index } => {
                if let (Some(ConstValue::List(items)), Some(ConstValue::Int(i))) =
                    (&base.constant, &index.constant)
                {
                    if let Some(v) = items.get(*i as usize) {
                        return self.const_value(v.clone(), expr.ty.clone());
                    }
                }
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let elem = expr.ty.clone();
                let dst = self.value(elem.clone());
                self.emit(Inst::VectorGet {
                    dst,
                    vec: base_v,
                    index: index_v,
                    elem,
                });
                dst
            }
            TExprKind::Cast { value, to } => {
                let v = self.lower_expr(value);
                let dst = self.value(to.clone());
                self.emit(Inst::Cast {
                    dst,
                    value: v,
                    from: value.ty.clone(),
                    to: to.clone(),
                });
                dst
            }
            TExprKind::StructNew { struct_id, args } => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.lower_expr(a));
                }
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::StructNew {
                    dst,
                    struct_id: *struct_id,
                    args: vals,
                });
                dst
            }
            TExprKind::NewStruct { struct_id, args } => {
                let mut vals = Vec::new();
                for a in args {
                    vals.push(self.lower_expr(a));
                }
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::NewStruct {
                    dst,
                    struct_id: *struct_id,
                    args: vals,
                });
                dst
            }
            TExprKind::EnumNew {
                enum_id,
                variant,
                payload,
            } => {
                let p = payload.as_ref().map(|e| self.lower_expr(e));
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::EnumNew {
                    dst,
                    enum_id: *enum_id,
                    variant: *variant,
                    payload: p,
                });
                dst
            }
            TExprKind::VectorNew { elem, cap } => {
                let cap_v = self.lower_expr(cap);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::VectorNew {
                    dst,
                    elem: elem.clone(),
                    cap: cap_v,
                });
                dst
            }
            TExprKind::VectorPush { vec, value, elem } => {
                let vec_v = self.lower_expr(vec);
                let val_v = self.lower_expr(value);
                self.emit(Inst::VectorPush {
                    vec: vec_v,
                    value: val_v,
                    elem: elem.clone(),
                });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::VectorPop { vec, elem } => {
                let vec_v = self.lower_expr(vec);
                let dst = self.value(elem.clone());
                self.emit(Inst::VectorPop {
                    dst,
                    vec: vec_v,
                    elem: elem.clone(),
                });
                dst
            }
            TExprKind::VectorLen { vec } => {
                let vec_v = self.lower_expr(vec);
                let dst = self.value(Ty::usize());
                self.emit(Inst::VectorLen { dst, vec: vec_v });
                dst
            }
            TExprKind::VectorGet { vec, index, elem } => {
                let vec_v = self.lower_expr(vec);
                let idx_v = self.lower_expr(index);
                let dst = self.value(elem.clone());
                self.emit(Inst::VectorGet {
                    dst,
                    vec: vec_v,
                    index: idx_v,
                    elem: elem.clone(),
                });
                dst
            }
            TExprKind::VectorSet {
                vec,
                index,
                value,
                elem,
            } => {
                let vec_v = self.lower_expr(vec);
                let idx_v = self.lower_expr(index);
                let val_v = self.lower_expr(value);
                self.emit(Inst::VectorSet {
                    vec: vec_v,
                    index: idx_v,
                    value: val_v,
                    elem: elem.clone(),
                });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::VectorClear { vec } => {
                let vec_v = self.lower_expr(vec);
                self.emit(Inst::VectorClear { vec: vec_v });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::List(items) => {
                let _ = items;
                self.const_value(ConstValue::Unit, expr.ty.clone())
            }
            TExprKind::Spawn(inner) => self.lower_expr(inner),
            TExprKind::Join { value } => self.lower_expr(value),
            TExprKind::Void => self.const_value(ConstValue::Unit, Ty::Void),
        }
    }

    fn lower_builtin(&mut self, b: Builtin, args: &[ValueId], _expr: &TExpr) -> ValueId {
        match b {
            Builtin::Print => {
                for arg in args {
                    let ty = self.value_ty(*arg);
                    let name = print_name(&ty);
                    self.emit(Inst::Call {
                        dst: None,
                        target: FnRef::Runtime(name),
                        args: vec![*arg],
                        ret: Ty::Void,
                    });
                }
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            Builtin::Sqrt => {
                let dst = self.value(Ty::f64());
                self.emit(Inst::Call {
                    dst: Some(dst),
                    target: FnRef::Runtime("sqrt".into()),
                    args: args.to_vec(),
                    ret: Ty::f64(),
                });
                dst
            }
            Builtin::Floor => {
                let dst = self.value(Ty::f64());
                self.emit(Inst::Call {
                    dst: Some(dst),
                    target: FnRef::Runtime("floor".into()),
                    args: args.to_vec(),
                    ret: Ty::f64(),
                });
                dst
            }
            Builtin::Ceil => {
                let dst = self.value(Ty::f64());
                self.emit(Inst::Call {
                    dst: Some(dst),
                    target: FnRef::Runtime("ceil".into()),
                    args: args.to_vec(),
                    ret: Ty::f64(),
                });
                dst
            }
            Builtin::Abs => {
                let ty = self.value_ty(args[0]);
                let name = format!("oc_abs_{}", type_suffix(&ty));
                let dst = self.value(ty.clone());
                self.emit(Inst::Call {
                    dst: Some(dst),
                    target: FnRef::Runtime(name),
                    args: args.to_vec(),
                    ret: ty,
                });
                dst
            }
            Builtin::Min | Builtin::Max => {
                let ty = self.value_ty(args[0]);
                let prefix = if b == Builtin::Min {
                    "oc_min"
                } else {
                    "oc_max"
                };
                let name = format!("{}_{}", prefix, type_suffix(&ty));
                let dst = self.value(ty.clone());
                self.emit(Inst::Call {
                    dst: Some(dst),
                    target: FnRef::Runtime(name),
                    args: args.to_vec(),
                    ret: ty,
                });
                dst
            }
            Builtin::Panic => {
                self.emit(Inst::Call {
                    dst: None,
                    target: FnRef::Runtime("oc_panic".into()),
                    args: Vec::new(),
                    ret: Ty::Void,
                });
                self.set_term(Terminator::Unreachable);
                self.const_value(ConstValue::Unit, Ty::Void)
            }
        }
    }

    fn finish(mut self, ret: &Ty) -> (Function, Vec<Function>) {
        if !self.terminated {
            if *ret == Ty::Void {
                self.ret(None);
            } else {
                let z = self.zero(ret);
                self.ret(Some(z));
            }
        }
        (self.func, self.outlined)
    }
}

pub struct Lowerer<'a> {
    program: &'a Program,
    outlined: Vec<Function>,
}

pub fn lower(program: &Program) -> IrModule {
    let mut lowerer = Lowerer {
        program,
        outlined: Vec::new(),
    };
    let mut funcs = Vec::new();
    for tf in &program.funcs {
        let f = lowerer.lower_function(tf);
        funcs.push(f);
    }
    funcs.extend(lowerer.outlined);
    IrModule {
        funcs,
        strings: Vec::new(),
    }
}

impl<'a> Lowerer<'a> {
    fn lower_function(&mut self, tf: &TFunction) -> Function {
        let f = Function::new(tf.name.clone(), tf.c_name.clone(), tf.ret.clone());
        let mut b = Builder::new(f);
        for p in &tf.params {
            let v = b.value(p.ty.clone());
            b.func.params.push(v);
            b.env.insert(p.var, v);
        }
        b.lower_stmts(&tf.body);
        let (func, outlined) = b.finish(&tf.ret);
        self.outlined.extend(outlined);
        let _ = self.program;
        func
    }
}

fn assign_binop(op: AssignOp) -> BinOp {
    match op {
        AssignOp::Assign | AssignOp::Add => BinOp::Add,
        AssignOp::Sub => BinOp::Sub,
        AssignOp::Mul => BinOp::Mul,
        AssignOp::Div => BinOp::Div,
        AssignOp::Rem => BinOp::Rem,
    }
}

fn print_name(ty: &Ty) -> String {
    match ty {
        Ty::Str => "oc_print_str".into(),
        Ty::Bool => "oc_print_bool".into(),
        Ty::Int(k) => format!("oc_print_{}", k.name()),
        Ty::Float(k) => format!("oc_print_{}", k.name()),
        Ty::Ref(_) | Ty::Vector(_) | Ty::Enum(_) => "oc_print_ptr".into(),
        Ty::Struct(_) => "oc_print_struct".into(),
        _ => "oc_print_ptr".into(),
    }
}

fn type_suffix(ty: &Ty) -> String {
    match ty {
        Ty::Int(k) => k.name().into(),
        Ty::Float(k) => k.name().into(),
        Ty::Bool => "bool".into(),
        _ => "i32".into(),
    }
}
