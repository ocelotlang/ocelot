use std::fmt::Write;

use crate::ast::*;

const RESET: &str = "\x1b[0m";
const TREE: &str = "\x1b[90m";
const KEYWORD: &str = "\x1b[1;34m";
const NAME: &str = "\x1b[1;36m";
const TYPE: &str = "\x1b[36m";
const LITERAL: &str = "\x1b[32m";
const FIELD: &str = "\x1b[94m";
const OPERATOR: &str = "\x1b[1;37m";

#[derive(Clone, Copy)]
struct Fmt {
    color: bool,
}

impl Fmt {
    fn paint(self, style: &str, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("{}{}{}", style, text, RESET)
        } else {
            text.to_string()
        }
    }

    fn keyword(self, text: &str) -> String {
        self.paint(KEYWORD, text)
    }

    fn name(self, text: &str) -> String {
        self.paint(NAME, text)
    }

    fn ty(self, text: &str) -> String {
        self.paint(TYPE, text)
    }

    fn literal(self, text: &str) -> String {
        self.paint(LITERAL, text)
    }

    fn field(self, text: &str) -> String {
        self.paint(FIELD, text)
    }

    fn operator(self, text: &str) -> String {
        self.paint(OPERATOR, text)
    }

    fn tree(self, text: &str) -> String {
        self.paint(TREE, text)
    }
}

struct Node {
    text: String,
    children: Vec<Node>,
}

impl Node {
    fn leaf(text: String) -> Self {
        Self {
            text,
            children: Vec::new(),
        }
    }

    fn branch(text: String, children: Vec<Node>) -> Self {
        Self { text, children }
    }
}

pub fn dump(module: &Module, path: &str, color: bool) -> String {
    let f = Fmt { color };
    let mut root = Node::branch(
        format!("{} {}", f.keyword("module"), f.name(path)),
        Vec::new(),
    );
    for item in &module.items {
        root.children.push(item_node(item, f));
    }
    for stmt in &module.stmts {
        root.children.push(stmt_node(stmt, f));
    }

    let mut out = String::new();
    render(&root, "", true, true, f, &mut out);
    out
}

fn render(node: &Node, prefix: &str, last: bool, root: bool, f: Fmt, out: &mut String) {
    if root {
        let _ = writeln!(out, "{}", node.text);
    } else {
        let connector = if last { "└── " } else { "├── " };
        let _ = writeln!(out, "{}{}{}", f.tree(prefix), f.tree(connector), node.text);
    }
    let child_prefix = if root {
        String::new()
    } else {
        format!("{}{}", prefix, if last { "    " } else { "│   " })
    };
    let count = node.children.len();
    for (index, child) in node.children.iter().enumerate() {
        render(child, &child_prefix, index + 1 == count, false, f, out);
    }
}

fn labelled(f: Fmt, label: &str, node: Node) -> Node {
    Node {
        text: format!("{}: {}", f.field(label), node.text),
        children: node.children,
    }
}

fn body_node(label: &str, stmts: &[Stmt], f: Fmt) -> Node {
    Node::branch(
        f.field(label),
        stmts.iter().map(|stmt| stmt_node(stmt, f)).collect(),
    )
}

fn generic_node(generic: &GenericParam, f: Fmt) -> Node {
    let mut text = format!("{} {}", f.field("generic"), f.name(&generic.name));
    if let Some(ty) = &generic.value_ty {
        text.push_str(&format!("{} {}", f.tree(":"), type_text(ty, f)));
    }
    Node::leaf(text)
}

fn param_node(param: &Param, f: Fmt) -> Node {
    Node::leaf(format!(
        "{} {}: {}",
        f.field("param"),
        f.name(&param.name),
        type_text(&param.ty, f)
    ))
}

fn where_node(clause: &WhereClause, f: Fmt) -> Node {
    let constraint = match &clause.fn_sig {
        Some(sig) => type_text(sig, f),
        None => f.ty(&clause.trait_name),
    };
    Node::leaf(format!(
        "{} {}: {}",
        f.field("where"),
        f.name(&clause.param),
        constraint
    ))
}

