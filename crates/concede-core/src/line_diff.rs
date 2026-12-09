//! Line diffs in memory (close-the-loop step 7c): the editor's change marks follow typing
//! without asking git, whose process start alone costs 120+ ms on Windows.
//!
//! [`diff_lines`] compares two versions line by line and returns hunks in git's `-U0` shape
//! ([`DiffHunk`]), so the code that draws git's hunks draws these too. [`unapply`] goes the
//! other way: from the current lines and a diff's hunks back to the old lines. The app uses
//! it to rebuild the file as it is at HEAD and at the branch base from the change set it
//! already read, then diffs the buffer against those as you type.
//!
//! The diff is Myers' O(ND) algorithm after trimming the common start and end, which is
//! all of the file for a typical edit. Past [`MAX_EDITS`] differences it gives up on finding
//! the shortest diff and reports the differing middle as one replaced block: still correct,
//! just coarser.

use crate::change_store::DiffHunk;
use crate::model::Hunk;

/// Differences beyond which the diff stops looking for the shortest edit (memory and time
/// grow with the square of this).
pub const MAX_EDITS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Equal,
    Delete,
    Insert,
}

/// The hunks that turn `old` into `new`, in order, git `-U0` style: a pure insertion's
/// `old_start` and a pure deletion's `new_start` name the line just before it (0 at the
/// top). Lines are compared without their endings.
pub fn diff_lines<A: AsRef<str>, B: AsRef<str>>(old: &[A], new: &[B]) -> Vec<DiffHunk> {
    let (n, m) = (old.len(), new.len());
    let mut start = 0;
    while start < n && start < m && old[start].as_ref() == new[start].as_ref() {
        start += 1;
    }
    let mut end = 0;
    while end < n - start
        && end < m - start
        && old[n - 1 - end].as_ref() == new[m - 1 - end].as_ref()
    {
        end += 1;
    }
    let a = &old[start..n - end];
    let b = &new[start..m - end];
    let ops = shortest_edit(a, b).unwrap_or_else(|| {
        // Too different: the whole middle is one replaced block.
        let mut ops = vec![Op::Delete; a.len()];
        ops.extend(std::iter::repeat_n(Op::Insert, b.len()));
        ops
    });
    hunks(old, &ops, start)
}

/// Group the edit script (for `old` from line `offset` on) into hunks.
fn hunks<A: AsRef<str>>(old: &[A], ops: &[Op], offset: usize) -> Vec<DiffHunk> {
    let mut result = Vec::new();
    let (mut i, mut j) = (offset, offset);
    let mut at = 0;
    while at < ops.len() {
        if ops[at] == Op::Equal {
            i += 1;
            j += 1;
            at += 1;
            continue;
        }
        let (old_from, new_from) = (i, j);
        while at < ops.len() && ops[at] != Op::Equal {
            match ops[at] {
                Op::Delete => i += 1,
                Op::Insert => j += 1,
                Op::Equal => unreachable!(),
            }
            at += 1;
        }
        let (old_lines, new_lines) = (i - old_from, j - new_from);
        let line = |from: usize, lines: usize| if lines > 0 { from + 1 } else { from };
        result.push(DiffHunk {
            hunk: Hunk {
                old_start: line(old_from, old_lines) as u32,
                old_lines: old_lines as u32,
                new_start: line(new_from, new_lines) as u32,
                new_lines: new_lines as u32,
            },
            removed: old[old_from..i]
                .iter()
                .map(|l| l.as_ref().to_owned())
                .collect(),
        });
    }
    result
}

/// Myers' shortest edit script from `a` to `b`, or `None` past [`MAX_EDITS`].
///
/// `v[k]` is how far along `a` the furthest path on diagonal `k = x - y` got. Each round `d`
/// keeps a copy of the diagonals it could have reached (`-d..=d`) so the path can be walked
/// back afterwards.
fn shortest_edit<A: AsRef<str>, B: AsRef<str>>(a: &[A], b: &[B]) -> Option<Vec<Op>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let offset = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let at = |k: isize| (k + offset) as usize;
    for d in 0..=max.min(MAX_EDITS) as isize {
        trace.push(v[at(-d)..=at(d)].to_vec());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]) {
                v[at(k + 1)]
            } else {
                v[at(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize].as_ref() == b[y as usize].as_ref() {
                x += 1;
                y += 1;
            }
            v[at(k)] = x;
            if x >= n && y >= m {
                return Some(walk_back(&trace, n, m));
            }
            k += 2;
        }
    }
    None
}

