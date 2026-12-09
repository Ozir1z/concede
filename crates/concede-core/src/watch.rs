//! Watching the checkout, so the app sees edits as they land (close-the-loop step 4).
//!
//! One recursive file watcher on the repository root. Raw events are classified per path
//! ([`classify`]), collected by a [`Debouncer`] until the tree has been quiet for a moment,
//! and handed out as one [`Refresh`] per batch: which of the app's reads are now stale.
//! Paths the repository ignores (build output) are dropped with one
//! [`ChangeStore::ignored`] call per batch, so a `dotnet build` doesn't refresh anything.
//!
//! The classifier and the debouncer are pure (time is passed in), so they are tested
//! without touching the disk; [`RepoWatcher`] wires them to `notify` on a thread.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::change_store::ChangeStore;
use crate::error::{Error, Result};
use crate::model::RepoPath;
use crate::store::DATA_DIR;

/// How long the tree must be quiet before a batch is handed out.
pub const QUIET: Duration = Duration::from_millis(250);
/// The longest a batch waits while events keep arriving (an agent writing steadily).
pub const MAX_WAIT: Duration = Duration::from_secs(1);

/// Which reads a batch of file events made stale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Refresh {
    /// The change set: a source file changed, or HEAD, the index or a ref moved.
    pub changes: bool,
    /// The code map: a source or project file was added or removed, or a project changed.
    pub map: bool,
    /// The decision log: a decision, capture or event record was written.
    pub inbox: bool,
    /// What agents read (`.concede/reads/`, ADR 0024).
    pub reads: bool,
}

impl Refresh {
    /// Everything stale, for when the watcher lost track (an event buffer overflowed).
    pub const ALL: Refresh = Refresh {
        changes: true,
        map: true,
        inbox: true,
        reads: true,
    };

    pub fn is_empty(&self) -> bool {
        !(self.changes || self.map || self.inbox || self.reads)
    }

    /// Both refreshes at once.
    pub fn merge(&mut self, other: Refresh) {
        self.changes |= other.changes;
        self.map |= other.map;
        self.inbox |= other.inbox;
        self.reads |= other.reads;
    }
}

/// What happened to a path, reduced to what the classifier needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// Its content changed.
    Modified,
    /// It appeared, disappeared or was renamed: the set of files changed.
    Structural,
}

impl Touch {
    /// The touch a `notify` event kind stands for; `None` for reads (access events).
    pub fn from_kind(kind: &EventKind) -> Option<Touch> {
        match kind {
            EventKind::Access(_) => None,
            EventKind::Modify(ModifyKind::Name(_)) => Some(Touch::Structural),
            EventKind::Modify(_) => Some(Touch::Modified),
            EventKind::Create(_) | EventKind::Remove(_) => Some(Touch::Structural),
            // Unknown: assume the worst.
            EventKind::Any | EventKind::Other => Some(Touch::Structural),
        }
    }
}

/// What one touched path means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Class {
    /// Nothing to refresh (git object writes, run streams, lock files).
    Skip,
    /// Refresh this, no questions asked (git refs, decision records).
    Refresh(Refresh),
    /// A file in the work tree: refreshes the change set, and the map when `map`, unless
    /// the repository ignores it.
    Worktree { path: RepoPath, map: bool },
}

/// Classify one touched path, given relative to the repository root.
pub fn classify(relative: &Path, touch: Touch) -> Class {
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => match part.to_str() {
                Some(part) => parts.push(part),
                // Not UTF-8: not a path the change set can name either.
                None => return Class::Skip,
            },
            // `..`, a root or a drive: not inside the repository.
            _ => return Class::Skip,
        }
    }
    match parts.as_slice() {
        [] => Class::Skip,
        [".git", rest @ ..] => {
            let changes = match rest {
                ["HEAD" | "index" | "packed-refs"] => true,
                ["refs", .., last] => !last.ends_with(".lock"),
                _ => false,
            };
            if changes {
                Class::Refresh(Refresh {
                    changes: true,
                    ..Refresh::default()
                })
            } else {
                Class::Skip
            }
        }
        [DATA_DIR, "decisions" | "captures" | "events", ..] => Class::Refresh(Refresh {
            inbox: true,
            ..Refresh::default()
        }),
        [DATA_DIR, crate::reads::READS_DIR, ..] => Class::Refresh(Refresh {
            reads: true,
            ..Refresh::default()
        }),
        [DATA_DIR, ..] => Class::Skip,
        _ => {
            let Ok(path) = RepoPath::new(parts.join("/")) else {
                return Class::Skip;
            };
            let name = parts.last().copied().unwrap_or_default();
            let map = if is_project_file(name) {
                // A project file's content is its references: any change reshapes the map.
                true
            } else {
                touch == Touch::Structural && is_source_file(name)
            };
            Class::Worktree { path, map }
        }
    }
}

