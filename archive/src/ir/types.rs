use crate::ast::{BinOp, UnOp};
use crate::sem::program::Program;
use crate::sem::typed::Builtin;
use crate::sem::types::{ConstValue, EnumId, FnInstId, StructId, Ty};
use crate::source::Span;

pub type ValueId = u32;
pub type BlockId = u32;

#[derive(Clone, Debug)]
pub enum FnRef {
    Local(FnInstId),
    Runtime(String),
    Builtin(Builtin),
}

#[derive(Clone, Debug)]
pub enum Inst {
    Const {
        dst: ValueId,
        ty: Ty,
        value: ConstValue,
    },
    Bin {
        dst: ValueId,
        op: BinOp,
        ty: Ty,
        lhs: ValueId,
        rhs: ValueId,
    },
    Cmp {
        dst: ValueId,
        op: BinOp,
        ty: Ty,
        lhs: ValueId,
        rhs: ValueId,
    },
    Un {
        dst: ValueId,
        op: UnOp,
        ty: Ty,
        value: ValueId,
    },
    Cast {
        dst: ValueId,
        value: ValueId,
        from: Ty,
        to: Ty,
    },
    Call {
        dst: Option<ValueId>,
        target: FnRef,
        args: Vec<ValueId>,
        ret: Ty,
    },
    CallIndirect {
        dst: Option<ValueId>,
        callee: ValueId,
        args: Vec<ValueId>,
        params: Vec<Ty>,
        ret: Ty,
    },
    FnAddr {
        dst: ValueId,
        func: FnInstId,
    },
    Alloca {
        dst: ValueId,
        ty: Ty,
    },
    Load {
        dst: ValueId,
        ptr: ValueId,
        ty: Ty,
    },
    Store {
        ptr: ValueId,
        value: ValueId,
        ty: Ty,
    },
    FieldPtr {
        dst: ValueId,
        base: ValueId,
        struct_id: StructId,
        field: usize,
        ty: Ty,
    },
    FieldGet {
        dst: ValueId,
        base: ValueId,
        struct_id: StructId,
        field: usize,
        ty: Ty,
    },
    ElemPtr {
        dst: ValueId,
        base: ValueId,
        index: ValueId,
        elem_ty: Ty,
    },
    StructNew {
        dst: ValueId,
        struct_id: StructId,
        args: Vec<ValueId>,
    },
    NewStruct {
        dst: ValueId,
        struct_id: StructId,
        args: Vec<ValueId>,
    },
    NewEnum {
        dst: ValueId,
        enum_id: EnumId,
        value: ValueId,
    },
    SliceNew {
        dst: ValueId,
        vec: ValueId,
        elem: Ty,
    },
    SliceLen {
        dst: ValueId,
        slice: ValueId,
    },
    SlicePtr {
        dst: ValueId,
        slice: ValueId,
        index: ValueId,
        elem: Ty,
    },
    AtomicNew {
        dst: ValueId,
        elem: Ty,
        value: ValueId,
    },
    AtomicLoad {
        dst: ValueId,
        cell: ValueId,
        elem: Ty,
    },
    AtomicStore {
        cell: ValueId,
        value: ValueId,
        elem: Ty,
    },
    LockNew {
        dst: ValueId,
        elem: Ty,
        value: ValueId,
    },
    LockGet {
        dst: ValueId,
        lock: ValueId,
        elem: Ty,
    },
    LockSet {
        lock: ValueId,
        value: ValueId,
        elem: Ty,
    },
    LockEnter {
        lock: ValueId,
    },
    LockRead {
        dst: ValueId,
        lock: ValueId,
        elem: Ty,
    },
    LockWrite {
        lock: ValueId,
        value: ValueId,
        elem: Ty,
    },
    LockLeave {
        lock: ValueId,
    },
    ChanNew {
        dst: ValueId,
        elem: Ty,
        cap: ValueId,
    },
    ChanSend {
        chan: ValueId,
        value: ValueId,
        elem: Ty,
    },
    ChanRecv {
        dst: ValueId,
        chan: ValueId,
        elem: Ty,
        option_id: EnumId,
        some_variant: usize,
        none_variant: usize,
    },
    BufAlloc {
        dst: ValueId,
        elem: Ty,
        count: ValueId,
        zero: bool,
    },
    BufPtr {
        dst: ValueId,
        buf: ValueId,
        index: ValueId,
        elem: Ty,
    },
    BufLen {
        dst: ValueId,
        buf: ValueId,
    },
    IoArgv {
        dst: ValueId,
    },
    IoStdin {
        dst: ValueId,
    },
    IoFile {
        dst: ValueId,
        path: ValueId,
    },
    ChanClose {
        chan: ValueId,
    },
    ChanLen {
        dst: ValueId,
        chan: ValueId,
    },
    EnumNew {
        dst: ValueId,
        enum_id: u32,
        variant: usize,
        payload: Option<ValueId>,
    },
    EnumTag {
        dst: ValueId,
        value: ValueId,
        enum_id: u32,
    },
    EnumPayload {
        dst: ValueId,
        value: ValueId,
        enum_id: u32,
        variant: usize,
        ty: Ty,
    },
    VectorNew {
        dst: ValueId,
        elem: Ty,
        cap: ValueId,
    },
    VectorPush {
        vec: ValueId,
        value: ValueId,
        elem: Ty,
    },
    VectorPop {
        dst: ValueId,
        vec: ValueId,
        elem: Ty,
    },
    VectorLen {
        dst: ValueId,
        vec: ValueId,
    },
    VectorGet {
        dst: ValueId,
        vec: ValueId,
        index: ValueId,
        elem: Ty,
    },
    VectorSet {
        vec: ValueId,
        index: ValueId,
        value: ValueId,
        elem: Ty,
    },
    VectorClear {
        vec: ValueId,
    },
    Assert {
        cond: ValueId,
        span: Span,
    },
    Safepoint,
    Spawn {
        dst: ValueId,
        body: String,
        ctx: ValueId,
        ret: Ty,
    },
    FutureSet {
        future: ValueId,
        value: ValueId,
        ty: Ty,
    },
    FutureJoin {
        dst: Option<ValueId>,
        future: ValueId,
        ty: Ty,
    },
    FutureReady {
        dst: ValueId,
        value: ValueId,
        ty: Ty,
    },
    ParReduce {
        lo: ValueId,
        hi: ValueId,
        ctx: ValueId,
        acc: ValueId,
        body: String,
        elem: Ty,
        op: BinOp,
    },
    ParFor {
        lo: ValueId,
        hi: ValueId,
        ctx: ValueId,
        body: String,
    },
}

