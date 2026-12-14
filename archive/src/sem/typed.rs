use crate::ast::{AssignOp, BinOp, UnOp};
use crate::sem::types::*;
use crate::source::Span;

pub type VarId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Print,
    Sqrt,
    Abs,
    Floor,
    Ceil,
    Min,
    Max,
    Panic,
}

#[derive(Clone, Debug)]
pub enum CallTarget {
    Fn(FnInstId),
    Builtin(Builtin),
    Runtime(String),
}

#[derive(Clone, Debug)]
pub struct TExpr {
    pub kind: TExprKind,
    pub ty: Ty,
    pub span: Span,
    pub constant: Option<ConstValue>,
}

#[derive(Clone, Debug)]
pub enum TExprKind {
    Const(ConstValue),
    Local(VarId),
    Tuple(Vec<TExpr>),
    Unary(UnOp, Box<TExpr>),
    Binary(BinOp, Box<TExpr>, Box<TExpr>),
    Call {
        target: CallTarget,
        args: Vec<TExpr>,
    },
    IndirectCall {
        callee: Box<TExpr>,
        args: Vec<TExpr>,
        params: Vec<Ty>,
        ret: Ty,
    },
    FnRef(FnInstId),
    Field {
        base: Box<TExpr>,
        struct_id: StructId,
        field: usize,
        through_ref: bool,
    },
    Index {
        base: Box<TExpr>,
        index: Box<TExpr>,
    },
    Cast {
        value: Box<TExpr>,
        to: Ty,
    },
    Deref {
        value: Box<TExpr>,
    },
    StructNew {
        struct_id: StructId,
        args: Vec<TExpr>,
    },
    NewStruct {
        struct_id: StructId,
        args: Vec<TExpr>,
    },
    NewEnum {
        enum_id: EnumId,
        value: Box<TExpr>,
    },
    EnumNew {
        enum_id: EnumId,
        variant: usize,
        payload: Option<Box<TExpr>>,
    },
    EnumTag {
        value: Box<TExpr>,
        enum_id: EnumId,
    },
    EnumPayload {
        value: Box<TExpr>,
        enum_id: EnumId,
        variant: usize,
        ty: Ty,
    },
    GetOption {
        base: Box<TExpr>,
        index: Box<TExpr>,
        elem: Ty,
        option_id: EnumId,
        some_variant: usize,
        none_variant: usize,
    },
    Try {
        value: Box<TExpr>,
        enum_id: EnumId,
        ok_variant: usize,
        err_variant: usize,
        ret_enum_id: EnumId,
        ret_err_variant: usize,
        err_ty: Ty,
    },
    VectorNew {
        elem: Ty,
        cap: Box<TExpr>,
    },
    VectorLiteral {
        elem: Ty,
        values: Vec<TExpr>,
    },
    VectorPush {
        vec: Box<TExpr>,
        value: Box<TExpr>,
        elem: Ty,
    },
    VectorPop {
        vec: Box<TExpr>,
        elem: Ty,
    },
    VectorLen {
        vec: Box<TExpr>,
    },
    VectorGet {
        vec: Box<TExpr>,
        index: Box<TExpr>,
        elem: Ty,
    },
    VectorSet {
        vec: Box<TExpr>,
        index: Box<TExpr>,
        value: Box<TExpr>,
        elem: Ty,
    },
    VectorClear {
        vec: Box<TExpr>,
    },
    SliceNew {
        vec: Box<TExpr>,
        elem: Ty,
    },
    SliceLen {
        slice: Box<TExpr>,
    },
    SliceGet {
        slice: Box<TExpr>,
        index: Box<TExpr>,
        elem: Ty,
    },
    StrLen {
        value: Box<TExpr>,
    },
    AtomicNew {
        elem: Ty,
        value: Box<TExpr>,
    },
    AtomicLoad {
        cell: Box<TExpr>,
        elem: Ty,
    },
    AtomicStore {
        cell: Box<TExpr>,
        value: Box<TExpr>,
        elem: Ty,
    },
    LockNew {
        elem: Ty,
        value: Box<TExpr>,
    },
    LockGet {
        lock: Box<TExpr>,
        elem: Ty,
    },
    LockSet {
        lock: Box<TExpr>,
        value: Box<TExpr>,
        elem: Ty,
    },
    LockUpdate {
        lock: Box<TExpr>,
        func: Box<TExpr>,
        elem: Ty,
    },
    ChanNew {
        elem: Ty,
        cap: Box<TExpr>,
    },
    ChanSend {
        chan: Box<TExpr>,
        value: Box<TExpr>,
        elem: Ty,
    },
    ChanRecv {
        chan: Box<TExpr>,
        elem: Ty,
        option_id: EnumId,
        some_variant: usize,
        none_variant: usize,
    },
    BufAlloc {
        elem: Ty,
        count: Box<TExpr>,
        zero: bool,
    },
    BufIndex {
        base: Box<TExpr>,
        index: Box<TExpr>,
        elem: Ty,
    },
    BufLen {
        base: Box<TExpr>,
    },
    IoArgv,
    IoStdin,
    IoFile {
        path: Box<TExpr>,
    },
    ChanClose {
        chan: Box<TExpr>,
    },
    ChanLen {
        chan: Box<TExpr>,
    },
    List(Vec<TExpr>),
    Spawn(Box<TExpr>),
    Join {
        value: Box<TExpr>,
    },
    Void,
}

