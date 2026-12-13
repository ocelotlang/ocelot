use std::collections::HashMap;

use crate::sem::typed::{TFunction, VarId};
use crate::sem::types::*;
use crate::source::Span;

#[derive(Clone, Debug)]
pub struct FieldInfo {
    pub name: String,
    pub ty: Ty,
    pub index: usize,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct StructInfo {
    pub id: StructId,
    pub def_index: usize,
    pub name: String,
    pub c_name: String,
    pub args: Vec<Ty>,
    pub fields: Vec<FieldInfo>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumVariantInfo {
    pub name: String,
    pub payload: Option<Ty>,
    pub tag: usize,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EnumInfo {
    pub id: EnumId,
    pub def_index: usize,
    pub name: String,
    pub c_name: String,
    pub args: Vec<Ty>,
    pub variants: Vec<EnumVariantInfo>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct ExternInfo {
    pub name: String,
    pub symbol: String,
    pub abi: String,
    pub library: Option<String>,
    pub params: Vec<Ty>,
    pub variadic: bool,
    pub ret: Ty,
    pub span: Span,
}

#[derive(Default)]
pub struct Program {
    pub funcs: Vec<TFunction>,
    pub structs: Vec<StructInfo>,
    pub enums: Vec<EnumInfo>,
    pub consts: HashMap<String, ConstValue>,
    pub externs: Vec<ExternInfo>,
    pub module: String,
}

impl Program {
    pub fn fn_by_id(&self, id: FnInstId) -> &TFunction {
        &self.funcs[id as usize]
    }

    pub fn struct_by_id(&self, id: StructId) -> &StructInfo {
        &self.structs[id as usize]
    }

    pub fn enum_by_id(&self, id: EnumId) -> &EnumInfo {
        &self.enums[id as usize]
    }
}

#[derive(Clone, Debug)]
pub struct ParamInfo {
    pub var: VarId,
    pub name: String,
    pub ty: Ty,
    pub span: Span,
}
