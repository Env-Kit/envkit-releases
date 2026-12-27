//! Servers → SSH: how the open terminal tabs are arranged (split panes, later windows).
//!
//! The window owns the editing (a pure reducer, `lib/ssh-layout.ts`); the daemon keeps the
//! result so it survives a window reload or unload and is the same for every window (tear-off
//! tabs read the `windows` part). In memory only, next to the tabs: tabs don't survive a daemon
//! restart, so neither does their layout.
//!
//! The doc: `{ rev, groups: [{ id, tree, focus, zoom? }], windows: { label: [groupId] },
//! titles: { tab: name } }`, a tree being `{ pane: tab }` or `{ dir: "row" | "col", ratio, a, b }`.
//! A tab in no group is its own one-pane group (the window draws it so); an older window that
//! knows nothing of layouts keeps working.
//!
//! The daemon treats the tree as data but checks its shape: ids, at most [`MAX_PANES`] panes per
//! group and [`MAX_DEPTH`] levels, a ratio clamped to 0.1–0.9, each tab in one place, focus and
//! zoom on a pane of the group. A tab that is not open (closed between the window's change and
//! this call) is pruned, never an error. `setLayout` with a stale `rev` is refused with CONFLICT:
//! the window reads the doc again and re-applies its change.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::ops::OpError;
use crate::base::sync::Lock;