#[derive(Clone, Debug)]
pub struct TParam {
    pub var: VarId,
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TFunction {
    pub id: FnInstId,
    pub def_index: usize,
    pub name: String,
    pub c_name: String,
    pub params: Vec<TParam>,
    pub ret: Ty,
    pub body: Vec<TStmt>,
    pub is_pure: bool,
    pub is_static: bool,
    pub span: Span,
    pub generic_args: Vec<Ty>,
}

#[derive(Clone, Debug)]
pub struct TUnwrap {
    pub enum_id: EnumId,
    pub ok_variant: usize,
    pub err_variant: usize,
    pub payload_ty: Ty,
    pub else_body: Vec<TStmt>,
}

#[derive(Clone, Debug)]
pub struct TMatchArm {
    pub variant: Option<usize>,
    pub bindings: Vec<(VarId, Ty)>,
    pub body: Vec<TStmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TStmt {
    Var {
        var: VarId,
        name: String,
        ty: Ty,
        value: Option<TExpr>,
        unwrap: Option<TUnwrap>,
        span: Span,
    },
    Assign {
        target: TExpr,
        op: AssignOp,
        value: TExpr,
        span: Span,
    },
    Expr(TExpr),
    Return {
        value: Option<TExpr>,
        span: Span,
    },
    If {
        cond: TExpr,
        then_body: Vec<TStmt>,
        else_body: Vec<TStmt>,
        span: Span,
    },
    While {
        cond: TExpr,
        body: Vec<TStmt>,
        span: Span,
    },
    ForRange {
        var: VarId,
        lo: TExpr,
        hi: TExpr,
        body: Vec<TStmt>,
        span: Span,
    },
    Match {
        value: TExpr,
        enum_id: EnumId,
        arms: Vec<TMatchArm>,
        span: Span,
    },
    ParFor {
        var: VarId,
        lo: TExpr,
        hi: TExpr,
        body: Vec<TStmt>,
        span: Span,
        reduce: Option<(BinOp, VarId)>,
    },
    ParBlock {
        tasks: Vec<TExpr>,
        span: Span,
    },
    With {
        lock: TExpr,
        var: VarId,
        name: String,
        ty: Ty,
        body: Vec<TStmt>,
        span: Span,
    },
    Defer {
        body: Vec<TStmt>,
        span: Span,
    },
    Assert {
        cond: TExpr,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
}

impl TStmt {
    pub fn span(&self) -> Span {
        match self {
            TStmt::Var { span, .. }
            | TStmt::Assign { span, .. }
            | TStmt::Return { span, .. }
            | TStmt::If { span, .. }
            | TStmt::While { span, .. }
            | TStmt::ForRange { span, .. }
            | TStmt::Match { span, .. }
            | TStmt::ParFor { span, .. }
            | TStmt::ParBlock { span, .. }
            | TStmt::With { span, .. }
            | TStmt::Defer { span, .. }
            | TStmt::Assert { span, .. }
            | TStmt::Break { span }
            | TStmt::Continue { span } => *span,
            TStmt::Expr(e) => e.span,
        }
    }
}
