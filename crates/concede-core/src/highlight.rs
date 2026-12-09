//! Syntax colours for the editor (close-the-loop step 7c), from tree-sitter: the grammar the
//! code map already parses C# with, and the highlight query that ships with it.
//!
//! [`Highlighter::highlight`] parses a whole text and returns, per line, the spans to colour
//! as byte columns into that line, tagged with a small [`Style`] set; the app owns the palette.
//! Captures the palette doesn't colour (punctuation, operators, plain variables) are left out.
//! The query lists general patterns first and specific ones after (`(identifier) @variable`
//! comes before `(class_declaration name: (identifier) @type)`), so captures are painted in
//! order and a later one wins. A capture inside another (an escape inside a string) colours
//! its own part. Captures left plain never erase a colour.

use std::path::Path;

use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

/// What a span of code is, as far as colour goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Attribute,
    Constant,
}

/// A coloured span in one line: byte columns `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleSpan {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

/// Per line, its spans in order.
pub type LineStyles = Vec<Vec<StyleSpan>>;

/// A grammar and its highlight query, compiled once.
#[derive(Debug)]
pub struct Highlighter {
    language: tree_sitter::Language,
    query: Query,
    /// Per capture index, the style it gets (`None`: left plain).
    styles: Vec<Option<Style>>,
}

impl Highlighter {
    /// The highlighter for `path`'s language, if there is one (C# for now). Compiled on
    /// first use and shared: compiling the query takes milliseconds.
    pub fn for_path(path: &Path) -> Option<&'static Self> {
        static CSHARP: std::sync::OnceLock<Highlighter> = std::sync::OnceLock::new();
        match path.extension()?.to_str()? {
            "cs" => Some(CSHARP.get_or_init(Self::csharp)),
            _ => None,
        }
    }

    pub fn csharp() -> Self {
        let language: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
        // The query ships with the grammar crate; a failure here is a packaging bug.
        let query = Query::new(&language, tree_sitter_c_sharp::HIGHLIGHTS_QUERY)
            .expect("the C# grammar's highlight query compiles");
        let styles = query
            .capture_names()
            .iter()
            .map(|name| style_for(name))
            .collect();
        Self {
            language,
            query,
            styles,
        }
    }

    /// The colours of `text`, line by line (lines split at `\n`; a `\r` before it is not
    /// part of any span).
    pub fn highlight(&self, text: &str) -> LineStyles {
        let starts: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let mut lines: LineStyles = vec![Vec::new(); starts.len()];
        let mut parser = Parser::new();
        if parser.set_language(&self.language).is_err() {
            return lines;
        }
        let Some(tree) = parser.parse(text, None) else {
            return lines;
        };
        // One style per byte: simple, and fine for source-file sizes.
        let mut painted: Vec<Option<Style>> = vec![None; text.len()];
        let mut cursor = QueryCursor::new();
        let mut captures = cursor.captures(&self.query, tree.root_node(), text.as_bytes());
        while let Some((found, index)) = captures.next() {
            let capture = found.captures()[*index];
            if let Some(style) = self.styles[capture.index as usize] {
                painted[capture.node.byte_range()].fill(Some(style));
            }
        }
        for (line, &start) in starts.iter().enumerate() {
            let end = starts.get(line + 1).map_or(text.len(), |&next| next - 1);
            let end = if text[start..end].ends_with('\r') {
                end - 1
            } else {
                end
            };
            lines[line] = runs(&painted[start..end]);
        }
        lines
    }
}

/// The spans of one line's painted bytes.
fn runs(bytes: &[Option<Style>]) -> Vec<StyleSpan> {
    let mut spans: Vec<StyleSpan> = Vec::new();
    for (at, style) in bytes.iter().enumerate() {
        let Some(style) = *style else { continue };
        match spans.last_mut() {
            Some(last) if last.end == at && last.style == style => last.end = at + 1,
            _ => spans.push(StyleSpan {
                start: at,
                end: at + 1,
                style,
            }),
        }
    }
    spans
}

/// The style for a capture name from the query (`type.builtin` counts as `type`).
fn style_for(name: &str) -> Option<Style> {
    Some(match name.split('.').next()? {
        "keyword" => Style::Keyword,
        "type" | "constructor" | "module" => Style::Type,
        "string" => Style::String,
        "comment" => Style::Comment,
        "number" => Style::Number,
        "function" => Style::Function,
        "attribute" => Style::Attribute,
        "constant" => Style::Constant,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text each span of `line` covers, with its style.
    fn spans<'a>(styles: &LineStyles, text: &'a str, line: usize) -> Vec<(&'a str, Style)> {
        let line_text = text.split('\n').nth(line).unwrap();
        styles[line]
            .iter()
            .map(|s| (&line_text[s.start..s.end], s.style))
            .collect()
    }

    #[test]
    fn csharp_gets_keywords_types_strings_comments_and_numbers() {
        let text = "// a note\r\npublic class Order : Base\r\n{\r\n    string Name = \"é\\n\"; int N = 42;\r\n    void Ship() { Run(); }\r\n}\r\n";
        let h = Highlighter::csharp();
        let styles = h.highlight(text);
        assert_eq!(styles.len(), text.split('\n').count());
        // The comment stops before the \r.
        assert_eq!(spans(&styles, text, 0), [("// a note", Style::Comment)]);
        let declaration = spans(&styles, text, 1);
        assert!(declaration.contains(&("public", Style::Keyword)));
        assert!(declaration.contains(&("class", Style::Keyword)));
        assert!(declaration.contains(&("Order", Style::Type)));
        let fields = spans(&styles, text, 3);
        assert!(fields.contains(&("string", Style::Type)));
        assert!(fields.contains(&("42", Style::Number)));
        assert!(
            fields
                .iter()
                .any(|(t, s)| t.contains('é') && *s == Style::String)
        );
        assert!(spans(&styles, text, 4).contains(&("Ship", Style::Function)));
        // Spans are in order, inside the line and on char boundaries.
        for (line, text_line) in text.split('\n').enumerate() {
            let mut at = 0;
            for s in &styles[line] {
                assert!(s.start >= at && s.end <= text_line.len());
                assert!(text_line.is_char_boundary(s.start) && text_line.is_char_boundary(s.end));
                at = s.end;
            }
        }
    }

    #[test]
    fn only_csharp_files_get_a_highlighter() {
        assert!(Highlighter::for_path(Path::new("src/Order.cs")).is_some());
        assert!(Highlighter::for_path(Path::new("README.md")).is_none());
        assert!(Highlighter::for_path(Path::new("Makefile")).is_none());
    }
}
