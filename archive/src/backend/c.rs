use std::collections::HashMap;
use std::fmt::Write;

use crate::ast::BinOp;
use crate::ir::types::*;
use crate::sem::program::Program;
use crate::sem::types::*;
use crate::source::SourceMap;

#[derive(Clone)]
enum Desc {
    Dummy,
    Vector,
    Slice,
    Bytes,
    Atomic,
    Lock,
    Chan,
    Struct(StructId),
    Enum(EnumId),
    Elem(Ty),
    Array(Ty, usize),
}

struct TypeTable {
    descs: Vec<Desc>,
    elem_ids: HashMap<Ty, u32>,
    array_ids: HashMap<(Ty, usize), u32>,
    struct_base: u32,
    enum_base: u32,
}

impl TypeTable {
    fn build(program: &Program, ir: &IrModule) -> Self {
        let mut elem_types = Vec::new();
        for func in &ir.funcs {
            for block in &func.blocks {
                for inst in &block.insts {
                    let elem = match inst {
                        Inst::VectorNew { elem, .. } => Some(elem),
                        Inst::AtomicNew { elem, .. }
                        | Inst::LockNew { elem, .. }
                        | Inst::ChanNew { elem, .. }
                        | Inst::BufAlloc { elem, .. } => Some(elem),
                        _ => None,
                    };
                    if let Some(elem) = elem {
                        if !elem_types.contains(elem) {
                            elem_types.push(elem.clone());
                        }
                    }
                }
            }
        }
        if !elem_types.contains(&Ty::Str) {
            elem_types.push(Ty::Str);
        }
        let mut descs = vec![
            Desc::Dummy,
            Desc::Vector,
            Desc::Slice,
            Desc::Bytes,
            Desc::Atomic,
            Desc::Lock,
            Desc::Chan,
        ];
        let struct_base = descs.len() as u32;
        for s in &program.structs {
            descs.push(Desc::Struct(s.id));
        }
        let enum_base = descs.len() as u32;
        for e in &program.enums {
            descs.push(Desc::Enum(e.id));
        }
        let mut elem_ids = HashMap::new();
        for ty in elem_types {
            let id = descs.len() as u32;
            descs.push(Desc::Elem(ty.clone()));
            elem_ids.insert(ty, id);
        }
        let mut array_ids = HashMap::new();
        for func in &ir.funcs {
            for ty in &func.value_tys {
                if let Ty::Array(inner, n) = ty {
                    if contains_refs(inner, program)
                        && !array_ids.contains_key(&(*inner.clone(), *n))
                    {
                        let id = descs.len() as u32;
                        descs.push(Desc::Array((**inner).clone(), *n));
                        array_ids.insert((*inner.clone(), *n), id);
                    }
                }
            }
        }
        Self {
            descs,
            elem_ids,
            array_ids,
            struct_base,
            enum_base,
        }
    }

    fn struct_id(&self, id: StructId) -> u32 {
        self.struct_base + id
    }

    fn enum_id(&self, id: EnumId) -> u32 {
        self.enum_base + id
    }

    fn elem_id(&self, ty: &Ty) -> u32 {
        self.elem_ids.get(ty).copied().unwrap_or(0)
    }

    fn array_id(&self, ty: &Ty, n: usize) -> u32 {
        self.array_ids.get(&(ty.clone(), n)).copied().unwrap_or(0)
    }
}

pub fn emit_c(program: &Program, ir: &IrModule, profile: bool, sources: &SourceMap) -> String {
    let table = TypeTable::build(program, ir);
    let mut out = String::new();
    out.push_str("#include <stdint.h>\n");
    out.push_str("#include <stdbool.h>\n");
    out.push_str("#include <stddef.h>\n");
    out.push_str("#include <string.h>\n");
    out.push_str("#include <math.h>\n");
    out.push_str("#include \"ocrt.h\"\n\n");
    out.push_str("typedef void (*oc_fnptr)(void);\n\n");

    out.push_str("#if defined(_WIN32) && defined(__GNUC__)\n");
    out.push_str("#define OC_ABI_STDCALL __attribute__((stdcall))\n");
    out.push_str("#elif defined(_WIN32)\n");
    out.push_str("#define OC_ABI_STDCALL __stdcall\n");
    out.push_str("#else\n");
    out.push_str("#define OC_ABI_STDCALL\n");
    out.push_str("#endif\n\n");

    emit_types(program, &mut out);
    emit_descriptors(program, &table, &mut out);
    emit_extern_prototypes(program, &mut out);
    emit_prototypes(program, ir, &mut out);
    if profile {
        out.push_str("static const char *const oc_prof_names[] = {\n");
        for func in &ir.funcs {
            let _ = writeln!(out, "  {},", escape_string(&func.name));
        }
        out.push_str("};\n\n");
    }

    for (idx, func) in ir.funcs.iter().enumerate() {
        emit_function(program, &table, func, idx, profile, sources, &mut out);
        out.push('\n');
    }

    emit_main(program, profile, ir.funcs.len(), &mut out);
    out
}