fn item_node(item: &Item, f: Fmt) -> Node {
    match item {
        Item::Const(constant) => {
            let mut node = Node::branch(
                format!(
                    "{}{} {}",
                    flag(f, constant.is_exported),
                    f.keyword("const"),
                    f.name(&constant.name)
                ),
                Vec::new(),
            );
            if let Some(ty) = &constant.ty {
                node.children.push(Node::leaf(format!(
                    "{}: {}",
                    f.field("type"),
                    type_text(ty, f)
                )));
            }
            node.children
                .push(labelled(f, "value", expr_node(&constant.value, f)));
            node
        }
        Item::Fn(function) => fn_node(function, f),
        Item::Struct(structure) => {
            let mut node = Node::branch(
                format!(
                    "{}{} {}",
                    flag(f, structure.is_exported),
                    f.keyword("type"),
                    f.name(&structure.name)
                ),
                Vec::new(),
            );
            for generic in &structure.generics {
                node.children.push(generic_node(generic, f));
            }
            for field in &structure.fields {
                node.children.push(Node::leaf(format!(
                    "{} {}: {}",
                    f.field("field"),
                    f.name(&field.name),
                    type_text(&field.ty, f)
                )));
            }
            node
        }
        Item::Enum(enumeration) => {
            let mut node = Node::branch(
                format!(
                    "{}{} {}",
                    flag(f, enumeration.is_exported),
                    f.keyword("enum"),
                    f.name(&enumeration.name)
                ),
                Vec::new(),
            );
            for generic in &enumeration.generics {
                node.children.push(generic_node(generic, f));
            }
            for variant in &enumeration.variants {
                let mut text = format!("{} {}", f.field("variant"), f.name(&variant.name));
                if let Some(payload) = &variant.payload {
                    text.push_str(&format!(
                        "{}{}{}",
                        f.tree("("),
                        type_text(payload, f),
                        f.tree(")")
                    ));
                }
                node.children.push(Node::leaf(text));
            }
            node
        }
        Item::Trait(trait_item) => {
            let mut node = Node::branch(
                format!(
                    "{}{} {}",
                    flag(f, trait_item.is_exported),
                    f.keyword("trait"),
                    f.name(&trait_item.name)
                ),
                Vec::new(),
            );
            for generic in &trait_item.generics {
                node.children.push(generic_node(generic, f));
            }
            for method in &trait_item.methods {
                node.children.push(fn_node(method, f));
            }
            node
        }
        Item::Inst(instance) => {
            let mut node = Node::branch(
                format!(
                    "{} {} {} {}",
                    f.keyword("inst"),
                    f.ty(&instance.trait_name),
                    f.keyword("of"),
                    type_text(&instance.target, f)
                ),
                Vec::new(),
            );
            for generic in &instance.generics {
                node.children.push(generic_node(generic, f));
            }
            for clause in &instance.where_clauses {
                node.children.push(where_node(clause, f));
            }
            for method in &instance.methods {
                node.children.push(fn_node(method, f));
            }
            node
        }
        Item::Test(test) => Node::branch(
            format!(
                "{} {}",
                f.keyword("test"),
                f.literal(&format!("{:?}", test.name))
            ),
            vec![body_node("body", &test.body, f)],
        ),
        Item::Use(use_item) => Node::leaf(format!(
            "{} {}",
            f.keyword("use"),
            f.name(&use_item.display_path())
        )),
        Item::Extern(external) => {
            let mut node = Node::branch(
                format!(
                    "{}{} {} {} {}",
                    flag(f, external.is_exported),
                    f.keyword("extern"),
                    f.literal(&format!("{:?}", external.abi)),
                    f.keyword("fn"),
                    f.name(&external.name)
                ),
                Vec::new(),
            );
            node.children.push(Node::leaf(format!(
                "{}: {}",
                f.field("symbol"),
                f.literal(&format!("{:?}", external.symbol))
            )));
            for param in &external.params {
                node.children.push(param_node(param, f));
            }
            if external.variadic {
                node.children.push(Node::leaf(f.keyword("variadic")));
            }
            if let Some(ret) = &external.ret {
                node.children.push(Node::leaf(format!(
                    "{}: {}",
                    f.field("ret"),
                    type_text(ret, f)
                )));
            }
            node
        }
        Item::TopIf(top_if) => top_if_node(top_if, f),
    }
}

