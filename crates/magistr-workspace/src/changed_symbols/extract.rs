use tree_sitter::{Node, Parser};

use crate::langs::WbLang;

/// One symbol extracted for signature/body comparison across snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedSymbol {
    pub name: String,
    pub kind: String,
    pub detail: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub signature: String,
    pub body: Option<String>,
}

/// Language id for files whose grammar supports symbol extraction (all 12
/// symbol-bearing bundled languages; excludes `"json"`).
pub(crate) fn symbol_language(path: &str) -> Option<&'static str> {
    match crate::source_language::language(path)? {
        "json" => None,
        other => Some(other),
    }
}

/// Parse `source` with `lang_id` and extract symbols with signature/body splits.
/// Returns `None` if `lang_id` is not a bundled language or parsing fails.
pub(crate) fn extract_symbols(lang_id: &str, source: &str) -> Option<Vec<ExtractedSymbol>> {
    let lang = WbLang::get(lang_id)?;
    let mut parser = Parser::new();
    parser.set_language(&lang.ts_language()).ok()?;
    let tree = parser.parse(source, None)?;

    let id = lang.id();
    let mut symbols = Vec::new();
    let mut cursor = tree.root_node().walk();
    let mut descending = true;
    loop {
        if descending {
            visit(id, cursor.node(), source, &mut symbols);
        }
        if (descending && cursor.goto_first_child()) || cursor.goto_next_sibling() {
            descending = true;
        } else if cursor.goto_parent() {
            descending = false;
        } else {
            break;
        }
    }
    Some(symbols)
}

fn visit(lang: &str, node: Node, source: &str, out: &mut Vec<ExtractedSymbol>) {
    if lang == "rust" {
        match node.kind() {
            "impl_item" | "trait_item" => rust_qualified_members(node, source, out),
            _ => {}
        }
        if is_inside_impl(node) {
            return;
        }
    }
    if let Some(kind) = symbol_kind(lang, node.kind()) {
        let declares = !requires_body(node.kind()) || node.child_by_field_name("body").is_some();
        if declares && let Some(name) = symbol_name(lang, node, source) {
            out.push(build_symbol(lang, node, kind, name, None, source, None));
        }
    } else if let Some(symbol) = js_function_declarator(lang, node, source) {
        out.push(symbol);
    }
}

fn symbol_kind(lang: &str, node_kind: &str) -> Option<&'static str> {
    let kind = match (lang, node_kind) {
        ("bash", "function_definition") => "function",
        ("c" | "cpp", "function_definition") => "function",
        ("c" | "cpp", "struct_specifier" | "union_specifier") => "struct",
        ("c" | "cpp", "enum_specifier") => "enum",
        ("c" | "cpp", "type_definition") => "type",
        ("cpp", "class_specifier") => "class",
        ("cpp", "namespace_definition") => "namespace",
        ("csharp", "class_declaration" | "record_declaration") => "class",
        ("csharp", "interface_declaration") => "interface",
        ("csharp", "struct_declaration") => "struct",
        ("csharp", "enum_declaration") => "enum",
        ("csharp", "method_declaration" | "constructor_declaration") => "method",
        ("csharp", "namespace_declaration" | "file_scoped_namespace_declaration") => "namespace",
        ("go", "function_declaration") => "function",
        ("go", "method_declaration") => "method",
        ("go", "type_spec") => "type",
        ("java", "class_declaration" | "record_declaration") => "class",
        ("java", "interface_declaration") => "interface",
        ("java", "enum_declaration") => "enum",
        ("java", "method_declaration" | "constructor_declaration") => "method",
        ("javascript" | "typescript" | "tsx", "function_declaration") => "function",
        ("javascript" | "typescript" | "tsx", "generator_function_declaration") => "function",
        ("javascript" | "typescript" | "tsx", "class_declaration") => "class",
        ("javascript" | "typescript" | "tsx", "method_definition") => "method",
        ("typescript" | "tsx", "interface_declaration") => "interface",
        ("typescript" | "tsx", "type_alias_declaration") => "type",
        ("typescript" | "tsx", "enum_declaration") => "enum",
        ("typescript" | "tsx", "abstract_class_declaration") => "class",
        ("python", "function_definition") => "function",
        ("python", "class_definition") => "class",
        ("ruby", "method" | "singleton_method") => "method",
        ("ruby", "class") => "class",
        ("ruby", "module") => "module",
        ("rust", "function_item") => "function",
        ("rust", "struct_item") => "struct",
        ("rust", "enum_item") => "enum",
        ("rust", "trait_item") => "trait",
        ("rust", "mod_item") => "module",
        ("rust", "const_item" | "static_item") => "const",
        ("rust", "type_item") => "type",
        ("rust", "macro_definition") => "macro",
        _ => return None,
    };
    Some(kind)
}