/// Follow the rounds back from the end to the start, collecting the edit script.
fn walk_back(trace: &[Vec<isize>], n: isize, m: isize) -> Vec<Op> {
    let mut ops = Vec::new();
    let (mut x, mut y) = (n, m);
    for (d, before) in trace.iter().enumerate().rev() {
        let d = d as isize;
        // `before` holds the diagonals as round `d` found them, indexed from `-d`.
        let prev = |k: isize| before[(k + d) as usize];
        if d == 0 {
            while x > 0 && y > 0 {
                ops.push(Op::Equal);
                x -= 1;
                y -= 1;
            }
            break;
        }
        let k = x - y;
        let prev_k = if k == -d || (k != d && prev(k - 1) < prev(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = prev(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            ops.push(Op::Equal);
            x -= 1;
            y -= 1;
        }
        ops.push(if x == prev_x { Op::Insert } else { Op::Delete });
        x = prev_x;
        y = prev_y;
    }
    ops.reverse();
    ops
}

/// The old lines, from the `current` lines and the `hunks` of the diff that made them
/// (sorted, git `-U0` style, as from git or [`diff_lines`]). `None` when the hunks don't fit
/// the lines: the file changed since the diff was read.
pub fn unapply<S: AsRef<str>>(current: &[S], hunks: &[DiffHunk]) -> Option<Vec<String>> {
    let mut old = Vec::with_capacity(current.len());
    let mut at = 0;
    for h in hunks {
        let new_lines = h.hunk.new_lines as usize;
        if h.removed.len() != h.hunk.old_lines as usize {
            return None;
        }
        let start = match new_lines {
            0 => h.hunk.new_start as usize,
            _ => (h.hunk.new_start as usize).checked_sub(1)?,
        };
        if start < at || start + new_lines > current.len() {
            return None;
        }
        old.extend(current[at..start].iter().map(|l| l.as_ref().to_owned()));
        old.extend(h.removed.iter().cloned());
        at = start + new_lines;
    }
    old.extend(current[at..].iter().map(|l| l.as_ref().to_owned()));
    Some(old)
}

/// A file's change marks, line by line, against the version its change set starts from
/// (the branch base) and HEAD.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveMarks {
    /// Per line: `None` unchanged, `Some(live)` added or changed, `live` when it differs
    /// from HEAD too (uncommitted).
    pub added: Vec<Option<bool>>,
    /// Per gap (`lines + 1` of them, gap `i` is just above line `i`): lines were removed
    /// there.
    pub removed_above: Vec<bool>,
    /// How many separate changes (hunks) against the base.
    pub changes: usize,
}

/// The marks for `lines` against `base` and, when the base isn't HEAD, against `head`
/// (`None`: the base is HEAD, so every change is uncommitted).
pub fn live_marks<S: AsRef<str>>(
    lines: &[S],
    base: &[String],
    head: Option<&[String]>,
) -> LiveMarks {
    let n = lines.len();
    let changes = diff_lines(base, lines);
    let mut live = vec![head.is_none(); n];
    if let Some(head) = head {
        for h in diff_lines(head, lines) {
            let from = (h.hunk.new_start as usize).saturating_sub(1);
            for slot in live.iter_mut().skip(from).take(h.hunk.new_lines as usize) {
                *slot = true;
            }
        }
    }
    let mut marks = LiveMarks {
        added: vec![None; n],
        removed_above: vec![false; n + 1],
        changes: changes.len(),
    };
    for h in &changes {
        let (start, count) = (h.hunk.new_start as usize, h.hunk.new_lines as usize);
        if count == 0 {
            // A pure deletion after line `start`: the gap above line index `start`.
            marks.removed_above[start.min(n)] = true;
            continue;
        }
        for i in start - 1..(start - 1 + count).min(n) {
            marks.added[i] = Some(live[i]);
        }
        if h.hunk.old_lines > h.hunk.new_lines {
            // More removed than put back: show it below the block.
            marks.removed_above[(start - 1 + count).min(n)] = true;
        }
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<&str> {
        text.split('\n').collect()
    }

    fn shape(hunks: &[DiffHunk]) -> Vec<(u32, u32, u32, u32)> {
        hunks
            .iter()
            .map(|h| {
                let h = h.hunk;
                (h.old_start, h.old_lines, h.new_start, h.new_lines)
            })
            .collect()
    }

    #[test]
    fn hunks_follow_gits_numbering() {
        let old = lines("a\nb\nc\nd");
        // One line changed.
        let d = diff_lines(&old, &lines("a\nB\nc\nd"));
        assert_eq!(shape(&d), [(2, 1, 2, 1)]);
        assert_eq!(d[0].removed, ["b"]);
        // An insertion after "b": old_start names the line before it.
        assert_eq!(
            shape(&diff_lines(&old, &lines("a\nb\nx\nc\nd"))),
            [(2, 0, 3, 1)]
        );
        // A deletion of "c": new_start names the line before it.
        assert_eq!(shape(&diff_lines(&old, &lines("a\nb\nd"))), [(3, 1, 2, 0)]);
        // At the very top.
        assert_eq!(
            shape(&diff_lines(&old, &lines("x\na\nb\nc\nd"))),
            [(0, 0, 1, 1)]
        );
        assert_eq!(shape(&diff_lines(&old, &lines("b\nc\nd"))), [(1, 1, 0, 0)]);
        // Two separate changes stay two hunks.
        assert_eq!(
            shape(&diff_lines(&old, &lines("A\nb\nc\nD"))),
            [(1, 1, 1, 1), (4, 1, 4, 1)]
        );
        assert!(diff_lines(&old, &old).is_empty());
    }

    #[test]
    fn unapply_rebuilds_the_old_lines_and_rejects_misfits() {
        let old = lines("a\nb\nc\nd");
        let new = lines("a\nB\nx\nd");
        let hunks = diff_lines(&old, &new);
        assert_eq!(unapply(&new, &hunks).unwrap(), old);
        // The current lines don't match the hunks any more.
        assert!(unapply(&lines("a"), &hunks).is_none());
    }

    /// Random edits on random files: unapplying the diff gives back the old lines, and the
    /// hunks never claim an unchanged line.
    #[test]
    fn random_edits_round_trip() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound.max(1) as u64) as usize
        };
        let words = ["{", "}", "x = 1;", "", "return;", "if (a)", "é"];
        for _ in 0..500 {
            let old: Vec<String> = (0..next(30))
                .map(|_| words[next(words.len())].to_owned())
                .collect();
            let mut new = old.clone();
            for _ in 0..next(6) {
                match next(3) {
                    0 if !new.is_empty() => {
                        let at = next(new.len());
                        new.remove(at);
                    }
                    1 => {
                        let at = next(new.len() + 1);
                        new.insert(at, words[next(words.len())].to_owned());
                    }
                    _ if !new.is_empty() => {
                        let at = next(new.len());
                        new[at] = format!("{}!", new[at]);
                    }
                    _ => {}
                }
            }
            let hunks = diff_lines(&old, &new);
            assert_eq!(
                unapply(&new, &hunks).as_ref(),
                Some(&old),
                "{old:?} -> {new:?}"
            );
            let changed: usize = hunks.iter().map(|h| h.hunk.new_lines as usize).sum();
            let removed: usize = hunks.iter().map(|h| h.hunk.old_lines as usize).sum();
            assert_eq!(
                new.len() - changed,
                old.len() - removed,
                "same unchanged count"
            );
        }
    }

    #[test]
    fn live_marks_split_branch_and_uncommitted_changes() {
        let owned = |t: &str| t.split('\n').map(str::to_owned).collect::<Vec<_>>();
        // The branch changed "b" (committed); the working tree then changed "d" and
        // removed "e".
        let base = owned("a\nb\nc\nd\ne\nf");
        let head = owned("a\nB\nc\nd\ne\nf");
        let now = lines("a\nB\nc\nD\nf");
        let marks = live_marks(&now, &base, Some(&head));
        assert_eq!(marks.added, [None, Some(false), None, Some(true), None]);
        // "e" went missing below "D", above "f".
        assert_eq!(
            marks.removed_above,
            [false, false, false, false, true, false]
        );
        assert_eq!(marks.changes, 2);
        // With the base at HEAD, every change is live.
        let marks = live_marks(&now, &head, None);
        assert_eq!(marks.added, [None, None, None, Some(true), None]);
        // A deletion at the very end marks the gap after the last line.
        let marks = live_marks(&lines("a"), &owned("a\nb"), None);
        assert_eq!(marks.removed_above, [false, true]);
    }

    #[test]
    fn a_huge_rewrite_falls_back_to_one_block() {
        let old: Vec<String> = (0..1500).map(|i| format!("old {i}")).collect();
        let new: Vec<String> = (0..1500).map(|i| format!("new {i}")).collect();
        let hunks = diff_lines(&old, &new);
        assert_eq!(shape(&hunks), [(1, 1500, 1, 1500)]);
        assert_eq!(unapply(&new, &hunks).unwrap(), old);
    }
}