fn flag(f: Fmt, exported: bool) -> String {
    if exported {
        format!("{} ", f.keyword("export"))
    } else {
        String::new()
    }
}

fn fn_node(function: &FnItem, f: Fmt) -> Node {
    let mut prefix = String::new();
    if function.is_exported {
        prefix.push_str(&format!("{} ", f.keyword("export")));
    }
    if function.is_pure {
        prefix.push_str(&format!("{} ", f.keyword("pure")));
    }
    if function.is_static {
        prefix.push_str(&format!("{} ", f.keyword("static")));
    }
    let mut node = Node::branch(
        format!("{}{} {}", prefix, f.keyword("fn"), f.name(&function.name)),
        Vec::new(),
    );
    for generic in &function.generics {
        node.children.push(generic_node(generic, f));
    }
    for param in &function.params {
        node.children.push(param_node(param, f));
    }
    if let Some(ret) = &function.ret {
        node.children.push(Node::leaf(format!(
            "{}: {}",
            f.field("ret"),
            type_text(ret, f)
        )));
    }
    for clause in &function.where_clauses {
        node.children.push(where_node(clause, f));
    }
    if let Some(body) = &function.body {
        node.children.push(body_node("body", body, f));
    }
    node
}

fn top_if_node(top_if: &TopIf, f: Fmt) -> Node {
    let mut node = Node::branch(f.keyword("static if"), Vec::new());
    for (index, (cond, block)) in top_if.branches.iter().enumerate() {
        if index == 0 {
            node.children.push(labelled(f, "cond", expr_node(cond, f)));
            push_top_block(&mut node, block, f);
        } else {
            let mut branch = Node::branch(f.keyword("elif"), Vec::new());
            branch
                .children
                .push(labelled(f, "cond", expr_node(cond, f)));
            push_top_block(&mut branch, block, f);
            node.children.push(branch);
        }
    }
    if let Some(block) = &top_if.else_body {
        let mut branch = Node::branch(f.keyword("else"), Vec::new());
        push_top_block(&mut branch, block, f);
        node.children.push(branch);
    }
    node
}

fn push_top_block(parent: &mut Node, block: &TopBlock, f: Fmt) {
    for item in &block.items {
        parent.children.push(item_node(item, f));
    }
    for stmt in &block.stmts {
        parent.children.push(stmt_node(stmt, f));
    }
}

