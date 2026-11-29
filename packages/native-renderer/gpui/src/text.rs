use gpui::{FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, StyledText, px};
use omochi_renderer_core::text_runs;

pub(super) fn formatted(source: &str) -> StyledText {
    let (text, highlights) = label(source);
    StyledText::new(text).with_highlights(highlights)
}

fn label(source: &str) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for run in text_runs(source) {
        let start = text.len();
        text.push_str(&run.text);
        let mut style = HighlightStyle::default();
        if run.style.bold {
            style.font_weight = Some(FontWeight::BOLD);
        }
        if run.style.italic {
            style.font_style = Some(FontStyle::Italic);
        }
        if run.style.code {
            style.background_color = Some(gpui::hsla(0., 0., 0.5, 0.2));
        }
        if run.style.strike {
            style.strikethrough = Some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            });
        }
        if style != HighlightStyle::default() {
            highlights.push((start..text.len(), style));
        }
    }
    (text, highlights)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_emphasis_has_disjoint_utf8_byte_ranges() {
        let (text, runs) = label("**日 *月*** and `code`");
        assert_eq!(text, "日 月 and code");
        assert_eq!(runs[0].0, 0..4);
        assert_eq!(runs[1].0, 4..7);
        assert_eq!(runs[1].1.font_style, Some(FontStyle::Italic));
        assert_eq!(&text[runs[2].0.clone()], "code");
        assert!(runs[2].1.background_color.is_some());
    }
}