fn emit_types(program: &Program, out: &mut String) {
    for s in &program.structs {
        let _ = writeln!(out, "typedef struct {} {};", s.c_name, s.c_name);
    }
    for e in &program.enums {
        if enum_has_payload(e) {
            let _ = writeln!(out, "typedef struct {} {};", e.c_name, e.c_name);
        } else {
            let _ = writeln!(out, "typedef int32_t {};", e.c_name);
        }
    }
    out.push('\n');

    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Rec {
        Struct(StructId),
        Enum(EnumId),
    }
    fn direct(ty: &Ty, out: &mut Vec<Rec>) {
        match ty {
            Ty::Struct(id) => out.push(Rec::Struct(*id)),
            Ty::Enum(id) => out.push(Rec::Enum(*id)),
            Ty::Array(inner, _) => direct(inner, out),
            _ => {}
        }
    }
    fn deps(rec: Rec, program: &Program) -> Vec<Rec> {
        let mut out = Vec::new();
        match rec {
            Rec::Struct(id) => {
                for f in &program.struct_by_id(id).fields {
                    direct(&f.ty, &mut out);
                }
            }
            Rec::Enum(id) => {
                for v in &program.enum_by_id(id).variants {
                    if let Some(payload) = &v.payload {
                        direct(payload, &mut out);
                    }
                }
            }
        }
        out
    }
    fn visit(rec: Rec, program: &Program, state: &mut HashMap<Rec, u8>, order: &mut Vec<Rec>) {
        if state.get(&rec).copied().unwrap_or(0) != 0 {
            return;
        }
        state.insert(rec, 1);
        for dep in deps(rec, program) {
            visit(dep, program, state, order);
        }
        state.insert(rec, 2);
        order.push(rec);
    }
    let mut state = HashMap::new();
    let mut order = Vec::new();
    for s in &program.structs {
        visit(Rec::Struct(s.id), program, &mut state, &mut order);
    }
    for e in &program.enums {
        if enum_has_payload(e) {
            visit(Rec::Enum(e.id), program, &mut state, &mut order);
        }
    }
    for rec in order {
        match rec {
            Rec::Struct(id) => {
                let s = program.struct_by_id(id);
                let _ = writeln!(out, "struct {} {{", s.c_name);
                out.push_str("  uint64_t __oc_header;\n");
                for f in &s.fields {
                    let _ = writeln!(out, "  {} {};", c_type(&f.ty, program), f.name);
                }
                out.push_str("};\n");
            }
            Rec::Enum(id) => {
                let e = program.enum_by_id(id);
                let _ = writeln!(out, "struct {} {{", e.c_name);
                out.push_str("  int32_t tag;\n");
                out.push_str("  union {\n");
                for (tag, variant) in e.variants.iter().enumerate() {
                    if let Some(payload) = &variant.payload {
                        let _ = writeln!(out, "    {} v{};", c_type(payload, program), tag);
                    }
                }
                out.push_str("  } value;\n");
                out.push_str("};\n");
            }
        }
    }
    out.push('\n');
}

fn enum_has_payload(e: &crate::sem::program::EnumInfo) -> bool {
    e.variants.iter().any(|v| v.payload.is_some())
}

fn emit_descriptors(program: &Program, table: &TypeTable, out: &mut String) {
    out.push_str("static const size_t oc_off_vec[] = { offsetof(oc_vec, data) };\n");
    out.push_str("static const size_t oc_off_slice[] = { offsetof(oc_slice, data) };\n");
    out.push_str("static const size_t oc_off_atomic[] = { offsetof(oc_atomic, value) };\n");
    out.push_str("static const size_t oc_off_lock[] = { offsetof(oc_lock, value) };\n");
    out.push_str("static const size_t oc_off_chan[] = { offsetof(oc_chan, data) };\n");
    for s in &program.structs {
        let mut offsets = Vec::new();
        for f in &s.fields {
            let base = format!("offsetof({}, {})", s.c_name, f.name);
            collect_offsets(&f.ty, &base, program, &mut offsets);
        }
        if !offsets.is_empty() {
            let _ = write!(out, "static const size_t oc_off_s{}[] = {{ ", s.id);
            for (i, o) in offsets.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(o);
            }
            out.push_str(" };\n");
        }
    }
    for e in &program.enums {
        if !enum_has_payload(e) {
            continue;
        }
        let mut offsets = Vec::new();
        for (tag, variant) in e.variants.iter().enumerate() {
            if let Some(payload) = &variant.payload {
                let base = format!("offsetof({}, value.v{})", e.c_name, tag);
                collect_offsets(payload, &base, program, &mut offsets);
            }
        }
        if !offsets.is_empty() {
            let _ = write!(out, "static const size_t oc_off_e{}[] = {{ ", e.id);
            for (i, o) in offsets.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(o);
            }
            out.push_str(" };\n");
        }
    }
    for (id, desc) in table.descs.iter().enumerate() {
        if let Desc::Array(elem, n) = desc {
            let mut offsets = Vec::new();
            for i in 0..*n {
                let base = format!("(sizeof({}) * {})", c_type(elem, program), i);
                collect_offsets(elem, &base, program, &mut offsets);
            }
            if !offsets.is_empty() {
                let _ = write!(out, "static const size_t oc_off_a{}[] = {{ ", id);
                for (i, o) in offsets.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(o);
                }
                out.push_str(" };\n");
            }
        }
    }
    out.push('\n');
    out.push_str("const oc_type oc_types[] = {\n");
    for (idx, desc) in table.descs.iter().enumerate() {
        let id = idx as u32;
        match desc {
            Desc::Dummy => {
                out.push_str("  { 0, 0, OC_NOSCAN, 0, NULL, 0 },\n");
            }
            Desc::Vector => {
                out.push_str("  { sizeof(oc_vec), 0, OC_OFFSETS, 1, oc_off_vec, 0 },\n");
            }
            Desc::Slice => {
                out.push_str("  { sizeof(oc_slice), 0, OC_OFFSETS, 1, oc_off_slice, 0 },\n");
            }
            Desc::Bytes => {
                out.push_str("  { 0, 1, OC_NOSCAN, 0, NULL, 0 },\n");
            }
            Desc::Atomic => {
                out.push_str("  { sizeof(oc_atomic), 0, OC_OFFSETS, 1, oc_off_atomic, 0 },\n");
            }
            Desc::Lock => {
                out.push_str("  { sizeof(oc_lock), 0, OC_OFFSETS, 1, oc_off_lock, 0 },\n");
            }
            Desc::Chan => {
                out.push_str("  { sizeof(oc_chan), 0, OC_OFFSETS, 1, oc_off_chan, 0 },\n");
            }
            Desc::Struct(sid) => {
                let s = program.struct_by_id(*sid);
                let kind = if s.fields.iter().any(|f| contains_refs(&f.ty, program)) {
                    "OC_OFFSETS"
                } else {
                    "OC_NOSCAN"
                };
                let mut nptrs = 0;
                let mut offs = String::new();
                if kind == "OC_OFFSETS" {
                    let mut offsets = Vec::new();
                    for f in &s.fields {
                        let base = format!("offsetof({}, {})", s.c_name, f.name);
                        collect_offsets(&f.ty, &base, program, &mut offsets);
                    }
                    nptrs = offsets.len();
                    offs = format!("oc_off_s{}", sid);
                }
                let offs_expr = if nptrs == 0 { "NULL".to_string() } else { offs };
                let _ = writeln!(
                    out,
                    "  {{ sizeof({}), 0, {}, {}, {}, 0 }},",
                    s.c_name, kind, nptrs, offs_expr
                );
            }
            Desc::Enum(eid) => {
                let e = program.enum_by_id(*eid);
                let mut nptrs = 0;
                let mut kind = "OC_NOSCAN";
                let mut offs = String::new();
                if enum_has_payload(e) {
                    let mut offsets = Vec::new();
                    for (tag, variant) in e.variants.iter().enumerate() {
                        if let Some(payload) = &variant.payload {
                            let base = format!("offsetof({}, value.v{})", e.c_name, tag);
                            collect_offsets(payload, &base, program, &mut offsets);
                        }
                    }
                    if !offsets.is_empty() {
                        nptrs = offsets.len();
                        kind = "OC_OFFSETS";
                        offs = format!("oc_off_e{}", eid);
                    }
                }
                let offs_expr = if nptrs == 0 { "NULL".to_string() } else { offs };
                let _ = writeln!(
                    out,
                    "  {{ sizeof({}), 0, {}, {}, {}, 0 }},",
                    e.c_name, kind, nptrs, offs_expr
                );
            }
            Desc::Elem(ty) => {
                let (kind, stride, elem_type) = elem_desc(ty, program, table);
                let _ = writeln!(
                    out,
                    "  {{ 0, {}, {}, 0, NULL, {} }},",
                    stride, kind, elem_type
                );
            }
            Desc::Array(elem, n) => {
                let nptrs = {
                    let mut offsets = Vec::new();
                    for i in 0..*n {
                        let base = format!("(sizeof({}) * {})", c_type(elem, program), i);
                        collect_offsets(elem, &base, program, &mut offsets);
                    }
                    offsets.len()
                };
                let offs = if nptrs == 0 {
                    "NULL".to_string()
                } else {
                    format!("oc_off_a{}", id)
                };
                let _ = writeln!(
                    out,
                    "  {{ sizeof({}) * {}, 0, OC_OFFSETS, {}, {}, 0 }},",
                    c_type(elem, program),
                    (*n).max(1),
                    nptrs,
                    offs
                );
            }
        }
    }
    out.push_str("};\n");
    let _ = writeln!(out, "const size_t oc_types_len = {};", table.descs.len());
    out.push('\n');
}