fn stmt_node(stmt: &Stmt, f: Fmt) -> Node {
    match stmt {
        Stmt::Var {
            name,
            ty,
            value,
            else_body,
            ..
        } => {
            let mut node =
                Node::branch(format!("{} {}", f.keyword("var"), f.name(name)), Vec::new());
            if let Some(ty) = ty {
                node.children.push(Node::leaf(format!(
                    "{}: {}",
                    f.field("type"),
                    type_text(ty, f)
                )));
            }
            if let Some(value) = value {
                node.children
                    .push(labelled(f, "value", expr_node(value, f)));
            }
            if let Some(body) = else_body {
                node.children.push(body_node("else", body, f));
            }
            node
        }
        Stmt::Assign {
            target, op, value, ..
        } => Node::branch(
            format!(
                "{} {}",
                f.keyword("assign"),
                f.operator(assign_op_text(*op))
            ),
            vec![
                labelled(f, "target", expr_node(target, f)),
                labelled(f, "value", expr_node(value, f)),
            ],
        ),
        Stmt::Expr(expr) => expr_node(expr, f),
        Stmt::Return { value, .. } => match value {
            Some(value) => Node::branch(
                f.keyword("return"),
                vec![labelled(f, "value", expr_node(value, f))],
            ),
            None => Node::leaf(f.keyword("return")),
        },
        Stmt::If {
            branches,
            else_body,
            ..
        } => if_node("if", branches, else_body, f),
        Stmt::While { cond, body, .. } => Node::branch(
            f.keyword("while"),
            vec![
                labelled(f, "cond", expr_node(cond, f)),
                body_node("body", body, f),
            ],
        ),
        Stmt::For {
            var, iter, body, ..
        } => Node::branch(
            format!("{} {}", f.keyword("for"), f.name(var)),
            vec![
                labelled(f, "iter", expr_node(iter, f)),
                body_node("body", body, f),
            ],
        ),
        Stmt::ParFor {
            var,
            iter,
            reduce,
            body,
            ..
        } => {
            let mut children = vec![labelled(f, "iter", expr_node(iter, f))];
            if let Some(reduce) = reduce {
                children.push(Node::leaf(format!(
                    "{} {}{} {}",
                    f.field("reduce"),
                    f.operator(bin_op_text(reduce.op)),
                    f.operator("="),
                    f.name(&reduce.var)
                )));
            }
            children.push(body_node("body", body, f));
            Node::branch(
                format!("{} {} {}", f.keyword("par"), f.keyword("for"), f.name(var)),
                children,
            )
        }
        Stmt::With {
            lock, name, body, ..
        } => Node::branch(
            format!("{} {}", f.keyword("with"), f.name(name)),
            vec![
                labelled(f, "lock", expr_node(lock, f)),
                body_node("body", body, f),
            ],
        ),
        Stmt::Defer { body, .. } => {
            Node::branch(f.keyword("defer"), vec![body_node("body", body, f)])
        }
        Stmt::ParBlock { tasks, .. } => Node::branch(
            f.keyword("par"),
            tasks
                .iter()
                .enumerate()
                .map(|(index, task)| {
                    labelled(f, &format!("task {}", index + 1), expr_node(task, f))
                })
                .collect(),
        ),
        Stmt::StaticIf {
            branches,
            else_body,
            ..
        } => if_node("static if", branches, else_body, f),
        Stmt::StaticFor {
            var, iter, body, ..
        } => Node::branch(
            format!(
                "{} {} {}",
                f.keyword("static"),
                f.keyword("for"),
                f.name(var)
            ),
            vec![
                labelled(f, "iter", expr_node(iter, f)),
                body_node("body", body, f),
            ],
        ),
        Stmt::Match { value, arms, .. } => {
            let mut node = Node::branch(f.keyword("match"), Vec::new());
            node.children
                .push(labelled(f, "value", expr_node(value, f)));
            for arm in arms {
                node.children.push(Node::branch(
                    f.field("arm"),
                    vec![
                        labelled(f, "pattern", pattern_node(&arm.pattern, f)),
                        body_node("body", &arm.body, f),
                    ],
                ));
            }
            node
        }
        Stmt::Break { .. } => Node::leaf(f.keyword("break")),
        Stmt::Continue { .. } => Node::leaf(f.keyword("continue")),
        Stmt::Pass { .. } => Node::leaf(f.keyword("pass")),
        Stmt::Assert { cond, .. } => Node::branch(
            f.keyword("assert"),
            vec![labelled(f, "cond", expr_node(cond, f))],
        ),
        Stmt::StaticAssert { cond, .. } => Node::branch(
            format!("{} {}", f.keyword("static"), f.keyword("assert")),
            vec![labelled(f, "cond", expr_node(cond, f))],
        ),
    }
}