/// Panes in one group: readability and one WebGL context each.
pub const MAX_PANES: usize = 6;
/// Split levels in one tree.
pub const MAX_DEPTH: usize = 6;
const MAX_GROUPS: usize = 256;
const MAX_WINDOWS: usize = 16;
const MAX_TITLE: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dir {
    /// Side by side (a | b).
    Row,
    /// Above each other (a over b).
    Col,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Node {
    Pane { pane: String },
    Split { dir: Dir, ratio: f64, a: Box<Node>, b: Box<Node> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub tree: Node,
    pub focus: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub rev: u64,
    pub groups: Vec<Group>,
    /// A torn-off window's label → the groups it shows (main shows every other group).
    #[serde(default)]
    pub windows: BTreeMap<String, Vec<String>>,
    /// Names the user gave tabs (Rename on the tab's menu); they follow the tab anywhere.
    #[serde(default)]
    pub titles: BTreeMap<String, String>,
}

fn bad(m: impl Into<String>) -> OpError {
    OpError::new("BAD_PARAMS", m)
}

/// A daemon tab id (`t` + hex today; the shell's `valid_tab` accepts the same).
pub fn valid_tab(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

fn valid_group(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A window label (`ssh-2`; never from the page in practice, the shell writes them).
fn valid_label(l: &str) -> bool {
    !l.is_empty() && l.len() <= 32 && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Node {
    pub fn panes(&self, out: &mut Vec<String>) {
        match self {
            Node::Pane { pane } => out.push(pane.clone()),
            Node::Split { a, b, .. } => {
                a.panes(out);
                b.panes(out);
            }
        }
    }

    fn depth(&self) -> usize {
        match self {
            Node::Pane { .. } => 0,
            Node::Split { a, b, .. } => 1 + a.depth().max(b.depth()),
        }
    }

    /// Ids checked, ratios made finite and clamped.
    fn check(&mut self) -> Result<(), OpError> {
        match self {
            Node::Pane { pane } => {
                if valid_tab(pane) {
                    Ok(())
                } else {
                    Err(bad("a pane's tab id is not valid"))
                }
            }
            Node::Split { ratio, a, b, .. } => {
                if !ratio.is_finite() {
                    return Err(bad("a split's ratio is not a number"));
                }
                *ratio = ratio.clamp(0.1, 0.9);
                a.check()?;
                b.check()
            }
        }
    }

    /// The tree without the panes `keep` refuses; a split left with one side becomes that side.
    pub fn prune(self, keep: &dyn Fn(&str) -> bool) -> Option<Node> {
        match self {
            Node::Pane { pane } => keep(&pane).then_some(Node::Pane { pane }),
            Node::Split { dir, ratio, a, b } => match (a.prune(keep), b.prune(keep)) {
                (Some(a), Some(b)) => Some(Node::Split { dir, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }
}

impl Group {
    pub fn panes(&self) -> Vec<String> {
        let mut v = Vec::new();
        self.tree.panes(&mut v);
        v
    }

    /// Focus and zoom back on a pane of the group (the first one; zoom off).
    fn settle(&mut self) {
        let panes = self.panes();
        if !panes.contains(&self.focus) {
            self.focus = panes.first().cloned().unwrap_or_default();
        }
        if self.zoom.as_ref().is_some_and(|z| !panes.contains(z) || panes.len() < 2) {
            self.zoom = None;
        }
    }
}

impl Doc {
    /// Drops tabs that are not open (and what only they held): panes, empty groups, groups
    /// gone from windows, empty windows, titles. True when anything changed.
    pub fn prune(&mut self, live: &dyn Fn(&str) -> bool) -> bool {
        let before = self.clone();
        let groups = std::mem::take(&mut self.groups);
        self.groups = groups
            .into_iter()
            .filter_map(|mut g| {
                g.tree = g.tree.prune(live)?;
                g.settle();
                Some(g)
            })
            .collect();
        let ids: HashSet<&str> = self.groups.iter().map(|g| g.id.as_str()).collect();
        for list in self.windows.values_mut() {
            list.retain(|g| ids.contains(g.as_str()));
        }
        self.windows.retain(|_, l| !l.is_empty());
        self.titles.retain(|t, _| live(t));
        *self != before
    }

    /// The window's proposed doc, checked. Its `rev` is ignored (the caller compares it).
    pub fn from_input(p: &Value) -> Result<Doc, OpError> {
        let groups = p.get("groups").cloned().unwrap_or(Value::Array(Vec::new()));
        let mut groups: Vec<Group> = serde_json::from_value(groups).map_err(|_| bad("\"groups\" is not a layout"))?;
        if groups.len() > MAX_GROUPS {
            return Err(bad("too many tab groups"));
        }
        let windows: BTreeMap<String, Vec<String>> = match p.get("windows") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|_| bad("\"windows\" is not a map of window → groups"))?,
        };
        let titles: BTreeMap<String, String> = match p.get("titles") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|_| bad("\"titles\" is not a map of tab → name"))?,
        };
        let mut seen_tabs = HashSet::new();
        let mut seen_groups = HashSet::new();
        for g in &mut groups {
            if !valid_group(&g.id) || !seen_groups.insert(g.id.clone()) {
                return Err(bad("a group id is not valid or is used twice"));
            }
            g.tree.check()?;
            if g.tree.depth() > MAX_DEPTH {
                return Err(bad("a group's splits are nested too deep"));
            }
            let panes = g.panes();
            if panes.len() > MAX_PANES {
                return Err(OpError::new("LIMIT", format!("A tab can be split into at most {MAX_PANES} panes.")));
            }
            for t in &panes {
                if !seen_tabs.insert(t.clone()) {
                    return Err(bad("a tab is in two panes"));
                }
            }
            if !panes.contains(&g.focus) {
                return Err(bad("the focused pane is not in its group"));
            }
            if g.zoom.as_ref().is_some_and(|z| !panes.contains(z)) {
                return Err(bad("the zoomed pane is not in its group"));
            }
        }
        if windows.len() > MAX_WINDOWS {
            return Err(bad("too many windows"));
        }
        let mut placed = HashSet::new();
        for (label, list) in &windows {
            if !valid_label(label) {
                return Err(bad("a window label is not valid"));
            }
            for g in list {
                if !seen_groups.contains(g) || !placed.insert(g.clone()) {
                    return Err(bad("a window lists a group that doesn't exist or is in another window"));
                }
            }
        }
        let mut clean = BTreeMap::new();
        for (t, name) in titles {
            if !valid_tab(&t) {
                return Err(bad("a title's tab id is not valid"));
            }
            let name = name.trim();
            if !name.is_empty() {
                clean.insert(t, name.chars().take(MAX_TITLE).collect());
            }
        }
        if clean.len() > MAX_GROUPS * MAX_PANES {
            return Err(bad("too many titles"));
        }
        Ok(Doc { rev: 0, groups, windows, titles: clean })
    }
}

/// The docs of each data folder (the daemon has one; tests run several).
fn docs() -> &'static Mutex<HashMap<PathBuf, Doc>> {
    static D: OnceLock<Mutex<HashMap<PathBuf, Doc>>> = OnceLock::new();
    D.get_or_init(Mutex::default)
}

/// The doc, pruned to the open tabs; true in the second place when pruning changed it (its rev
/// went up: tell the windows).
pub fn get(root: &Path, live: &dyn Fn(&str) -> bool) -> (Doc, bool) {
    let mut all = docs().guard();
    let doc = all.entry(root.to_path_buf()).or_default();
    let changed = doc.prune(live);
    if changed {
        doc.rev += 1;
    }
    (doc.clone(), changed)
}

/// Stores the window's doc when `rev` is the current one (CONFLICT otherwise), pruned to the
/// open tabs. Returns the stored doc (its new rev).
pub fn set(root: &Path, p: &Value, live: &dyn Fn(&str) -> bool) -> Result<Doc, OpError> {
    let rev = p.get("rev").and_then(Value::as_u64).ok_or_else(|| bad("missing parameter \"rev\" (the doc's rev the change was made on)"))?;
    let mut next = Doc::from_input(p)?;
    let mut all = docs().guard();
    let doc = all.entry(root.to_path_buf()).or_default();
    // A tab closed since the window read the doc is pruned on both sides before comparing.
    if doc.prune(live) {
        doc.rev += 1;
    }
    if rev != doc.rev {
        return Err(OpError::new("CONFLICT", "The tab layout changed in another window: read it again and retry."));
    }
    next.prune(live);
    next.rev = doc.rev + 1;
    *doc = next;
    Ok(doc.clone())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pane(t: &str) -> Value {
        json!({ "pane": t })
    }
    fn split(dir: &str, a: Value, b: Value) -> Value {
        json!({ "dir": dir, "ratio": 0.5, "a": a, "b": b })
    }
    fn all_live(_: &str) -> bool {
        true
    }
    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("envkit-layout-test-{name}-{}", std::process::id()))
    }

    #[test]
    fn a_split_tree_round_trips() {
        let p = json!({ "rev": 0, "groups": [{ "id": "g1", "tree": split("row", pane("t1"), split("col", pane("t2"), pane("t3"))), "focus": "t2" }], "titles": { "t1": "  web  " } });
        let doc = Doc::from_input(&p).unwrap();
        assert_eq!(doc.groups[0].panes(), vec!["t1", "t2", "t3"]);
        assert_eq!(doc.titles["t1"], "web");
        let back = serde_json::to_value(&doc).unwrap();
        assert_eq!(back["groups"][0]["tree"]["b"]["dir"], "col");
        assert!(back["groups"][0].get("zoom").is_none());
    }

    #[test]
    fn ratios_are_clamped_and_must_be_numbers() {
        let p = json!({ "groups": [{ "id": "g", "tree": { "dir": "row", "ratio": 0.99, "a": pane("t1"), "b": pane("t2") }, "focus": "t1" }] });
        let doc = Doc::from_input(&p).unwrap();
        assert!(matches!(doc.groups[0].tree, Node::Split { ratio, .. } if (ratio - 0.9).abs() < 1e-9));
        let p = json!({ "groups": [{ "id": "g", "tree": { "dir": "row", "ratio": "half", "a": pane("t1"), "b": pane("t2") }, "focus": "t1" }] });
        assert_eq!(Doc::from_input(&p).unwrap_err().code, "BAD_PARAMS");
        let p = json!({ "groups": [{ "id": "g", "tree": { "dir": "diag", "ratio": 0.5, "a": pane("t1"), "b": pane("t2") }, "focus": "t1" }] });
        assert_eq!(Doc::from_input(&p).unwrap_err().code, "BAD_PARAMS");
    }

    #[test]
    fn invalid_ids_and_shapes_are_refused() {
        let g = |tree: Value, focus: &str| json!({ "groups": [{ "id": "g1", "tree": tree, "focus": focus }] });
        for (p, why) in [
            (g(pane("t-1/.."), "t-1/.."), "tab id"),
            (g(pane(""), ""), "empty tab id"),
            (json!({ "groups": [{ "id": "g 1", "tree": pane("t1"), "focus": "t1" }] }), "group id"),
            (json!({ "groups": [{ "id": "g1", "tree": pane("t1"), "focus": "t1" }, { "id": "g1", "tree": pane("t2"), "focus": "t2" }] }), "group twice"),
            (g(split("row", pane("t1"), pane("t1")), "t1"), "tab twice"),
            (json!({ "groups": [{ "id": "g1", "tree": pane("t1"), "focus": "t1" }, { "id": "g2", "tree": pane("t1"), "focus": "t1" }] }), "tab in two groups"),
            (g(split("row", pane("t1"), pane("t2")), "t3"), "focus elsewhere"),
            (json!({ "groups": [{ "id": "g1", "tree": split("row", pane("t1"), pane("t2")), "focus": "t1", "zoom": "t9" }] }), "zoom elsewhere"),
            (json!({ "groups": [{ "id": "g1", "tree": pane("t1"), "focus": "t1" }], "windows": { "SSH 2": ["g1"] } }), "label"),
            (json!({ "groups": [{ "id": "g1", "tree": pane("t1"), "focus": "t1" }], "windows": { "ssh-2": ["g9"] } }), "unknown group in a window"),
            (json!({ "groups": [{ "id": "g1", "tree": pane("t1"), "focus": "t1" }], "windows": { "ssh-2": ["g1"], "ssh-3": ["g1"] } }), "group in two windows"),
            (json!({ "groups": [], "titles": { "../x": "a" } }), "title id"),
            (json!({ "groups": "nope" }), "groups not a list"),
            (g(json!({ "leaf": "t1" }), "t1"), "unknown node"),
        ] {
            assert_eq!(Doc::from_input(&p).unwrap_err().code, "BAD_PARAMS", "{why}");
        }
    }

    #[test]
    fn caps_on_panes_and_depth() {
        let mut tree = pane("t0");
        for i in 1..MAX_PANES {
            tree = split("row", tree, pane(&format!("t{i}")));
        }
        let ok = json!({ "groups": [{ "id": "g", "tree": tree.clone(), "focus": "t0" }] });
        assert_eq!(Doc::from_input(&ok).unwrap().groups[0].panes().len(), MAX_PANES);
        let too_many = json!({ "groups": [{ "id": "g", "tree": split("col", tree, pane("t99")), "focus": "t0" }] });
        assert_eq!(Doc::from_input(&too_many).unwrap_err().code, "LIMIT");
    }

    #[test]
    fn closing_a_pane_collapses_its_split() {
        // t1 | (t2 / t3); t2 closes → t1 | t3; then t3 → just t1; then t1 → the group goes.
        let p = json!({ "groups": [{ "id": "g1", "tree": split("row", pane("t1"), split("col", pane("t2"), pane("t3"))), "focus": "t2", "zoom": "t3" }], "windows": { "ssh-2": ["g1"] }, "titles": { "t2": "db" } });
        let mut doc = Doc::from_input(&p).unwrap();
        let mut open: HashSet<String> = ["t1", "t2", "t3"].iter().map(|s| s.to_string()).collect();
        open.remove("t2");
        assert!(doc.prune(&|t| open.contains(t)));
        let g = &doc.groups[0];
        assert_eq!(serde_json::to_value(&g.tree).unwrap(), split("row", pane("t1"), pane("t3")));
        assert_eq!(g.focus, "t1", "the focus moves to a pane that is still there");
        assert_eq!(g.zoom.as_deref(), Some("t3"));
        assert!(doc.titles.is_empty());
        open.remove("t3");
        assert!(doc.prune(&|t| open.contains(t)));
        assert_eq!(serde_json::to_value(&doc.groups[0].tree).unwrap(), pane("t1"));
        assert_eq!(doc.groups[0].zoom, None, "one pane left: nothing to zoom");
        open.remove("t1");
        assert!(doc.prune(&|t| open.contains(t)));
        assert!(doc.groups.is_empty());
        assert!(doc.windows.is_empty(), "an emptied window's entry goes");
        assert!(!doc.prune(&|t| open.contains(t)), "nothing left to change");
    }

    #[test]
    fn swapped_panes_are_just_another_valid_tree() {
        let a = Doc::from_input(&json!({ "groups": [{ "id": "g", "tree": split("row", pane("t1"), pane("t2")), "focus": "t1" }] })).unwrap();
        let b = Doc::from_input(&json!({ "groups": [{ "id": "g", "tree": split("row", pane("t2"), pane("t1")), "focus": "t1" }] })).unwrap();
        assert_eq!(a.groups[0].panes(), vec!["t1", "t2"]);
        assert_eq!(b.groups[0].panes(), vec!["t2", "t1"]);
    }

    #[test]
    fn set_needs_the_current_rev_and_prunes_closed_tabs() {
        let r = root("rev");
        let (d0, changed) = get(&r, &all_live);
        assert_eq!((d0.rev, changed), (0, false));
        let change = json!({ "rev": 0, "groups": [{ "id": "g1", "tree": split("row", pane("t1"), pane("t2")), "focus": "t2" }] });
        let d1 = set(&r, &change, &all_live).unwrap();
        assert_eq!(d1.rev, 1);
        // The same change again: made on rev 0, which is gone.
        assert_eq!(set(&r, &change, &all_live).unwrap_err().code, "CONFLICT");
        assert_eq!(set(&r, &json!({ "groups": [] }), &all_live).unwrap_err().code, "BAD_PARAMS");
        // t2 closed: reading prunes and moves the rev on.
        let (d2, changed) = get(&r, &|t| t != "t2");
        assert!(changed);
        assert_eq!(d2.rev, 2);
        assert_eq!(serde_json::to_value(&d2.groups[0].tree).unwrap(), pane("t1"));
        // A change naming a tab that closed meanwhile: stored without it.
        let d3 = set(&r, &json!({ "rev": 2, "groups": [{ "id": "g1", "tree": split("col", pane("t1"), pane("t7")), "focus": "t7" }] }), &|t| t != "t7").unwrap();
        assert_eq!((d3.rev, d3.groups[0].focus.as_str()), (3, "t1"));
        // Another data folder has its own doc.
        assert_eq!(get(&root("other"), &all_live).0.rev, 0);
    }
}