fn elem_desc(ty: &Ty, program: &Program, table: &TypeTable) -> (&'static str, String, u32) {
    match ty {
        Ty::Ref(_) | Ty::Vector(_) | Ty::Slice(_) | Ty::Chan(_) | Ty::Atomic(_) | Ty::Lock(_) => {
            ("OC_PTRARRAY", "sizeof(void*)".into(), 0)
        }
        Ty::Future(_) => ("OC_PTRARRAY", "sizeof(void*)".into(), 0),
        Ty::Str => ("OC_PTRARRAY", "sizeof(const char*)".into(), 0),
        Ty::Struct(id) => {
            let s = program.struct_by_id(*id);
            if s.fields.iter().any(|f| contains_refs(&f.ty, program)) {
                (
                    "OC_OBJARRAY",
                    format!("sizeof({})", s.c_name),
                    table.struct_id(*id),
                )
            } else {
                ("OC_NOSCAN", format!("sizeof({})", s.c_name), 0)
            }
        }
        Ty::Enum(id) => {
            let e = program.enum_by_id(*id);
            let has_refs = e.variants.iter().any(|v| {
                v.payload
                    .as_ref()
                    .map(|p| contains_refs(p, program))
                    .unwrap_or(false)
            });
            if has_refs {
                (
                    "OC_OBJARRAY",
                    format!("sizeof({})", e.c_name),
                    table.enum_id(*id),
                )
            } else {
                ("OC_NOSCAN", format!("sizeof({})", e.c_name), 0)
            }
        }
        Ty::Array(inner, n) => (
            "OC_NOSCAN",
            format!("sizeof({}) * {}", c_type(inner, program), (*n).max(1)),
            0,
        ),
        _ => ("OC_NOSCAN", format!("sizeof({})", c_type(ty, program)), 0),
    }
}

fn collect_offsets(ty: &Ty, base: &str, program: &Program, out: &mut Vec<String>) {
    match ty {
        Ty::Ref(_)
        | Ty::Vector(_)
        | Ty::Slice(_)
        | Ty::Future(_)
        | Ty::Str
        | Ty::Chan(_)
        | Ty::Atomic(_)
        | Ty::Lock(_) => {
            out.push(base.to_string());
        }
        Ty::Struct(id) => {
            let s = program.struct_by_id(*id);
            for f in &s.fields {
                let expr = format!("(offsetof({}, {}) + {})", s.c_name, f.name, base);
                collect_offsets(&f.ty, &expr, program, out);
            }
        }
        Ty::Enum(id) => {
            let e = program.enum_by_id(*id);
            for (tag, variant) in e.variants.iter().enumerate() {
                if let Some(payload) = &variant.payload {
                    let expr = format!("(offsetof({}, value.v{}) + {})", e.c_name, tag, base);
                    collect_offsets(payload, &expr, program, out);
                }
            }
        }
        Ty::Array(inner, n) => {
            for i in 0..*n {
                let expr = format!("(({}) + sizeof({}) * {})", base, c_type(inner, program), i);
                collect_offsets(inner, &expr, program, out);
            }
        }
        _ => {}
    }
}

fn contains_refs(ty: &Ty, program: &Program) -> bool {
    match ty {
        Ty::Ref(_)
        | Ty::Vector(_)
        | Ty::Future(_)
        | Ty::Slice(_)
        | Ty::Str
        | Ty::Chan(_)
        | Ty::Atomic(_)
        | Ty::Lock(_) => true,
        Ty::Struct(id) => program
            .struct_by_id(*id)
            .fields
            .iter()
            .any(|f| contains_refs(&f.ty, program)),
        Ty::Enum(id) => program.enum_by_id(*id).variants.iter().any(|v| {
            v.payload
                .as_ref()
                .map(|p| contains_refs(p, program))
                .unwrap_or(false)
        }),
        Ty::Array(inner, _) => contains_refs(inner, program),
        Ty::Tuple(items) => items.iter().any(|t| contains_refs(t, program)),
        _ => false,
    }
}

fn emit_extern_prototypes(program: &Program, out: &mut String) {
    for ext in &program.externs {
        let params = ext
            .params
            .iter()
            .enumerate()
            .map(|(i, ty)| format!("{} a{}", c_type(ty, program), i))
            .collect::<Vec<_>>()
            .join(", ");
        let params = if params.is_empty() {
            if ext.variadic {
                "...".to_string()
            } else {
                "void".to_string()
            }
        } else if ext.variadic {
            format!("{}, ...", params)
        } else {
            params
        };
        let decl = if ext.abi.eq_ignore_ascii_case("stdcall") {
            format!("OC_ABI_STDCALL {}", ext.symbol)
        } else {
            ext.symbol.clone()
        };
        let _ = writeln!(
            out,
            "extern {} {}({});",
            c_type(&ext.ret, program),
            decl,
            params
        );
    }
    if !program.externs.is_empty() {
        out.push('\n');
    }
}