fn has_extension(name: &str, extensions: &[&str]) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

fn is_source_file(name: &str) -> bool {
    has_extension(name, &["cs"])
}

fn is_project_file(name: &str) -> bool {
    has_extension(name, &["csproj", "sln", "slnx"])
}

/// A batch of classified paths, before ignored ones are dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    /// Refreshes that don't depend on ignore rules.
    pub refresh: Refresh,
    /// Work-tree paths, each with whether it touches the map.
    pub worktree: BTreeMap<RepoPath, bool>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.refresh.is_empty() && self.worktree.is_empty()
    }

    pub fn add(&mut self, class: Class) {
        match class {
            Class::Skip => {}
            Class::Refresh(refresh) => self.refresh.merge(refresh),
            Class::Worktree { path, map } => *self.worktree.entry(path).or_default() |= map,
        }
    }

    /// The work-tree paths, to ask which are ignored.
    pub fn paths(&self) -> Vec<RepoPath> {
        self.worktree.keys().cloned().collect()
    }

    /// The refresh left once the `ignored` paths are dropped.
    pub fn resolve(&self, ignored: &[RepoPath]) -> Refresh {
        let mut refresh = self.refresh;
        for (path, map) in &self.worktree {
            if !ignored.contains(path) {
                refresh.changes = true;
                refresh.map |= map;
            }
        }
        refresh
    }
}

/// Collects classified paths until the tree has been quiet for `quiet`, or until `max_wait`
/// has passed since the batch's first path, whichever comes first.
#[derive(Debug)]
pub struct Debouncer {
    quiet: Duration,
    max_wait: Duration,
    batch: Batch,
    /// When the batch's first and latest paths arrived.
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Debouncer {
    pub fn new(quiet: Duration, max_wait: Duration) -> Self {
        Self {
            quiet,
            max_wait,
            batch: Batch::default(),
            first: None,
            last: None,
        }
    }

    /// Add a classified path seen at `now`. Skipped paths don't extend the wait.
    pub fn push(&mut self, class: Class, now: Instant) {
        if class == Class::Skip {
            return;
        }
        self.batch.add(class);
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// When the current batch is due, or `None` when there is none.
    pub fn deadline(&self) -> Option<Instant> {
        let (first, last) = (self.first?, self.last?);
        Some((last + self.quiet).min(first + self.max_wait))
    }

    /// The batch, once it is due at `now`.
    pub fn poll(&mut self, now: Instant) -> Option<Batch> {
        if now < self.deadline()? {
            return None;
        }
        self.first = None;
        self.last = None;
        Some(std::mem::take(&mut self.batch))
    }
}

/// A running watcher on a repository. Dropping it stops the watcher and its thread.
pub struct RepoWatcher {
    // Held only to keep the OS watch alive; dropping it ends the thread's event channel.
    _watcher: RecommendedWatcher,
    refreshes: Receiver<Refresh>,
}

impl std::fmt::Debug for RepoWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoWatcher").finish_non_exhaustive()
    }
}

