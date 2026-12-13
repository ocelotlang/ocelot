use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::diag::Diagnostics;
use crate::lex::lex;
use crate::parse::parse;
use crate::source::{SourceMap, Span};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Function,
    Type,
    Enum,
    Trait,
    Implementation,
    Constant,
    External,
}

impl ItemKind {
    fn label(self) -> &'static str {
        match self {
            ItemKind::Function => "function",
            ItemKind::Type => "type",
            ItemKind::Enum => "enum",
            ItemKind::Trait => "trait",
            ItemKind::Implementation => "implementation",
            ItemKind::Constant => "constant",
            ItemKind::External => "external function",
        }
    }

    fn initial(self) -> &'static str {
        match self {
            ItemKind::Function | ItemKind::External => "fn",
            ItemKind::Type => "type",
            ItemKind::Enum => "enum",
            ItemKind::Trait => "trait",
            ItemKind::Implementation => "inst",
            ItemKind::Constant => "const",
        }
    }
}

#[derive(Clone)]
struct DocItem {
    id: usize,
    kind: ItemKind,
    name: String,
    signature: String,
    details: Vec<(String, String)>,
    children: Vec<DocItem>,
    private: bool,
    anchor: String,
    start_line: u32,
}

#[derive(Clone, Default)]
struct ModuleDoc {
    description: Vec<String>,
    license: Option<String>,
    copyright: Option<String>,
}

impl ModuleDoc {
    fn is_empty(&self) -> bool {
        self.description.is_empty() && self.license.is_none() && self.copyright.is_none()
    }

    fn html(&self) -> String {
        let mut out = String::from("<header class=\"module-header\">\n");
        if !self.description.is_empty() {
            out.push_str("<div class=\"module-doc prose\">");
            out.push_str(&render_doc_html(&self.description));
            out.push_str("</div>\n");
        }
        if self.license.is_some() || self.copyright.is_some() {
            out.push_str("<div class=\"module-meta\">\n");
            if let Some(license) = &self.license {
                out.push_str(&format!(
                    "<span class=\"module-license\">{}</span>\n",
                    escape_html(license)
                ));
            }
            if let Some(copyright) = &self.copyright {
                out.push_str(&format!(
                    "<span class=\"module-copyright\">{}</span>\n",
                    escape_html(copyright)
                ));
            }
            out.push_str("</div>\n");
        }
        out.push_str("</header>\n");
        out
    }

    fn markdown(&self) -> String {
        let mut out = String::new();
        if !self.description.is_empty() {
            out.push_str(&render_doc_markdown(&self.description));
        }
        if let Some(license) = &self.license {
            out.push_str(&format!("`{}`\n\n", license.replace('`', "'")));
        }
        if let Some(copyright) = &self.copyright {
            out.push_str(&format!("*{}*\n\n", copyright));
        }
        out
    }

    fn adoc(&self) -> String {
        let mut out = String::new();
        if !self.description.is_empty() {
            out.push_str(&render_doc_adoc(&self.description));
        }
        if let Some(license) = &self.license {
            out.push_str(&format!("`{}`\n\n", license));
        }
        if let Some(copyright) = &self.copyright {
            out.push_str(&format!("_{}_\n\n", copyright));
        }
        out
    }
}

#[derive(Clone)]
struct DocModule {
    name: String,
    display_path: String,
    slug: String,
    doc: ModuleDoc,
    items: Vec<DocItem>,
}

struct HeaderInfo {
    id: usize,
    start_line: u32,
    body_first_line: Option<u32>,
    header_indent: usize,
}

#[derive(Clone)]
struct DocComment {
    lines: Vec<String>,
    start_line: u32,
    end_line: u32,
    indent: usize,
}

pub fn generate(input: &Path, markdown: bool) -> Result<PathBuf, String> {
    let modules = collect_modules(input)?;
    let output = output_dir_for(input);
    prepare_output(&output)?;

    let site = doc_title(input);
    write_index(&output, &site, &modules)?;
    for module in &modules {
        write_module(&output, &site, module, &modules)?;
        if markdown {
            write_markdown(&output, module)?;
        }
    }
    write_search_index(&output, &modules)?;
    fs::write(output.join("style.css"), STYLE)
        .map_err(|e| format!("cannot write {}: {}", output.join("style.css").display(), e))?;
    if markdown {
        write_markdown_index(&output, &modules)?;
    }
    Ok(output)
}

fn collect_modules(input: &Path) -> Result<Vec<DocModule>, String> {
    if !input.exists() {
        return Err(format!(
            "cannot read {}: no such file or directory",
            input.display()
        ));
    }
    let files = if input.is_dir() {
        let mut files = Vec::new();
        collect_source_files(input, &mut files)?;
        files.sort();
        files
    } else if input.extension().and_then(|s| s.to_str()) == Some("oc") {
        vec![input.to_path_buf()]
    } else {
        return Err(format!("{} is not an ocelot source file", input.display()));
    };

    if files.is_empty() {
        return Err(format!("no .oc files found in {}", input.display()));
    }

    let mut modules = Vec::new();
    let mut slugs = HashMap::new();
    for file in &files {
        let name = module_name(input, file);
        let mut slug = slugify(&name);
        if slug.is_empty() {
            slug = "module".into();
        }
        let base = slug.clone();
        let mut suffix = 2;
        while slugs.contains_key(&slug) {
            slug = format!("{}-{}", base, suffix);
            suffix += 1;
        }
        slugs.insert(slug.clone(), ());
        let display_path = file.display().to_string();
        let (mut items, headers) = load_items(file)?;
        let comments = extract_comments(&file_text(file)?);
        let assigned = assign_comments(&comments, &headers, &items);
        apply_comments(&mut items, &assigned);
        modules.push(DocModule {
            name,
            display_path,
            slug,
            doc: parse_module_doc(&assigned.module),
            items,
        });
    }
    Ok(modules)
}

pub fn library_reference(input: &Path) -> Result<String, String> {
    let mut modules = collect_modules(input)?;
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    let mut text = String::from("# Standard Library\n\n");
    text.push_str(
        "This section documents the standard library that was active when the reference was generated.\n\n",
    );
    for module in &modules {
        let display_path = Path::new(&module.display_path)
            .strip_prefix(input)
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| module.display_path.clone());
        text.push_str(&format!("## std/{}\n\n`{}`\n\n", module.name, display_path));
        text.push_str(&module.doc.markdown());
        write_markdown_items(&mut text, &module.items, 3, false);
    }
    Ok(text)
}

pub fn library_reference_adoc(input: &Path) -> Result<String, String> {
    let mut modules = collect_modules(input)?;
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    let mut text = String::from("[[standard-library]]\n== Standard Library\n\n");
    text.push_str(
        "This chapter documents the standard library that was active when this reference was generated.\n\n",
    );
    for module in &modules {
        let display_path = Path::new(&module.display_path)
            .strip_prefix(input)
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| module.display_path.clone());
        text.push_str(&format!(
            "[[std-{}]]\n=== std/{}\n\n`{}`\n\n",
            module.slug, module.name, display_path
        ));
        text.push_str(&module.doc.adoc());
        write_adoc_items(&mut text, &module.items, 4, false);
    }
    Ok(text)
}

fn file_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {}", path.display(), e))
}

fn load_items(path: &Path) -> Result<(Vec<DocItem>, Vec<HeaderInfo>), String> {
    let text = file_text(path)?;
    let mut sources = SourceMap::default();
    let mut diags = Diagnostics::default();
    let fid = sources.add(path, text.clone());
    let tokens = lex(fid, &text, &mut diags);
    let module = parse(tokens, &mut diags);
    if diags.has_errors() {
        let rendered = diags.render_all(&sources, true, false);
        eprint!("{}", rendered);
        return Err(format!("cannot document {}: parse errors", path.display()));
    }
    let lines = text.lines().collect::<Vec<_>>();
    let mut next_id = 0;
    let mut headers = Vec::new();
    let items = build_items(&module.items, &lines, &sources, &mut next_id, &mut headers);
    Ok((items, headers))
}

