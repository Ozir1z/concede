//! Named **groups** of projects for the grouped map (ADR 0024).
//!
//! Deterministic rules put every [`Component`] in exactly one [`Group`]; the first rule
//! that matches wins:
//! 1. test projects → *Tests*;
//! 2. a folder shared by two or more projects, one level deeper for a generic folder
//!    (`Tools/Sync/*` → *Sync*);
//! 3. a name prefix shared by two or more projects, beyond the repository's common one
//!    (`Acme.Billing.Api` + `Acme.Billing.Data` → *Billing*);
//! 4. leftovers: *Apps* when they run on their own or no other project references them,
//!    else *Shared*.
//!
//! Test projects don't count in rules 2–4. This is the baseline; a checked-in architecture
//! file will fill the same structure later (ADR 0023).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::components::{Component, ComponentMap, DepStatus};

const APPS: &str = "Apps";
const SHARED: &str = "Shared";
const TESTS: &str = "Tests";

/// Folders that say nothing about what is in them: never a group themselves.
const CONTAINER_DIRS: &[&str] = &["src", "source", "sources", "projects", "code"];
/// Folders that say little: look one level deeper first, but usable as a group.
const BROAD_DIRS: &[&str] = &[
    "apps", "lib", "libs", "modules", "packages", "samples", "services", "tools",
];

/// Which rule put a group together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupRule {
    Tests,
    Folder,
    NamePrefix,
    Position,
}

/// A named set of projects, drawn as one frame on the map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    /// Unique within a repository.
    pub name: String,
    /// The rule that placed the group's first member.
    pub rule: GroupRule,
    /// Component ids, sorted. Never empty.
    pub members: Vec<String>,
}

impl ComponentMap {
    /// Put every component in exactly one group. In reading order: *Apps*, the named
    /// groups alphabetically, *Shared*, *Tests*.
    pub fn groups(&self) -> Vec<Group> {
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        let mut add = |name: &str, rule, id: &str| {
            groups
                .entry(name.to_owned())
                .or_insert_with(|| Group {
                    name: name.to_owned(),
                    rule,
                    members: Vec::new(),
                })
                .members
                .push(id.to_owned());
        };

        let (tests, rest): (Vec<&Component>, Vec<&Component>) =
            self.components.iter().partition(|c| c.is_test);
        for c in tests {
            add(TESTS, GroupRule::Tests, &c.id);
        }

        let by_folder = folder_groups(&rest);
        let (in_folder, rest): (Vec<&Component>, Vec<&Component>) = rest
            .into_iter()
            .partition(|c| by_folder.contains_key(c.id.as_str()));
        for c in in_folder {
            add(&by_folder[c.id.as_str()], GroupRule::Folder, &c.id);
        }

        let by_name = name_groups(&rest);
        for c in rest {
            match by_name.get(c.id.as_str()) {
                Some(name) => add(name, GroupRule::NamePrefix, &c.id),
                None if self.is_used(c) && !c.is_runnable => {
                    add(SHARED, GroupRule::Position, &c.id)
                }
                None => add(APPS, GroupRule::Position, &c.id),
            }
        }

        let mut groups: Vec<Group> = groups.into_values().collect();
        for g in &mut groups {
            g.members.sort();
        }
        // A stable sort: named groups keep the map's alphabetical order.
        groups.sort_by_key(|g| match g.name.as_str() {
            APPS => 0,
            SHARED => 2,
            TESTS => 3,
            _ => 1,
        });
        groups
    }

    /// Per component id, the name a map row shows inside its group: without the first
    /// segment most projects share and without the group's own name. Two that would read
    /// the same in one group keep their full names.
    pub fn short_names(&self, groups: &[Group]) -> BTreeMap<String, String> {
        let first = |c: &Component| c.name.split('.').next().unwrap_or("").to_owned();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for c in &self.components {
            *counts.entry(first(c)).or_default() += 1;
        }
        let common = counts
            .into_iter()
            .find(|(_, n)| *n > 1 && n * 2 > self.components.len())
            .map(|(name, _)| name);

        let mut out = BTreeMap::new();
        for group in groups {
            let members: Vec<(&Component, &str)> = group
                .members
                .iter()
                .filter_map(|id| self.component(id))
                .map(|c| {
                    let mut short = c.name.as_str();
                    for prefix in common.iter().chain([&group.name]) {
                        short = short
                            .strip_prefix(prefix.as_str())
                            .and_then(|rest| rest.strip_prefix('.'))
                            .filter(|rest| !rest.is_empty())
                            .unwrap_or(short);
                    }
                    (c, short)
                })
                .collect();
            for (c, short) in &members {
                let unique = members.iter().filter(|(_, s)| s == short).count() == 1;
                let name = if unique { short } else { c.name.as_str() };
                out.insert(c.id.clone(), name.to_owned());
            }
        }
        out
    }

