use std::fmt;

pub type StructId = u32;
pub type EnumId = u32;
pub type FnInstId = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Isize,
    Usize,
}

impl IntKind {
    pub fn name(self) -> &'static str {
        match self {
            IntKind::I8 => "i8",
            IntKind::I16 => "i16",
            IntKind::I32 => "i32",
            IntKind::I64 => "i64",
            IntKind::U8 => "u8",
            IntKind::U16 => "u16",
            IntKind::U32 => "u32",
            IntKind::U64 => "u64",
            IntKind::Isize => "isize",
            IntKind::Usize => "usize",
        }
    }

    pub fn c_name(self) -> &'static str {
        match self {
            IntKind::I8 => "int8_t",
            IntKind::I16 => "int16_t",
            IntKind::I32 => "int32_t",
            IntKind::I64 => "int64_t",
            IntKind::U8 => "uint8_t",
            IntKind::U16 => "uint16_t",
            IntKind::U32 => "uint32_t",
            IntKind::U64 => "uint64_t",
            IntKind::Isize => "intptr_t",
            IntKind::Usize => "uintptr_t",
        }
    }

    pub fn signed(self) -> bool {
        matches!(
            self,
            IntKind::I8 | IntKind::I16 | IntKind::I32 | IntKind::I64 | IntKind::Isize
        )
    }

    pub fn bits(self) -> u32 {
        match self {
            IntKind::I8 | IntKind::U8 => 8,
            IntKind::I16 | IntKind::U16 => 16,
            IntKind::I32 | IntKind::U32 => 32,
            IntKind::I64 | IntKind::U64 => 64,
            IntKind::Isize | IntKind::Usize => usize::BITS,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "i8" => IntKind::I8,
            "i16" => IntKind::I16,
            "i32" => IntKind::I32,
            "i64" => IntKind::I64,
            "u8" => IntKind::U8,
            "u16" => IntKind::U16,
            "u32" => IntKind::U32,
            "u64" => IntKind::U64,
            "isize" => IntKind::Isize,
            "usize" => IntKind::Usize,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FloatKind {
    F32,
    F64,
}

impl FloatKind {
    pub fn name(self) -> &'static str {
        match self {
            FloatKind::F32 => "f32",
            FloatKind::F64 => "f64",
        }
    }

    pub fn c_name(self) -> &'static str {
        match self {
            FloatKind::F32 => "float",
            FloatKind::F64 => "double",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "f32" => Some(FloatKind::F32),
            "f64" => Some(FloatKind::F64),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Void,
    Bool,
    Str,
    Rune,
    Int(IntKind),
    Float(FloatKind),
    Ref(Box<Ty>),
    Ptr(Box<Ty>),
    Vector(Box<Ty>),
    Future(Box<Ty>),
    Slice(Box<Ty>),
    Chan(Box<Ty>),
    Atomic(Box<Ty>),
    Lock(Box<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Struct(StructId),
    Enum(EnumId),
    Array(Box<Ty>, usize),
    Tuple(Vec<Ty>),
    Param(u32),
    Value(i128),
    Infer(u32),
    Never,
}

impl Ty {
    pub fn i32() -> Self {
        Ty::Int(IntKind::I32)
    }

    pub fn usize() -> Self {
        Ty::Int(IntKind::Usize)
    }

    pub fn f64() -> Self {
        Ty::Float(FloatKind::F64)
    }

    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Int(_))
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Ty::Float(_))
    }

    pub fn is_numeric(&self) -> bool {
        self.is_int() || self.is_float()
    }

    pub fn is_ref_like(&self) -> bool {
        matches!(
            self,
            Ty::Ref(_) | Ty::Vector(_) | Ty::Slice(_) | Ty::Str | Ty::Enum(_)
        )
    }

    pub fn contains_refs(&self, structs: &[crate::sem::program::StructInfo]) -> bool {
        match self {
            Ty::Ref(_) | Ty::Vector(_) | Ty::Future(_) | Ty::Slice(_) | Ty::Str => true,
            Ty::Chan(_) | Ty::Atomic(_) | Ty::Lock(_) => true,
            Ty::Struct(id) => structs
                .get(*id as usize)
                .map(|s| s.fields.iter().any(|f| f.ty.contains_refs(structs)))
                .unwrap_or(false),
            Ty::Enum(_) => true,
            Ty::Array(inner, _) => inner.contains_refs(structs),
            Ty::Tuple(items) => items.iter().any(|t| t.contains_refs(structs)),
            Ty::Ptr(_) => false,
            _ => false,
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Void => write!(f, "void"),
            Ty::Bool => write!(f, "bool"),
            Ty::Str => write!(f, "str"),
            Ty::Rune => write!(f, "rune"),
            Ty::Int(k) => write!(f, "{}", k.name()),
            Ty::Float(k) => write!(f, "{}", k.name()),
            Ty::Ref(t) => write!(f, "ref {}", t),
            Ty::Ptr(t) => write!(f, "ptr({})", t),
            Ty::Vector(t) => write!(f, "vec({})", t),
            Ty::Future(t) => write!(f, "Future({})", t),
            Ty::Slice(t) => write!(f, "[]{}", t),
            Ty::Chan(t) => write!(f, "chan({})", t),
            Ty::Atomic(t) => write!(f, "atomic({})", t),
            Ty::Lock(t) => write!(f, "lock({})", t),
            Ty::Fn(params, ret) => {
                write!(f, "fn(")?;
                for (i, param) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", param)?;
                }
                write!(f, ") {}", ret)
            }
            Ty::Struct(id) => write!(f, "struct#{}", id),
            Ty::Enum(id) => write!(f, "enum#{}", id),
            Ty::Array(t, n) => write!(f, "[{}; {}]", t, n),
            Ty::Tuple(items) => {
                write!(f, "(")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", item)?;
                }
                write!(f, ")")
            }
            Ty::Param(i) => write!(f, "T{}", i),
            Ty::Value(v) => write!(f, "{}", v),
            Ty::Infer(i) => write!(f, "?{}", i),
            Ty::Never => write!(f, "never"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConstValue {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
    Rune(u32),
    Unit,
    List(Vec<ConstValue>),
}

impl ConstValue {
    pub fn ty(&self) -> Ty {
        match self {
            ConstValue::Int(_) => Ty::i32(),
            ConstValue::Float(_) => Ty::f64(),
            ConstValue::Bool(_) => Ty::Bool,
            ConstValue::Str(_) => Ty::Str,
            ConstValue::Rune(_) => Ty::Rune,
            ConstValue::Unit => Ty::Void,
            ConstValue::List(items) => {
                let inner = items.first().map(|v| v.ty()).unwrap_or(Ty::Void);
                Ty::Array(Box::new(inner), items.len())
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Target {
    pub os: String,
    pub arch: String,
}

impl Target {
    pub fn host() -> Self {
        let os = match std::env::consts::OS {
            "macos" => "darwin",
            other => other,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x86_64",
            "aarch64" => "arm64",
            other => other,
        };
        Self {
            os: os.to_string(),
            arch: arch.to_string(),
        }
    }

    pub fn parse(spec: &str) -> Self {
        let sep = if spec.contains('.') { '.' } else { '/' };
        let mut parts = spec.split(sep);
        let os = parts.next().unwrap_or("linux").to_string();
        let arch = parts.next().unwrap_or(std::env::consts::ARCH).to_string();
        Self { os, arch }
    }
}

pub fn mangle_ty(
    ty: &Ty,
    structs: &[crate::sem::program::StructInfo],
    enums: &[crate::sem::program::EnumInfo],
) -> String {
    match ty {
        Ty::Void => "void".into(),
        Ty::Bool => "bool".into(),
        Ty::Str => "str".into(),
        Ty::Rune => "rune".into(),
        Ty::Int(k) => k.name().into(),
        Ty::Float(k) => k.name().into(),
        Ty::Ref(t) => format!("ref_{}", mangle_ty(t, structs, enums)),
        Ty::Ptr(t) => format!("ptr_{}", mangle_ty(t, structs, enums)),
        Ty::Vector(t) => format!("vec_{}", mangle_ty(t, structs, enums)),
        Ty::Future(t) => format!("future_{}", mangle_ty(t, structs, enums)),
        Ty::Slice(t) => format!("slice_{}", mangle_ty(t, structs, enums)),
        Ty::Chan(t) => format!("chan_{}", mangle_ty(t, structs, enums)),
        Ty::Atomic(t) => format!("atomic_{}", mangle_ty(t, structs, enums)),
        Ty::Lock(t) => format!("lock_{}", mangle_ty(t, structs, enums)),
        Ty::Fn(params, ret) => {
            let mut out = String::from("fn_");
            for param in params {
                out.push_str(&mangle_ty(param, structs, enums));
                out.push('_');
            }
            out.push_str("to_");
            out.push_str(&mangle_ty(ret, structs, enums));
            out
        }
        Ty::Struct(id) => structs
            .get(*id as usize)
            .map(|s| s.c_name.clone())
            .unwrap_or_else(|| format!("s{}", id)),
        Ty::Enum(id) => enums
            .get(*id as usize)
            .map(|e| e.c_name.clone())
            .unwrap_or_else(|| format!("e{}", id)),
        Ty::Array(t, n) => format!("arr{}_{}", n, mangle_ty(t, structs, enums)),
        Ty::Tuple(items) => {
            let mut out = String::from("tuple_");
            for item in items {
                out.push_str(&mangle_ty(item, structs, enums));
                out.push('_');
            }
            if items.is_empty() {
                out.push_str("empty");
            }
            out
        }
        Ty::Param(i) => format!("p{}", i),
        Ty::Value(v) => format!("v{}", v),
        Ty::Infer(i) => format!("infer{}", i),
        Ty::Never => "never".into(),
    }
}