fn build_items(
    items: &[Item],
    lines: &[&str],
    sources: &SourceMap,
    next_id: &mut usize,
    headers: &mut Vec<HeaderInfo>,
) -> Vec<DocItem> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Fn(function) => {
                out.push(function_item(
                    function, false, lines, sources, next_id, headers,
                ));
            }
            Item::Struct(structure) => {
                let mut details = Vec::new();
                for field in &structure.fields {
                    details.push((field.name.clone(), type_text(&field.ty)));
                }
                let start_line = line_of(structure.span, sources);
                let body_first_line = structure
                    .fields
                    .first()
                    .map(|field| line_of(field.span, sources));
                let item = simple_item(
                    ItemKind::Type,
                    &structure.name,
                    format!(
                        "{}type {}{}",
                        export_prefix(structure.is_exported),
                        structure.name,
                        generics_text(&structure.generics)
                    ),
                    details,
                    !structure.is_exported,
                    start_line,
                    next_id,
                );
                push_header(headers, item.id, start_line, body_first_line, lines);
                out.push(item);
            }
            Item::Enum(enumeration) => {
                let mut details = Vec::new();
                for variant in &enumeration.variants {
                    let mut text = variant.name.clone();
                    if let Some(payload) = &variant.payload {
                        text.push_str(": ");
                        text.push_str(&type_text(payload));
                    }
                    details.push((variant.name.clone(), text));
                }
                let start_line = line_of(enumeration.span, sources);
                let body_first_line = enumeration
                    .variants
                    .first()
                    .map(|variant| line_of(variant.span, sources));
                let item = simple_item(
                    ItemKind::Enum,
                    &enumeration.name,
                    format!(
                        "{}enum {}{}",
                        export_prefix(enumeration.is_exported),
                        enumeration.name,
                        generics_text(&enumeration.generics)
                    ),
                    details,
                    !enumeration.is_exported,
                    start_line,
                    next_id,
                );
                push_header(headers, item.id, start_line, body_first_line, lines);
                out.push(item);
            }
            Item::Trait(trait_item) => {
                let children = trait_item
                    .methods
                    .iter()
                    .map(|method| {
                        function_item(
                            method,
                            !trait_item.is_exported,
                            lines,
                            sources,
                            next_id,
                            headers,
                        )
                    })
                    .collect();
                let id = take_id(next_id);
                let start_line = line_of(trait_item.span, sources);
                let body_first_line = trait_item
                    .methods
                    .first()
                    .map(|method| line_of(method.span, sources));
                push_header(headers, id, start_line, body_first_line, lines);
                out.push(DocItem {
                    id,
                    kind: ItemKind::Trait,
                    name: trait_item.name.clone(),
                    signature: format!(
                        "{}trait {}{}",
                        export_prefix(trait_item.is_exported),
                        trait_item.name,
                        generics_text(&trait_item.generics)
                    ),
                    details: Vec::new(),
                    children,
                    private: !trait_item.is_exported,
                    anchor: String::new(),
                    start_line,
                });
            }
            Item::Inst(instance) => {
                let children = instance
                    .methods
                    .iter()
                    .map(|method| function_item(method, false, lines, sources, next_id, headers))
                    .collect();
                let mut signature = format!(
                    "inst {} of {}",
                    instance.trait_name,
                    type_text(&instance.target)
                );
                let where_text = where_text(&instance.where_clauses);
                if !where_text.is_empty() {
                    signature.push_str(" where ");
                    signature.push_str(&where_text);
                }
                let id = take_id(next_id);
                let start_line = line_of(instance.span, sources);
                let body_first_line = instance
                    .methods
                    .first()
                    .map(|method| line_of(method.span, sources));
                push_header(headers, id, start_line, body_first_line, lines);
                out.push(DocItem {
                    id,
                    kind: ItemKind::Implementation,
                    name: format!(
                        "{} for {}",
                        instance.trait_name,
                        type_text(&instance.target)
                    ),
                    signature,
                    details: Vec::new(),
                    children,
                    private: false,
                    anchor: String::new(),
                    start_line,
                });
            }
            Item::Const(constant) => {
                let mut signature = format!(
                    "{}const {}",
                    export_prefix(constant.is_exported),
                    constant.name
                );
                if let Some(ty) = &constant.ty {
                    signature.push(' ');
                    signature.push_str(&type_text(ty));
                }
                let start_line = line_of(constant.span, sources);
                let item = simple_item(
                    ItemKind::Constant,
                    &constant.name,
                    signature,
                    Vec::new(),
                    !constant.is_exported,
                    start_line,
                    next_id,
                );
                push_header(headers, item.id, start_line, None, lines);
                out.push(item);
            }
            Item::Extern(external) => {
                let start_line = line_of(external.name_span, sources);
                let item = simple_item(
                    ItemKind::External,
                    &external.name,
                    format!(
                        "{}extern \"{}\" fn {}({}){}",
                        export_prefix(external.is_exported),
                        external.abi,
                        external.name,
                        params_text(&external.params, external.variadic),
                        external
                            .ret
                            .as_ref()
                            .map(|ty| format!(" {}", type_text(ty)))
                            .unwrap_or_default()
                    ),
                    Vec::new(),
                    !external.is_exported,
                    start_line,
                    next_id,
                );
                push_header(headers, item.id, start_line, None, lines);
                out.push(item);
            }
            Item::TopIf(top_if) => {
                let mut branch_items = Vec::new();
                for (_, block) in &top_if.branches {
                    branch_items.extend(build_items(
                        &block.items,
                        lines,
                        sources,
                        next_id,
                        headers,
                    ));
                }
                if let Some(block) = &top_if.else_body {
                    branch_items.extend(build_items(
                        &block.items,
                        lines,
                        sources,
                        next_id,
                        headers,
                    ));
                }
                out.extend(branch_items);
            }
            Item::Test(_) | Item::Use(_) => {}
        }
    }
    assign_anchors(&mut out);
    out
}

fn function_item(
    function: &FnItem,
    inherited_private: bool,
    lines: &[&str],
    sources: &SourceMap,
    next_id: &mut usize,
    headers: &mut Vec<HeaderInfo>,
) -> DocItem {
    let id = take_id(next_id);
    let start_line = line_of(function.span, sources);
    let body_first_line = function
        .body
        .as_ref()
        .and_then(|body| body.first())
        .map(|stmt| line_of(stmt.span(), sources));
    let mut signature = String::new();
    if function.is_exported {
        signature.push_str("export ");
    }
    if function.is_pure {
        signature.push_str("pure ");
    }
    if function.is_static {
        signature.push_str("static ");
    }
    signature.push_str("fn ");
    signature.push_str(&function.name);
    let generics = generics_text(&function.generics);
    signature.push_str(&generics);
    signature.push('(');
    signature.push_str(&params_text(&function.params, false));
    signature.push(')');
    if let Some(ret) = &function.ret {
        signature.push(' ');
        signature.push_str(&type_text(ret));
    }
    let where_text = where_text(&function.where_clauses);
    if !where_text.is_empty() {
        signature.push_str(" where ");
        signature.push_str(&where_text);
    }
    push_header(headers, id, start_line, body_first_line, lines);
    DocItem {
        id,
        kind: ItemKind::Function,
        name: function.name.clone(),
        signature,
        details: Vec::new(),
        children: Vec::new(),
        private: !function.is_exported || inherited_private,
        anchor: String::new(),
        start_line,
    }
}

fn simple_item(
    kind: ItemKind,
    name: &str,
    signature: String,
    details: Vec<(String, String)>,
    private: bool,
    start_line: u32,
    next_id: &mut usize,
) -> DocItem {
    DocItem {
        id: take_id(next_id),
        kind,
        name: name.to_string(),
        signature,
        details,
        children: Vec::new(),
        private,
        anchor: String::new(),
        start_line,
    }
}

fn take_id(next_id: &mut usize) -> usize {
    let id = *next_id;
    *next_id += 1;
    id
}

fn push_header(
    headers: &mut Vec<HeaderInfo>,
    id: usize,
    start_line: u32,
    body_first_line: Option<u32>,
    lines: &[&str],
) {
    headers.push(HeaderInfo {
        id,
        start_line,
        body_first_line,
        header_indent: indent_of(lines, start_line),
    });
}

fn assign_anchors(items: &mut [DocItem]) {
    let mut counts = HashMap::new();
    assign_anchors_impl(items, &mut counts);
}

fn assign_anchors_impl(items: &mut [DocItem], counts: &mut HashMap<String, usize>) {
    for item in items {
        let base = format!("{}-{}", item.kind.initial(), slugify(&item.name));
        let count = counts.entry(base.clone()).or_insert(0);
        *count += 1;
        item.anchor = if *count == 1 {
            base
        } else {
            format!("{}-{}", base, *count)
        };
        assign_anchors_impl(&mut item.children, counts);
    }
}

fn apply_comments(items: &mut [DocItem], assigned: &AssignedComments) {
    for item in items {
        if let Some(lines) = assigned.items.get(&item.id) {
            item.details.insert(0, ("__doc__".into(), lines.join("\n")));
        }
        apply_comments(&mut item.children, assigned);
    }
}

#[derive(Default)]
struct AssignedComments {
    module: Vec<String>,
    items: HashMap<usize, Vec<String>>,
}

fn assign_comments(
    comments: &[DocComment],
    headers: &[HeaderInfo],
    items: &[DocItem],
) -> AssignedComments {
    let mut assigned = AssignedComments::default();
    let all_ids = all_item_ids(items);
    let first_item_line = all_ids
        .iter()
        .map(|(_, line)| *line)
        .min()
        .unwrap_or(u32::MAX);
    for comment in comments {
        let before_first_item = comment.start_line < first_item_line;
        let separated = comment.end_line + 1 < first_item_line;
        if before_first_item && (separated || has_module_metadata(comment)) {
            if !assigned.module.is_empty() {
                assigned.module.push(String::new());
            }
            assigned.module.extend(comment.lines.clone());
            continue;
        }
        if let Some(id) = body_owner(comment, headers) {
            append_doc(&mut assigned, id, comment);
            continue;
        }
        if let Some(id) = leading_owner(comment, headers) {
            append_doc(&mut assigned, id, comment);
            continue;
        }
        if comment.start_line < first_item_line {
            if !assigned.module.is_empty() {
                assigned.module.push(String::new());
            }
            assigned.module.extend(comment.lines.clone());
        }
    }
    assigned
}

