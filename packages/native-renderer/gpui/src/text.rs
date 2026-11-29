//! Paint Markdown inside the native text element so it inherits the label's
//! font and color, including inside buttons. Embedded URLs remain inert.
use gpui::{FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, StyledText, px};
use markdown::{ParseOptions, mdast::Node};
use std::ops::Range;

#[derive(Default)]
struct Label {
    text: String,
    runs: Vec<(Range<usize>, HighlightStyle)>,
}

impl Label {
    fn append(&mut self, node: &Node, mut style: HighlightStyle) {
        match node {
            Node::Strong(_) | Node::Heading(_) => style.font_weight = Some(FontWeight::BOLD),
            Node::Emphasis(_) => style.font_style = Some(FontStyle::Italic),
            Node::Delete(_) => {
                style.strikethrough = Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                })
            }
            Node::Break(_) => self.text.push('\n'),
            Node::Image(image) => self.text.push_str(&image.alt),
            Node::ImageReference(image) => self.text.push_str(&image.alt),
            Node::List(list) => {
                for (i, child) in list.children.iter().enumerate() {
                    if i > 0 {
                        self.text.push('\n');
                    }
                    if list.ordered {
                        self.text
                            .push_str(&format!("{}. ", list.start.unwrap_or(1) as usize + i));
                    } else {
                        self.text.push_str("• ");
                    }
                    self.append(child, style);
                }
                return;
            }
            _ => {}
        }
        if let Some(children) = node.children() {
            let block = matches!(
                node,
                Node::Root(_) | Node::Blockquote(_) | Node::ListItem(_)
            );
            for (i, child) in children.iter().enumerate() {
                if i > 0 && block {
                    self.text.push('\n');
                }
                self.append(child, style);
            }
        } else {
            let start = self.text.len();
            self.text.push_str(&node.to_string());
            if style != HighlightStyle::default() && self.text.len() > start {
                self.runs.push((start..self.text.len(), style));
            }
        }
    }
}

pub(super) fn formatted(source: &str) -> StyledText {
    let Ok(root) = markdown::to_mdast(source, &ParseOptions::gfm()) else {
        return StyledText::new(source.to_owned());
    };
    let mut label = Label::default();
    label.append(&root, HighlightStyle::default());
    StyledText::new(label.text).with_highlights(label.runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_emphasis_has_disjoint_utf8_byte_ranges() {
        let root = markdown::to_mdast(
            "**日 *月***\n\n![夕](https://example.test/image)",
            &ParseOptions::gfm(),
        )
        .unwrap();
        let mut label = Label::default();
        label.append(&root, HighlightStyle::default());
        assert_eq!(label.text, "日 月\n夕");
        assert_eq!(label.runs[0].0, 0..4);
        assert_eq!(label.runs[1].0, 4..7);
        assert_eq!(label.runs[1].1.font_style, Some(FontStyle::Italic));
    }
}