fn requires_body(node_kind: &str) -> bool {
    matches!(
        node_kind,
        "struct_specifier" | "union_specifier" | "enum_specifier" | "class_specifier"
    )
}

fn text_of(node: Node, source: &str) -> Option<String> {
    node.utf8_text(source.as_bytes())
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn declarator_name(node: Node, source: &str) -> Option<String> {
    let mut current = node.child_by_field_name("declarator")?;
    loop {
        match current.kind() {
            "identifier"
            | "field_identifier"
            | "type_identifier"
            | "qualified_identifier"
            | "operator_name"
            | "destructor_name" => return text_of(current, source),
            "function_declarator"
            | "pointer_declarator"
            | "array_declarator"
            | "parenthesized_declarator"
            | "reference_declarator"
            | "init_declarator" => {
                current = current
                    .child_by_field_name("declarator")
                    .or_else(|| current.named_child(0))?;
            }
            _ => return None,
        }
    }
}

fn symbol_name(lang: &str, node: Node, source: &str) -> Option<String> {
    match (lang, node.kind()) {
        ("c" | "cpp", "function_definition" | "type_definition") => declarator_name(node, source),
        _ => node
            .child_by_field_name("name")
            .and_then(|child| text_of(child, source)),
    }
}

fn js_function_declarator(lang: &str, node: Node, source: &str) -> Option<ExtractedSymbol> {
    if !matches!(lang, "javascript" | "typescript" | "tsx") {
        return None;
    }
    if node.kind() != "variable_declarator" {
        return None;
    }
    let value = node.child_by_field_name("value")?;
    if !matches!(
        value.kind(),
        "arrow_function" | "function_expression" | "function" | "generator_function"
    ) {
        return None;
    }
    let name = node
        .child_by_field_name("name")
        .and_then(|child| text_of(child, source))?;
    let body = value.child_by_field_name("body");
    Some(build_symbol(
        lang, node, "function", name, None, source, body,
    ))
}

fn impl_type_name(node: Node, source: &str) -> Option<String> {
    let ty = node.child_by_field_name("type")?;
    let base = match ty.kind() {
        "generic_type" => ty.child_by_field_name("type").unwrap_or(ty),
        _ => ty,
    };
    let text = text_of(base, source)?;
    Some(text.split('<').next().unwrap_or(&text).trim().to_string())
}

fn impl_trait_name(node: Node, source: &str) -> Option<String> {
    let tr = node.child_by_field_name("trait")?;
    let text = text_of(tr, source)?;
    Some(text.split('<').next().unwrap_or(&text).trim().to_string())
}

fn rust_qualified_members(node: Node, source: &str, out: &mut Vec<ExtractedSymbol>) {
    let (owner, trait_name) = match node.kind() {
        "impl_item" => {
            let Some(type_name) = impl_type_name(node, source) else {
                return;
            };
            (type_name, impl_trait_name(node, source))
        }
        _ => {
            let Some(name) = node
                .child_by_field_name("name")
                .and_then(|child| text_of(child, source))
            else {
                return;
            };
            (name, None)
        }
    };
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        let kind = match member.kind() {
            "function_item" | "function_signature_item" => "method",
            "const_item" => "const",
            "type_item" | "associated_type" => "type",
            _ => continue,
        };
        let Some(name) = member
            .child_by_field_name("name")
            .and_then(|child| text_of(child, source))
        else {
            continue;
        };
        out.push(build_symbol(
            "rust",
            member,
            kind,
            format!("{owner}::{name}"),
            trait_name.clone(),
            source,
            None,
        ));
    }
}

fn is_inside_impl(node: Node) -> bool {
    node.parent()
        .filter(|parent| parent.kind() == "declaration_list")
        .and_then(|parent| parent.parent())
        .is_some_and(|grand| matches!(grand.kind(), "impl_item" | "trait_item"))
}

