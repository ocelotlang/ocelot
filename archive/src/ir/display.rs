use std::fmt::Write;

use crate::ir::types::*;

pub fn dump(module: &IrModule) -> String {
    let mut out = String::new();
    for func in &module.funcs {
        let _ = writeln!(out, "fn {} @{} -> {} {{", func.name, func.c_name, func.ret);
        for (idx, block) in func.blocks.iter().enumerate() {
            let params = block
                .params
                .iter()
                .map(|(v, t)| format!("v{}: {}", v, t))
                .collect::<Vec<_>>()
                .join(", ");
            if params.is_empty() {
                let _ = writeln!(out, "  b{}:", idx);
            } else {
                let _ = writeln!(out, "  b{}({}):", idx, params);
            }
            for inst in &block.insts {
                let _ = writeln!(out, "    {}", inst_text(inst, func));
            }
            let _ = writeln!(out, "    {}", term_text(&block.term));
        }
        let _ = writeln!(out, "}}");
        let _ = writeln!(out);
    }
    out
}

fn inst_text(inst: &Inst, _func: &Function) -> String {
    match inst {
        Inst::Const { dst, ty, value } => {
            format!("v{} = const {} : {}", dst, value_text(value), ty)
        }
        Inst::Bin {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => format!("v{} = {:?} v{}, v{} : {}", dst, op, lhs, rhs, ty),
        Inst::Cmp {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => format!("v{} = cmp {:?} v{}, v{} : {}", dst, op, lhs, rhs, ty),
        Inst::Un { dst, op, ty, value } => format!("v{} = {:?} v{} : {}", dst, op, value, ty),
        Inst::Cast {
            dst,
            value,
            from,
            to,
        } => format!("v{} = cast v{} {} -> {}", dst, value, from, to),
        Inst::Call {
            dst,
            target,
            args,
            ret,
        } => {
            let d = dst.map(|d| format!("v{} = ", d)).unwrap_or_default();
            let args = args
                .iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}call {:?}({}) : {}", d, target, args, ret)
        }
        Inst::CallIndirect {
            dst,
            callee,
            args,
            params,
            ret,
        } => {
            let d = dst.map(|d| format!("v{} = ", d)).unwrap_or_default();
            let args = args
                .iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ");
            let params = params
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{}call v{}({}) : fn({}) -> {}",
                d, callee, args, params, ret
            )
        }
        Inst::FnAddr { dst, func } => format!("v{} = fnaddr @{}", dst, func),
        Inst::Alloca { dst, ty } => format!("v{} = alloca {}", dst, ty),
        Inst::Load { dst, ptr, ty } => format!("v{} = load v{} : {}", dst, ptr, ty),
        Inst::Store { ptr, value, ty } => format!("store v{}, v{} : {}", ptr, value, ty),
        Inst::FieldPtr {
            dst,
            base,
            struct_id,
            field,
            ty,
        } => format!(
            "v{} = fieldptr v{}, #{} . {} : {}",
            dst, base, struct_id, field, ty
        ),
        Inst::FieldGet {
            dst,
            base,
            struct_id,
            field,
            ty,
        } => format!(
            "v{} = field v{}, #{} . {} : {}",
            dst, base, struct_id, field, ty
        ),
        Inst::ElemPtr {
            dst,
            base,
            index,
            elem_ty,
        } => format!("v{} = elemptr v{}[v{}] : {}", dst, base, index, elem_ty),
        Inst::StructNew {
            dst,
            struct_id,
            args,
        } => format!(
            "v{} = struct #{} ({})",
            dst,
            struct_id,
            args.iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Inst::NewStruct {
            dst,
            struct_id,
            args,
        } => format!(
            "v{} = new #{} ({})",
            dst,
            struct_id,
            args.iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Inst::NewEnum {
            dst,
            enum_id,
            value,
        } => format!("v{} = new enum #{} (v{})", dst, enum_id, value),
        Inst::SliceNew { dst, vec, elem } => {
            format!("v{} = slice<{}>(v{})", dst, elem, vec)
        }
        Inst::SliceLen { dst, slice } => format!("v{} = slice.len(v{})", dst, slice),
        Inst::SlicePtr {
            dst,
            slice,
            index,
            elem,
        } => format!("v{} = slice.get<{}>(v{}, v{})", dst, elem, slice, index),
        Inst::AtomicNew { dst, elem, value } => {
            format!("v{} = atomic<{}>(v{})", dst, elem, value)
        }
        Inst::AtomicLoad { dst, cell, elem } => {
            format!("v{} = atomic.load<{}>(v{})", dst, elem, cell)
        }
        Inst::AtomicStore { cell, value, elem } => {
            format!("atomic.store<{}>(v{}, v{})", elem, cell, value)
        }
        Inst::LockNew { dst, elem, value } => {
            format!("v{} = lock<{}>(v{})", dst, elem, value)
        }
        Inst::LockGet { dst, lock, elem } => format!("v{} = lock.get<{}>(v{})", dst, elem, lock),
        Inst::LockSet { lock, value, elem } => {
            format!("lock.set<{}>(v{}, v{})", elem, lock, value)
        }
        Inst::LockEnter { lock } => format!("lock.enter(v{})", lock),
        Inst::LockRead { dst, lock, elem } => {
            format!("v{} = lock.read<{}>(v{})", dst, elem, lock)
        }
        Inst::LockWrite { lock, value, elem } => {
            format!("lock.write<{}>(v{}, v{})", elem, lock, value)
        }
        Inst::LockLeave { lock } => format!("lock.leave(v{})", lock),
        Inst::ChanNew { dst, elem, cap } => format!("v{} = chan<{}>(v{})", dst, elem, cap),
        Inst::ChanSend { chan, value, elem } => {
            format!("chan.send<{}>(v{}, v{})", elem, chan, value)
        }
        Inst::ChanRecv {
            dst,
            chan,
            elem,
            option_id,
            some_variant,
            none_variant,
        } => format!(
            "v{} = chan.recv<{}>(v{}) option#{} {} {}",
            dst, elem, chan, option_id, some_variant, none_variant
        ),
        Inst::BufAlloc {
            dst,
            elem,
            count,
            zero,
        } => format!("v{} = mem.alloc<{}>(v{}, zero={})", dst, elem, count, zero),
        Inst::BufPtr {
            dst,
            buf,
            index,
            elem,
        } => format!("v{} = buf.get<{}>(v{}, v{})", dst, elem, buf, index),
        Inst::BufLen { dst, buf } => format!("v{} = buf.len(v{})", dst, buf),
        Inst::IoArgv { dst } => format!("v{} = io.argv()", dst),
        Inst::IoStdin { dst } => format!("v{} = io.stdin()", dst),
        Inst::IoFile { dst, path } => format!("v{} = io.file(v{})", dst, path),
        Inst::ChanClose { chan } => format!("chan.close(v{})", chan),
        Inst::ChanLen { dst, chan } => format!("v{} = chan.len(v{})", dst, chan),
        Inst::EnumNew {
            dst,
            enum_id,
            variant,
            payload,
        } => format!("v{} = enum #{} . {} {:?}", dst, enum_id, variant, payload),
        Inst::EnumTag {
            dst,
            value,
            enum_id,
        } => format!("v{} = enum.tag #{} (v{})", dst, enum_id, value),
        Inst::EnumPayload {
            dst,
            value,
            enum_id,
            variant,
            ty,
        } => format!(
            "v{} = enum.payload<{}> #{} . {} (v{})",
            dst, ty, enum_id, variant, value
        ),
        Inst::VectorNew { dst, elem, cap } => {
            format!("v{} = vec.new<{}>(v{})", dst, elem, cap)
        }
        Inst::VectorPush { vec, value, elem } => {
            format!("vec.push<{}>(v{}, v{})", elem, vec, value)
        }
        Inst::VectorPop { dst, vec, elem } => {
            format!("v{} = vec.pop<{}>(v{})", dst, elem, vec)
        }
        Inst::VectorLen { dst, vec } => format!("v{} = vec.len(v{})", dst, vec),
        Inst::VectorGet {
            dst,
            vec,
            index,
            elem,
        } => format!("v{} = vec.get<{}>(v{}, v{})", dst, elem, vec, index),
        Inst::VectorSet {
            vec,
            index,
            value,
            elem,
        } => format!("vec.set<{}>(v{}, v{}, v{})", elem, vec, index, value),
        Inst::VectorClear { vec } => format!("vec.clear(v{})", vec),
        Inst::Assert { cond, .. } => format!("assert v{}", cond),
        Inst::Safepoint => "safepoint".into(),
        Inst::Spawn {
            dst,
            body,
            ctx,
            ret,
        } => format!("v{} = spawn @{} ctx v{} : Future({})", dst, body, ctx, ret),
        Inst::FutureSet { future, value, ty } => {
            format!("future.set(v{}, v{}) : {}", future, value, ty)
        }
        Inst::FutureJoin { dst, future, ty } => match dst {
            Some(d) => format!("v{} = future.join(v{}) : {}", d, future, ty),
            None => format!("future.join(v{}) : {}", future, ty),
        },
        Inst::FutureReady { dst, value, ty } => {
            format!("v{} = future.ready(v{}) : {}", dst, value, ty)
        }
        Inst::ParReduce {
            lo,
            hi,
            ctx,
            acc,
            body,
            elem,
            op,
        } => format!(
            "parreduce v{}..v{} ctx v{} acc v{} body @{} {:?} : {}",
            lo, hi, ctx, acc, body, op, elem
        ),
        Inst::ParFor { lo, hi, ctx, body } => {
            format!("parfor v{}..v{} ctx v{} body @{}", lo, hi, ctx, body)
        }
    }
}

fn term_text(term: &Terminator) -> String {
    match term {
        Terminator::Br { target, args } => format!(
            "br b{}({})",
            target,
            args.iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Terminator::CondBr {
            cond,
            then_target,
            then_args,
            else_target,
            else_args,
        } => format!(
            "condbr v{} ? b{}({}) : b{}({})",
            cond,
            then_target,
            then_args
                .iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", "),
            else_target,
            else_args
                .iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Terminator::Ret(Some(v)) => format!("ret v{}", v),
        Terminator::Ret(None) => "ret".into(),
        Terminator::Unreachable => "unreachable".into(),
    }
}

fn value_text(value: &crate::sem::types::ConstValue) -> String {
    use crate::sem::types::ConstValue;
    match value {
        ConstValue::Int(v) => v.to_string(),
        ConstValue::Float(v) => v.to_string(),
        ConstValue::Bool(v) => v.to_string(),
        ConstValue::Str(v) => format!("{:?}", v),
        ConstValue::Rune(v) => format!("U+{:04X}", v),
        ConstValue::Unit => "unit".into(),
        ConstValue::List(v) => format!("{:?}", v),
    }
}