#[derive(Clone, Debug)]
pub enum Terminator {
    Br {
        target: BlockId,
        args: Vec<ValueId>,
    },
    CondBr {
        cond: ValueId,
        then_target: BlockId,
        then_args: Vec<ValueId>,
        else_target: BlockId,
        else_args: Vec<ValueId>,
    },
    Ret(Option<ValueId>),
    Unreachable,
}

impl Default for Terminator {
    fn default() -> Self {
        Terminator::Unreachable
    }
}

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub params: Vec<(ValueId, Ty)>,
    pub insts: Vec<Inst>,
    pub term: Terminator,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub c_name: String,
    pub params: Vec<ValueId>,
    pub ret: Ty,
    pub blocks: Vec<Block>,
    pub value_tys: Vec<Ty>,
    pub next_value: ValueId,
}

impl Function {
    pub fn new(name: String, c_name: String, ret: Ty) -> Self {
        Self {
            name,
            c_name,
            params: Vec::new(),
            ret,
            blocks: vec![Block::default()],
            value_tys: Vec::new(),
            next_value: 0,
        }
    }

    pub fn value_ty(&self, value: ValueId) -> Ty {
        self.value_tys
            .get(value as usize)
            .cloned()
            .unwrap_or(Ty::Void)
    }
}

#[derive(Default)]
pub struct IrModule {
    pub funcs: Vec<Function>,
    pub strings: Vec<String>,
}

impl IrModule {
    pub fn add_string(&mut self, value: &str) -> usize {
        if let Some(idx) = self.strings.iter().position(|s| s == value) {
            return idx;
        }
        let idx = self.strings.len();
        self.strings.push(value.to_string());
        idx
    }
}

pub fn lower_program(program: &mut Program) -> IrModule {
    crate::ir::lower::lower(program)
}