fn if_node(
    keyword: &str,
    branches: &[(Expr, Vec<Stmt>)],
    else_body: &Option<Vec<Stmt>>,
    f: Fmt,
) -> Node {
    let mut node = Node::branch(f.keyword(keyword), Vec::new());
    for (index, (cond, body)) in branches.iter().enumerate() {
        if index == 0 {
            node.children.push(labelled(f, "cond", expr_node(cond, f)));
            node.children.push(body_node("then", body, f));
        } else {
            let mut branch = Node::branch(f.keyword("elif"), Vec::new());
            branch
                .children
                .push(labelled(f, "cond", expr_node(cond, f)));
            branch.children.push(body_node("then", body, f));
            node.children.push(branch);
        }
    }
    if let Some(body) = else_body {
        node.children.push(body_node("else", body, f));
    }
    node
}

fn pattern_node(pattern: &Pattern, f: Fmt) -> Node {
    match pattern {
        Pattern::Variant { name, bindings, .. } => {
            let mut text = format!("{} {}", f.field("variant"), f.name(name));
            if !bindings.is_empty() {
                let names = bindings
                    .iter()
                    .map(|(binding, _)| f.name(binding))
                    .collect::<Vec<_>>()
                    .join(&format!("{} ", f.tree(",")));
                text.push_str(&format!("{}{}{}", f.tree("("), names, f.tree(")")));
            }
            Node::leaf(text)
        }
        Pattern::Wildcard { .. } => Node::leaf(f.tree("_")),
    }
}

fn expr_node(expr: &Expr, f: Fmt) -> Node {
    match &expr.kind {
        ExprKind::Int(value) => Node::leaf(format!(
            "{} {}",
            f.field("int"),
            f.literal(&value.to_string())
        )),
        ExprKind::Float(value) => Node::leaf(format!(
            "{} {}",
            f.field("float"),
            f.literal(&format!("{:?}", value))
        )),
        ExprKind::Str(value) => Node::leaf(format!(
            "{} {}",
            f.field("str"),
            f.literal(&format!("{:?}", value))
        )),
        ExprKind::Rune(value) => Node::leaf(format!(
            "{} {}",
            f.field("rune"),
            f.literal(&format!("U+{:04X}", value))
        )),
        ExprKind::Bool(value) => Node::leaf(format!(
            "{} {}",
            f.field("bool"),
            f.literal(&value.to_string())
        )),
        ExprKind::Var(name) => Node::leaf(format!("{} {}", f.field("var"), f.name(name))),
        ExprKind::Unary(op, operand) => Node::branch(
            format!("{} {}", f.field("unary"), f.operator(un_op_text(*op))),
            vec![labelled(f, "operand", expr_node(operand, f))],
        ),
        ExprKind::Binary(op, lhs, rhs) => Node::branch(
            format!("{} {}", f.field("binary"), f.operator(bin_op_text(*op))),
            vec![
                labelled(f, "lhs", expr_node(lhs, f)),
                labelled(f, "rhs", expr_node(rhs, f)),
            ],
        ),
        ExprKind::Call { callee, args } => {
            let mut node = Node::branch(f.field("call"), Vec::new());
            node.children
                .push(labelled(f, "callee", expr_node(callee, f)));
            for (index, arg) in args.iter().enumerate() {
                node.children.push(labelled(
                    f,
                    &format!("arg {}", index + 1),
                    expr_node(arg, f),
                ));
            }
            node
        }
        ExprKind::Index { base, index } => Node::branch(
            f.field("index"),
            vec![
                labelled(f, "base", expr_node(base, f)),
                labelled(f, "index", expr_node(index, f)),
            ],
        ),
        ExprKind::Member { base, name, .. } => Node::branch(
            format!("{} {}", f.field("member"), f.name(name)),
            vec![labelled(f, "base", expr_node(base, f))],
        ),
        ExprKind::Cast { value, ty } => Node::branch(
            f.field("cast"),
            vec![
                labelled(f, "value", expr_node(value, f)),
                Node::leaf(format!("{}: {}", f.field("type"), type_text(ty, f))),
            ],
        ),
        ExprKind::Make { ty, args, .. } => {
            let mut node = Node::branch(
                format!("{} {}", f.field("make"), type_text(ty, f)),
                Vec::new(),
            );
            for (index, arg) in args.iter().enumerate() {
                node.children.push(labelled(
                    f,
                    &format!("arg {}", index + 1),
                    expr_node(arg, f),
                ));
            }
            node
        }
        ExprKind::List(values) => Node::branch(
            f.field("list"),
            values
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    labelled(f, &format!("item {}", index + 1), expr_node(value, f))
                })
                .collect(),
        ),
        ExprKind::VecLiteral { elem, values } => {
            let mut node = Node::branch(
                format!("{} {}", f.field("vec literal"), type_text(elem, f)),
                Vec::new(),
            );
            for (index, value) in values.iter().enumerate() {
                node.children.push(labelled(
                    f,
                    &format!("item {}", index + 1),
                    expr_node(value, f),
                ));
            }
            node
        }
        ExprKind::ListComp {
            value, var, iter, ..
        } => Node::branch(
            f.field("list comp"),
            vec![
                labelled(f, "value", expr_node(value, f)),
                Node::leaf(format!("{}: {}", f.field("binding"), f.name(var))),
                labelled(f, "iter", expr_node(iter, f)),
            ],
        ),
        ExprKind::Spawn(body) => Node::branch(
            f.field("spawn"),
            vec![labelled(f, "body", expr_node(body, f))],
        ),
        ExprKind::Static(body) => Node::branch(
            f.field("static"),
            vec![labelled(f, "body", expr_node(body, f))],
        ),
        ExprKind::Try(body) => Node::branch(
            f.field("try"),
            vec![labelled(f, "body", expr_node(body, f))],
        ),
        ExprKind::Spread(body) => Node::branch(
            f.field("spread"),
            vec![labelled(f, "body", expr_node(body, f))],
        ),
    }
}

