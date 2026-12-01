//! Snapshot mode: open the app straight into a given state, for design iteration and
//! screenshots without driving the keyboard.
//!
//! `CONCEDE_SNAPSHOT` holds space-separated tokens, applied once the map is read:
//! - `select=<Name>`: select that component on Level 1 (by display name);
//! - `zoom`: zoom into the selected component (Level 3);
//! - `stories`: show the story inbox instead of the map;
//! - `portfolio`: Level 0; `lens` or `lens=<n>`: the Level 2 story lens (on story n);
//! - `code`: after `zoom`, walk into the first member and open its code (Level 4);
//! - `changes`: open the Changes list; `change=<n>`: open the n-th changed file (from 0)
//!   at Level 4 with its diff.
//!
//! `CONCEDE_WINDOW=<w>x<h>` sets the initial window size. Both are developer aids: they
//! never change what the app shows unless set.

/// The state to open into.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) select: Option<String>,
    pub(crate) zoom: bool,
    pub(crate) stories: bool,
    pub(crate) portfolio: bool,
    pub(crate) lens: Option<usize>,
    pub(crate) code: bool,
    pub(crate) changes: bool,
    pub(crate) change: Option<usize>,
}

impl Snapshot {
    pub(crate) fn from_env() -> Option<Self> {
        std::env::var("CONCEDE_SNAPSHOT")
            .ok()
            .map(|spec| Self::parse(&spec))
    }

    fn parse(spec: &str) -> Self {
        let mut snap = Self::default();
        for token in spec.split_whitespace() {
            match token.split_once('=') {
                Some(("select", name)) => snap.select = Some(name.to_owned()),
                None if token == "zoom" => snap.zoom = true,
                None if token == "stories" => snap.stories = true,
                None if token == "portfolio" => snap.portfolio = true,
                None if token == "lens" => snap.lens = Some(0),
                Some(("lens", n)) if n.parse::<usize>().is_ok() => snap.lens = n.parse().ok(),
                None if token == "code" => snap.code = true,
                None if token == "changes" => snap.changes = true,
                Some(("change", n)) if n.parse::<usize>().is_ok() => snap.change = n.parse().ok(),
                _ => eprintln!("concede: ignoring snapshot token {token:?}"),
            }
        }
        snap
    }
}

/// The initial window size from `CONCEDE_WINDOW` (`1400x900`), if set and valid.
pub(crate) fn window_size() -> Option<(f32, f32)> {
    let spec = std::env::var("CONCEDE_WINDOW").ok()?;
    let (w, h) = spec.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokens_and_skips_unknown_ones() {
        let snap = Snapshot::parse("select=Web zoom bogus");
        assert_eq!(snap.select.as_deref(), Some("Web"));
        assert!(snap.zoom);
        assert!(!snap.stories);
    }
}