fn emit_prototypes(program: &Program, ir: &IrModule, out: &mut String) {
    for func in &ir.funcs {
        let params = func
            .params
            .iter()
            .map(|p| format!("{} a{}", c_type(&func.value_ty(*p), program), p))
            .collect::<Vec<_>>()
            .join(", ");
        let params = if params.is_empty() {
            "void".to_string()
        } else {
            params
        };
        let _ = writeln!(
            out,
            "{} {}({});",
            c_type(&func.ret, program),
            func.c_name,
            params
        );
    }
    out.push('\n');
}

fn emit_function(
    program: &Program,
    table: &TypeTable,
    func: &Function,
    func_id: usize,
    profile: bool,
    sources: &SourceMap,
    out: &mut String,
) {
    let params = func
        .params
        .iter()
        .map(|p| format!("{} a{}", c_type(&func.value_ty(*p), program), p))
        .collect::<Vec<_>>()
        .join(", ");
    let params = if params.is_empty() {
        "void".to_string()
    } else {
        params
    };
    let _ = writeln!(
        out,
        "{} {}({}) {{",
        c_type(&func.ret, program),
        func.c_name,
        params
    );

    let param_set: std::collections::HashSet<ValueId> = func.params.iter().copied().collect();
    for value in 0..func.next_value {
        let ty = func.value_ty(value);
        if ty == Ty::Void {
            let _ = writeln!(out, "  int v{};", value);
        } else {
            let volatile = if contains_refs(&ty, program) && !matches!(ty, Ty::Array(_, _)) {
                " volatile"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "  {}{} v{};",
                declare_type(&ty, program),
                volatile,
                value
            );
        }
    }

    let mut array_allocas: std::collections::HashSet<ValueId> = std::collections::HashSet::new();
    for block in &func.blocks {
        for inst in &block.insts {
            if let Inst::Alloca { dst, ty } = inst {
                match ty {
                    Ty::Array(inner, n) => {
                        array_allocas.insert(*dst);
                        let _ = writeln!(
                            out,
                            "  {} slot{}[{}];",
                            c_type(inner, program),
                            dst,
                            (*n).max(1)
                        );
                        let _ = writeln!(out, "  v{} = slot{};", dst, dst);
                        if contains_refs(inner, program) {
                            let _ = writeln!(
                                out,
                                "  memset((void*)slot{}, 0, sizeof(slot{}));",
                                dst, dst
                            );
                        }
                    }
                    _ => {
                        let _ = writeln!(out, "  {} slot{};", c_type(ty, program), dst);
                    }
                }
            }
        }
    }

    for value in &func.params {
        let _ = writeln!(out, "  v{} = a{};", value, value);
    }

    let mut roots: Vec<(ValueId, String)> = Vec::new();
    for value in 0..func.next_value {
        let ty = func.value_ty(value);
        if matches!(ty, Ty::Array(_, _)) && !array_allocas.contains(&value) {
            continue;
        }
        if let Some(tid) = root_type_id(&ty, program, table) {
            roots.push((value, tid));
        }
    }
    let _ = writeln!(out, "  oc_root_entry __oc_roots[{}];", roots.len().max(1));
    out.push_str("  oc_root_frame __oc_rf;\n");
    for (i, (value, tid)) in roots.iter().enumerate() {
        let ty = func.value_ty(*value);
        let is_array = matches!(ty, Ty::Array(_, _));
        if !param_set.contains(value) && !is_array {
            if matches!(ty, Ty::Struct(_) | Ty::Enum(_)) {
                let _ = writeln!(out, "  memset((void*)&v{}, 0, sizeof(v{}));", value, value);
            } else {
                let _ = writeln!(out, "  v{} = 0;", value);
            }
        }
        if is_array {
            let _ = writeln!(out, "  __oc_roots[{}].addr = (void*)v{};", i, value);
        } else {
            let _ = writeln!(out, "  __oc_roots[{}].addr = (void*)&v{};", i, value);
        }
        let _ = writeln!(out, "  __oc_roots[{}].type_id = {};", i, tid);
    }
    let _ = writeln!(
        out,
        "  oc_root_push(&__oc_rf, __oc_roots, {});",
        roots.len()
    );
    if profile {
        let _ = writeln!(
            out,
            "  uint64_t __oc_prof_t0 = oc_prof_begin(); (void)__oc_prof_t0;"
        );
    }

    for (idx, block) in func.blocks.iter().enumerate() {
        if idx != 0 {
            let _ = writeln!(out, "b{}:;", idx);
        }
        for inst in &block.insts {
            emit_inst(program, table, func, inst, sources, out);
        }
        emit_term(program, func, func_id, profile, &block.term, out);
    }

    out.push_str("}\n");
}

fn declare_type(ty: &Ty, program: &Program) -> String {
    match ty {
        Ty::Array(inner, _) => format!("{}*", c_type(inner, program)),
        _ => c_type(ty, program),
    }
}