impl RepoWatcher {
    /// Watch `store`'s root. The store moves to the watcher's thread, which uses it only to
    /// ask which paths are ignored (one git call per batch).
    pub fn start<S>(store: S) -> Result<Self>
    where
        S: ChangeStore + Send + 'static,
    {
        let root = store.root().to_path_buf();
        let (event_tx, event_rx) = mpsc::channel();
        let watch_error = |e: notify::Error| Error::Io {
            path: root.clone(),
            source: std::io::Error::other(e),
        };
        let mut watcher = notify::recommended_watcher(event_tx).map_err(watch_error)?;
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(watch_error)?;
        let (refresh_tx, refreshes) = mpsc::channel();
        std::thread::Builder::new()
            .name("concede-watch".to_owned())
            .spawn(move || watch_loop(store, root, event_rx, refresh_tx))
            .map_err(|source| Error::Io {
                path: PathBuf::from("concede-watch"),
                source,
            })?;
        Ok(Self {
            _watcher: watcher,
            refreshes,
        })
    }

    /// Everything that became stale since the last call, merged; `None` when nothing did.
    /// Never blocks: cheap enough to call from the UI thread on a timer.
    pub fn drain(&self) -> Option<Refresh> {
        let mut total = Refresh::default();
        while let Ok(refresh) = self.refreshes.try_recv() {
            total.merge(refresh);
        }
        (!total.is_empty()).then_some(total)
    }
}

