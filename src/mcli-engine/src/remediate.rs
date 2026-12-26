//! Turn matches into edits, and edits into new content.

use std::ops::Range;
use std::time::Instant;

use serde::Deserialize;
use tree_sitter::{Node, Tree};

use crate::treesitter::Grammar;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

pub(crate) enum Fix {
    Template {
        capture: String,
        template: String,
        imports: Vec<String>,
    },
    /// The golden pack's form: concatenated values become query parameters.
    Parameterize { placeholder: String },
}

#[derive(Deserialize)]
struct Raw {
    capture: Option<String>,
    replace_template: Option<String>,
    #[serde(default)]
    add_imports: Vec<String>,
    action: Option<String>,
    placeholder: Option<String>,
}

/// The `{{name}}` parts of a template, as (text before, name).
fn holes(template: &str) -> (Vec<(&str, &str)>, &str) {
    let mut parts = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        let Some(close) = rest[open + 2..].find("}}") else {
            break;
        };
        parts.push((&rest[..open], rest[open + 2..open + 2 + close].trim()));
        rest = &rest[open + close + 4..];
    }
    (parts, rest)
}

impl Fix {
    pub fn parse(text: &str, captures: &[&str]) -> Result<Self, String> {
        let raw: Raw =
            serde_norway::from_str(text).map_err(|e| format!("unreadable remediation: {e}"))?;
        if let Some(action) = raw.action {
            return match action.as_str() {
                "parameterize_concatenation" => Ok(Self::Parameterize {
                    placeholder: raw.placeholder.unwrap_or_else(|| "$n".into()),
                }),
                _ => Err(format!("remediation action `{action}` is not supported")),
            };
        }
        let (Some(capture), Some(template)) = (raw.capture, raw.replace_template) else {
            return Err("a remediation needs `capture` and `replace_template`".into());
        };
        let capture = capture.trim_start_matches('@').to_owned();
        let unknown = |name: &&str| !captures.contains(name);
        if let Some(name) = holes(&template)
            .0
            .iter()
            .map(|(_, name)| *name)
            .chain([capture.as_str()])
            .find(unknown)
        {
            return Err(format!("the query has no capture `{name}`"));
        }
        Ok(Self::Template {
            capture,
            template,
            imports: raw.add_imports,
        })
    }

    pub fn imports(&self) -> &[String] {
        match self {
            Self::Template { imports, .. } => imports,
            Self::Parameterize { .. } => &[],
        }
    }

    /// The edit for one match; `None` when it cannot be fixed safely.
    pub fn edit<'t>(
        &self,
        violation: Node<'t>,
        captured: &impl Fn(&str) -> Option<Node<'t>>,
        text: &str,
    ) -> Option<Edit> {
        match self {
            Self::Template {
                capture, template, ..
            } => {
                let target = match capture.as_str() {
                    "violation" => violation,
                    name => captured(name).unwrap_or(violation),
                };
                let (parts, tail) = holes(template);
                let mut out = String::new();
                for (before, name) in parts {
                    out.push_str(before);
                    let node = captured(name).or((name == "violation").then_some(violation))?;
                    out.push_str(&text[node.byte_range()]);
                }
                out.push_str(tail);
                Some(Edit {
                    range: target.byte_range(),
                    text: out,
                })
            }
            Self::Parameterize { placeholder } => parameterize(violation, placeholder, text),
        }
    }
}

enum Operand<'t> {
    Literal(Node<'t>),
    Value(Node<'t>),
}

/// The operands of a `+` chain, left to right.
fn operands<'t>(node: Node<'t>, text: &str, out: &mut Vec<Operand<'t>>) -> Option<()> {
    if out.len() > 64 {
        return None;
    }
    let plus = node
        .child_by_field_name("operator")
        .is_some_and(|o| &text[o.byte_range()] == "+");
    match node.kind() {
        "binary_expression" if plus => {
            operands(node.child_by_field_name("left")?, text, out)?;
            operands(node.child_by_field_name("right")?, text, out)?;
        }
        "string" | "interpreted_string_literal" => out.push(Operand::Literal(node)),
        // Literals this cannot rewrite; treating one as a value would be wrong.
        "template_string" | "raw_string_literal" => return None,
        _ => out.push(Operand::Value(node)),
    }
    Some(())
}