fn root_type_id(ty: &Ty, program: &Program, table: &TypeTable) -> Option<String> {
    match ty {
        Ty::Ref(_)
        | Ty::Vector(_)
        | Ty::Slice(_)
        | Ty::Str
        | Ty::Chan(_)
        | Ty::Atomic(_)
        | Ty::Lock(_) => Some("OC_ROOT_REF".to_string()),
        Ty::Struct(id) => {
            if program
                .struct_by_id(*id)
                .fields
                .iter()
                .any(|f| contains_refs(&f.ty, program))
            {
                Some(table.struct_id(*id).to_string())
            } else {
                None
            }
        }
        Ty::Enum(id) => {
            let e = program.enum_by_id(*id);
            if e.variants.iter().any(|v| {
                v.payload
                    .as_ref()
                    .map(|p| contains_refs(p, program))
                    .unwrap_or(false)
            }) {
                Some(table.enum_id(*id).to_string())
            } else {
                None
            }
        }
        Ty::Array(inner, n) => {
            if contains_refs(inner, program) {
                Some(table.array_id(inner, *n).to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn emit_inst(
    program: &Program,
    table: &TypeTable,
    func: &Function,
    inst: &Inst,
    sources: &SourceMap,
    out: &mut String,
) {
    match inst {
        Inst::Const { dst, ty, value } => {
            let _ = writeln!(out, "  v{} = {};", dst, const_c(value, ty, program));
        }
        Inst::Bin {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => {
            let op = bin_op(*op);
            let _ = writeln!(
                out,
                "  v{} = ({})(v{} {} v{});",
                dst,
                c_type(ty, program),
                lhs,
                op,
                rhs
            );
        }
        Inst::Cmp {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => {
            let op = bin_op(*op);
            let _ = writeln!(out, "  v{} = (v{} {} v{});", dst, lhs, op, rhs);
            let _ = ty;
        }
        Inst::Un { dst, op, ty, value } => {
            let op = match op {
                crate::ast::UnOp::Neg => "-",
                crate::ast::UnOp::Not => "!",
                crate::ast::UnOp::BitNot => "~",
            };
            let _ = writeln!(
                out,
                "  v{} = ({})({}v{});",
                dst,
                c_type(ty, program),
                op,
                value
            );
        }
        Inst::Cast {
            dst,
            value,
            from,
            to,
        } => {
            let _ = from;
            let _ = writeln!(out, "  v{} = ({})v{};", dst, c_type(to, program), value);
        }
        Inst::Call {
            dst,
            target,
            args,
            ret,
        } => {
            let name = match target {
                FnRef::Local(id) => program.fn_by_id(*id).c_name.clone(),
                FnRef::Runtime(name) => name.clone(),
                FnRef::Builtin(_) => "oc_unimplemented".into(),
            };
            let args = args
                .iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ");
            let call = format!("{}({})", name, args);
            match dst {
                Some(d) => {
                    let _ = writeln!(out, "  v{} = {};", d, call);
                }
                None => {
                    let _ = writeln!(out, "  (void){};", call);
                }
            }
            let _ = ret;
        }
        Inst::CallIndirect {
            dst,
            callee,
            args,
            params,
            ret,
        } => {
            let param_tys = if params.is_empty() {
                "void".to_string()
            } else {
                params
                    .iter()
                    .map(|p| c_type(p, program))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let args = args
                .iter()
                .map(|a| format!("v{}", a))
                .collect::<Vec<_>>()
                .join(", ");
            let call = format!(
                "(({} (*)({}))v{})({})",
                c_type(ret, program),
                param_tys,
                callee,
                args
            );
            match dst {
                Some(d) => {
                    let _ = writeln!(out, "  v{} = {};", d, call);
                }
                None => {
                    let _ = writeln!(out, "  (void){};", call);
                }
            }
        }
        Inst::FnAddr { dst, func } => {
            let name = program.fn_by_id(*func).c_name.clone();
            let _ = writeln!(out, "  v{} = (oc_fnptr){};", dst, name);
        }
        Inst::Alloca { dst, ty } => {
            if matches!(ty, Ty::Array(_, _)) {
                let _ = writeln!(out, "  v{} = slot{};", dst, dst);
            } else {
                let _ = writeln!(out, "  v{} = &slot{};", dst, dst);
            }
        }
        Inst::Load { dst, ptr, ty } => {
            let _ = writeln!(out, "  v{} = *({}*)v{};", dst, c_type(ty, program), ptr);
        }
        Inst::Store { ptr, value, ty } => {
            let _ = writeln!(out, "  *({}*)v{} = v{};", c_type(ty, program), ptr, value);
        }
        Inst::FieldPtr {
            dst,
            base,
            struct_id,
            field,
            ty,
        } => {
            let s = program.struct_by_id(*struct_id);
            let f = &s.fields[*field];
            let _ = writeln!(out, "  v{} = &(({}*)v{})->{};", dst, s.c_name, base, f.name);
            let _ = ty;
        }
        Inst::FieldGet {
            dst,
            base,
            struct_id,
            field,
            ty,
        } => {
            let s = program.struct_by_id(*struct_id);
            let f = &s.fields[*field];
            let _ = writeln!(out, "  v{} = v{}.{};", dst, base, f.name);
            let _ = ty;
        }
        Inst::ElemPtr {
            dst,
            base,
            index,
            elem_ty,
        } => {
            let et = c_type(elem_ty, program);
            let _ = writeln!(out, "  v{} = &(({}*)v{})[v{}];", dst, et, base, index);
        }
        Inst::StructNew {
            dst,
            struct_id,
            args,
        } => {
            let s = program.struct_by_id(*struct_id);
            for (arg, field) in args.iter().zip(s.fields.iter()) {
                let _ = writeln!(out, "  v{}.{} = v{};", dst, field.name, arg);
            }
        }
        Inst::NewStruct {
            dst,
            struct_id,
            args,
        } => {
            let s = program.struct_by_id(*struct_id);
            let _ = writeln!(
                out,
                "  v{} = ({}*)oc_alloc({});",
                dst,
                s.c_name,
                table.struct_id(*struct_id)
            );
            for (arg, field) in args.iter().zip(s.fields.iter()) {
                let _ = writeln!(out, "  v{}->{} = v{};", dst, field.name, arg);
            }
        }
        Inst::NewEnum {
            dst,
            enum_id,
            value,
        } => {
            let e = program.enum_by_id(*enum_id);
            let _ = writeln!(
                out,
                "  v{} = ({}*)oc_alloc({});",
                dst,
                e.c_name,
                table.enum_id(*enum_id)
            );
            let _ = writeln!(out, "  *v{} = v{};", dst, value);
        }
        Inst::SliceNew { dst, vec, elem } => {
            let _ = writeln!(
                out,
                "  v{} = oc_slice_new(v{}, sizeof({}));",
                dst,
                vec,
                c_type(elem, program)
            );
        }
        Inst::SliceLen { dst, slice } => {
            let _ = writeln!(out, "  v{} = oc_slice_len(v{});", dst, slice);
        }
        Inst::SlicePtr {
            dst,
            slice,
            index,
            elem,
        } => {
            let _ = writeln!(
                out,
                "  v{} = oc_slice_ptr(v{}, v{}, sizeof({}));",
                dst,
                slice,
                index,
                c_type(elem, program)
            );
        }
        Inst::AtomicNew { dst, elem, value } => {
            let _ = writeln!(
                out,
                "  v{} = oc_atomic_new({}, sizeof({}), (const void *)&v{});",
                dst,
                table.elem_id(elem),
                c_type(elem, program),
                value
            );
        }
        Inst::AtomicLoad { dst, cell, elem } => {
            let _ = writeln!(
                out,
                "  oc_atomic_cell_load(v{}, (void *)&v{}, sizeof({}));",
                cell,
                dst,
                c_type(elem, program)
            );
        }
        Inst::AtomicStore { cell, value, elem } => {
            let _ = writeln!(
                out,
                "  oc_atomic_cell_store(v{}, (const void *)&v{}, sizeof({}));",
                cell,
                value,
                c_type(elem, program)
            );
        }
        Inst::LockNew { dst, elem, value } => {
            let _ = writeln!(
                out,
                "  v{} = oc_lock_new({}, sizeof({}), (const void *)&v{});",
                dst,
                table.elem_id(elem),
                c_type(elem, program),
                value
            );
        }
        Inst::LockGet { dst, lock, elem } => {
            let _ = writeln!(
                out,
                "  oc_lock_get(v{}, (void *)&v{}, sizeof({}));",
                lock,
                dst,
                c_type(elem, program)
            );
        }
        Inst::LockSet { lock, value, elem } => {
            let _ = writeln!(
                out,
                "  oc_lock_set(v{}, (const void *)&v{}, sizeof({}));",
                lock,
                value,
                c_type(elem, program)
            );
        }
        Inst::LockEnter { lock } => {
            let _ = writeln!(out, "  oc_lock_enter(v{});", lock);
        }
        Inst::LockRead { dst, lock, elem } => {
            let _ = writeln!(
                out,
                "  oc_lock_read(v{}, (void *)&v{}, sizeof({}));",
                lock,
                dst,
                c_type(elem, program)
            );
        }
        Inst::LockWrite { lock, value, elem } => {
            let _ = writeln!(
                out,
                "  oc_lock_write(v{}, (const void *)&v{}, sizeof({}));",
                lock,
                value,
                c_type(elem, program)
            );
        }
        Inst::LockLeave { lock } => {
            let _ = writeln!(out, "  oc_lock_leave(v{});", lock);
        }
        Inst::ChanNew { dst, elem, cap } => {
            let _ = writeln!(
                out,
                "  v{} = oc_chan_new(v{}, sizeof({}), {});",
                dst,
                cap,
                c_type(elem, program),
                table.elem_id(elem)
            );
        }
        Inst::ChanSend { chan, value, elem } => {
            let _ = writeln!(
                out,
                "  oc_chan_send(v{}, (const void *)&v{}, sizeof({}));",
                chan,
                value,
                c_type(elem, program)
            );
        }
        Inst::ChanRecv {
            dst,
            chan,
            elem,
            option_id,
            some_variant,
            none_variant,
        } => {
            let _ = option_id;
            let _ = writeln!(out, "  memset((void*)&v{}, 0, sizeof(v{}));", dst, dst);
            let _ = writeln!(
                out,
                "  if (oc_chan_recv(v{}, (void *)&v{}.value.v{}, sizeof({}))) v{}.tag = {}; else v{}.tag = {};",
                chan,
                dst,
                some_variant,
                c_type(elem, program),
                dst,
                some_variant,
                dst,
                none_variant
            );
        }
        Inst::BufAlloc {
            dst,
            elem,
            count,
            zero,
        } => {
            let _ = writeln!(
                out,
                "  v{} = ({})oc_mem_alloc({}, v{}, sizeof({}), {});",
                dst,
                c_type(&Ty::Ref(Box::new(elem.clone())), program),
                table.elem_id(elem),
                count,
                c_type(elem, program),
                if *zero { 1 } else { 0 }
            );
        }
        Inst::BufPtr {
            dst,
            buf,
            index,
            elem,
        } => {
            let _ = writeln!(
                out,
                "  v{} = oc_buf_ptr(v{}, v{}, sizeof({}));",
                dst,
                buf,
                index,
                c_type(elem, program)
            );
        }
        Inst::BufLen { dst, buf } => {
            let _ = writeln!(out, "  v{} = oc_buf_len(v{});", dst, buf);
        }
        Inst::IoArgv { dst } => {
            let _ = writeln!(out, "  v{} = oc_io_argv({});", dst, table.elem_id(&Ty::Str));
        }
        Inst::IoStdin { dst } => {
            let _ = writeln!(out, "  v{} = oc_io_stdin();", dst);
        }
        Inst::IoFile { dst, path } => {
            let _ = writeln!(out, "  v{} = oc_io_file(v{});", dst, path);
        }
        Inst::ChanClose { chan } => {
            let _ = writeln!(out, "  oc_chan_close(v{});", chan);
        }
        Inst::ChanLen { dst, chan } => {
            let _ = writeln!(out, "  v{} = oc_chan_len(v{});", dst, chan);
        }
        Inst::EnumNew {
            dst,
            enum_id,
            variant,
            payload,
        } => {
            let info = program.enum_by_id(*enum_id);
            if enum_has_payload(info) {
                let _ = writeln!(out, "  memset((void*)&v{}, 0, sizeof(v{}));", dst, dst);
                let _ = writeln!(out, "  v{}.tag = {};", dst, variant);
                if let Some(payload) = payload {
                    let _ = writeln!(out, "  v{}.value.v{} = v{};", dst, variant, payload);
                }
            } else {
                let _ = writeln!(out, "  v{} = {};", dst, variant);
            }
        }
        Inst::EnumTag {
            dst,
            value,
            enum_id,
        } => {
            let info = program.enum_by_id(*enum_id);
            if enum_has_payload(info) {
                let _ = writeln!(out, "  v{} = v{}.tag;", dst, value);
            } else {
                let _ = writeln!(out, "  v{} = v{};", dst, value);
            }
        }
        Inst::EnumPayload {
            dst,
            value,
            enum_id,
            variant,
            ty,
        } => {
            let _ = program.enum_by_id(*enum_id);
            let _ = ty;
            let _ = writeln!(out, "  v{} = v{}.value.v{};", dst, value, variant);
        }
        Inst::VectorNew { dst, elem, cap } => {
            let _ = writeln!(
                out,
                "  v{} = oc_vec_new(sizeof({}), {}, v{});",
                dst,
                c_type(elem, program),
                table.elem_id(elem),
                cap
            );
        }
        Inst::VectorPush { vec, value, elem } => {
            let _ = writeln!(
                out,
                "  oc_vec_push(v{}, (const void *)&v{}, sizeof({}));",
                vec,
                value,
                c_type(elem, program)
            );
        }
        Inst::VectorPop { dst, vec, elem } => {
            let _ = writeln!(
                out,
                "  oc_vec_pop(v{}, &v{}, sizeof({}));",
                vec,
                dst,
                c_type(elem, program)
            );
        }
        Inst::VectorLen { dst, vec } => {
            let _ = writeln!(out, "  v{} = oc_vec_len(v{});", dst, vec);
        }
        Inst::VectorGet {
            dst,
            vec,
            index,
            elem,
        } => {
            let _ = writeln!(
                out,
                "  v{} = *(({}*)oc_vec_get(v{}, v{}));",
                dst,
                c_type(elem, program),
                vec,
                index
            );
        }
        Inst::VectorSet {
            vec,
            index,
            value,
            elem,
        } => {
            let _ = writeln!(
                out,
                "  oc_vec_set(v{}, v{}, (const void *)&v{}, sizeof({}));",
                vec,
                index,
                value,
                c_type(elem, program)
            );
        }
        Inst::VectorClear { vec } => {
            let _ = writeln!(out, "  oc_vec_clear(v{});", vec);
        }
        Inst::Assert { cond, span } => {
            let (path, line, col) = match sources.files.get(span.file as usize) {
                Some(file) => {
                    let (line, col) = file.line_col(span.start);
                    (file.path.display().to_string(), line, col)
                }
                None => (String::new(), 1, 1),
            };
            let _ = writeln!(
                out,
                "  oc_assert(v{}, {}, {}, {});",
                cond,
                escape_string(&path),
                line,
                col
            );
        }
        Inst::Safepoint => {
            out.push_str("  oc_safepoint();\n");
        }
        Inst::Spawn {
            dst,
            body,
            ctx,
            ret,
        } => {
            let size = if *ret == Ty::Void {
                "0".to_string()
            } else {
                format!("sizeof({})", c_type(ret, program))
            };
            let root = root_type_id(ret, program, table).unwrap_or_else(|| "0".to_string());
            let _ = writeln!(
                out,
                "  v{} = oc_spawn({}, v{}, {}, {});",
                dst, body, ctx, size, root
            );
        }
        Inst::FutureSet { future, value, ty } => {
            let size = if *ty == Ty::Void {
                "0".to_string()
            } else {
                format!("sizeof({})", c_type(ty, program))
            };
            let _ = writeln!(
                out,
                "  oc_future_set(v{}, (const void *)&v{}, {});",
                future, value, size
            );
        }
        Inst::FutureJoin { dst, future, ty } => {
            if let Some(d) = dst {
                let _ = writeln!(
                    out,
                    "  oc_future_join(v{}, (void *)&v{}, sizeof({}));",
                    future,
                    d,
                    c_type(ty, program)
                );
            } else {
                let _ = writeln!(out, "  oc_future_join(v{}, NULL, 0);", future);
            }
        }
        Inst::FutureReady { dst, value, ty } => {
            let size = if *ty == Ty::Void {
                "0".to_string()
            } else {
                format!("sizeof({})", c_type(ty, program))
            };
            let root = root_type_id(ty, program, table).unwrap_or_else(|| "0".to_string());
            let _ = writeln!(
                out,
                "  v{} = oc_future_ready((const void *)&v{}, {}, {});",
                dst, value, size, root
            );
        }
        Inst::ParReduce {
            lo,
            hi,
            ctx,
            acc,
            body,
            elem,
            op,
        } => {
            let op_code = match op {
                BinOp::Add => 0,
                BinOp::Sub => 1,
                BinOp::Mul => 2,
                BinOp::Div => 3,
                _ => 0,
            };
            let type_code = reduce_type_code(elem);
            let _ = writeln!(
                out,
                "  oc_parallel_reduce(v{}, v{}, OC_AUTO, {}, v{}, v{}, sizeof({}), {}, {});",
                lo,
                hi,
                body,
                ctx,
                acc,
                c_type(elem, program),
                op_code,
                type_code
            );
        }
        Inst::ParFor { lo, hi, ctx, body } => {
            let _ = writeln!(
                out,
                "  oc_parallel_for(v{}, v{}, OC_AUTO, {}, v{});",
                lo, hi, body, ctx
            );
        }
    }
    let _ = func;
}

fn emit_term(
    program: &Program,
    func: &Function,
    func_id: usize,
    profile: bool,
    term: &Terminator,
    out: &mut String,
) {
    match term {
        Terminator::Br { target, args } => {
            emit_edge(program, func, *target, args, out);
            let _ = writeln!(out, "  goto b{};", target);
        }
        Terminator::CondBr {
            cond,
            then_target,
            then_args,
            else_target,
            else_args,
        } => {
            let _ = writeln!(out, "  if (v{}) {{", cond);
            emit_edge(program, func, *then_target, then_args, out);
            let _ = writeln!(out, "    goto b{};", then_target);
            out.push_str("  } else {\n");
            emit_edge(program, func, *else_target, else_args, out);
            let _ = writeln!(out, "    goto b{};", else_target);
            out.push_str("  }\n");
        }
        Terminator::Ret(Some(v)) => {
            if profile {
                let _ = writeln!(out, "  oc_prof_end({}, __oc_prof_t0);", func_id);
            }
            out.push_str("  oc_root_pop(&__oc_rf);\n");
            let _ = writeln!(out, "  return v{};", v);
        }
        Terminator::Ret(None) => {
            if profile {
                let _ = writeln!(out, "  oc_prof_end({}, __oc_prof_t0);", func_id);
            }
            out.push_str("  oc_root_pop(&__oc_rf);\n");
            let _ = writeln!(out, "  return;");
        }
        Terminator::Unreachable => {
            out.push_str("  __builtin_unreachable();\n");
        }
    }
}

fn emit_edge(
    program: &Program,
    func: &Function,
    target: BlockId,
    args: &[ValueId],
    out: &mut String,
) {
    let block = &func.blocks[target as usize];
    if block.params.is_empty() {
        return;
    }
    out.push_str("    {\n");
    for (i, ((_param, ty), arg)) in block.params.iter().zip(args.iter()).enumerate() {
        let _ = writeln!(
            out,
            "      {} t{} = v{};",
            declare_type(ty, program),
            i,
            arg
        );
    }
    for (i, (param, _)) in block.params.iter().enumerate() {
        let _ = writeln!(out, "      v{} = t{};", param, i);
    }
    out.push_str("    }\n");
}

fn emit_main(program: &Program, profile: bool, prof_count: usize, out: &mut String) {
    let main = program.funcs.iter().find(|f| f.name == "main");
    out.push_str("int main(int argc, char** argv) {\n");
    out.push_str("  oc_set_args(argc, argv);\n");
    out.push_str("  oc_rt_init();\n");
    if profile {
        let _ = writeln!(out, "  oc_prof_set_names(oc_prof_names, {});", prof_count);
    }
    if let Some(main) = main {
        if main.ret == Ty::Void {
            let _ = writeln!(out, "  {}();", main.c_name);
            if profile {
                out.push_str("  oc_prof_report();\n");
            }
            out.push_str("  oc_rt_shutdown();\n");
            out.push_str("  return 0;\n");
        } else {
            let _ = writeln!(
                out,
                "  {} __oc_main_ret = {}();",
                c_type(&main.ret, program),
                main.c_name
            );
            if profile {
                out.push_str("  oc_prof_report();\n");
            }
            out.push_str("  oc_rt_shutdown();\n");
            out.push_str("  return (int)__oc_main_ret;\n");
        }
    } else {
        if profile {
            out.push_str("  oc_prof_report();\n");
        }
        out.push_str("  oc_rt_shutdown();\n  return 0;\n");
    }
    out.push_str("}\n");
    let _ = program;
}

fn c_type(ty: &Ty, program: &Program) -> String {
    match ty {
        Ty::Void => "void".into(),
        Ty::Bool => "bool".into(),
        Ty::Str => "const char*".into(),
        Ty::Rune => "uint32_t".into(),
        Ty::Int(k) => k.c_name().into(),
        Ty::Float(k) => k.c_name().into(),
        Ty::Ref(inner) => match &**inner {
            Ty::Array(t, _) => format!("{}*", c_type(t, program)),
            _ => format!("{}*", c_type(inner, program)),
        },
        Ty::Ptr(inner) => match &**inner {
            Ty::Void => "void*".into(),
            other => format!("{}*", c_type(other, program)),
        },
        Ty::Vector(_) => "oc_vec*".into(),
        Ty::Future(_) => "oc_future*".into(),
        Ty::Slice(_) => "oc_slice*".into(),
        Ty::Chan(_) => "oc_chan*".into(),
        Ty::Atomic(_) => "oc_atomic*".into(),
        Ty::Lock(_) => "oc_lock*".into(),
        Ty::Fn(_, _) => "oc_fnptr".into(),
        Ty::Struct(id) => program.struct_by_id(*id).c_name.clone(),
        Ty::Enum(id) => program.enum_by_id(*id).c_name.clone(),
        Ty::Array(t, _) => format!("{}*", c_type(t, program)),
        Ty::Tuple(_) => "void".into(),
        Ty::Param(_) | Ty::Infer(_) | Ty::Value(_) => "int32_t".into(),
        Ty::Never => "void".into(),
    }
}

fn const_c(value: &ConstValue, ty: &Ty, program: &Program) -> String {
    match value {
        ConstValue::Int(v) => {
            if let Ty::Enum(id) = ty {
                if enum_has_payload(program.enum_by_id(*id)) {
                    format!("({}){{ .tag = {} }}", c_type(ty, program), v)
                } else {
                    format!("({}){}", c_type(ty, program), v)
                }
            } else {
                let suffix = match ty {
                    Ty::Int(IntKind::U32) | Ty::Int(IntKind::U16) | Ty::Int(IntKind::U8) => "u",
                    Ty::Int(IntKind::U64) => "ull",
                    Ty::Int(IntKind::I64) => "ll",
                    _ => "",
                };
                if matches!(ty, Ty::Int(IntKind::I64)) && *v == i64::MIN as i128 {
                    return format!("({})(-9223372036854775807ll - 1)", c_type(ty, program));
                }
                format!("({}){}{}", c_type(ty, program), v, suffix)
            }
        }
        ConstValue::Float(v) => {
            if v.is_nan() {
                return format!("({})NAN", c_type(ty, program));
            }
            if v.is_infinite() {
                let literal = if *v < 0.0 { "-INFINITY" } else { "INFINITY" };
                return format!("({}){}", c_type(ty, program), literal);
            }
            let mut s = format!("{}", v);
            if !s.contains('.') && !s.contains('e') {
                s.push_str(".0");
            }
            format!("({}){}", c_type(ty, program), s)
        }
        ConstValue::Bool(v) => {
            if *v {
                "true".into()
            } else {
                "false".into()
            }
        }
        ConstValue::Str(v) => escape_string(v),
        ConstValue::Rune(v) => format!("({}){}", c_type(ty, program), v),
        ConstValue::Unit => match ty {
            Ty::Ref(_)
            | Ty::Vector(_)
            | Ty::Slice(_)
            | Ty::Array(_, _)
            | Ty::Fn(_, _)
            | Ty::Ptr(_)
            | Ty::Chan(_)
            | Ty::Atomic(_)
            | Ty::Lock(_) => "NULL".into(),
            Ty::Str => "\"\"".into(),
            Ty::Struct(_) => format!("({}){{0}}", c_type(ty, program)),
            Ty::Enum(_) => format!("({}){{0}}", c_type(ty, program)),
            Ty::Bool => "false".into(),
            Ty::Int(_) => "0".into(),
            Ty::Rune => "0".into(),
            Ty::Float(_) => "0.0".into(),
            _ => "0".into(),
        },
        ConstValue::List(_) => match ty {
            Ty::Array(_, _) => "NULL".into(),
            _ => "0".into(),
        },
    }
}

fn escape_string(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 32 => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn reduce_type_code(ty: &Ty) -> i32 {
    match ty {
        Ty::Int(IntKind::I32) => 0,
        Ty::Int(IntKind::I64) => 1,
        Ty::Int(IntKind::U32) => 2,
        Ty::Int(IntKind::U64) => 3,
        Ty::Int(IntKind::Isize) => 4,
        Ty::Float(FloatKind::F32) => 5,
        Ty::Float(FloatKind::F64) => 6,
        Ty::Int(IntKind::Usize) => 7,
        Ty::Int(IntKind::I8) => 8,
        Ty::Int(IntKind::I16) => 9,
        Ty::Int(IntKind::U8) => 10,
        Ty::Int(IntKind::U16) => 11,
        _ => 0,
    }
}

fn bin_op(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Is => "==",
    }
}