    /// Whether another non-test project references `c`. Undeclared uses don't count: many
    /// are two types that share a name, and one must not turn an app into a library.
    fn is_used(&self, c: &Component) -> bool {
        self.dependents(&c.id).any(|e| {
            e.from != c.id
                && e.status != DepStatus::Undeclared
                && self.component(&e.from).is_some_and(|from| !from.is_test)
        })
    }
}

/// Rule 2: component id → folder name.
fn folder_groups(components: &[&Component]) -> BTreeMap<String, String> {
    // The folders above each project's own directory.
    let mut parents: Vec<Vec<&str>> = components
        .iter()
        .map(|c| {
            let mut segs: Vec<&str> = c.dir.split('/').filter(|s| !s.is_empty()).collect();
            segs.pop();
            segs
        })
        .collect();
    // A folder that holds every project tells nothing.
    while let Some(first) = parents.first().and_then(|p| p.first().copied()) {
        if !parents.iter().all(|p| p.first() == Some(&first)) {
            break;
        }
        for p in &mut parents {
            p.remove(0);
        }
    }

    // Each project's candidate folders (as paths), most specific first.
    let candidates: Vec<Vec<String>> = parents
        .iter()
        .map(|p| {
            let start = p
                .iter()
                .take_while(|s| is_one_of(s, CONTAINER_DIRS))
                .count();
            let path = |len: usize| p[..len].join("/");
            match p.get(start) {
                None => Vec::new(),
                Some(top) if is_one_of(top, BROAD_DIRS) => {
                    let deeper = p
                        .get(start + 1)
                        .filter(|s| !is_one_of(s, CONTAINER_DIRS))
                        .map(|_| path(start + 2));
                    deeper.into_iter().chain([path(start + 1)]).collect()
                }
                Some(_) => vec![path(start + 1)],
            }
        })
        .collect();

    // Give each project its most specific folder that two or more want. Specific choices
    // are settled before anyone falls back to a broader folder.
    let mut result = BTreeMap::new();
    let mut settled = vec![false; components.len()];
    let depth = candidates.iter().map(Vec::len).max().unwrap_or(0);
    for from_end in (1..=depth).rev() {
        let mut wanted: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, c) in candidates.iter().enumerate() {
            if settled[i] || c.len() < from_end {
                continue;
            }
            wanted.entry(&c[c.len() - from_end]).or_default().push(i);
        }
        for (path, who) in wanted.into_iter().filter(|(_, who)| who.len() > 1) {
            let name = path.rsplit('/').next().unwrap_or(path);
            for i in who {
                settled[i] = true;
                result.insert(components[i].id.clone(), name.to_owned());
            }
        }
    }
    result
}

/// Rule 3: component id → shared name prefix.
fn name_groups(components: &[&Component]) -> BTreeMap<String, String> {
    let names: Vec<Vec<&str>> = components
        .iter()
        .map(|c| c.name.split('.').collect())
        .collect();
    let common = common_prefix(&names);
    let tails: Vec<&[&str]> = names
        .iter()
        .map(|n| n.strip_prefix(common.as_slice()).unwrap_or(n))
        .collect();

    let mut by_first: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, tail) in tails.iter().enumerate() {
        if let Some(first) = tail.first() {
            by_first.entry(first).or_default().push(i);
        }
    }
    let shared: BTreeMap<&str, Vec<usize>> = by_first
        .into_iter()
        .filter(|(_, who)| who.len() > 1)
        .collect();

    let mut result = BTreeMap::new();
    let mut place = |i: usize, name: &str| {
        result.insert(components[i].id.clone(), name.to_owned());
    };
    for (word, who) in &shared {
        // Name it by all its members share: `Microsoft.AspNetCore`, not `Microsoft`.
        let name = group_name(word, who, &tails);
        for &i in who {
            place(i, &name);
        }
    }
    // `FleetOperations` joins the `Fleet` group: same words, no dot.
    for (i, tail) in tails.iter().enumerate() {
        let Some(first) = tail.first().filter(|f| !shared.contains_key(*f)) else {
            continue;
        };
        let home = shared.iter().find(|(word, _)| {
            first
                .strip_prefix(**word)
                .is_some_and(|rest| rest.starts_with(char::is_uppercase))
        });
        if let Some((word, who)) = home {
            place(i, &group_name(word, who, &tails));
        }
    }
    result
}

/// The longest dotted prefix all of `who` share; at least `word`, their first segment.
fn group_name(word: &str, who: &[usize], tails: &[&[&str]]) -> String {
    let Some((&first, others)) = who.split_first() else {
        return word.to_owned();
    };
    let mut name = tails[first];
    for &i in others {
        let same = name.iter().zip(tails[i]).take_while(|(a, b)| a == b);
        name = &name[..same.count()];
    }
    name.join(".")
}