fn type_text(ty: &TypeExpr, f: Fmt) -> String {
    match &ty.kind {
        TypeExprKind::Name(name, args) => {
            let mut text = f.ty(name);
            if !args.is_empty() {
                let args = args
                    .iter()
                    .map(|arg| type_text(arg, f))
                    .collect::<Vec<_>>()
                    .join(&format!("{} ", f.tree(",")));
                text.push_str(&format!("{}{}{}", f.tree("("), args, f.tree(")")));
            }
            text
        }
        TypeExprKind::Ref(inner) => format!("{} {}", f.keyword("ref"), type_text(inner, f)),
        TypeExprKind::Slice(inner) => {
            format!("{}{}{}", f.tree("["), type_text(inner, f), f.tree("]"))
        }
        TypeExprKind::Fn(params, ret) => {
            let params = params
                .iter()
                .map(|param| type_text(param, f))
                .collect::<Vec<_>>()
                .join(&format!("{} ", f.tree(",")));
            let mut text = format!(
                "{}{}{}{}",
                f.keyword("fn"),
                f.tree("("),
                params,
                f.tree(")")
            );
            if let Some(ret) = ret {
                text.push_str(&format!(" {} {}", f.keyword("->"), type_text(ret, f)));
            }
            text
        }
        TypeExprKind::Infer => f.tree("_"),
        TypeExprKind::Value(value) => f.literal(&value.to_string()),
    }
}

fn assign_op_text(op: AssignOp) -> &'static str {
    match op {
        AssignOp::Assign => "=",
        AssignOp::Add => "+=",
        AssignOp::Sub => "-=",
        AssignOp::Mul => "*=",
        AssignOp::Div => "/=",
        AssignOp::Rem => "%=",
    }
}

fn un_op_text(op: UnOp) -> &'static str {
    match op {
        UnOp::Neg => "-",
        UnOp::Not => "!",
        UnOp::BitNot => "~",
    }
}

fn bin_op_text(op: BinOp) -> &'static str {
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
        BinOp::Is => "is",
    }
}
