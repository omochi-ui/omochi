//! Inline styles shared by native adapters. Only text is passed to the host.
use markdown::{ParseOptions, mdast::Node};
use serde::Serialize;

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

fn visit(node: &Node, mut style: TextStyle, runs: &mut Vec<TextRun>) {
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
            visit(child, style, runs);
        }
    } else {
        append(runs, &node.to_string(), style);
    }
}

pub fn text_runs(source: &str) -> Vec<TextRun> {
    let mut runs = Vec::new();
    match markdown::to_mdast(source, &ParseOptions::gfm()) {
        Ok(root) => visit(&root, TextStyle::default(), &mut runs),
        Err(_) => append(&mut runs, source, TextStyle::default()),
    }
    runs
}