/// The name segments the repository's projects share, tolerating outliers: the first
/// segment when over half have it, then further ones that at least 80% of those have.
fn common_prefix<'a>(names: &[Vec<&'a str>]) -> Vec<&'a str> {
    let mut prefix: Vec<&'a str> = Vec::new();
    let mut pool: Vec<&Vec<&'a str>> = names.iter().collect();
    loop {
        let depth = prefix.len();
        let words: BTreeSet<&'a str> = pool.iter().filter_map(|n| n.get(depth).copied()).collect();
        let next = words.into_iter().find(|word| {
            let have = pool.iter().filter(|n| n.get(depth) == Some(word)).count();
            let enough = if depth == 0 {
                have * 2 > pool.len()
            } else {
                have * 5 >= pool.len() * 4
            };
            // One project alone has no "common" prefix.
            enough && have > 1
        });
        let Some(word) = next else {
            return prefix;
        };
        pool.retain(|n| n.get(depth) == Some(&word));
        prefix.push(word);
    }
}

fn is_one_of(segment: &str, list: &[&str]) -> bool {
    list.iter().any(|s| segment.eq_ignore_ascii_case(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::CodeMap;
    use crate::components::ComponentEdge;
    use crate::model::RepoPath;

    /// Projects without code: `(path, referenced project paths)`.
    fn arch(projects: &[(&str, &[&str])]) -> ComponentMap {
        let files: Vec<(RepoPath, String)> = projects
            .iter()
            .map(|(path, refs)| {
                let up = "../".repeat(path.matches('/').count());
                let refs: String = refs
                    .iter()
                    .map(|r| format!(r#"<ProjectReference Include="{up}{r}"/>"#))
                    .collect();
                (
                    RepoPath::new(*path).unwrap(),
                    format!("<Project><ItemGroup>{refs}</ItemGroup></Project>"),
                )
            })
            .collect();
        ComponentMap::from_sources(
            files.iter().map(|(p, s)| (p.clone(), s.as_str())),
            &CodeMap::default(),
        )
    }

    /// Projects at `<name>/<name>.csproj` without references.
    fn flat(names: &[&str]) -> ComponentMap {
        let paths: Vec<String> = names.iter().map(|n| format!("{n}/{n}.csproj")).collect();
        let projects: Vec<(&str, &[&str])> = paths.iter().map(|p| (p.as_str(), &[][..])).collect();
        arch(&projects)
    }

    /// `Group: project, project` lines, for short assertions.
    fn show(arch: &ComponentMap) -> Vec<String> {
        arch.groups()
            .iter()
            .map(|g| {
                let names: Vec<&str> = g
                    .members
                    .iter()
                    .map(|id| arch.component(id).unwrap().name.as_str())
                    .collect();
                format!("{}: {}", g.name, names.join(", "))
            })
            .collect()
    }

    #[test]
    fn no_projects_no_groups() {
        assert!(arch(&[]).groups().is_empty());
    }

    #[test]
    fn leftovers_split_by_position_and_tests_come_last() {
        let arch = arch(&[
            ("src/Core/Core.csproj", &[]),
            ("src/Web/Web.csproj", &["src/Core/Core.csproj"]),
            ("tests/UnitTests/UnitTests.csproj", &["src/Web/Web.csproj"]),
        ]);
        // Only a test references Web, so it is still an app.
        assert_eq!(
            show(&arch),
            ["Apps: Web", "Shared: Core", "Tests: UnitTests"]
        );
    }

    #[test]
    fn a_program_is_an_app_even_when_referenced() {
        let mut arch = arch(&[
            ("Api/Api.csproj", &[]),
            ("Host/Host.csproj", &["Api/Api.csproj"]),
        ]);
        assert_eq!(show(&arch), ["Apps: Host", "Shared: Api"]);
        arch.components[0].is_runnable = true;
        assert_eq!(show(&arch), ["Apps: Api, Host"]);
    }

    #[test]
    fn an_undeclared_use_does_not_make_an_app_shared() {
        let mut arch = flat(&["Admin", "Web"]);
        arch.edges.push(ComponentEdge {
            from: "Admin/Admin.csproj".into(),
            to: "Web/Web.csproj".into(),
            count: 3,
            status: DepStatus::Undeclared,
            implied: false,
        });
        assert_eq!(show(&arch), ["Apps: Admin, Web"]);
    }

    #[test]
    fn a_shared_top_folder_is_a_group_and_a_lone_one_is_not() {
        let arch = arch(&[
            ("Portal/Portal.Data/Portal.Data.csproj", &[]),
            ("Portal/Portal.Web/Portal.Web.csproj", &[]),
            ("Cloud/Workers/Workers.csproj", &[]),
            ("Server/Server.csproj", &[]),
        ]);
        assert_eq!(
            show(&arch),
            ["Apps: Workers, Server", "Portal: Portal.Data, Portal.Web"]
        );
    }

    #[test]
    fn a_broad_folder_goes_one_level_deeper_and_collects_its_loners() {
        let arch = arch(&[
            ("Server/Server.csproj", &[]),
            ("Tools/Backup/Backup.csproj", &[]),
            ("Tools/Chat/Bot/Bot.csproj", &[]),
            ("Tools/Sync/src/Sync.Data/Sync.Data.csproj", &[]),
            ("Tools/Sync/src/Sync.Service/Sync.Service.csproj", &[]),
        ]);
        assert_eq!(
            show(&arch),
            [
                "Apps: Server",
                "Sync: Sync.Data, Sync.Service",
                "Tools: Backup, Bot"
            ]
        );
    }

    #[test]
    fn a_folder_around_everything_is_ignored() {
        let arch = arch(&[
            ("Product/Billing/Api/Api.csproj", &[]),
            ("Product/Billing/Db/Db.csproj", &[]),
            ("Product/Web/Web.csproj", &[]),
        ]);
        assert_eq!(show(&arch), ["Apps: Web", "Billing: Api, Db"]);
    }

    #[test]
    fn name_prefixes_group_beyond_the_common_one() {
        let arch = flat(&[
            "Acme.Core",
            "Acme.Core.Services",
            "Acme.Fleet.Connect",
            "Acme.Fleet.Orders",
            "Acme.FleetCenter.Integration",
            "Acme.Web",
            "Viewer",
        ]);
        assert_eq!(
            show(&arch),
            [
                "Apps: Acme.Web, Viewer",
                "Core: Acme.Core.Services, Acme.Core",
                "Fleet: Acme.Fleet.Connect, Acme.Fleet.Orders, Acme.FleetCenter.Integration",
            ]
        );
    }

    #[test]
    fn a_prefix_outside_the_common_one_keeps_its_full_name() {
        let arch = flat(&[
            "Acme.Api",
            "Acme.Data",
            "Acme.Web",
            "Microsoft.AspNetCore.Alpha",
            "Microsoft.AspNetCore.Beta",
        ]);
        assert_eq!(
            show(&arch),
            [
                "Apps: Acme.Api, Acme.Data, Acme.Web",
                "Microsoft.AspNetCore: Microsoft.AspNetCore.Alpha, Microsoft.AspNetCore.Beta",
            ]
        );
    }

    #[test]
    fn a_prefix_every_project_shares_is_no_group() {
        let arch = flat(&["Acme.Shop", "Acme.Shop.Data", "Acme.Shop.Web"]);
        assert_eq!(
            show(&arch),
            ["Apps: Acme.Shop.Data, Acme.Shop.Web, Acme.Shop"]
        );
    }

    #[test]
    fn short_names_drop_what_the_map_already_says() {
        let arch = flat(&[
            "Acme.Core",
            "Acme.Core.Services",
            "Acme.Web",
            "Acme.Fleet.Connect",
            "Acme.Fleet.Orders",
            "Viewer",
        ]);
        let names = arch.short_names(&arch.groups());
        let of = |name: &str| {
            let c = arch.components.iter().find(|c| c.name == name).unwrap();
            names[&c.id].as_str()
        };
        assert_eq!(of("Acme.Core"), "Core");
        assert_eq!(of("Acme.Core.Services"), "Services");
        assert_eq!(of("Acme.Fleet.Orders"), "Orders");
        assert_eq!(of("Acme.Web"), "Web");
        assert_eq!(of("Viewer"), "Viewer");
    }

    #[test]
    fn short_names_stay_full_when_they_would_clash() {
        let arch = flat(&["Acme.Api", "Acme.Data", "Acme.Web", "Web"]);
        let names = arch.short_names(&arch.groups());
        let mut all: Vec<&str> = names.values().map(String::as_str).collect();
        all.sort();
        assert_eq!(all, ["Acme.Web", "Api", "Data", "Web"]);
    }

    #[test]
    fn every_project_lands_in_exactly_one_group() {
        let arch = arch(&[
            ("Root.csproj", &[]),
            ("Tools/A/A.csproj", &[]),
            ("lib/X.One/X.One.csproj", &[]),
            ("lib/X.Two/X.Two.csproj", &[]),
            ("X.Three/X.Three.csproj", &[]),
            ("X.Four/X.Four.csproj", &["X.Three/X.Three.csproj"]),
            ("test/T/T.csproj", &[]),
        ]);
        let mut placed: Vec<String> = arch.groups().into_iter().flat_map(|g| g.members).collect();
        placed.sort();
        let mut all: Vec<String> = arch.components.iter().map(|c| c.id.clone()).collect();
        all.sort();
        assert_eq!(placed, all);
    }
}
