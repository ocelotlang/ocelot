use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ast::{AssignOp, BinOp, UnOp};
use crate::ir::types::*;
use crate::sem::program::{FieldInfo, Program, StructInfo};
use crate::sem::typed::*;
use crate::sem::types::*;
use crate::source::Span;

struct LoopCtx {
    exit: BlockId,
    continue_block: BlockId,
    params: Vec<(VarId, ValueId)>,
    exit_values: Vec<(VarId, ValueId)>,
}

#[derive(Clone)]
struct DeferScope {
    start: usize,
    is_loop: bool,
}

struct Builder {
    func: Function,
    current: BlockId,
    env: HashMap<VarId, ValueId>,
    terminated: bool,
    loops: Vec<LoopCtx>,
    outlined: Vec<Function>,
    extra_structs: Vec<StructInfo>,
    next_struct_id: u32,
    defers: Vec<Vec<TStmt>>,
    defer_scopes: Vec<DeferScope>,
    next_scope_loop: bool,
}

impl Builder {
    fn new(func: Function, next_struct_id: u32) -> Self {
        Self {
            func,
            current: 0,
            env: HashMap::new(),
            terminated: false,
            loops: Vec::new(),
            outlined: Vec::new(),
            extra_structs: Vec::new(),
            next_struct_id,
            defers: Vec::new(),
            defer_scopes: Vec::new(),
            next_scope_loop: false,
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
            Ty::Rune => ConstValue::Rune(0),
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
        let saved_defers = self.defers.clone();
        let saved_scopes = self.defer_scopes.clone();
        let is_loop = self.next_scope_loop;
        self.next_scope_loop = false;
        self.defer_scopes.push(DeferScope {
            start: self.defers.len(),
            is_loop,
        });
        for stmt in stmts {
            if self.terminated {
                break;
            }
            self.lower_stmt(stmt);
        }
        let scope = self.defer_scopes.pop().expect("defer scope");
        if !self.terminated {
            self.run_defers_from(scope.start);
        }
        self.defers = saved_defers;
        self.defer_scopes = saved_scopes;
    }

    fn run_defers_from(&mut self, start: usize) {
        let bodies: Vec<Vec<TStmt>> = self.defers[start..].iter().cloned().collect();
        for body in bodies.into_iter().rev() {
            if self.terminated {
                break;
            }
            let keys: HashSet<VarId> = self.env.keys().copied().collect();
            self.next_scope_loop = false;
            self.lower_stmts(&body);
            self.env.retain(|key, _| keys.contains(key));
        }
    }

    fn run_escaping_defers(&mut self, to_loop: bool) {
        let start = if to_loop {
            self.defer_scopes
                .iter()
                .rposition(|scope| scope.is_loop)
                .map(|index| self.defer_scopes[index].start)
        } else {
            Some(0)
        };
        if let Some(start) = start {
            self.run_defers_from(start);
            self.defers.truncate(start);
        }
    }

    fn lower_stmt(&mut self, stmt: &TStmt) {
        match stmt {
            TStmt::Var {
                var,
                ty,
                value,
                unwrap,
                ..
            } => {
                let v = match value {
                    Some(e) => self.lower_expr(e),
                    None => self.zero(ty),
                };
                if let Some(unwrap) = unwrap {
                    self.lower_var_unwrap(*var, ty, v, unwrap);
                } else {
                    self.env.insert(*var, v);
                }
            }
            TStmt::Assign {
                target, op, value, ..
            } => self.lower_assign(target, *op, value),
            TStmt::Expr(e) => {
                self.lower_expr(e);
            }
            TStmt::Return { value, .. } => {
                let v = value.as_ref().map(|e| self.lower_expr(e));
                self.run_escaping_defers(false);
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
            TStmt::Match {
                value,
                enum_id,
                arms,
                ..
            } => self.lower_match(value, *enum_id, arms),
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
                if let Some((op, rvar)) = reduce {
                    self.lower_par_reduce(*var, lo_v, hi_v, body, *op, *rvar);
                } else {
                    self.lower_par_for(*var, lo_v, hi_v, body);
                }
            }
            TStmt::ParBlock { tasks, .. } => {
                for task in tasks {
                    self.lower_expr(task);
                }
            }
            TStmt::With {
                lock,
                var,
                ty,
                body,
                ..
            } => {
                let lock_v = self.lower_expr(lock);
                self.emit(Inst::LockEnter { lock: lock_v });
                let dst = self.value(ty.clone());
                self.emit(Inst::LockRead {
                    dst,
                    lock: lock_v,
                    elem: ty.clone(),
                });
                self.env.insert(*var, dst);
                self.lower_stmts(body);
                if !self.terminated {
                    let value = self.env.get(var).copied().unwrap_or(dst);
                    self.emit(Inst::LockWrite {
                        lock: lock_v,
                        value,
                        elem: ty.clone(),
                    });
                    self.emit(Inst::LockLeave { lock: lock_v });
                }
            }
            TStmt::Defer { body, .. } => {
                self.defers.push(body.clone());
            }
            TStmt::Assert { cond, span } => {
                let c = self.lower_expr(cond);
                self.emit(Inst::Assert {
                    cond: c,
                    span: *span,
                });
            }
            TStmt::Break { .. } => {
                if let Some(ctx) = self.loops.last() {
                    let exit = ctx.exit;
                    let exit_values = ctx.exit_values.clone();
                    self.run_escaping_defers(true);
                    let args = exit_values
                        .iter()
                        .map(|(var, default)| self.env.get(var).copied().unwrap_or(*default))
                        .collect();
                    self.br(exit, args);
                }
            }
            TStmt::Continue { .. } => {
                if let Some(ctx) = self
                    .loops
                    .last()
                    .map(|c| (c.continue_block, c.params.clone()))
                {
                    self.run_escaping_defers(true);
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

    fn join_envs(
        &mut self,
        pre_env: &HashMap<VarId, ValueId>,
        live: Vec<(BlockId, HashMap<VarId, ValueId>)>,
    ) {
        if live.is_empty() {
            self.terminated = true;
            return;
        }
        let mut keys: BTreeSet<VarId> = BTreeSet::new();
        keys.extend(pre_env.keys().copied());
        for (_, env) in &live {
            keys.extend(env.keys().copied());
        }
        let mut params = Vec::new();
        let mut join_env = HashMap::new();
        let mut key_tys = HashMap::new();
        for key in &keys {
            let ty = live
                .iter()
                .find_map(|(_, env)| env.get(key).or_else(|| pre_env.get(key)))
                .map(|v| self.value_ty(*v));
            let Some(ty) = ty else {
                continue;
            };
            let param = self.value(ty.clone());
            params.push((param, ty.clone()));
            join_env.insert(*key, param);
            key_tys.insert(*key, ty);
        }
        let join = self.func.blocks.len() as BlockId;
        self.func.blocks.push(Block {
            params,
            insts: Vec::new(),
            term: Terminator::Unreachable,
        });
        for (end, env) in live {
            self.switch(end);
            let mut args = Vec::new();
            for key in &keys {
                if let Some(v) = env.get(key).or_else(|| pre_env.get(key)) {
                    args.push(*v);
                } else if let Some(ty) = key_tys.get(key) {
                    args.push(self.zero(ty));
                }
            }
            self.br(join, args);
        }
        self.switch(join);
        self.env = join_env;
    }

    fn lower_var_unwrap(&mut self, var: VarId, ty: &Ty, enum_v: ValueId, unwrap: &TUnwrap) {
        let pre_env = self.env.clone();
        let tag = self.value(Ty::i32());
        self.emit(Inst::EnumTag {
            dst: tag,
            value: enum_v,
            enum_id: unwrap.enum_id,
        });
        let ok_tag = self.const_value(ConstValue::Int(unwrap.ok_variant as i128), Ty::i32());
        let cond = self.value(Ty::Bool);
        self.emit(Inst::Cmp {
            dst: cond,
            op: BinOp::Eq,
            ty: Ty::i32(),
            lhs: tag,
            rhs: ok_tag,
        });
        let some_block = self.new_block();
        let none_block = self.new_block();
        self.cond_br(cond, some_block, Vec::new(), none_block, Vec::new());

        self.switch(some_block);
        self.env = pre_env.clone();
        let payload = self.value(unwrap.payload_ty.clone());
        self.emit(Inst::EnumPayload {
            dst: payload,
            value: enum_v,
            enum_id: unwrap.enum_id,
            variant: unwrap.ok_variant,
            ty: unwrap.payload_ty.clone(),
        });
        self.env.insert(var, payload);
        let some_live = !self.terminated;
        let some_env = self.env.clone();
        let some_end = self.current;

        self.switch(none_block);
        self.env = pre_env.clone();
        self.lower_stmts(&unwrap.else_body);
        let none_live = !self.terminated;
        if none_live {
            let zero = self.zero(ty);
            self.env.insert(var, zero);
        }
        let none_env = self.env.clone();
        let none_end = self.current;

        let mut live = Vec::new();
        if some_live {
            live.push((some_end, some_env));
        }
        if none_live {
            live.push((none_end, none_env));
        }
        self.join_envs(&pre_env, live);
    }

    fn lower_match(&mut self, value: &TExpr, enum_id: EnumId, arms: &[TMatchArm]) {
        let enum_v = self.lower_expr(value);
        let pre_env = self.env.clone();
        let mut live = Vec::new();
        let mut matched_wildcard = false;
        for arm in arms {
            let Some(variant) = arm.variant else {
                self.env = pre_env.clone();
                self.lower_stmts(&arm.body);
                if !self.terminated {
                    live.push((self.current, self.env.clone()));
                }
                matched_wildcard = true;
                break;
            };
            let tag = self.value(Ty::i32());
            self.emit(Inst::EnumTag {
                dst: tag,
                value: enum_v,
                enum_id,
            });
            let tag_value = self.const_value(ConstValue::Int(variant as i128), Ty::i32());
            let cond = self.value(Ty::Bool);
            self.emit(Inst::Cmp {
                dst: cond,
                op: BinOp::Eq,
                ty: Ty::i32(),
                lhs: tag,
                rhs: tag_value,
            });
            let body = self.new_block();
            let next = self.new_block();
            self.cond_br(cond, body, Vec::new(), next, Vec::new());

            self.switch(body);
            self.env = pre_env.clone();
            if let Some((var, binding_ty)) = arm.bindings.first() {
                let payload = self.value(binding_ty.clone());
                self.emit(Inst::EnumPayload {
                    dst: payload,
                    value: enum_v,
                    enum_id,
                    variant,
                    ty: binding_ty.clone(),
                });
                self.env.insert(*var, payload);
            }
            self.lower_stmts(&arm.body);
            if !self.terminated {
                live.push((self.current, self.env.clone()));
            }
            self.switch(next);
            self.env = pre_env.clone();
        }
        if !matched_wildcard && !self.terminated {
            live.push((self.current, self.env.clone()));
        }
        self.join_envs(&pre_env, live);
    }

    fn lower_logical(&mut self, op: BinOp, lhs: &TExpr, rhs: &TExpr) -> ValueId {
        let lhs_value = self.lower_expr(lhs);
        let pre_env = self.env.clone();
        let rhs_block = self.new_block();
        let short_block = self.new_block();
        let (then_block, else_block) = if op == BinOp::And {
            (rhs_block, short_block)
        } else {
            (short_block, rhs_block)
        };
        self.cond_br(lhs_value, then_block, Vec::new(), else_block, Vec::new());

        self.switch(rhs_block);
        self.env = pre_env.clone();
        let rhs_value = self.lower_expr(rhs);
        let rhs_live = !self.terminated;
        let rhs_end = self.current;

        self.switch(short_block);
        let short_value = self.const_value(ConstValue::Bool(op == BinOp::Or), Ty::Bool);
        let short_live = !self.terminated;
        let short_end = self.current;

        let join_value = self.value(Ty::Bool);
        let join = self.func.blocks.len() as BlockId;
        self.func.blocks.push(Block {
            params: vec![(join_value, Ty::Bool)],
            insts: Vec::new(),
            term: Terminator::Unreachable,
        });
        if rhs_live {
            self.switch(rhs_end);
            self.br(join, vec![rhs_value]);
        }
        if short_live {
            self.switch(short_end);
            self.br(join, vec![short_value]);
        }
        self.switch(join);
        self.env = pre_env;
        join_value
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
        let (exit, exit_env, exit_params) = self.make_block_params(&keys, &header_env);
        let exit_args: Vec<ValueId> = keys.iter().map(|k| header_env[k]).collect();
        self.cond_br(cond_v, body_block, Vec::new(), exit, exit_args);

        self.loops.push(LoopCtx {
            exit,
            continue_block: header,
            params: header_params.clone(),
            exit_values: exit_params,
        });
        self.switch(body_block);
        self.emit(Inst::Safepoint);
        self.env = header_env.clone();
        self.next_scope_loop = true;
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
        self.env = exit_env;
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
        let (exit, exit_env, exit_params) = self.make_block_params(&keys, &header_env);
        let exit_args: Vec<ValueId> = keys.iter().map(|k| header_env[k]).collect();
        self.cond_br(cond, body_block, Vec::new(), exit, exit_args);
        let (latch, latch_env, latch_params) = self.make_block_params(&keys, &header_env);

        self.loops.push(LoopCtx {
            exit,
            continue_block: latch,
            params: latch_params.clone(),
            exit_values: exit_params,
        });
        self.switch(body_block);
        self.env = header_env.clone();
        self.next_scope_loop = true;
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
        self.emit(Inst::Safepoint);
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
        self.env = exit_env;
    }

    fn build_capture_ctx(&mut self, keys: &[VarId]) -> ValueId {
        let ctx_len = keys.len().max(1);
        let ctx_ty = Ty::Array(Box::new(Ty::Ref(Box::new(Ty::Void))), ctx_len);
        let ctx_ptr = self.value(Ty::Ref(Box::new(ctx_ty.clone())));
        self.emit(Inst::Alloca {
            dst: ctx_ptr,
            ty: ctx_ty,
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
        ctx_ptr
    }

    fn lower_par_for(&mut self, var: VarId, lo: ValueId, hi: ValueId, body: &[TStmt]) {
        let keys = Builder::sorted_env_keys(&self.env);
        let ctx_ptr = self.build_capture_ctx(&keys);
        let body_name = self.lower_outlined_par_body(var, &keys, body);
        self.emit(Inst::ParFor {
            lo,
            hi,
            ctx: ctx_ptr,
            body: body_name,
        });
    }

    fn lower_par_reduce(
        &mut self,
        var: VarId,
        lo: ValueId,
        hi: ValueId,
        body: &[TStmt],
        op: BinOp,
        reduce_var: VarId,
    ) {
        let keys: Vec<VarId> = Builder::sorted_env_keys(&self.env)
            .into_iter()
            .filter(|k| *k != reduce_var)
            .collect();
        let ctx_ptr = self.build_capture_ctx(&keys);
        let elem_ty = self.value_ty(self.env[&reduce_var]);
        let acc_ptr = self.value(Ty::Ref(Box::new(elem_ty.clone())));
        self.emit(Inst::Alloca {
            dst: acc_ptr,
            ty: elem_ty.clone(),
        });
        let initial = self.env[&reduce_var];
        self.emit(Inst::Store {
            ptr: acc_ptr,
            value: initial,
            ty: elem_ty.clone(),
        });
        let body_name = self.lower_outlined_reduce_body(var, &keys, body, reduce_var, &elem_ty);
        self.emit(Inst::ParReduce {
            lo,
            hi,
            ctx: ctx_ptr,
            acc: acc_ptr,
            body: body_name,
            elem: elem_ty.clone(),
            op,
        });
        let result = self.value(elem_ty.clone());
        self.emit(Inst::Load {
            dst: result,
            ptr: acc_ptr,
            ty: elem_ty,
        });
        self.env.insert(reduce_var, result);
    }

    fn lower_outlined_par_body(&mut self, var: VarId, keys: &[VarId], body: &[TStmt]) -> String {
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

        let mut b = Builder::new(f, self.next_struct_id);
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
        b.emit(Inst::Safepoint);
        b.env = env;
        b.lower_loop_values(var, lo_v, hi_v, body);
        let (f, nested, extra) = b.finish(&Ty::Void);
        self.next_struct_id += extra.len() as u32;
        self.outlined.push(f);
        self.outlined.extend(nested);
        self.extra_structs.extend(extra);
        c_name
    }

    fn lower_outlined_reduce_body(
        &mut self,
        var: VarId,
        keys: &[VarId],
        body: &[TStmt],
        reduce_var: VarId,
        elem_ty: &Ty,
    ) -> String {
        let name = format!("{}__reduce{}", self.func.name, self.outlined.len());
        let c_name = format!("{}_reduce{}", self.func.c_name, self.outlined.len());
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
        let acc_v = f.next_value;
        f.next_value += 1;
        f.value_tys.push(Ty::Ref(Box::new(Ty::Void)));
        f.params = vec![ctx_v, lo_v, hi_v, acc_v];

        let mut b = Builder::new(f, self.next_struct_id);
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
        b.emit(Inst::Safepoint);
        let typed_acc = b.value(Ty::Ref(Box::new(elem_ty.clone())));
        b.emit(Inst::Cast {
            dst: typed_acc,
            value: acc_v,
            from: Ty::Ref(Box::new(Ty::Void)),
            to: Ty::Ref(Box::new(elem_ty.clone())),
        });
        let initial = b.value(elem_ty.clone());
        b.emit(Inst::Load {
            dst: initial,
            ptr: typed_acc,
            ty: elem_ty.clone(),
        });
        env.insert(reduce_var, initial);
        b.env = env;
        b.lower_loop_values(var, lo_v, hi_v, body);
        let out = b.env.get(&reduce_var).copied().unwrap_or(initial);
        b.emit(Inst::Store {
            ptr: typed_acc,
            value: out,
            ty: elem_ty.clone(),
        });
        let (f, nested, extra) = b.finish(&Ty::Void);
        self.next_struct_id += extra.len() as u32;
        self.outlined.push(f);
        self.outlined.extend(nested);
        self.extra_structs.extend(extra);
        c_name
    }

    fn add_ctx_struct(&mut self, fields: Vec<(String, Ty)>) -> StructId {
        let id = self.next_struct_id;
        self.next_struct_id += 1;
        let name = format!("{}__spawn_ctx_{}", self.func.name, id);
        let c_name = format!("{}__ctx{}", self.func.c_name, id);
        let fields = fields
            .into_iter()
            .enumerate()
            .map(|(index, (name, ty))| FieldInfo {
                name,
                ty,
                index,
                span: Span::default(),
            })
            .collect();
        self.extra_structs.push(StructInfo {
            id,
            def_index: usize::MAX,
            name,
            c_name,
            args: Vec::new(),
            fields,
            span: Span::default(),
        });
        id
    }

    fn lower_spawn(&mut self, inner: &TExpr, future_ty: &Ty) -> ValueId {
        if let TExprKind::Call {
            target: CallTarget::Fn(id),
            args,
        } = &inner.kind
        {
            let mut vals = Vec::new();
            for a in args {
                vals.push(self.lower_expr(a));
            }
            let field_types: Vec<(String, Ty)> = vals
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("a{}", i), self.value_ty(*v)))
                .collect();
            let struct_id = self.add_ctx_struct(field_types.clone());
            let ctx_ty = Ty::Ref(Box::new(Ty::Struct(struct_id)));
            let ctx_val = self.value(ctx_ty.clone());
            self.emit(Inst::NewStruct {
                dst: ctx_val,
                struct_id,
                args: vals,
            });
            let name = format!("{}__spawn{}", self.func.name, self.outlined.len());
            let c_name = format!("{}_spawn{}", self.func.c_name, self.outlined.len());
            let mut f = Function::new(name, c_name.clone(), Ty::Void);
            let ctx_v = f.next_value;
            f.next_value += 1;
            f.value_tys.push(Ty::Ref(Box::new(Ty::Void)));
            let fut_v = f.next_value;
            f.next_value += 1;
            f.value_tys.push(Ty::Ref(Box::new(Ty::Void)));
            f.params = vec![ctx_v, fut_v];
            let mut b = Builder::new(f, self.next_struct_id);
            b.emit(Inst::Safepoint);
            let typed_ctx = b.value(ctx_ty.clone());
            b.emit(Inst::Cast {
                dst: typed_ctx,
                value: ctx_v,
                from: Ty::Ref(Box::new(Ty::Void)),
                to: ctx_ty,
            });
            let mut call_args = Vec::new();
            for i in 0..field_types.len() {
                let ty = field_types[i].1.clone();
                let ptr = b.value(Ty::Ref(Box::new(ty.clone())));
                b.emit(Inst::FieldPtr {
                    dst: ptr,
                    base: typed_ctx,
                    struct_id,
                    field: i,
                    ty: ty.clone(),
                });
                let val = b.value(ty.clone());
                b.emit(Inst::Load { dst: val, ptr, ty });
                call_args.push(val);
            }
            if inner.ty == Ty::Void {
                b.emit(Inst::Call {
                    dst: None,
                    target: FnRef::Local(*id),
                    args: call_args,
                    ret: Ty::Void,
                });
            } else {
                let result = b.value(inner.ty.clone());
                b.emit(Inst::Call {
                    dst: Some(result),
                    target: FnRef::Local(*id),
                    args: call_args,
                    ret: inner.ty.clone(),
                });
                b.emit(Inst::FutureSet {
                    future: fut_v,
                    value: result,
                    ty: inner.ty.clone(),
                });
            }
            let (f, nested, extra) = b.finish(&Ty::Void);
            self.next_struct_id += extra.len() as u32;
            self.outlined.push(f);
            self.outlined.extend(nested);
            self.extra_structs.extend(extra);
            let dst = self.value(future_ty.clone());
            self.emit(Inst::Spawn {
                dst,
                body: c_name,
                ctx: ctx_val,
                ret: inner.ty.clone(),
            });
            return dst;
        }
        let value = self.lower_expr(inner);
        let dst = self.value(future_ty.clone());
        self.emit(Inst::FutureReady {
            dst,
            value,
            ty: inner.ty.clone(),
        });
        dst
    }

    fn lower_join(&mut self, value: &TExpr, out_ty: &Ty) -> ValueId {
        let future = self.lower_expr(value);
        if *out_ty == Ty::Void {
            self.emit(Inst::FutureJoin {
                dst: None,
                future,
                ty: Ty::Void,
            });
            self.const_value(ConstValue::Unit, Ty::Void)
        } else {
            let dst = self.value(out_ty.clone());
            self.emit(Inst::FutureJoin {
                dst: Some(dst),
                future,
                ty: out_ty.clone(),
            });
            dst
        }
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
                    let loaded = self.value(base_ty.clone());
                    self.emit(Inst::Load {
                        dst: loaded,
                        ptr: base_slot,
                        ty: base_ty,
                    });
                    self.store_place(base, loaded);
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
                        let ptr = self.value(Ty::Ptr(Box::new(target.ty.clone())));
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
            TExprKind::SliceGet { slice, index, elem } => {
                let slice_v = self.lower_expr(slice);
                let index_v = self.lower_expr(index);
                let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                self.emit(Inst::SlicePtr {
                    dst: ptr,
                    slice: slice_v,
                    index: index_v,
                    elem: elem.clone(),
                });
                let new = if op == AssignOp::Assign {
                    self.lower_expr(value)
                } else {
                    let old = self.value(elem.clone());
                    self.emit(Inst::Load {
                        dst: old,
                        ptr,
                        ty: elem.clone(),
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
                self.emit(Inst::Store {
                    ptr,
                    value: new,
                    ty: elem.clone(),
                });
            }
            TExprKind::BufIndex { base, index, elem } => {
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                self.emit(Inst::BufPtr {
                    dst: ptr,
                    buf: base_v,
                    index: index_v,
                    elem: elem.clone(),
                });
                let new = if op == AssignOp::Assign {
                    self.lower_expr(value)
                } else {
                    let old = self.value(elem.clone());
                    self.emit(Inst::Load {
                        dst: old,
                        ptr,
                        ty: elem.clone(),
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
                self.emit(Inst::Store {
                    ptr,
                    value: new,
                    ty: elem.clone(),
                });
            }
            _ => {}
        }
    }

    fn store_place(&mut self, target: &TExpr, value: ValueId) {
        match &target.kind {
            TExprKind::Local(var) => {
                self.env.insert(*var, value);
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
                    self.emit(Inst::Store {
                        ptr,
                        value,
                        ty: target.ty.clone(),
                    });
                } else {
                    let base_v = self.lower_expr(base);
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
                    self.emit(Inst::Store {
                        ptr,
                        value,
                        ty: target.ty.clone(),
                    });
                    let loaded = self.value(base_ty.clone());
                    self.emit(Inst::Load {
                        dst: loaded,
                        ptr: base_slot,
                        ty: base_ty,
                    });
                    self.store_place(base, loaded);
                }
            }
            TExprKind::VectorGet { vec, index, elem } => {
                let vec_v = self.lower_expr(vec);
                let index_v = self.lower_expr(index);
                self.emit(Inst::VectorSet {
                    vec: vec_v,
                    index: index_v,
                    value,
                    elem: elem.clone(),
                });
            }
            TExprKind::Index { base, index } => {
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let base_is_vec = matches!(base.ty, Ty::Vector(_))
                    || matches!(&base.ty, Ty::Ref(inner) if matches!(**inner, Ty::Vector(_)));
                if base_is_vec {
                    self.emit(Inst::VectorSet {
                        vec: base_v,
                        index: index_v,
                        value,
                        elem: target.ty.clone(),
                    });
                } else {
                    let ptr = self.value(Ty::Ptr(Box::new(target.ty.clone())));
                    self.emit(Inst::ElemPtr {
                        dst: ptr,
                        base: base_v,
                        index: index_v,
                        elem_ty: target.ty.clone(),
                    });
                    self.emit(Inst::Store {
                        ptr,
                        value,
                        ty: target.ty.clone(),
                    });
                }
            }
            TExprKind::SliceGet { slice, index, elem } => {
                let slice_v = self.lower_expr(slice);
                let index_v = self.lower_expr(index);
                let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                self.emit(Inst::SlicePtr {
                    dst: ptr,
                    slice: slice_v,
                    index: index_v,
                    elem: elem.clone(),
                });
                self.emit(Inst::Store {
                    ptr,
                    value,
                    ty: elem.clone(),
                });
            }
            TExprKind::BufIndex { base, index, elem } => {
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                self.emit(Inst::BufPtr {
                    dst: ptr,
                    buf: base_v,
                    index: index_v,
                    elem: elem.clone(),
                });
                self.emit(Inst::Store {
                    ptr,
                    value,
                    ty: elem.clone(),
                });
            }
            _ => {}
        }
    }

    fn lower_expr(&mut self, expr: &TExpr) -> ValueId {
        if let Some(c) = &expr.constant {
            if !matches!(expr.kind, TExprKind::List(_)) {
                return self.const_value(c.clone(), expr.ty.clone());
            }
        }
        match &expr.kind {
            TExprKind::Const(v) => self.const_value(v.clone(), expr.ty.clone()),
            TExprKind::Local(var) => self.env.get(var).copied().unwrap_or_else(|| {
                let ty = expr.ty.clone();
                self.zero(&ty)
            }),
            TExprKind::Tuple(_) => self.zero(&expr.ty),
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
                if *op == BinOp::And || *op == BinOp::Or {
                    return self.lower_logical(*op, lhs, rhs);
                }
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
                if lhs.ty == Ty::Str && matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
                {
                    let cmp = self.value(Ty::i32());
                    self.emit(Inst::Call {
                        dst: Some(cmp),
                        target: FnRef::Runtime("oc_str_cmp".into()),
                        args: vec![a, b],
                        ret: Ty::i32(),
                    });
                    let zero = self.const_value(ConstValue::Int(0), Ty::i32());
                    let dst = self.value(Ty::Bool);
                    self.emit(Inst::Cmp {
                        dst,
                        op: *op,
                        ty: Ty::i32(),
                        lhs: cmp,
                        rhs: zero,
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
            TExprKind::IndirectCall {
                callee,
                args,
                params,
                ret,
            } => {
                let callee = self.lower_expr(callee);
                let mut vals = Vec::new();
                for arg in args {
                    vals.push(self.lower_expr(arg));
                }
                let dst = if expr.ty == Ty::Void {
                    None
                } else {
                    Some(self.value(expr.ty.clone()))
                };
                self.emit(Inst::CallIndirect {
                    dst,
                    callee,
                    args: vals,
                    params: params.clone(),
                    ret: ret.clone(),
                });
                dst.unwrap_or_else(|| self.const_value(ConstValue::Unit, Ty::Void))
            }
            TExprKind::FnRef(id) => {
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::FnAddr { dst, func: *id });
                dst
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
                let is_vec = matches!(base.ty, Ty::Vector(_))
                    || matches!(&base.ty, Ty::Ref(inner) if matches!(**inner, Ty::Vector(_)));
                if is_vec {
                    let dst = self.value(elem.clone());
                    self.emit(Inst::VectorGet {
                        dst,
                        vec: base_v,
                        index: index_v,
                        elem,
                    });
                    dst
                } else {
                    let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                    self.emit(Inst::ElemPtr {
                        dst: ptr,
                        base: base_v,
                        index: index_v,
                        elem_ty: elem.clone(),
                    });
                    let dst = self.value(elem.clone());
                    self.emit(Inst::Load { dst, ptr, ty: elem });
                    dst
                }
            }
            TExprKind::SliceGet { slice, index, elem } => {
                let slice_v = self.lower_expr(slice);
                let index_v = self.lower_expr(index);
                let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                self.emit(Inst::SlicePtr {
                    dst: ptr,
                    slice: slice_v,
                    index: index_v,
                    elem: elem.clone(),
                });
                let dst = self.value(elem.clone());
                self.emit(Inst::Load {
                    dst,
                    ptr,
                    ty: elem.clone(),
                });
                dst
            }
            TExprKind::SliceNew { vec, elem } => {
                let vec_v = self.lower_expr(vec);
                let dst = self.value(Ty::Slice(Box::new(elem.clone())));
                self.emit(Inst::SliceNew {
                    dst,
                    vec: vec_v,
                    elem: elem.clone(),
                });
                dst
            }
            TExprKind::SliceLen { slice } => {
                let slice_v = self.lower_expr(slice);
                let dst = self.value(Ty::usize());
                self.emit(Inst::SliceLen {
                    dst,
                    slice: slice_v,
                });
                dst
            }
            TExprKind::StrLen { value } => {
                let value_v = self.lower_expr(value);
                let dst = self.value(Ty::usize());
                self.emit(Inst::Call {
                    dst: Some(dst),
                    target: FnRef::Runtime("oc_str_len".into()),
                    args: vec![value_v],
                    ret: Ty::usize(),
                });
                dst
            }
            TExprKind::AtomicNew { elem, value } => {
                let value_v = self.lower_expr(value);
                let dst = self.value(Ty::Atomic(Box::new(elem.clone())));
                self.emit(Inst::AtomicNew {
                    dst,
                    elem: elem.clone(),
                    value: value_v,
                });
                dst
            }
            TExprKind::AtomicLoad { cell, elem } => {
                let cell_v = self.lower_expr(cell);
                let dst = self.value(elem.clone());
                self.emit(Inst::AtomicLoad {
                    dst,
                    cell: cell_v,
                    elem: elem.clone(),
                });
                dst
            }
            TExprKind::AtomicStore { cell, value, elem } => {
                let cell_v = self.lower_expr(cell);
                let value_v = self.lower_expr(value);
                self.emit(Inst::AtomicStore {
                    cell: cell_v,
                    value: value_v,
                    elem: elem.clone(),
                });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::LockNew { elem, value } => {
                let value_v = self.lower_expr(value);
                let dst = self.value(Ty::Lock(Box::new(elem.clone())));
                self.emit(Inst::LockNew {
                    dst,
                    elem: elem.clone(),
                    value: value_v,
                });
                dst
            }
            TExprKind::LockGet { lock, elem } => {
                let lock_v = self.lower_expr(lock);
                let dst = self.value(elem.clone());
                self.emit(Inst::LockGet {
                    dst,
                    lock: lock_v,
                    elem: elem.clone(),
                });
                dst
            }
            TExprKind::LockSet { lock, value, elem } => {
                let lock_v = self.lower_expr(lock);
                let value_v = self.lower_expr(value);
                self.emit(Inst::LockSet {
                    lock: lock_v,
                    value: value_v,
                    elem: elem.clone(),
                });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::LockUpdate { lock, func, elem } => {
                let func_v = self.lower_expr(func);
                let lock_v = self.lower_expr(lock);
                self.emit(Inst::LockEnter { lock: lock_v });
                let dst = self.value(elem.clone());
                self.emit(Inst::LockRead {
                    dst,
                    lock: lock_v,
                    elem: elem.clone(),
                });
                let result = self.value(elem.clone());
                self.emit(Inst::CallIndirect {
                    dst: Some(result),
                    callee: func_v,
                    args: vec![dst],
                    params: vec![elem.clone()],
                    ret: elem.clone(),
                });
                self.emit(Inst::LockWrite {
                    lock: lock_v,
                    value: result,
                    elem: elem.clone(),
                });
                self.emit(Inst::LockLeave { lock: lock_v });
                result
            }
            TExprKind::ChanNew { elem, cap } => {
                let cap_v = self.lower_expr(cap);
                let dst = self.value(Ty::Chan(Box::new(elem.clone())));
                self.emit(Inst::ChanNew {
                    dst,
                    elem: elem.clone(),
                    cap: cap_v,
                });
                dst
            }
            TExprKind::ChanSend { chan, value, elem } => {
                let chan_v = self.lower_expr(chan);
                let value_v = self.lower_expr(value);
                self.emit(Inst::ChanSend {
                    chan: chan_v,
                    value: value_v,
                    elem: elem.clone(),
                });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::ChanRecv {
                chan,
                elem,
                option_id,
                some_variant,
                none_variant,
            } => {
                let chan_v = self.lower_expr(chan);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::ChanRecv {
                    dst,
                    chan: chan_v,
                    elem: elem.clone(),
                    option_id: *option_id,
                    some_variant: *some_variant,
                    none_variant: *none_variant,
                });
                dst
            }
            TExprKind::BufAlloc { elem, count, zero } => {
                let count_v = self.lower_expr(count);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::BufAlloc {
                    dst,
                    elem: elem.clone(),
                    count: count_v,
                    zero: *zero,
                });
                dst
            }
            TExprKind::BufIndex { base, index, elem } => {
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let ptr = self.value(Ty::Ptr(Box::new(elem.clone())));
                self.emit(Inst::BufPtr {
                    dst: ptr,
                    buf: base_v,
                    index: index_v,
                    elem: elem.clone(),
                });
                let dst = self.value(elem.clone());
                self.emit(Inst::Load {
                    dst,
                    ptr,
                    ty: elem.clone(),
                });
                dst
            }
            TExprKind::BufLen { base } => {
                let base_v = self.lower_expr(base);
                let dst = self.value(Ty::usize());
                self.emit(Inst::BufLen { dst, buf: base_v });
                dst
            }
            TExprKind::IoArgv => {
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::IoArgv { dst });
                dst
            }
            TExprKind::IoStdin => {
                let dst = self.value(Ty::Str);
                self.emit(Inst::IoStdin { dst });
                dst
            }
            TExprKind::IoFile { path } => {
                let path_v = self.lower_expr(path);
                let dst = self.value(Ty::Str);
                self.emit(Inst::IoFile { dst, path: path_v });
                dst
            }
            TExprKind::ChanClose { chan } => {
                let chan_v = self.lower_expr(chan);
                self.emit(Inst::ChanClose { chan: chan_v });
                self.const_value(ConstValue::Unit, Ty::Void)
            }
            TExprKind::ChanLen { chan } => {
                let chan_v = self.lower_expr(chan);
                let dst = self.value(Ty::usize());
                self.emit(Inst::ChanLen { dst, chan: chan_v });
                dst
            }
            TExprKind::NewEnum { enum_id, value } => {
                let value_v = self.lower_expr(value);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::NewEnum {
                    dst,
                    enum_id: *enum_id,
                    value: value_v,
                });
                dst
            }
            TExprKind::Deref { value } => {
                let ptr = self.lower_expr(value);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::Load {
                    dst,
                    ptr,
                    ty: expr.ty.clone(),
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
            TExprKind::EnumTag { value, enum_id } => {
                let v = self.lower_expr(value);
                let dst = self.value(Ty::i32());
                self.emit(Inst::EnumTag {
                    dst,
                    value: v,
                    enum_id: *enum_id,
                });
                dst
            }
            TExprKind::EnumPayload {
                value,
                enum_id,
                variant,
                ty,
            } => {
                let v = self.lower_expr(value);
                let dst = self.value(ty.clone());
                self.emit(Inst::EnumPayload {
                    dst,
                    value: v,
                    enum_id: *enum_id,
                    variant: *variant,
                    ty: ty.clone(),
                });
                dst
            }
            TExprKind::Try {
                value,
                enum_id,
                ok_variant,
                err_variant,
                ret_enum_id,
                ret_err_variant,
                err_ty,
            } => {
                let enum_v = self.lower_expr(value);
                let tag = self.value(Ty::i32());
                self.emit(Inst::EnumTag {
                    dst: tag,
                    value: enum_v,
                    enum_id: *enum_id,
                });
                let err_tag = self.const_value(ConstValue::Int(*err_variant as i128), Ty::i32());
                let cond = self.value(Ty::Bool);
                self.emit(Inst::Cmp {
                    dst: cond,
                    op: BinOp::Eq,
                    ty: Ty::i32(),
                    lhs: tag,
                    rhs: err_tag,
                });
                let err_block = self.new_block();
                let ok_block = self.new_block();
                self.cond_br(cond, err_block, Vec::new(), ok_block, Vec::new());

                self.switch(err_block);
                let err_payload = self.value(err_ty.clone());
                self.emit(Inst::EnumPayload {
                    dst: err_payload,
                    value: enum_v,
                    enum_id: *enum_id,
                    variant: *err_variant,
                    ty: err_ty.clone(),
                });
                let result = self.value(Ty::Enum(*ret_enum_id));
                self.emit(Inst::EnumNew {
                    dst: result,
                    enum_id: *ret_enum_id,
                    variant: *ret_err_variant,
                    payload: Some(err_payload),
                });
                self.ret(Some(result));

                self.switch(ok_block);
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::EnumPayload {
                    dst,
                    value: enum_v,
                    enum_id: *enum_id,
                    variant: *ok_variant,
                    ty: expr.ty.clone(),
                });
                dst
            }
            TExprKind::GetOption {
                base,
                index,
                elem,
                option_id,
                some_variant,
                none_variant,
            } => {
                let base_v = self.lower_expr(base);
                let index_v = self.lower_expr(index);
                let len = match &base.ty {
                    Ty::Array(_, n) => self.const_value(ConstValue::Int(*n as i128), Ty::usize()),
                    Ty::Ref(inner) if matches!(**inner, Ty::Array(_, _)) => {
                        if let Ty::Ref(inner) = &base.ty {
                            if let Ty::Array(_, n) = &**inner {
                                self.const_value(ConstValue::Int(*n as i128), Ty::usize())
                            } else {
                                self.zero(&Ty::usize())
                            }
                        } else {
                            self.zero(&Ty::usize())
                        }
                    }
                    _ => {
                        let dst = self.value(Ty::usize());
                        self.emit(Inst::VectorLen { dst, vec: base_v });
                        dst
                    }
                };
                let cond = self.value(Ty::Bool);
                self.emit(Inst::Cmp {
                    dst: cond,
                    op: BinOp::Lt,
                    ty: Ty::usize(),
                    lhs: index_v,
                    rhs: len,
                });
                let found = self.new_block();
                let missing = self.new_block();
                self.cond_br(cond, found, Vec::new(), missing, Vec::new());

                self.switch(found);
                let is_vec = matches!(base.ty, Ty::Vector(_))
                    || matches!(&base.ty, Ty::Ref(inner) if matches!(**inner, Ty::Vector(_)));
                let value = if is_vec {
                    let dst = self.value(elem.clone());
                    self.emit(Inst::VectorGet {
                        dst,
                        vec: base_v,
                        index: index_v,
                        elem: elem.clone(),
                    });
                    dst
                } else {
                    let ptr = self.value(Ty::Ref(Box::new(elem.clone())));
                    self.emit(Inst::ElemPtr {
                        dst: ptr,
                        base: base_v,
                        index: index_v,
                        elem_ty: elem.clone(),
                    });
                    let dst = self.value(elem.clone());
                    self.emit(Inst::Load {
                        dst,
                        ptr,
                        ty: elem.clone(),
                    });
                    dst
                };
                let some = self.value(expr.ty.clone());
                self.emit(Inst::EnumNew {
                    dst: some,
                    enum_id: *option_id,
                    variant: *some_variant,
                    payload: Some(value),
                });
                let found_live = !self.terminated;
                let found_env = self.env.clone();
                let found_end = self.current;

                self.switch(missing);
                let none = self.value(expr.ty.clone());
                self.emit(Inst::EnumNew {
                    dst: none,
                    enum_id: *option_id,
                    variant: *none_variant,
                    payload: None,
                });
                let missing_live = !self.terminated;
                let missing_env = self.env.clone();
                let missing_end = self.current;

                let join = self.func.blocks.len() as BlockId;
                let param = self.value(expr.ty.clone());
                self.func.blocks.push(Block {
                    params: vec![(param, expr.ty.clone())],
                    insts: Vec::new(),
                    term: Terminator::Unreachable,
                });
                if found_live {
                    self.switch(found_end);
                    self.br(join, vec![some]);
                }
                if missing_live {
                    self.switch(missing_end);
                    self.br(join, vec![none]);
                }
                let _ = (found_env, missing_env);
                self.switch(join);
                param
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
            TExprKind::VectorLiteral { elem, values } => {
                let cap = self.const_value(ConstValue::Int(values.len() as i128), Ty::usize());
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::VectorNew {
                    dst,
                    elem: elem.clone(),
                    cap,
                });
                for (index, value) in values.iter().enumerate() {
                    let value = self.lower_expr(value);
                    let index = self.const_value(ConstValue::Int(index as i128), Ty::usize());
                    self.emit(Inst::VectorSet {
                        vec: dst,
                        index,
                        value,
                        elem: elem.clone(),
                    });
                }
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
                let elem_ty = match &expr.ty {
                    Ty::Array(elem, _) => (**elem).clone(),
                    _ => Ty::Void,
                };
                let dst = self.value(expr.ty.clone());
                self.emit(Inst::Alloca {
                    dst,
                    ty: expr.ty.clone(),
                });
                for (i, item) in items.iter().enumerate() {
                    let value = self.lower_expr(item);
                    let index = self.const_value(ConstValue::Int(i as i128), Ty::usize());
                    let ptr = self.value(Ty::Ref(Box::new(elem_ty.clone())));
                    self.emit(Inst::ElemPtr {
                        dst: ptr,
                        base: dst,
                        index,
                        elem_ty: elem_ty.clone(),
                    });
                    self.emit(Inst::Store {
                        ptr,
                        value,
                        ty: elem_ty.clone(),
                    });
                }
                dst
            }
            TExprKind::Spawn(inner) => self.lower_spawn(inner, &expr.ty),
            TExprKind::Join { value } => self.lower_join(value, &expr.ty),
            TExprKind::Void => self.const_value(ConstValue::Unit, Ty::Void),
        }
    }

    fn lower_builtin(&mut self, b: Builtin, args: &[ValueId], _expr: &TExpr) -> ValueId {
        match b {
            Builtin::Print => {
                for arg in args {
                    let ty = self.value_ty(*arg);
                    if let Ty::Enum(id) = ty {
                        let tag = self.value(Ty::i32());
                        self.emit(Inst::EnumTag {
                            dst: tag,
                            value: *arg,
                            enum_id: id,
                        });
                        self.emit(Inst::Call {
                            dst: None,
                            target: FnRef::Runtime("oc_print_i32".into()),
                            args: vec![tag],
                            ret: Ty::Void,
                        });
                        continue;
                    }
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

    fn finish(mut self, ret: &Ty) -> (Function, Vec<Function>, Vec<StructInfo>) {
        if !self.terminated {
            if *ret == Ty::Void {
                self.ret(None);
            } else {
                let z = self.zero(ret);
                self.ret(Some(z));
            }
        }
        (self.func, self.outlined, self.extra_structs)
    }
}

pub struct Lowerer<'a> {
    program: &'a mut Program,
    outlined: Vec<Function>,
    extra_structs: Vec<StructInfo>,
    next_struct_id: u32,
}

pub fn lower(program: &mut Program) -> IrModule {
    let funcs_in = program.funcs.clone();
    let next_struct_id = program.structs.len() as u32;
    let mut lowerer = Lowerer {
        program,
        outlined: Vec::new(),
        extra_structs: Vec::new(),
        next_struct_id,
    };
    let mut funcs = Vec::new();
    for tf in &funcs_in {
        let f = lowerer.lower_function(tf);
        funcs.push(f);
    }
    funcs.extend(lowerer.outlined);
    let extra = std::mem::take(&mut lowerer.extra_structs);
    lowerer.program.structs.extend(extra);
    IrModule {
        funcs,
        strings: Vec::new(),
    }
}

impl<'a> Lowerer<'a> {
    fn lower_function(&mut self, tf: &TFunction) -> Function {
        let f = Function::new(tf.name.clone(), tf.c_name.clone(), tf.ret.clone());
        let mut b = Builder::new(f, self.next_struct_id);
        for p in &tf.params {
            let v = b.value(p.ty.clone());
            b.func.params.push(v);
            b.env.insert(p.var, v);
        }
        b.emit(Inst::Safepoint);
        b.lower_stmts(&tf.body);
        let (func, outlined, extra) = b.finish(&tf.ret);
        self.next_struct_id += extra.len() as u32;
        self.outlined.extend(outlined);
        self.extra_structs.extend(extra);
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
        Ty::Rune => "oc_print_rune".into(),
        Ty::Int(k) => format!("oc_print_{}", k.name()),
        Ty::Float(k) => format!("oc_print_{}", k.name()),
        Ty::Ref(_) | Ty::Vector(_) => "oc_print_ptr".into(),
        Ty::Enum(_) => "oc_print_i32".into(),
        Ty::Struct(_) => "oc_print_struct".into(),
        _ => "oc_print_ptr".into(),
    }
}

fn type_suffix(ty: &Ty) -> String {
    match ty {
        Ty::Int(k) => k.name().into(),
        Ty::Float(k) => k.name().into(),
        Ty::Bool => "bool".into(),
        Ty::Rune => "rune".into(),
        _ => "i32".into(),
    }
}