/// Whether a parameter may follow this SQL: a value position, not a name.
fn takes_value(sql: &str) -> bool {
    let sql = sql.trim_end();
    if sql.ends_with(['=', '<', '>', '(', ',']) {
        return true;
    }
    let word = sql
        .rsplit(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();
    ["like", "limit", "offset"]
        .iter()
        .any(|k| word.eq_ignore_ascii_case(k))
}

/// `f("a = '" + x + "'")` becomes `f("a = $1", [x])`, or `f("a = $1", x)` in Go.
fn parameterize(node: Node, placeholder: &str, text: &str) -> Option<Edit> {
    let go = match node.kind() {
        "binary_expression" => node.parent().filter(|p| p.kind() == "argument_list"),
        _ => None,
    };
    let call = go.or_else(|| node.parent().filter(|p| p.kind() == "arguments"))?;
    let mut walk = call.walk();
    if call.named_children(&mut walk).count() != 1 {
        return None;
    }
    let mut parts = Vec::new();
    operands(node, text, &mut parts)?;

    let mut sql = String::new();
    let mut values = Vec::new();
    let mut quote = None;
    // The quote a value was wrapped in, which the next literal must close.
    let mut open = None;
    let mut after_value = false;
    for part in parts {
        match part {
            Operand::Literal(node) => {
                let raw = &text[node.byte_range()];
                let mine = raw.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                let mut body = raw.strip_prefix(mine)?.strip_suffix(mine)?;
                let outer = *quote.get_or_insert(mine);
                if body.contains(['\\', '$', '?']) || body.contains(outer) {
                    return None;
                }
                if let Some(q) = open.take() {
                    body = body.strip_prefix(q)?;
                }
                sql.push_str(body);
                after_value = false;
            }
            Operand::Value(node) => {
                quote?;
                if after_value {
                    return None;
                }
                if sql.ends_with('\'') {
                    sql.pop();
                    open = Some('\'');
                }
                // Inside a quoted SQL string a placeholder is just text.
                if !sql.matches('\'').count().is_multiple_of(2) || !takes_value(&sql) {
                    return None;
                }
                values.push(&text[node.byte_range()]);
                let number = values.len().to_string();
                sql.push_str(&placeholder.replace("$n", &format!("${number}")));
                after_value = true;
            }
        }
    }
    if open.is_some() || values.is_empty() {
        return None;
    }
    let quote = quote?;
    let values = values.join(", ");
    let text = if go.is_some() {
        format!("{quote}{sql}{quote}, {values}")
    } else {
        format!("{quote}{sql}{quote}, [{values}]")
    };
    Some(Edit {
        range: node.byte_range(),
        text,
    })
}

/// `accepted` and `more` together, or `None` if any two overlap.
pub(crate) fn merge(accepted: &[Edit], more: Vec<Edit>) -> Option<Vec<Edit>> {
    let mut all = accepted.to_vec();
    all.extend(more);
    all.sort_by_key(|e| (e.range.start, e.range.end));
    all.windows(2)
        .all(|w| w[0].range.end <= w[1].range.start && w[0].range.start != w[1].range.start)
        .then_some(all)
}

/// Syntax errors and missing tokens.
pub(crate) fn errors(tree: &Tree) -> usize {
    if !tree.root_node().has_error() {
        return 0;
    }
    let mut cursor = tree.walk();
    let mut count = 0;
    loop {
        let node = cursor.node();
        count += usize::from(node.is_error() || node.is_missing());
        if node.has_error() && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return count;
            }
        }
    }
}

/// `text` with `edits` made and any missing `imports` added.
pub(crate) fn rewrite(
    text: &str,
    edits: &[Edit],
    imports: &[&str],
    grammar: Grammar,
    tree: &Tree,
    deadline: Instant,
) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let root = tree.root_node();
    let mut walk = root.walk();
    let top: Vec<Node> = root.named_children(&mut walk).collect();
    let is_import = |n: &&Node| {
        matches!(
            n.kind(),
            "import_statement"
                | "import_from_statement"
                | "future_import_statement"
                | "import_declaration"
        )
    };
    let existing: Vec<&str> = top
        .iter()
        .filter(is_import)
        .map(|n| &text[n.byte_range()])
        .collect();

    let mut lines: Vec<String> = Vec::new();
    for import in imports {
        let import = import.trim();
        let (line, present) = if grammar == Grammar::Go {
            let spec = import.strip_prefix("import ").unwrap_or(import).trim();
            (
                format!("import {spec}"),
                existing.iter().any(|e| e.contains(spec)),
            )
        } else {
            let bare = |s: &str| s.trim().trim_end_matches(';').to_owned();
            (
                import.to_owned(),
                existing.iter().any(|e| bare(e) == bare(import)),
            )
        };
        if !present && !lines.contains(&line) {
            lines.push(line);
        }
    }

    let mut edits = edits.to_vec();
    if !lines.is_empty() {
        // After the last import, else after what must stay first.
        let anchor = top.iter().rev().find(is_import).or_else(|| {
            top.first().filter(|n| match grammar {
                Grammar::Go => n.kind() == "package_clause",
                Grammar::Python => n.kind() == "comment" || is_docstring(n),
                _ => n.kind() == "hash_bang_line",
            })
        });
        let at = anchor.map_or(0, |n| {
            text[n.end_byte()..]
                .find('\n')
                .map_or(text.len(), |i| n.end_byte() + i + 1)
        });
        let mut block = lines.join(newline);
        block.push_str(newline);
        if at == text.len() && at > 0 && !text.ends_with('\n') {
            block.insert_str(0, newline);
        }
        edits = merge(
            &edits,
            vec![Edit {
                range: at..at,
                text: block,
            }],
        )?;
    }

    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for edit in edits {
        out.push_str(text.get(from..edit.range.start)?);
        out.push_str(&edit.text);
        from = edit.range.end;
    }
    out.push_str(text.get(from..)?);
    Some(out)
}

fn is_docstring(node: &Node) -> bool {
    node.kind() == "expression_statement"
        && node.named_child(0).is_some_and(|c| c.kind() == "string")
}
