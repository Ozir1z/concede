//! Syntax colours at Level 4 (close-the-loop step 7c): core's tree-sitter spans, kept per
//! line with a hash of the line's text, and the palette.
//!
//! The colours are worked out in the background after an edit. Until they're back, a line
//! keeps the colours of the same text: at its own index when it didn't move, else wherever
//! that text was (lines below an inserted line). Lines that changed show plain for that
//! moment.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;

use concede_core::highlight::{Highlighter, LineStyles, Style, StyleSpan};
use gpui::{HighlightStyle, SharedString, StyledText, rgb};

/// A file's colours, line by line.
pub(crate) struct Colors {
    lines: LineStyles,
    /// Per line, a hash of the text the colours were worked out for.
    hashes: Vec<u64>,
    /// The first line with each text hash.
    by_hash: HashMap<u64, usize>,
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl Colors {
    /// The colours of `text`, when `path`'s language has a highlighter.
    pub(crate) fn of(path: &Path, text: &str) -> Option<Self> {
        let lines = Highlighter::for_path(path)?.highlight(text);
        let hashes: Vec<u64> = text
            .split('\n')
            .map(|l| hash(l.strip_suffix('\r').unwrap_or(l)))
            .collect();
        let mut by_hash = HashMap::new();
        for (i, h) in hashes.iter().enumerate() {
            by_hash.entry(*h).or_insert(i);
        }
        Some(Self {
            lines,
            hashes,
            by_hash,
        })
    }

    /// The spans for line `i`, whose text is now `text` (`None`: unchanged since the read).
    pub(crate) fn spans(&self, i: usize, text: Option<&str>) -> Option<&[StyleSpan]> {
        let Some(text) = text else {
            return self.lines.get(i).map(Vec::as_slice);
        };
        let h = hash(text);
        let at = if self.hashes.get(i) == Some(&h) {
            i
        } else {
            *self.by_hash.get(&h)?
        };
        self.lines.get(at).map(Vec::as_slice)
    }
}

/// The palette (dark theme).
fn color(style: Style) -> u32 {
    match style {
        Style::Keyword => 0xc792ea,
        Style::Type => 0x4ec9b0,
        Style::String => 0xd69d85,
        Style::Comment => 0x6a9955,
        Style::Number => 0xb5cea8,
        Style::Function => 0x82aaff,
        Style::Attribute => 0x9cdcfe,
        Style::Constant => 0x569cd6,
    }
}

/// `text` with `spans` coloured. The spans are byte columns into `tabs` when given (the
/// line before its tabs were expanded into `text`), else into `text` itself. Spans that
/// don't fit (a stale moment) are left out.
pub(crate) fn styled(text: String, spans: Option<&[StyleSpan]>, tabs: Option<&str>) -> StyledText {
    let Some(spans) = spans.filter(|s| !s.is_empty()) else {
        return StyledText::new(text);
    };
    let place = |col: usize| match tabs {
        Some(line) => line
            .get(..col)
            .map(|prefix| concede_core::text_buffer::expand_tabs(prefix, crate::editor::TAB).len()),
        None => Some(col),
    };
    let highlights: Vec<_> = spans
        .iter()
        .filter_map(|s| {
            let (start, end) = (place(s.start)?, place(s.end)?);
            (end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end)).then(
                || {
                    let style = HighlightStyle {
                        color: Some(rgb(color(s.style)).into()),
                        ..Default::default()
                    };
                    (start..end, style)
                },
            )
        })
        .collect();
    StyledText::new(SharedString::from(text)).with_highlights(highlights)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_their_colours_when_they_move() {
        let text = "class A {}\nint x = 1;\n";
        let colors = Colors::of(Path::new("A.cs"), text).unwrap();
        let class_line = colors.spans(0, None).unwrap().to_vec();
        assert!(!class_line.is_empty());
        // A line inserted above: "class A {}" is now line 1, found by its text.
        assert_eq!(colors.spans(1, Some("class A {}")).unwrap(), class_line);
        // A changed line has no colours until the next parse.
        assert!(colors.spans(0, Some("class B {}")).is_none());
        assert!(Colors::of(Path::new("notes.txt"), text).is_none());
    }
}