/// The watcher thread: classify events, debounce, drop ignored paths, send refreshes.
/// Ends when the watcher is dropped (its event channel closes) or nobody listens anymore.
fn watch_loop<S: ChangeStore>(
    store: S,
    root: PathBuf,
    events: Receiver<notify::Result<notify::Event>>,
    refreshes: Sender<Refresh>,
) {
    let mut debouncer = Debouncer::new(QUIET, MAX_WAIT);
    loop {
        let timeout = debouncer
            .deadline()
            .map(|due| due.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(3600));
        match events.recv_timeout(timeout) {
            Ok(Ok(event)) if event.need_rescan() => {
                debouncer.push(Class::Refresh(Refresh::ALL), Instant::now());
            }
            Ok(Ok(event)) => {
                let Some(touch) = Touch::from_kind(&event.kind) else {
                    continue;
                };
                let now = Instant::now();
                for path in &event.paths {
                    if let Ok(relative) = path.strip_prefix(&root) {
                        debouncer.push(classify(relative, touch), now);
                    }
                }
            }
            // The OS dropped events (a buffer overflow): we no longer know what changed.
            Ok(Err(_)) => debouncer.push(Class::Refresh(Refresh::ALL), Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if let Some(batch) = debouncer.poll(Instant::now()) {
            // If git can't answer, refresh anyway: a needless re-read beats a missed edit.
            let ignored = store.ignored(&batch.paths()).unwrap_or_default();
            let refresh = batch.resolve(&ignored);
            if !refresh.is_empty() && refreshes.send(refresh).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(path: &str, map: bool) -> Class {
        Class::Worktree {
            path: RepoPath::new(path).unwrap(),
            map,
        }
    }

    fn changes() -> Class {
        Class::Refresh(Refresh {
            changes: true,
            ..Refresh::default()
        })
    }

    fn inbox() -> Class {
        Class::Refresh(Refresh {
            inbox: true,
            ..Refresh::default()
        })
    }

    #[test]
    fn source_edits_refresh_the_change_set_and_new_files_the_map() {
        let p = Path::new;
        assert_eq!(
            classify(p("src/Web/Order.cs"), Touch::Modified),
            worktree("src/Web/Order.cs", false)
        );
        assert_eq!(
            classify(p("src/Web/Order.cs"), Touch::Structural),
            worktree("src/Web/Order.cs", true)
        );
        assert_eq!(
            classify(p("src/Web/Web.CSPROJ"), Touch::Modified),
            worktree("src/Web/Web.CSPROJ", true)
        );
        assert_eq!(
            classify(p("Acme.sln"), Touch::Modified),
            worktree("Acme.sln", true)
        );
        assert_eq!(
            classify(p("README.md"), Touch::Structural),
            worktree("README.md", false)
        );
    }

    #[test]
    fn git_internals_count_only_when_head_index_or_refs_move() {
        let p = Path::new;
        assert_eq!(classify(p(".git/HEAD"), Touch::Modified), changes());
        assert_eq!(classify(p(".git/index"), Touch::Modified), changes());
        assert_eq!(classify(p(".git/packed-refs"), Touch::Modified), changes());
        assert_eq!(
            classify(p(".git/refs/heads/main"), Touch::Structural),
            changes()
        );
        assert_eq!(
            classify(p(".git/refs/heads/main.lock"), Touch::Structural),
            Class::Skip
        );
        assert_eq!(
            classify(p(".git/index.lock"), Touch::Structural),
            Class::Skip
        );
        assert_eq!(
            classify(p(".git/objects/ab/cdef"), Touch::Structural),
            Class::Skip
        );
        assert_eq!(classify(p(".git/logs/HEAD"), Touch::Modified), Class::Skip);
        assert_eq!(classify(p(".git"), Touch::Modified), Class::Skip);
    }

    #[test]
    fn decision_records_refresh_the_inbox_and_runs_are_skipped() {
        let p = Path::new;
        assert_eq!(
            classify(p(".concede/decisions/01J.json"), Touch::Structural),
            inbox()
        );
        assert_eq!(
            classify(p(".concede/captures/01J.json"), Touch::Structural),
            inbox()
        );
        assert_eq!(
            classify(p(".concede/events/01J.json"), Touch::Structural),
            inbox()
        );
        assert_eq!(
            classify(p(".concede/runs/r1.jsonl"), Touch::Modified),
            Class::Skip
        );
        assert_eq!(
            classify(p(".concede/reads/s1.jsonl"), Touch::Modified),
            Class::Refresh(Refresh {
                reads: true,
                ..Refresh::default()
            }),
            "new reads redraw the blind spots"
        );
        assert_eq!(
            classify(p(".concede/worktrees/r1/src/Order.cs"), Touch::Structural),
            Class::Skip
        );
        assert_eq!(classify(p(""), Touch::Modified), Class::Skip);
        assert_eq!(classify(p("../outside.cs"), Touch::Modified), Class::Skip);
    }

    #[test]
    fn reads_are_not_touches() {
        use notify::event::{AccessKind, CreateKind, RenameMode};
        assert_eq!(Touch::from_kind(&EventKind::Access(AccessKind::Any)), None);
        assert_eq!(
            Touch::from_kind(&EventKind::Create(CreateKind::File)),
            Some(Touch::Structural)
        );
        assert_eq!(
            Touch::from_kind(&EventKind::Modify(ModifyKind::Name(RenameMode::Both))),
            Some(Touch::Structural)
        );
        assert_eq!(
            Touch::from_kind(&EventKind::Modify(ModifyKind::Any)),
            Some(Touch::Modified)
        );
    }

    #[test]
    fn ignored_paths_drop_out_of_a_batch() {
        let mut batch = Batch::default();
        batch.add(worktree("obj/Debug/Gen.cs", true));
        batch.add(worktree("src/Order.cs", false));
        batch.add(worktree("src/Order.cs", true));
        batch.add(Class::Skip);
        assert_eq!(batch.paths().len(), 2);

        let build_output = [RepoPath::new("obj/Debug/Gen.cs").unwrap()];
        assert_eq!(
            batch.resolve(&build_output),
            Refresh {
                changes: true,
                map: true,
                inbox: false,
                reads: false,
            }
        );

        let mut only_build = Batch::default();
        only_build.add(worktree("obj/Debug/Gen.cs", true));
        assert!(only_build.resolve(&build_output).is_empty());
        only_build.add(inbox());
        assert_eq!(
            only_build.resolve(&build_output),
            Refresh {
                inbox: true,
                ..Refresh::default()
            }
        );
    }

    #[test]
    fn a_batch_waits_for_quiet_but_not_forever() {
        let ms = Duration::from_millis;
        let start = Instant::now();
        let mut debouncer = Debouncer::new(ms(250), ms(1000));
        assert_eq!(debouncer.deadline(), None);
        assert!(debouncer.poll(start).is_none());

        debouncer.push(Class::Skip, start);
        assert_eq!(debouncer.deadline(), None, "skipped paths start no batch");

        debouncer.push(changes(), start);
        assert_eq!(debouncer.deadline(), Some(start + ms(250)));
        assert!(debouncer.poll(start + ms(249)).is_none());

        // Steady events push the deadline out, up to the maximum wait.
        for step in 1..=10 {
            debouncer.push(worktree("a.cs", false), start + ms(step * 200));
            if step * 200 + 250 < 1000 {
                assert!(debouncer.poll(start + ms(step * 200)).is_none());
            }
        }
        assert_eq!(debouncer.deadline(), Some(start + ms(1000)));
        let batch = debouncer
            .poll(start + ms(1000))
            .expect("due at the maximum");
        assert!(batch.refresh.changes);
        assert_eq!(batch.paths(), vec![RepoPath::new("a.cs").unwrap()]);

        assert_eq!(debouncer.deadline(), None, "the next batch starts empty");
        assert!(debouncer.poll(start + ms(5000)).is_none());
    }

    #[test]
    fn git_reports_ignored_paths_but_never_tracked_ones() {
        let repo = crate::git::tests::TestRepo::new();
        repo.write(".gitignore", "obj/\n*.log\n");
        repo.write("src/Order.cs", "class Order {}\n");
        repo.write("kept.log", "tracked anyway\n");
        repo.git(&["add", "-f", ".gitignore", "src/Order.cs", "kept.log"]);
        repo.git(&["commit", "-m", "init"]);
        let store = crate::GitCli::open(repo.path()).unwrap();

        let path = |p: &str| RepoPath::new(p).unwrap();
        let mut ignored = store
            .ignored(&[
                path("src/Order.cs"),
                path("obj/Debug/Gen.cs"),
                path("kept.log"),
                path("new.log"),
                path("src/New.cs"),
            ])
            .unwrap();
        ignored.sort();
        assert_eq!(ignored, vec![path("new.log"), path("obj/Debug/Gen.cs")]);
        assert!(store.ignored(&[path("src/Order.cs")]).unwrap().is_empty());
        assert!(store.ignored(&[]).unwrap().is_empty());
    }

    #[test]
    fn git_ignore_check_handles_a_large_batch() {
        // Thousands of paths overflow the pipes both ways; this deadlocks if stdin and
        // stdout aren't handled at the same time.
        let repo = crate::git::tests::TestRepo::new();
        repo.write(".gitignore", "obj/\n");
        let store = crate::GitCli::open(repo.path()).unwrap();
        let paths: Vec<RepoPath> = (0..5000)
            .map(|i| RepoPath::new(format!("obj/Debug/net9.0/some/long/dir/File{i}.cs")).unwrap())
            .collect();
        assert_eq!(store.ignored(&paths).unwrap().len(), paths.len());
    }

    #[test]
    fn the_watcher_reports_edits_and_skips_build_output() {
        let repo = crate::git::tests::TestRepo::new();
        repo.write(".gitignore", "obj/\n");
        repo.write("src/Order.cs", "class Order {}\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", "init"]);
        let store = crate::GitCli::open(repo.path()).unwrap();
        let watcher = RepoWatcher::start(store).unwrap();

        // Wait (up to a generous limit, CI machines are slow) for the next refresh.
        let next = || {
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if let Some(refresh) = watcher.drain() {
                    return Some(refresh);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            None
        };

        repo.write("obj/Debug/Gen.cs", "// generated\n");
        repo.write("src/Line.cs", "class Line {}\n");
        let refresh = next().expect("a refresh for the new file");
        assert!(refresh.changes && refresh.map, "{refresh:?}");

        // Build output alone refreshes nothing.
        // Under load the first writes can trail in over several batches: wait until the
        // watcher has been quiet for a while before starting.
        let mut quiet_since = Instant::now();
        while quiet_since.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(100));
            if watcher.drain().is_some() {
                quiet_since = Instant::now();
            }
        }
        repo.write("obj/Debug/Other.cs", "// generated\n");
        std::thread::sleep(QUIET + Duration::from_millis(1000));
        assert_eq!(watcher.drain(), None);
    }
}
