//! A light outline of Python and Rust: definitions and their lines.

use tree_sitter::{Node, Parser};

/// `None` for other languages.
pub fn outline(path: &str, source: &str) -> Option<Vec<String>> {
    let python = path.ends_with(".py");
    if !python && !path.ends_with(".rs") {
        return None;
    }
    let mut parser = Parser::new();
    let language = if python {
        tree_sitter_python::LANGUAGE.into()
    } else {
        tree_sitter_rust::LANGUAGE.into()
    };
    parser.set_language(&language).ok()?;
    let tree = parser.parse(source, None)?;
    let mut items = Vec::new();
    walk(tree.root_node(), source, 0, &mut items);
    Some(items)
}

fn walk(node: Node, source: &str, depth: usize, items: &mut Vec<String>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = match child.kind() {
            "function_definition" => "def",
            "class_definition" => "class",
            "function_item" => "fn",
            "struct_item" => "struct",
            "enum_item" => "enum",
            "trait_item" => "trait",
            "impl_item" => "impl",
            "mod_item" => "mod",
            "decorated_definition" | "block" | "declaration_list" => {
                walk(child, source, depth, items);
                continue;
            }
            _ => continue,
        };
        let name = child
            .child_by_field_name("name")
            .or_else(|| child.child_by_field_name("type"))
            .and_then(|n| n.utf8_text(source.as_bytes()).ok())
            .unwrap_or("?");
        // Rust test modules say nothing about what the code is for.
        if kind == "mod" && name == "tests" {
            continue;
        }
        items.push(format!(
            "{}{kind} {name}:{}",
            "  ".repeat(depth),
            child.start_position().row + 1
        ));
        // Look inside containers, not inside function bodies.
        if matches!(kind, "class" | "impl" | "trait" | "mod") && depth < 1 {
            if let Some(body) = child.child_by_field_name("body") {
                walk(body, source, depth + 1, items);
            }
        }
    }
}