fn build_symbol(
    lang: &str,
    node: Node,
    kind: &'static str,
    name: String,
    detail: Option<String>,
    source: &str,
    body_override: Option<Node>,
) -> ExtractedSymbol {
    let (signature, body) = split_signature_and_body(lang, node, kind, body_override, source);
    ExtractedSymbol {
        name,
        kind: kind.to_owned(),
        detail,
        start_line: u32::try_from(node.start_position().row + 1).unwrap_or(u32::MAX),
        end_line: u32::try_from(node.end_position().row + 1).unwrap_or(u32::MAX),
        signature,
        body,
    }
}

fn allows_body_split(kind: &str) -> bool {
    matches!(
        kind,
        "function" | "method" | "class" | "module" | "namespace" | "trait"
    )
}

fn split_signature_and_body(
    lang: &str,
    node: Node,
    kind: &str,
    body_override: Option<Node>,
    source: &str,
) -> (String, Option<String>) {
    if !allows_body_split(kind) {
        return (
            slice_trimmed(source, node.start_byte(), node.end_byte()),
            None,
        );
    }
    if let Some(body) = find_body_node(lang, node, body_override)
        && body.start_byte() >= node.start_byte()
        && body.end_byte() <= node.end_byte()
    {
        let sig_end = match lang {
            "python" => python_colon_end(node, body.start_byte()).unwrap_or(body.start_byte()),
            "ruby" => ruby_header_end(node, body.start_byte()).unwrap_or(body.start_byte()),
            _ => body.start_byte(),
        };
        return (
            slice_trimmed(source, node.start_byte(), sig_end),
            Some(slice_trimmed(source, sig_end, body.end_byte())),
        );
    }
    if lang == "ruby"
        && let Some(split) = split_empty_ruby_body(node, source)
    {
        return split;
    }
    (
        slice_trimmed(source, node.start_byte(), node.end_byte()),
        None,
    )
}

fn python_colon_end(node: Node, body_start: usize) -> Option<usize> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| child.kind() == ":" && child.end_byte() <= body_start)
        .last()
        .map(|colon| colon.end_byte())
}

fn find_body_node<'a>(
    lang: &str,
    node: Node<'a>,
    body_override: Option<Node<'a>>,
) -> Option<Node<'a>> {
    if let Some(body) = body_override.or_else(|| node.child_by_field_name("body")) {
        return Some(body);
    }
    let mut cursor = node.walk();
    match lang {
        "ruby" => node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "body_statement"),
        "bash" => node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "compound_statement"),
        "csharp" => node
            .named_children(&mut cursor)
            .find(|child| child.kind() == "arrow_expression_clause"),
        _ => None,
    }
}

fn ruby_header_end(node: Node, limit: usize) -> Option<usize> {
    if !matches!(
        node.kind(),
        "method" | "singleton_method" | "class" | "module"
    ) {
        return None;
    }
    let mut header_end = node.start_byte();
    let mut header_cursor = node.walk();
    for child in node.children(&mut header_cursor) {
        if child.start_byte() >= limit {
            break;
        }
        if matches!(
            child.kind(),
            "def"
                | "class"
                | "module"
                | "identifier"
                | "constant"
                | "scope_resolution"
                | "method_parameters"
                | "superclass"
                | "self"
                | "."
                | "::"
        ) || Some(child.id()) == node.child_by_field_name("name").map(|n| n.id())
            || Some(child.id()) == node.child_by_field_name("parameters").map(|n| n.id())
            || Some(child.id()) == node.child_by_field_name("superclass").map(|n| n.id())
        {
            header_end = header_end.max(child.end_byte());
        }
    }
    (header_end > node.start_byte() && header_end <= limit).then_some(header_end)
}

fn split_empty_ruby_body(node: Node, source: &str) -> Option<(String, Option<String>)> {
    let mut cursor = node.walk();
    let end_tok = node
        .children(&mut cursor)
        .filter(|child| child.kind() == "end")
        .last()?;
    let header_end = ruby_header_end(node, end_tok.start_byte())?;
    Some((
        slice_trimmed(source, node.start_byte(), header_end),
        Some(slice_trimmed(source, header_end, end_tok.start_byte())),
    ))
}

fn slice_trimmed(source: &str, start: usize, end: usize) -> String {
    source
        .get(start..end)
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}