fn has_module_metadata(comment: &DocComment) -> bool {
    comment.lines.iter().any(|line| {
        let line = line.trim_start();
        line.starts_with("SPDX-License-Identifier:")
            || line.starts_with("(C)")
            || line.starts_with("©")
            || line.starts_with("Copyright")
    })
}

fn parse_module_doc(lines: &[String]) -> ModuleDoc {
    let mut doc = ModuleDoc::default();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            doc.description.push(String::new());
            continue;
        }
        if trimmed.starts_with("SPDX-License-Identifier:") {
            doc.license = Some(trimmed.to_string());
            continue;
        }
        if trimmed.starts_with("(C)")
            || trimmed.starts_with("©")
            || trimmed.starts_with("Copyright")
        {
            doc.copyright = Some(trimmed.to_string());
            continue;
        }
        doc.description.push(raw.trim_end().to_string());
    }
    while doc
        .description
        .last()
        .is_some_and(|line| line.trim().is_empty())
    {
        doc.description.pop();
    }
    while doc
        .description
        .first()
        .is_some_and(|line| line.trim().is_empty())
    {
        doc.description.remove(0);
    }
    doc
}

fn append_doc(assigned: &mut AssignedComments, id: usize, comment: &DocComment) {
    let lines = assigned.items.entry(id).or_insert_with(Vec::new);
    if !lines.is_empty() {
        lines.push(String::new());
    }
    lines.extend(comment.lines.clone());
}

fn body_owner(comment: &DocComment, headers: &[HeaderInfo]) -> Option<usize> {
    if headers
        .iter()
        .any(|header| header.start_line == comment.end_line + 1)
    {
        return None;
    }
    headers
        .iter()
        .filter(|header| {
            header.start_line < comment.start_line
                && comment.end_line < header.body_first_line.unwrap_or(0)
                && comment.indent > header.header_indent
        })
        .max_by_key(|header| header.start_line)
        .map(|header| header.id)
}

fn leading_owner(comment: &DocComment, headers: &[HeaderInfo]) -> Option<usize> {
    headers
        .iter()
        .filter(|header| header.start_line > comment.end_line)
        .min_by_key(|header| header.start_line)
        .map(|header| header.id)
}

fn all_item_ids(items: &[DocItem]) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    for item in items {
        out.push((item.id, item.start_line));
        out.extend(all_item_ids(&item.children));
    }
    out
}

fn extract_comments(text: &str) -> Vec<DocComment> {
    let mut comments: Vec<DocComment> = Vec::new();
    let mut current: Option<DocComment> = None;
    for (index, raw) in text.lines().enumerate() {
        let line_number = index as u32 + 1;
        let without_cr = raw.strip_suffix('\r').unwrap_or(raw);
        let indent = without_cr.len() - without_cr.trim_start_matches([' ', '\t']).len();
        let trimmed = without_cr.trim_start_matches([' ', '\t']);
        if let Some(rest) = trimmed.strip_prefix("##") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            match &mut current {
                Some(comment) if comment.end_line + 1 == line_number => {
                    comment.lines.push(rest.trim_end().to_string());
                    comment.end_line = line_number;
                }
                _ => {
                    if let Some(comment) = current.take() {
                        comments.push(comment);
                    }
                    current = Some(DocComment {
                        lines: vec![rest.trim_end().to_string()],
                        start_line: line_number,
                        end_line: line_number,
                        indent,
                    });
                }
            }
        } else if !trimmed.is_empty() {
            if let Some(comment) = current.take() {
                comments.push(comment);
            }
        }
    }
    if let Some(comment) = current {
        comments.push(comment);
    }
    for comment in &mut comments {
        dedent_doc(&mut comment.lines);
    }
    comments
}

fn dedent_doc(lines: &mut [String]) {
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty() && !is_bullet(line))
        .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    if indent == 0 {
        return;
    }
    for line in lines {
        if line.len() >= indent {
            *line = line[indent..].to_string();
        } else {
            *line = String::new();
        }
    }
}

fn is_bullet(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    trimmed.starts_with("- ") || trimmed == "-"
}

fn line_of(span: Span, sources: &SourceMap) -> u32 {
    sources.file(span.file).line_col(span.start).0
}

fn indent_of(lines: &[&str], line: u32) -> usize {
    let Some(text) = lines.get(line.saturating_sub(1) as usize) else {
        return 0;
    };
    text.len() - text.trim_start_matches([' ', '\t']).len()
}

fn export_prefix(exported: bool) -> &'static str {
    if exported {
        "export "
    } else {
        ""
    }
}

fn generics_text(generics: &[GenericParam]) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = generics
        .iter()
        .map(|generic| {
            let mut text = generic.name.clone();
            if let Some(ty) = &generic.value_ty {
                text.push_str(": ");
                text.push_str(&type_text(ty));
            }
            if generic.is_variadic {
                text.push_str(" ...");
            }
            text
        })
        .collect();
    format!("({})", parts.join(", "))
}

fn params_text(params: &[Param], variadic: bool) -> String {
    let mut parts: Vec<String> = params
        .iter()
        .map(|param| {
            let mut text = format!("{} {}", param.name, type_text(&param.ty));
            if param.is_variadic {
                text.push_str(" ...");
            }
            text
        })
        .collect();
    if variadic {
        parts.push("...".into());
    }
    parts.join(", ")
}

fn where_text(clauses: &[WhereClause]) -> String {
    clauses
        .iter()
        .map(|clause| {
            let constraint = match &clause.fn_sig {
                Some(sig) => type_text(sig),
                None => clause.trait_name.clone(),
            };
            format!("{}: {}", clause.param, constraint)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn type_text(ty: &TypeExpr) -> String {
    match &ty.kind {
        TypeExprKind::Name(name, args) => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{}({})",
                    name,
                    args.iter().map(type_text).collect::<Vec<_>>().join(", ")
                )
            }
        }
        TypeExprKind::Ref(inner) => format!("ref {}", type_text(inner)),
        TypeExprKind::Slice(inner) => format!("[]{}", type_text(inner)),
        TypeExprKind::Fn(params, ret) => {
            let mut text = format!(
                "fn({})",
                params.iter().map(type_text).collect::<Vec<_>>().join(", ")
            );
            if let Some(ret) = ret {
                text.push(' ');
                text.push_str(&type_text(ret));
            }
            text
        }
        TypeExprKind::Infer => "_".into(),
        TypeExprKind::Value(value) => value.to_string(),
    }
}

fn module_name(input: &Path, file: &Path) -> String {
    let relative = if input.is_dir() {
        file.strip_prefix(input).unwrap_or(file)
    } else {
        file.file_name().map(Path::new).unwrap_or(file)
    };
    let mut name = relative
        .to_string_lossy()
        .trim_end_matches(".oc")
        .replace('\\', "/");
    if name.ends_with("/mod") {
        name.truncate(name.len() - 4);
    } else if name == "mod" {
        if let Some(parent) = file.parent().and_then(|p| p.file_name()) {
            name = parent.to_string_lossy().into_owned();
        }
    }
    if name.is_empty() {
        "module".into()
    } else {
        name
    }
}

fn doc_title(input: &Path) -> String {
    input
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Ocelot docs".into())
}

pub fn output_dir_for(input: &Path) -> PathBuf {
    let name = if input.is_dir() {
        input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "docs".into())
    } else {
        input
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "docs".into())
    };
    let directory = format!("{}-docs", name);
    match input.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(directory),
        _ => PathBuf::from(directory),
    }
}

fn prepare_output(output: &Path) -> Result<(), String> {
    if output.exists() {
        if !output.is_dir() {
            return Err(format!(
                "refusing to write documentation: {} is not a directory",
                output.display()
            ));
        }
        let mut entries =
            fs::read_dir(output).map_err(|e| format!("cannot read {}: {}", output.display(), e))?;
        if entries.next().is_some() {
            return Err(format!(
                "refusing to write documentation into non-empty folder {}",
                output.display()
            ));
        }
    } else {
        fs::create_dir_all(output)
            .map_err(|e| format!("cannot create {}: {}", output.display(), e))?;
    }
    Ok(())
}

fn collect_source_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {}", dir.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {}", dir.display(), e))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        if file_type.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == ".git" || name == "lib" || name == "target" || name.ends_with("-docs") {
                continue;
            }
            collect_source_files(&path, files)?;
        } else if file_type.is_file() && path.extension().and_then(|s| s.to_str()) == Some("oc") {
            files.push(path);
        }
    }
    Ok(())
}

fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_ascii() {
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn write_index(output: &Path, site: &str, modules: &[DocModule]) -> Result<(), String> {
    let mut body = String::new();
    body.push_str("<ul class=\"module-list\">\n");
    for module in modules {
        body.push_str(&format!(
            "<li><a href=\"{}.html\"><strong>{}</strong></a><span class=\"path\">{}</span></li>\n",
            module.slug,
            escape_html(&module.name),
            escape_html(&module.display_path)
        ));
    }
    body.push_str("</ul>\n");
    let page = render_page("Ocelot documentation", site, None, modules, &body, "");
    write_file(&output.join("index.html"), &page)
}

fn write_module(
    output: &Path,
    site: &str,
    module: &DocModule,
    modules: &[DocModule],
) -> Result<(), String> {
    let mut body = String::new();
    body.push_str(&format!("<h1>{}</h1>\n", escape_html(&module.name)));
    body.push_str(&format!(
        "<p class=\"source-path\">{}</p>\n",
        escape_html(&module.display_path)
    ));
    if !module.doc.is_empty() {
        body.push_str(&module.doc.html());
    }
    body.push_str("<div class=\"items\">\n");
    for item in &module.items {
        body.push_str(&render_item(item));
    }
    body.push_str("</div>\n");
    let page = render_page(
        &format!("{} — Ocelot docs", module.name),
        site,
        Some(module),
        modules,
        &body,
        "",
    );
    write_file(&output.join(format!("{}.html", module.slug)), &page)
}

fn render_item(item: &DocItem) -> String {
    let mut out = String::new();
    let class = if item.private {
        "doc-item private"
    } else {
        "doc-item"
    };
    out.push_str(&format!(
        "<section class=\"{}\" id=\"{}\" data-name=\"{}\" data-kind=\"{}\">\n",
        class,
        escape_html(&item.anchor),
        escape_html(&item.name),
        item.kind.label()
    ));
    out.push_str(&format!(
        "<h2><span class=\"kind\">{}</span> {}</h2>\n",
        item.kind.label(),
        escape_html(&item.name)
    ));
    if item.private {
        out.push_str("<span class=\"badge\">private</span>\n");
    }
    out.push_str(&format!(
        "<pre class=\"signature\"><code>{}</code></pre>\n",
        highlight_code(&item.signature)
    ));
    if let Some((_, doc)) = item.details.iter().find(|(key, _)| key == "__doc__") {
        out.push_str("<div class=\"prose\">");
        out.push_str(&render_doc_html(
            &doc.lines().map(str::to_string).collect::<Vec<_>>(),
        ));
        out.push_str("</div>\n");
    }
    let details: Vec<&(String, String)> = item
        .details
        .iter()
        .filter(|(key, _)| key != "__doc__")
        .collect();
    if !details.is_empty() {
        out.push_str("<ul class=\"members\">\n");
        for (name, value) in details {
            out.push_str(&format!(
                "<li><code class=\"member-name\">{}</code><span class=\"member-type\">{}</span></li>\n",
                escape_html(name),
                escape_html(value)
            ));
        }
        out.push_str("</ul>\n");
    }
    for child in &item.children {
        out.push_str(&render_item(child));
    }
    out.push_str("</section>\n");
    out
}

fn render_page(
    title: &str,
    site: &str,
    current: Option<&DocModule>,
    modules: &[DocModule],
    body: &str,
    note: &str,
) -> String {
    let mut nav = String::new();
    nav.push_str("<nav class=\"file-nav\">\n");
    for module in modules {
        let active = current.map(|c| c.slug == module.slug).unwrap_or(false);
        nav.push_str(&format!(
            "<a class=\"{}\" href=\"{}.html\">{}</a>\n",
            if active { "active" } else { "" },
            module.slug,
            escape_html(&module.name)
        ));
    }
    nav.push_str("</nav>\n");
    if let Some(module) = current {
        let links = render_nav_items(&module.items);
        if !links.is_empty() {
            nav.push_str("<nav class=\"item-nav\">\n");
            nav.push_str(&links);
            nav.push_str("</nav>\n");
        }
    }
    format!(
        "<!doctype html>\n<html lang=\"en\" data-theme=\"light\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{}</title>\n<link rel=\"stylesheet\" href=\"style.css\">\n<script>\n(function() {{\n  try {{\n    var root = document.documentElement;\n    var theme = localStorage.getItem('ocelot-docs-theme');\n    if (!theme) theme = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';\n    root.setAttribute('data-theme', theme);\n    if (localStorage.getItem('ocelot-docs-private') === 'hide') root.classList.add('hide-private');\n  }} catch (e) {{}}\n}})();\n</script>\n</head>\n<body>\n<div class=\"topbar\">\n  <a class=\"topbar-title\" href=\"index.html\">{}</a>\n  <div class=\"search\">\n    <input id=\"symbol-search\" class=\"search-input\" type=\"search\" placeholder=\"Search symbols (Ctrl+K or /)\" autocomplete=\"off\" spellcheck=\"false\" aria-label=\"Search symbols\" aria-keyshortcuts=\"Control+K Meta+K\">\n    <div id=\"search-results\" class=\"search-results\" role=\"listbox\" hidden></div>\n  </div>\n  <div class=\"controls\">\n    <button type=\"button\" id=\"private-toggle\" class=\"toggle\" aria-pressed=\"false\">Hide private</button>\n    <button type=\"button\" id=\"theme-toggle\" class=\"toggle\" aria-label=\"Toggle color theme\">Dark mode</button>\n  </div>\n</div>\n<div class=\"layout\">\n<aside class=\"sidebar\">\n{}\n</aside>\n<main>\n{}\n{}\n</main>\n</div>\n<script>\n(function() {{\n  var root = document.documentElement;\n  var themeButton = document.getElementById('theme-toggle');\n  var privateButton = document.getElementById('private-toggle');\n  function applyTheme() {{\n    var dark = root.getAttribute('data-theme') === 'dark';\n    themeButton.textContent = dark ? 'Light mode' : 'Dark mode';\n  }}\n  function applyPrivate() {{\n    var hidden = root.classList.contains('hide-private');\n    privateButton.textContent = hidden ? 'Show private' : 'Hide private';\n    privateButton.setAttribute('aria-pressed', String(hidden));\n  }}\n  themeButton.addEventListener('click', function() {{\n    var next = root.getAttribute('data-theme') === 'dark' ? 'light' : 'dark';\n    root.setAttribute('data-theme', next);\n    try {{ localStorage.setItem('ocelot-docs-theme', next); }} catch (e) {{}}\n    applyTheme();\n  }});\n  privateButton.addEventListener('click', function() {{\n    root.classList.toggle('hide-private');\n    try {{ localStorage.setItem('ocelot-docs-private', root.classList.contains('hide-private') ? 'hide' : 'show'); }} catch (e) {{}}\n    applyPrivate();\n  }});\n  applyTheme();\n  applyPrivate();\n}})();\n</script>\n<script src=\"search-data.js\"></script>\n<script>\n{}\n</script>\n</body>\n</html>\n",
        escape_html(title),
        escape_html(site),
        nav,
        body,
        if note.is_empty() {
            String::new()
        } else {
            format!("<p class=\"note\">{}</p>\n", escape_html(note))
        },
        SEARCH_JS
    )
}

fn render_nav_items(items: &[DocItem]) -> String {
    let mut out = String::new();
    for item in items {
        let class = if item.private { "private" } else { "" };
        out.push_str(&format!(
            "<a class=\"item-link {}\" href=\"#{}\"><span class=\"nav-kind\">{}</span>{}</a>\n",
            class,
            escape_html(&item.anchor),
            item.kind.initial(),
            escape_html(&item.name)
        ));
        for child in &item.children {
            let class = if child.private { "private" } else { "" };
            out.push_str(&format!(
                "<a class=\"item-link child {}\" href=\"#{}\"><span class=\"nav-kind\">{}</span>{}</a>\n",
                class,
                escape_html(&child.anchor),
                child.kind.initial(),
                escape_html(&child.name)
            ));
        }
    }
    out
}

fn render_doc_html(lines: &[String]) -> String {
    let blocks = doc_blocks(lines);
    let mut out = String::new();
    for block in blocks {
        match block {
            DocBlock::Paragraph(text) => {
                out.push_str(&format!("<p>{}</p>\n", inline_html(&text)));
            }
            DocBlock::Bullets(items) => {
                out.push_str("<ul>\n");
                for item in items {
                    out.push_str(&format!("<li>{}</li>\n", inline_html(&item)));
                }
                out.push_str("</ul>\n");
            }
            DocBlock::Code(lines) => {
                out.push_str("<pre><code>");
                out.push_str(&highlight_code(&lines.join("\n")));
                out.push_str("</code></pre>\n");
            }
        }
    }
    out
}

enum DocBlock {
    Paragraph(String),
    Bullets(Vec<String>),
    Code(Vec<String>),
}

fn doc_blocks(lines: &[String]) -> Vec<DocBlock> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut bullets: Vec<String> = Vec::new();
    let mut code: Vec<String> = Vec::new();
    let flush = |blocks: &mut Vec<DocBlock>,
                 paragraph: &mut Vec<String>,
                 bullets: &mut Vec<String>,
                 code: &mut Vec<String>| {
        if !paragraph.is_empty() {
            blocks.push(DocBlock::Paragraph(paragraph.join(" ")));
            paragraph.clear();
        }
        if !bullets.is_empty() {
            blocks.push(DocBlock::Bullets(std::mem::take(bullets)));
        }
        if !code.is_empty() {
            blocks.push(DocBlock::Code(std::mem::take(code)));
        }
    };
    for raw in lines {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            flush(&mut blocks, &mut paragraph, &mut bullets, &mut code);
        } else if is_bullet(trimmed) {
            if !paragraph.is_empty() || !code.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut bullets, &mut code);
            }
            bullets.push(trimmed[1..].trim_start().to_string());
        } else if line.starts_with("    ") || line.starts_with('\t') {
            if !paragraph.is_empty() || !bullets.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut bullets, &mut code);
            }
            let code_line = if let Some(rest) = line.strip_prefix("    ") {
                rest
            } else {
                line.strip_prefix('\t').unwrap_or(line)
            };
            code.push(code_line.to_string());
        } else {
            if !bullets.is_empty() || !code.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut bullets, &mut code);
            }
            paragraph.push(trimmed.to_string());
        }
    }
    flush(&mut blocks, &mut paragraph, &mut bullets, &mut code);
    blocks
}

