pub mod display;

use crate::source::Span;

#[derive(Clone, Debug)]
pub struct Module {
    pub items: Vec<Item>,
    pub stmts: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Const(ConstItem),
    Fn(FnItem),
    Struct(StructItem),
    Enum(EnumItem),
    Trait(TraitItem),
    Inst(InstItem),
    Test(TestItem),
    Use(UseItem),
    Extern(ExternItem),
    TopIf(TopIf),
}

#[derive(Clone, Debug)]
pub struct ExternItem {
    pub name: String,
    pub name_span: Span,
    pub symbol: String,
    pub symbol_span: Span,
    pub abi: String,
    pub library: Option<String>,
    pub params: Vec<Param>,
    pub variadic: bool,
    pub is_exported: bool,
    pub ret: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TopIf {
    pub branches: Vec<(Expr, TopBlock)>,
    pub else_body: Option<TopBlock>,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct TopBlock {
    pub items: Vec<Item>,
    pub stmts: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct UseItem {
    pub path: Vec<String>,
    pub span: Span,
}

impl UseItem {
    pub fn display_path(&self) -> String {
        self.path.join("/")
    }
}

#[derive(Clone, Debug)]
pub struct ConstItem {
    pub name: String,
    pub name_span: Span,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    pub is_exported: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct FnItem {
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub where_clauses: Vec<WhereClause>,
    pub body: Option<Vec<Stmt>>,
    pub is_pure: bool,
    pub is_static: bool,
    pub is_exported: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub name_span: Span,
    pub ty: TypeExpr,
    pub is_variadic: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct GenericParam {
    pub name: String,
    pub name_span: Span,
    pub value_ty: Option<TypeExpr>,
    pub is_variadic: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct WhereClause {
    pub param: String,
    pub param_span: Span,
    pub trait_name: String,
    pub trait_span: Span,
    pub fn_sig: Option<TypeExpr>,
}

#[derive(Clone, Debug)]
pub struct StructItem {
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<FieldItem>,
    pub is_exported: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct FieldItem {
    pub name: String,
    pub name_span: Span,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumItem {
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<EnumVariant>,
    pub is_exported: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumVariant {
    pub name: String,
    pub name_span: Span,
    pub payload: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TraitItem {
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<GenericParam>,
    pub methods: Vec<FnItem>,
    pub is_exported: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct InstItem {
    pub trait_name: String,
    pub trait_span: Span,
    pub target: TypeExpr,
    pub generics: Vec<GenericParam>,
    pub where_clauses: Vec<WhereClause>,
    pub methods: Vec<FnItem>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TestItem {
    pub name: String,
    pub name_span: Span,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeExprKind {
    Name(String, Vec<TypeExpr>),
    Ref(Box<TypeExpr>),
    Slice(Box<TypeExpr>),
    Fn(Vec<TypeExpr>, Option<Box<TypeExpr>>),
    Infer,
    Value(i128),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Var {
        name: String,
        name_span: Span,
        ty: Option<TypeExpr>,
        value: Option<Expr>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    Assign {
        target: Expr,
        op: AssignOp,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
    Return {
        value: Option<Expr>,
        span: Span,
    },
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    For {
        var: String,
        var_span: Span,
        iter: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    ParFor {
        var: String,
        var_span: Span,
        iter: Expr,
        reduce: Option<ReduceClause>,
        body: Vec<Stmt>,
        span: Span,
    },
    ParBlock {
        tasks: Vec<Expr>,
        span: Span,
    },
    With {
        lock: Expr,
        name: String,
        name_span: Span,
        body: Vec<Stmt>,
        span: Span,
    },
    Defer {
        body: Vec<Stmt>,
        span: Span,
    },
    StaticIf {
        branches: Vec<(Expr, Vec<Stmt>)>,
        else_body: Option<Vec<Stmt>>,
        span: Span,
    },
    StaticFor {
        var: String,
        var_span: Span,
        iter: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Match {
        value: Expr,
        arms: Vec<MatchArm>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Pass {
        span: Span,
    },
    Assert {
        cond: Expr,
        span: Span,
    },
    StaticAssert {
        cond: Expr,
        span: Span,
    },
}

impl Stmt {
    pub fn span(&self) -> Span {
        match self {
            Stmt::Var { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::Return { span, .. }
            | Stmt::If { span, .. }
            | Stmt::While { span, .. }
            | Stmt::For { span, .. }
            | Stmt::ParFor { span, .. }
            | Stmt::ParBlock { span, .. }
            | Stmt::With { span, .. }
            | Stmt::Defer { span, .. }
            | Stmt::StaticIf { span, .. }
            | Stmt::StaticFor { span, .. }
            | Stmt::Match { span, .. }
            | Stmt::Break { span }
            | Stmt::Continue { span }
            | Stmt::Pass { span }
            | Stmt::Assert { span, .. }
            | Stmt::StaticAssert { span, .. } => *span,
            Stmt::Expr(e) => e.span,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

#[derive(Clone, Debug)]
pub struct ReduceClause {
    pub op: BinOp,
    pub var: String,
    pub var_span: Span,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Variant {
        name: String,
        name_span: Span,
        bindings: Vec<(String, Span)>,
        nested: Option<Box<Pattern>>,
        span: Span,
    },
    Wildcard {
        span: Span,
    },
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(i128),
    Float(f64),
    Str(String),
    Rune(u32),
    Bool(bool),
    Var(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Member {
        base: Box<Expr>,
        name: String,
        name_span: Span,
    },
    Cast {
        value: Box<Expr>,
        ty: TypeExpr,
    },
    Make {
        ty: TypeExpr,
        args: Vec<Expr>,
        span: Span,
    },
    List(Vec<Expr>),
    VecLiteral {
        elem: TypeExpr,
        values: Vec<Expr>,
    },
    ListComp {
        value: Box<Expr>,
        var: String,
        var_span: Span,
        iter: Box<Expr>,
    },
    Spawn(Box<Expr>),
    Static(Box<Expr>),
    Try(Box<Expr>),
    Spread(Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Is,
}
