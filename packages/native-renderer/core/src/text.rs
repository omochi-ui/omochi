//! Inline styles shared by native adapters. Only text is passed to the host.
use markdown::{ParseOptions, mdast::Node};
use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;

/// A2UI DynamicString coercion belongs at the consuming property, not in
/// expression evaluation: the same binding may also supply typed event data.
pub(super) fn dynamic_string(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(Cow::Borrowed(text)),
        Value::Number(number) => {
            let n = number.as_f64()?;
            // ECMAScript uses decimal notation from 1e-6 up to (but not
            // including) 1e21, and prints either sign of zero as "0".
            Some(Cow::Owned(if n == 0. {
                "0".into()
            } else if n.abs() >= 1e21 {
                format!("{n:e}").replace('e', "e+")
            } else if n.abs() < 1e-6 {
                format!("{n:e}")
            } else {
                n.to_string()
            }))
        }
        _ => Some(Cow::Owned(value.to_string())),
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TextRun {
    pub text: String,
    #[serde(flatten)]
    pub style: TextStyle,
}

fn append(runs: &mut Vec<TextRun>, text: &str, style: TextStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut().filter(|last| last.style == style) {
        last.text.push_str(text);
    } else {
        runs.push(TextRun {
            text: text.into(),
            style,
        });
    }
}

fn visit(node: &Node, mut style: TextStyle, list_depth: usize, runs: &mut Vec<TextRun>) {
    match node {
        Node::Strong(_) | Node::Heading(_) => style.bold = true,
        Node::Emphasis(_) => style.italic = true,
        Node::Delete(_) => style.strike = true,
        Node::Code(_) | Node::InlineCode(_) => style.code = true,
        Node::ListItem(item) => {
            if let Some(checked) = item.checked {
                append(runs, if checked { "[x] " } else { "[ ] " }, style);
            }
        }
        Node::FootnoteReference(note) => {
            return append(runs, &format!("[^{}]", note.identifier), style);
        }
        Node::FootnoteDefinition(note) => {
            append(runs, &format!("[^{}]: ", note.identifier), style);
        }
        Node::ThematicBreak(_) => return append(runs, "───", style),
        Node::Break(_) => return append(runs, "\n", style),
        Node::Image(image) => return append(runs, &image.alt, style),
        Node::ImageReference(image) => return append(runs, &image.alt, style),
        _ => {}
    }
    if matches!(node, Node::Blockquote(_)) {
        let mut quoted = Vec::new();
        visit_children(node, style, list_depth, &mut quoted);
        let mut start_of_line = true;
        for run in quoted {
            for line in run.text.split_inclusive('\n') {
                if start_of_line {
                    append(runs, "> ", style);
                }
                append(runs, line, run.style);
                start_of_line = line.ends_with('\n');
            }
        }
    } else if node.children().is_some() {
        visit_children(node, style, list_depth, runs);
    } else {
        append(runs, &node.to_string(), style);
    }
}

fn visit_children(node: &Node, style: TextStyle, list_depth: usize, runs: &mut Vec<TextRun>) {
    if let Some(children) = node.children() {
        for (i, child) in children
            .iter()
            .filter(|child| !matches!(child, Node::Definition(_)))
            .enumerate()
        {
            if i > 0
                && matches!(
                    node,
                    Node::Root(_)
                        | Node::FootnoteDefinition(_)
                        | Node::Blockquote(_)
                        | Node::ListItem(_)
                        | Node::List(_)
                        | Node::Table(_)
                )
            {
                append(runs, "\n", style);
            }
            if i > 0 && matches!(node, Node::TableRow(_)) {
                append(runs, " | ", style);
            }
            if let Node::List(list) = node {
                for _ in 0..list_depth {
                    append(runs, "  ", style);
                }
                if list.ordered {
                    append(
                        runs,
                        &format!("{}. ", list.start.unwrap_or(1) as usize + i),
                        style,
                    );
                } else {
                    append(runs, "• ", style);
                }
            }
            visit(
                child,
                style,
                list_depth + usize::from(matches!(node, Node::List(_))),
                runs,
            );
        }
    }
}

/// Respect the producer's plain-text override for logs and command output.
pub fn component_text_runs(props: &Value) -> Vec<TextRun> {
    let text = dynamic_string(&props["text"]).unwrap_or_default();
    if props["omochiMarkdown"] == false {
        return vec![TextRun {
            text: text.into(),
            style: TextStyle::default(),
        }];
    }
    text_runs(&text)
}

pub fn text_runs(source: &str) -> Vec<TextRun> {
    let mut runs = Vec::new();
    match markdown::to_mdast(source, &ParseOptions::gfm()) {
        Ok(root) => visit(&root, TextStyle::default(), 0, &mut runs),
        Err(_) => append(&mut runs, source, TextStyle::default()),
    }
    runs
}