fn inline_html(text: &str) -> String {
    let mut out = String::new();
    let mut parts = text.split('`');
    let mut in_code = false;
    for part in parts.by_ref() {
        if in_code {
            out.push_str("<code>");
            out.push_str(&escape_html(part));
            out.push_str("</code>");
        } else {
            out.push_str(&escape_html(part));
        }
        in_code = !in_code;
    }
    out
}

fn render_doc_markdown(lines: &[String]) -> String {
    let blocks = doc_blocks(lines);
    let mut out = String::new();
    for block in blocks {
        match block {
            DocBlock::Paragraph(text) => {
                out.push_str(&text);
                out.push_str("\n\n");
            }
            DocBlock::Bullets(items) => {
                for item in items {
                    out.push_str("- ");
                    out.push_str(&item);
                    out.push('\n');
                }
                out.push('\n');
            }
            DocBlock::Code(lines) => {
                out.push_str("```\n");
                out.push_str(&lines.join("\n"));
                out.push_str("\n```\n\n");
            }
        }
    }
    out
}

fn render_doc_adoc(lines: &[String]) -> String {
    let blocks = doc_blocks(lines);
    let mut out = String::new();
    for block in blocks {
        match block {
            DocBlock::Paragraph(text) => {
                out.push_str(&text);
                out.push_str("\n\n");
            }
            DocBlock::Bullets(items) => {
                for item in items {
                    out.push_str("* ");
                    out.push_str(&item);
                    out.push('\n');
                }
                out.push('\n');
            }
            DocBlock::Code(lines) => {
                out.push_str("[source,ocelot]\n----\n");
                out.push_str(&lines.join("\n"));
                out.push_str("\n----\n\n");
            }
        }
    }
    out
}

fn write_adoc_items(out: &mut String, items: &[DocItem], level: usize, show_private: bool) {
    for item in items {
        if !show_private && item.private {
            continue;
        }
        out.push_str(&format!(
            "{} {} {}\n\n",
            "=".repeat(level),
            item.kind.label(),
            item.name
        ));
        if item.private {
            out.push_str("_private_\n\n");
        }
        out.push_str("[source,ocelot]\n----\n");
        out.push_str(&item.signature);
        out.push_str("\n----\n\n");
        if let Some((_, doc)) = item.details.iter().find(|(key, _)| key == "__doc__") {
            out.push_str(&render_doc_adoc(
                &doc.lines().map(str::to_string).collect::<Vec<_>>(),
            ));
        }
        let details: Vec<&(String, String)> = item
            .details
            .iter()
            .filter(|(key, _)| key != "__doc__")
            .collect();
        if !details.is_empty() {
            out.push_str("[cols=\"1,2\"]\n|===\n");
            for (name, value) in details {
                out.push_str(&format!(
                    "| `{}`\n| `{}`\n\n",
                    escape_adoc(name),
                    escape_adoc(value)
                ));
            }
            out.push_str("|===\n\n");
        }
        write_adoc_items(out, &item.children, level + 1, show_private);
    }
}

fn write_markdown(output: &Path, module: &DocModule) -> Result<(), String> {
    let mut text = format!("# {}\n\n`{}`\n\n", module.name, module.display_path);
    text.push_str(&module.doc.markdown());
    write_markdown_items(&mut text, &module.items, 2, true);
    write_file(&output.join(format!("{}.md", module.slug)), &text)
}

fn write_markdown_items(out: &mut String, items: &[DocItem], level: usize, show_private: bool) {
    for item in items {
        if !show_private && item.private {
            continue;
        }
        out.push_str(&format!(
            "{} {} {}\n\n",
            "#".repeat(level),
            item.kind.label(),
            item.name
        ));
        if item.private {
            out.push_str("_private_\n\n");
        }
        out.push_str("```ocelot\n");
        out.push_str(&item.signature);
        out.push_str("\n```\n\n");
        if let Some((_, doc)) = item.details.iter().find(|(key, _)| key == "__doc__") {
            out.push_str(&render_doc_markdown(
                &doc.lines().map(str::to_string).collect::<Vec<_>>(),
            ));
        }
        let details: Vec<&(String, String)> = item
            .details
            .iter()
            .filter(|(key, _)| key != "__doc__")
            .collect();
        if !details.is_empty() {
            for (name, value) in details {
                out.push_str(&format!("- `{}` `{}`\n", name, value));
            }
            out.push('\n');
        }
        write_markdown_items(out, &item.children, level + 1, show_private);
    }
}

fn write_markdown_index(output: &Path, modules: &[DocModule]) -> Result<(), String> {
    let mut text = String::from("# Ocelot documentation\n\n");
    for module in modules {
        text.push_str(&format!(
            "- [{}]({}.md) — `{}`\n",
            module.name, module.slug, module.display_path
        ));
    }
    text.push('\n');
    write_file(&output.join("index.md"), &text)
}

fn write_search_index(output: &Path, modules: &[DocModule]) -> Result<(), String> {
    let mut text = String::from("window.OCELOT_SEARCH = [\n");
    let mut first = true;
    for module in modules {
        append_search_entries(&mut text, module, &module.items, &mut first);
    }
    text.push_str("];\n");
    write_file(&output.join("search-data.js"), &text)
}

fn append_search_entries(
    text: &mut String,
    module: &DocModule,
    items: &[DocItem],
    first: &mut bool,
) {
    for item in items {
        if !*first {
            text.push_str(",\n");
        }
        *first = false;
        text.push_str(&format!(
            "  {{\"name\":{},\"kind\":{},\"short\":{},\"module\":{},\"slug\":{},\"anchor\":{},\"signature\":{},\"private\":{}}}",
            js_string(&item.name),
            js_string(item.kind.label()),
            js_string(item.kind.initial()),
            js_string(&module.name),
            js_string(&module.slug),
            js_string(&item.anchor),
            js_string(&item.signature),
            item.private
        ));
        append_search_entries(text, module, &item.children, first);
    }
}

fn js_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("cannot write {}: {}", path.display(), e))
}

fn highlight_code(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + text.len() / 2);
    let mut i = 0;
    let mut after_fn = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '#' {
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            push_token(&mut out, "com", &chars[start..i]);
            after_fn = false;
        } else if ch == '"' || ch == '\'' {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i = (i + 2).min(chars.len());
                } else if chars[i] == ch {
                    i += 1;
                    break;
                } else if chars[i] == '\n' {
                    break;
                } else {
                    i += 1;
                }
            }
            push_token(&mut out, "str", &chars[start..i]);
            after_fn = false;
        } else if ch.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || chars[i] == '_'
                    || (chars[i] == '.'
                        && chars.get(i + 1).is_some_and(|next| next.is_ascii_digit())))
            {
                i += 1;
            }
            push_token(&mut out, "num", &chars[start..i]);
            after_fn = false;
        } else if is_ident_start(ch) {
            let start = i;
            i += 1;
            while i < chars.len() && is_ident_continue(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let class = if is_keyword(&word) {
                after_fn = word == "fn";
                "kw"
            } else if after_fn {
                after_fn = false;
                "fn"
            } else if is_type_name(&word) {
                after_fn = false;
                "type"
            } else if next_non_space(&chars, i) == Some('(') {
                after_fn = false;
                "fn"
            } else {
                after_fn = false;
                ""
            };
            push_token(&mut out, class, &chars[start..i]);
        } else if ch.is_whitespace() {
            out.push(ch);
            i += 1;
        } else {
            let start = i;
            i += 1;
            while i < chars.len() && is_operator(chars[i]) {
                i += 1;
            }
            push_token(&mut out, "op", &chars[start..i]);
            after_fn = false;
        }
    }
    out
}

fn push_token(out: &mut String, class: &str, chars: &[char]) {
    let text: String = chars.iter().collect();
    if class.is_empty() {
        out.push_str(&escape_html(&text));
        return;
    }
    out.push_str("<span class=\"tok-");
    out.push_str(class);
    out.push_str("\">");
    out.push_str(&escape_html(&text));
    out.push_str("</span>");
}

fn is_ident_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn next_non_space(chars: &[char], mut i: usize) -> Option<char> {
    while let Some(ch) = chars.get(i) {
        if !ch.is_whitespace() {
            return Some(*ch);
        }
        i += 1;
    }
    None
}

fn is_operator(ch: char) -> bool {
    matches!(
        ch,
        '+' | '-'
            | '*'
            | '/'
            | '%'
            | '='
            | '!'
            | '<'
            | '>'
            | '&'
            | '|'
            | '^'
            | '~'
            | '?'
            | ':'
            | ';'
            | ','
            | '.'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
    )
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "pure"
            | "static"
            | "const"
            | "type"
            | "enum"
            | "trait"
            | "inst"
            | "return"
            | "if"
            | "elif"
            | "else"
            | "for"
            | "in"
            | "match"
            | "par"
            | "with"
            | "spawn"
            | "task"
            | "reduce"
            | "as"
            | "where"
            | "Self"
            | "ref"
            | "var"
            | "break"
            | "continue"
            | "pass"
            | "assert"
            | "test"
            | "use"
            | "export"
            | "import"
            | "extern"
            | "true"
            | "false"
            | "and"
            | "or"
            | "not"
            | "make"
            | "alloc"
            | "alloc_uninit"
            | "is"
            | "comptime"
    )
}

fn is_type_name(word: &str) -> bool {
    if word.chars().next().is_some_and(char::is_uppercase) {
        return true;
    }
    matches!(
        word,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
            | "bool"
            | "str"
            | "rune"
            | "unit"
            | "ptr"
            | "vec"
    )
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_adoc(text: &str) -> String {
    text.replace('|', "\\|")
}

const SEARCH_JS: &str = r#"(function () {
  var input = document.getElementById('symbol-search');
  var results = document.getElementById('search-results');
  if (!input || !results) return;
  var entries = window.OCELOT_SEARCH || [];
  var matches = [];
  var active = -1;
  var isMac = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent || '');
  input.placeholder = 'Search symbols (' + (isMac ? 'Cmd+K' : 'Ctrl+K') + ' or /)';

  function hide() {
    results.hidden = true;
    results.textContent = '';
    matches = [];
    active = -1;
  }

  function setActive(index) {
    if (matches.length === 0) {
      active = -1;
      return;
    }
    active = (index + matches.length) % matches.length;
    var links = results.querySelectorAll('.search-result');
    for (var i = 0; i < links.length; i++) {
      var on = i === active;
      links[i].classList.toggle('active', on);
      if (on && links[i].scrollIntoView) links[i].scrollIntoView({ block: 'nearest' });
    }
  }

  function resultLink(entry) {
    var link = document.createElement('a');
    link.className = 'search-result' + (entry.private ? ' private' : '');
    link.href = entry.slug + '.html#' + entry.anchor;
    link.setAttribute('role', 'option');
    var kind = document.createElement('span');
    kind.className = 'search-kind';
    kind.textContent = entry.short;
    var name = document.createElement('span');
    name.className = 'search-name';
    name.textContent = entry.name;
    var module = document.createElement('span');
    module.className = 'search-module';
    module.textContent = entry.module;
    link.appendChild(kind);
    link.appendChild(name);
    link.appendChild(module);
    link.addEventListener('mousedown', function (event) { event.preventDefault(); });
    return link;
  }

  function render() {
    results.textContent = '';
    if (matches.length === 0) {
      var empty = document.createElement('div');
      empty.className = 'search-empty';
      empty.textContent = 'No symbols found.';
      results.appendChild(empty);
      results.hidden = false;
      active = -1;
      return;
    }
    for (var i = 0; i < matches.length; i++) {
      results.appendChild(resultLink(matches[i]));
    }
    results.hidden = false;
    setActive(0);
  }

  function search(query) {
    var terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (terms.length === 0) {
      hide();
      return;
    }
    var hidePrivate = document.documentElement.classList.contains('hide-private');
    matches = entries.filter(function (entry) {
      if (hidePrivate && entry.private) return false;
      var haystack = [entry.name, entry.module, entry.slug, entry.kind, entry.signature].join(' ').toLowerCase();
      return terms.every(function (term) { return haystack.indexOf(term) !== -1; });
    }).slice(0, 80);
    render();
  }

  var privateButton = document.getElementById('private-toggle');
  if (privateButton) {
    privateButton.addEventListener('click', function () {
      if (input.value.trim()) search(input.value);
      else hide();
    });
  }
  input.addEventListener('input', function () { search(input.value); });
  input.addEventListener('focus', function () { if (input.value.trim()) search(input.value); });
  input.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') {
      hide();
      input.blur();
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setActive(active + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      setActive(active - 1);
    } else if (event.key === 'Enter' && active >= 0 && matches[active]) {
      event.preventDefault();
      window.location.href = matches[active].slug + '.html#' + matches[active].anchor;
    }
  });
  document.addEventListener('click', function (event) {
    if (event.target.closest && event.target.closest('.controls')) return;
    if (!results.hidden && !results.contains(event.target) && event.target !== input) hide();
  });
  document.addEventListener('keydown', function (event) {
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && (event.key === 'k' || event.key === 'K')) {
      event.preventDefault();
      input.focus();
      input.select();
      if (input.value.trim()) search(input.value);
      return;
    }
    var tag = document.activeElement && document.activeElement.tagName;
    if (event.key === '/' && tag !== 'INPUT' && tag !== 'TEXTAREA') {
      event.preventDefault();
      input.focus();
      input.select();
    }
  });
})();"#;

const STYLE: &str = r#":root {
    color-scheme: light;
    --bg: #f7f6f2;
    --panel: #efeee8;
    --text: #1f2320;
    --muted: #62675f;
    --line: #d8d7cf;
    --accent: #245b48;
    --accent-soft: #dce8e1;
    --code-bg: #eeede6;
    --code-text: #232823;
    --topbar: rgba(247, 246, 242, 0.94);
    --syn-kw: #b4541f;
    --syn-type: #1c6ca8;
    --syn-fn: #8a6516;
    --syn-str: #357a38;
    --syn-num: #9c4a25;
    --syn-com: #7d766c;
    --syn-op: #55504a;
}
html[data-theme="dark"] {
    color-scheme: dark;
    --bg: #16120f;
    --panel: #1d1815;
    --text: #ece5de;
    --muted: #a99c90;
    --line: #362c24;
    --accent: #e9a06b;
    --accent-soft: #3a2a1d;
    --code-bg: #100d0b;
    --code-text: #ece1d7;
    --topbar: rgba(22, 18, 15, 0.94);
    --syn-kw: #ff9e64;
    --syn-type: #82c7ff;
    --syn-fn: #e5c07b;
    --syn-str: #9ece6a;
    --syn-num: #f2b48c;
    --syn-com: #8a7d72;
    --syn-op: #b3a69a;
}
* { box-sizing: border-box; }
html { background: var(--bg); }
body {
    margin: 0;
    color: var(--text);
    background: var(--bg);
    font-family: ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    font-size: 16px;
    line-height: 1.65;
}
a { color: var(--accent); text-decoration-thickness: 1px; text-underline-offset: 2px; }
a:hover { filter: brightness(0.9); }
.topbar {
    position: sticky;
    top: 0;
    z-index: 10;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    padding: 0.65rem 1.25rem;
    border-bottom: 1px solid var(--line);
    background: var(--topbar);
    backdrop-filter: blur(8px);
}
.topbar-title { color: var(--text); font-size: 0.92rem; font-weight: 700; letter-spacing: -0.01em; text-decoration: none; }
.topbar-title:hover { color: var(--accent); }
.controls { display: flex; flex-wrap: wrap; gap: 0.5rem; }
.search { position: relative; flex: 1 1 18rem; max-width: 28rem; }
.search-input {
    width: 100%;
    padding: 0.4rem 0.6rem;
    border: 1px solid var(--line);
    border-radius: 6px;
    color: var(--text);
    background: var(--panel);
    font: inherit;
    font-size: 0.86rem;
}
.search-input:focus { outline: 2px solid var(--accent-soft); border-color: var(--accent); }
.search-results {
    position: absolute;
    top: calc(100% + 0.35rem);
    left: 0;
    right: 0;
    z-index: 30;
    max-height: min(70vh, 28rem);
    overflow-y: auto;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--bg);
    box-shadow: 0 16px 36px rgba(0, 0, 0, 0.22);
}
.search-result {
    display: flex;
    align-items: baseline;
    gap: 0.5rem;
    padding: 0.42rem 0.65rem;
    border-bottom: 1px solid var(--line);
    color: var(--text);
    text-decoration: none;
}
.search-result:last-child { border-bottom: 0; }
.search-result:hover, .search-result.active { background: var(--accent-soft); }
.search-result.private { opacity: 0.72; }
.search-kind {
    min-width: 2.2rem;
    color: var(--muted);
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 0.72rem;
}
.search-name { font-weight: 600; }
.search-module {
    margin-left: auto;
    color: var(--muted);
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 0.76rem;
}
.search-empty { padding: 0.65rem; color: var(--muted); font-size: 0.86rem; }
.toggle {
    padding: 0.35rem 0.65rem;
    border: 1px solid var(--line);
    border-radius: 6px;
    color: var(--text);
    background: var(--panel);
    font: inherit;
    font-size: 0.82rem;
    cursor: pointer;
}
.toggle:hover { border-color: var(--accent); color: var(--accent); }
.layout {
    display: grid;
    grid-template-columns: 16rem minmax(0, 52rem);
    gap: 3.2rem;
    max-width: 76rem;
    margin: 0 auto;
    padding: 2.1rem 1.5rem 5rem;
}
.sidebar { position: sticky; top: 4.4rem; align-self: start; max-height: calc(100vh - 5rem); overflow-y: auto; }
nav { display: flex; flex-direction: column; gap: 0.12rem; padding-left: 0.8rem; border-left: 1px solid var(--line); }
nav a { padding: 0.18rem 0; color: var(--muted); font-size: 0.9rem; text-decoration: none; }
nav a:hover { color: var(--text); }
nav a.active { color: var(--accent); font-weight: 650; }
.item-nav { margin-top: 1.1rem; }
.item-link { display: flex; gap: 0.38rem; align-items: baseline; }
.item-link.child { padding-left: 0.85rem; font-size: 0.84rem; }
.nav-kind { min-width: 2.4rem; color: var(--muted); font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.72rem; }
main { min-width: 0; }
main h1 { margin: 0 0 0.5rem; font-size: clamp(2rem, 5vw, 2.7rem); line-height: 1.1; letter-spacing: -0.035em; }
main h2 { margin: 2.4rem 0 0.55rem; padding-bottom: 0.3rem; border-bottom: 1px solid var(--line); font-size: 1.32rem; line-height: 1.25; letter-spacing: -0.015em; }
main h3 { margin: 1.75rem 0 0.45rem; font-size: 1.08rem; }
.lead, .note, .source-path, .path { color: var(--muted); }
.source-path { margin: 0 0 2.2rem; font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.86rem; }
.module-header { margin: 0 0 2.2rem; padding-bottom: 1.1rem; border-bottom: 1px solid var(--line); }
.module-header .module-meta { display: flex; flex-wrap: wrap; gap: 0.35rem 1.1rem; margin-top: 0.9rem; color: var(--muted); font-size: 0.82rem; }
.module-meta .module-license, .module-meta .module-copyright { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
.module-doc > :first-child { margin-top: 0; }
.module-doc > :last-child { margin-bottom: 0; }
.module-list { padding-left: 0; list-style: none; }
.module-list li { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 0.5rem 1rem; padding: 0.55rem 0; border-bottom: 1px solid var(--line); }
.module-list .path { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.82rem; }
.doc-item { position: relative; }
.doc-item.private h2 { opacity: 0.84; }
.kind { color: var(--muted); font-size: 0.72rem; font-weight: 500; letter-spacing: 0.05em; text-transform: uppercase; }
.badge { display: inline-block; margin: -0.2rem 0 0.65rem; padding: 0.08rem 0.38rem; border: 1px solid var(--line); border-radius: 999px; color: var(--muted); font-size: 0.72rem; }
pre { margin: 0.8rem 0; padding: 0.8rem 0.95rem; overflow-x: auto; border-radius: 6px; background: var(--code-bg); color: var(--code-text); font-size: 0.88rem; }
.signature { margin: 0.7rem 0; }
.signature code { padding: 0; background: transparent; color: inherit; }
code, pre, .member-name { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace; }
code { padding: 0.1em 0.28em; border-radius: 3px; background: var(--accent-soft); font-size: 0.9em; }
pre code { padding: 0; background: transparent; }
.tok-kw { color: var(--syn-kw); }
.tok-type { color: var(--syn-type); }
.tok-fn { color: var(--syn-fn); }
.tok-str { color: var(--syn-str); }
.tok-num { color: var(--syn-num); }
.tok-com { color: var(--syn-com); font-style: italic; }
.tok-op { color: var(--syn-op); }
.prose p, .prose ul { margin: 0.8rem 0; }
.prose li { margin: 0.25rem 0; }
.members { padding-left: 0; list-style: none; }
.members li { display: flex; flex-wrap: wrap; gap: 0.4rem 0.8rem; padding: 0.32rem 0; border-bottom: 1px dashed var(--line); }
.member-name { color: var(--accent); font-size: 0.9rem; }
.member-type { color: var(--muted); font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.85rem; }
.hide-private .private { display: none !important; }
@media (max-width: 820px) {
    .layout { display: block; padding: 1.3rem 1.1rem 3rem; }
    .sidebar { position: static; max-height: none; margin-bottom: 2rem; }
    nav { flex-direction: row; flex-wrap: wrap; gap: 0.18rem 1rem; padding-left: 0; border-left: 0; }
    .item-nav { display: none; }
    .topbar { align-items: flex-start; flex-wrap: wrap; }
    .search { order: 3; flex-basis: 100%; max-width: none; }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let serial = NEXT.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "ocelot-doc-{}-{}-{}-{}",
            name,
            std::process::id(),
            nanos,
            serial
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn renders_bullets_and_inline_code() {
        let lines = vec![
            "This does some:".to_string(),
            "    - Really".to_string(),
            "    - `Cool` stuff".to_string(),
            "    - Stuff".to_string(),
            String::new(),
            "You know?".to_string(),
        ];
        let html = render_doc_html(&lines);
        assert!(html.contains("<p>This does some:</p>"));
        assert!(html.contains("<ul>"));
        assert!(html.contains("<li>Really</li>"));
        assert!(html.contains("<code>Cool</code>"));
        assert!(html.contains("<p>You know?</p>"));
    }

    #[test]
    fn renders_code_blocks_with_highlighting_and_indentation() {
        let lines = vec![
            "Example:".to_string(),
            String::new(),
            "    fn f(x i32) i32:".to_string(),
            "        return x + 1".to_string(),
        ];
        let html = render_doc_html(&lines);
        assert!(html.contains("<pre><code>"));
        assert!(html.contains("<span class=\"tok-fn\">f</span>"));
        assert!(html.contains("\n    <span class=\"tok-kw\">return</span>"));
    }

    #[test]
    fn highlights_ocelot_tokens() {
        let html =
            highlight_code("export fn f(x i32) bool:\n    # note\n    return x == 42 and true");
        assert!(html.contains("<span class=\"tok-kw\">export</span>"));
        assert!(html.contains("<span class=\"tok-fn\">f</span>"));
        assert!(html.contains("<span class=\"tok-type\">i32</span>"));
        assert!(html.contains("<span class=\"tok-com\"># note</span>"));
        assert!(html.contains("<span class=\"tok-num\">42</span>"));
        assert!(html.contains("<span class=\"tok-op\">==</span>"));
    }

    #[test]
    fn extracts_only_doc_comments() {
        let source =
            "## Module docs\n# ordinary comment\nfn a():\n    ## Body docs\n    print(1)\n";
        let comments = extract_comments(source);
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].lines, vec!["Module docs"]);
        assert_eq!(comments[1].lines, vec!["Body docs"]);
    }

    #[test]
    fn output_folder_is_derived_from_input_name() {
        assert_eq!(
            output_dir_for(Path::new("examples/app.oc")),
            PathBuf::from("examples/app-docs")
        );
        assert_eq!(
            output_dir_for(Path::new("examples/lib")),
            PathBuf::from("examples/lib-docs")
        );
    }

    #[test]
    fn refuses_non_empty_output_folder() {
        let root = temp_dir("refuse");
        let source = root.join("app.oc");
        fs::write(&source, "fn main():\n    pass\n").unwrap();
        let output = root.join("app-docs");
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("keep.txt"), "important").unwrap();
        let error = generate(&source, false).unwrap_err();
        assert!(error.contains("non-empty folder"));
        assert!(output.join("keep.txt").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn generates_html_with_controls_and_markdown() {
        let root = temp_dir("generate");
        let source = root.join("app.oc");
        fs::write(
            &source,
            "export fn public_fn(value i32) i32:\n    ## Doubles `value`.\n    ##\n    ## - one\n    ## - two\n    return value * 2\n\nfn private_fn():\n    pass\n",
        )
        .unwrap();
        let output = generate(&source, true).unwrap();
        let html = fs::read_to_string(output.join("app.html")).unwrap();
        assert!(html.contains("public_fn"));
        assert!(html.contains("private_fn"));
        assert!(html.contains("<code>value</code>"));
        assert!(html.contains("<li>one</li>"));
        assert!(html.contains("id=\"theme-toggle\""));
        assert!(html.contains("id=\"private-toggle\""));
        assert!(html.contains("ocelot-docs-theme"));
        assert!(html.contains("ocelot-docs-private"));
        assert!(html.contains("hide-private"));
        assert!(html.contains("<a class=\"topbar-title\" href=\"index.html\">app.oc</a>"));
        assert!(!html.contains(">Ocelot docs</a>"));
        assert!(html.contains("<span class=\"tok-kw\">export</span>"));
        assert!(html.contains("<span class=\"tok-fn\">public_fn</span>"));
        assert!(html.contains("id=\"symbol-search\""));
        assert!(html.contains("aria-keyshortcuts=\"Control+K Meta+K\""));
        assert!(html.contains("event.metaKey"));
        assert!(html.contains("search-data.js"));
        let search = fs::read_to_string(output.join("search-data.js")).unwrap();
        assert!(search.contains("\"name\":\"public_fn\""));
        assert!(search.contains("\"module\":\"app\""));
        assert!(search.contains("\"anchor\":\"fn-public_fn\""));
        assert!(search.contains("\"signature\":\"export fn public_fn(value i32) i32\""));
        let markdown = fs::read_to_string(output.join("app.md")).unwrap();
        assert!(markdown.contains("# function public_fn"));
        assert!(markdown.contains("- one"));
        assert!(markdown.contains("Doubles `value`."));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn accepts_an_existing_empty_output_folder() {
        let root = temp_dir("empty-output");
        let source = root.join("app.oc");
        fs::write(&source, "fn main():\n    pass\n").unwrap();
        fs::create_dir_all(root.join("app-docs")).unwrap();
        let output = generate(&source, false).unwrap();
        assert!(output.join("app.html").exists());
        assert!(!output.join("app.md").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn docs_folder_must_be_empty_but_created_when_missing() {
        let root = temp_dir("create");
        let source = root.join("lib");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("a.oc"), "fn a():\n    pass\n").unwrap();
        fs::write(source.join("b.oc"), "fn b():\n    pass\n").unwrap();
        let output = generate(&source, false).unwrap();
        assert!(output.join("index.html").exists());
        assert!(output.join("a.html").exists());
        assert!(output.join("b.html").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn renders_file_metadata_above_items() {
        let root = temp_dir("metadata");
        let source = root.join("app.oc");
        fs::write(
            &source,
            "## A small module.\n##\n## SPDX-License-Identifier: GPL-3.0-only\n## (C) Alice, Bob - 2026\n\nexport type Widget:\n    ## A documented type.\n    name str\n\n## Doubles a value.\nexport fn double(value i32) i32:\n    return value * 2\n",
        )
        .unwrap();
        let output = generate(&source, true).unwrap();
        let html = fs::read_to_string(output.join("app.html")).unwrap();
        let header = html.find("<header class=\"module-header\">").unwrap();
        let first_item = html.find("<div class=\"items\">").unwrap();
        assert!(header < first_item);
        assert!(html.contains("<p>A small module.</p>"));
        assert!(html.contains("<span class=\"module-license\">SPDX-License-Identifier: GPL-3.0-only</span>"));
        assert!(html.contains("<span class=\"module-copyright\">(C) Alice, Bob - 2026</span>"));
        let double = html.find("id=\"fn-double\"").unwrap();
        let type_doc = html.find("<p>A documented type.</p>").unwrap();
        assert!(type_doc < double);
        assert!(!html[double..].contains("A small module."));
        let markdown = fs::read_to_string(output.join("app.md")).unwrap();
        assert!(markdown.contains("`SPDX-License-Identifier: GPL-3.0-only`"));
        assert!(markdown.contains("*(C) Alice, Bob - 2026*"));
        assert!(markdown.contains("A documented type."));
        let reference = library_reference(&root).unwrap();
        assert!(reference.contains("`SPDX-License-Identifier: GPL-3.0-only`"));
        assert!(reference.contains("A documented type."));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn keeps_trait_and_method_docs_separate() {
        let root = temp_dir("trait-docs");
        let source = root.join("app.oc");
        fs::write(
            &source,
            "export trait Show:\n    ## Values that can be shown.\n\n    ## Formats a value.\n    fn show(x Self) i32\n",
        )
        .unwrap();
        let output = generate(&source, false).unwrap();
        let html = fs::read_to_string(output.join("app.html")).unwrap();
        let trait_at = html.find("id=\"trait-show\"").unwrap();
        let method_at = html.find("id=\"fn-show\"").unwrap();
        let trait_text = &html[trait_at..method_at];
        assert!(trait_text.contains("Values that can be shown."));
        assert!(!trait_text.contains("Formats a value."));
        assert!(html[method_at..].contains("Formats a value."));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn documents_externs_and_respects_their_visibility() {
        let root = temp_dir("externs");
        let source = root.join("ffi.oc");
        fs::write(
            &source,
            r#"## Foreign bindings.

## Raw puts binding.
extern "C" fn puts(s str) i32 :: "puts"

extern "C":
    ## Square root.
    fn sqrt(x f64) f64 :: "sqrt"

    ## Cosine.
    fn cos(x f64) f64 :: "cos"

## Exported binding.
export extern "C" fn exported_one(x i32) i32 :: "exported_one"

export extern "C":
    ## Exported foo.
    fn exported_foo(x i32) i32 :: "exported_foo"

    ## Exported bar.
    fn exported_bar(x i32) i32 :: "exported_bar"
"#,
        )
        .unwrap();
        let output = generate(&source, true).unwrap();
        let html = fs::read_to_string(output.join("ffi.html")).unwrap();
        let section = |anchor: &str| {
            let id_at = html.find(&format!("id=\"{}\"", anchor)).unwrap();
            let start = html[..id_at].rfind("<section").unwrap();
            let end = html[start..]
                .find("</section>")
                .map(|offset| start + offset)
                .unwrap_or(html.len());
            &html[start..end]
        };

        assert!(section("fn-puts").contains("Raw puts binding."));
        assert!(section("fn-sqrt").contains("Square root."));
        assert!(!section("fn-sqrt").contains("Cosine."));
        assert!(section("fn-cos").contains("Cosine."));
        assert!(section("fn-puts").contains("doc-item private"));
        assert!(section("fn-sqrt").contains("doc-item private"));
        assert!(section("fn-exported_one").contains("Exported binding."));
        assert!(!section("fn-exported_one").contains("doc-item private"));
        assert!(section("fn-exported_foo").contains("Exported foo."));
        assert!(section("fn-exported_bar").contains("Exported bar."));
        assert!(!section("fn-exported_foo").contains("doc-item private"));
        assert!(!section("fn-exported_bar").contains("doc-item private"));

        let markdown = fs::read_to_string(output.join("ffi.md")).unwrap();
        assert!(markdown.contains("## external function puts"));
        assert!(markdown.contains("_private_"));
        assert!(markdown.contains("Raw puts binding."));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn renders_a_sorted_library_reference() {
        let root = temp_dir("library");
        fs::create_dir_all(root.join("widgets")).unwrap();
        fs::create_dir_all(root.join("core")).unwrap();
        fs::write(
            root.join("widgets/mod.oc"),
            "## Widget helpers.\n\nexport fn make_widget() i32:\n    return 1\n\nfn hidden_widget():\n    pass\n",
        )
        .unwrap();
        fs::write(
            root.join("core/mod.oc"),
            "export fn core_value() i32:\n    return 0\n",
        )
        .unwrap();
        let text = library_reference(&root).unwrap();
        assert!(text.contains("# Standard Library"));
        let core = text.find("## std/core").unwrap();
        let widgets = text.find("## std/widgets").unwrap();
        assert!(core < widgets);
        assert!(text.contains("### function make_widget"));
        assert!(text.contains("Widget helpers."));
        assert!(!text.contains("hidden_widget"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn renders_a_sorted_library_reference_as_asciidoc() {
        let root = temp_dir("library-adoc");
        fs::create_dir_all(root.join("widgets")).unwrap();
        fs::create_dir_all(root.join("core")).unwrap();
        fs::write(
            root.join("widgets/mod.oc"),
            "## Widget helpers.\n\nexport fn make_widget() i32:\n    return 1\n\nfn hidden_widget():\n    pass\n",
        )
        .unwrap();
        fs::write(
            root.join("core/mod.oc"),
            "export fn core_value() i32:\n    return 0\n",
        )
        .unwrap();
        let text = library_reference_adoc(&root).unwrap();
        assert!(text.starts_with("[[standard-library]]\n== Standard Library"));
        let core = text.find("=== std/core").unwrap();
        let widgets = text.find("=== std/widgets").unwrap();
        assert!(core < widgets);
        assert!(text.contains("==== function make_widget"));
        assert!(text.contains("[source,ocelot]\n----"));
        assert!(!text.contains("hidden_widget"));
        let _ = fs::remove_dir_all(root);
    }
}
