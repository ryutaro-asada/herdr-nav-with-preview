//! Builds a `workspace > tab > pane` tree from the flat lists returned by the
//! herdr CLI, grouping tabs under workspaces and panes under tabs by their id
//! fields. Tabs and panes are ordered by id and workspaces by name group (see
//! `workspace_group_key`), so the UI is deterministic.

use anyhow::Result;

use crate::herdr_client::{HerdrApi, Pane, Tab, Workspace};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneNode {
    pub pane_id: String,
    pub tab_id: String,
    pub workspace_id: String,
    pub title: String,
    pub agent: Option<String>,
    pub agent_status: Option<String>,
    pub cwd: Option<String>,
    pub agent_session_id: Option<String>,
    /// Model the agent runs, resolved after build; `None` when unknown.
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabNode {
    pub tab_id: String,
    pub workspace_id: String,
    pub label: String,
    pub number: u32,
    pub agent_status: Option<String>,
    pub panes: Vec<PaneNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceNode {
    pub workspace_id: String,
    pub label: String,
    pub number: u32,
    pub focused: bool,
    pub agent_status: Option<String>,
    /// cwd of the workspace's representative (first) pane, used to resolve the
    /// git branch and the new-workspace default name.
    pub cwd: Option<String>,
    /// Git branch of `cwd`, resolved once after build; `None` outside a repo.
    pub branch: Option<String>,
    pub tabs: Vec<TabNode>,
}

/// Sort key that puts similarly named workspaces next to each other: the
/// label lowercased, with trailing ` (branch)` suffixes and a trailing
/// `-N` / ` N` counter removed. `sptv-video`, `sptv-video-2` and
/// `sptv-video (develop)` all map to `sptv-video`. Falls back to the id for an
/// empty label. Pure.
pub fn workspace_group_key(label: &str, workspace_id: &str) -> String {
    let mut s = label.trim().to_lowercase();
    // Strip trailing "(...)" groups, e.g. "name (feat/x) (develop)".
    while s.ends_with(')') {
        match s.rfind(" (") {
            Some(i) => s.truncate(i),
            None => break,
        }
        s = s.trim_end().to_string();
    }
    // Strip a trailing counter: "name-2", "name 3" (not a bare number).
    let digits = s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 && digits < s.len() {
        let head = &s[..s.len() - digits];
        if let Some(stripped) = head.strip_suffix('-').or_else(|| head.strip_suffix(' ')) {
            if !stripped.is_empty() {
                s = stripped.to_string();
            }
        }
    }
    if s.is_empty() {
        workspace_id.to_lowercase()
    } else {
        s
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tree {
    pub workspaces: Vec<WorkspaceNode>,
}

impl Tree {
    /// Assemble a tree from the three flat lists. Panes are matched to tabs by
    /// `tab_id`; tabs are matched to workspaces by `workspace_id`. Tabs and
    /// panes are sorted by id; workspaces are grouped by similar name (see
    /// `workspace_group_key`). `exclude_pane` drops one pane from the tree,
    /// used to hide the navigator's own overlay pane so it doesn't show up as
    /// a stray `wN:pM` row.
    pub fn build(
        mut workspaces: Vec<Workspace>,
        mut tabs: Vec<Tab>,
        mut panes: Vec<Pane>,
        exclude_pane: Option<&str>,
    ) -> Self {
        if let Some(ex) = exclude_pane {
            panes.retain(|p| p.pane_id != ex);
        }
        panes.sort_by(|a, b| a.pane_id.cmp(&b.pane_id));

        tabs.sort_by(|a, b| a.tab_id.cmp(&b.tab_id));

        // Group similarly named workspaces together ("api", "api-2",
        // "api (main)" sit next to each other), groups alphabetically, then
        // by herdr's workspace number within a group.
        workspaces.sort_by_cached_key(|w| {
            (
                workspace_group_key(&w.label, &w.workspace_id),
                w.number,
                w.workspace_id.clone(),
            )
        });

        let ws_nodes = workspaces
            .into_iter()
            .map(|w| {
                let tab_nodes = tabs
                    .iter()
                    .filter(|t| t.workspace_id == w.workspace_id)
                    .map(|t| {
                        let pane_nodes = panes
                            .iter()
                            .filter(|p| p.tab_id == t.tab_id)
                            .map(|p| PaneNode {
                                pane_id: p.pane_id.clone(),
                                tab_id: p.tab_id.clone(),
                                workspace_id: p.workspace_id.clone(),
                                title: p.display_title(),
                                agent: p.agent.clone(),
                                agent_status: p.agent_status.clone(),
                                cwd: p.cwd.clone(),
                                agent_session_id: p
                                    .agent_session
                                    .as_ref()
                                    .and_then(|s| s.value.clone()),
                                model: None,
                            })
                            .collect();
                        TabNode {
                            tab_id: t.tab_id.clone(),
                            workspace_id: t.workspace_id.clone(),
                            label: t.label.clone(),
                            number: t.number,
                            agent_status: t.agent_status.clone(),
                            panes: pane_nodes,
                        }
                    })
                    .collect::<Vec<TabNode>>();
                let cwd = tab_nodes
                    .first()
                    .and_then(|t| t.panes.first())
                    .and_then(|p| p.cwd.clone());
                WorkspaceNode {
                    workspace_id: w.workspace_id,
                    label: w.label,
                    number: w.number,
                    focused: w.focused,
                    agent_status: w.agent_status,
                    cwd,
                    branch: None,
                    tabs: tab_nodes,
                }
            })
            .collect();

        Tree {
            workspaces: ws_nodes,
        }
    }

    /// Fetch the live tree from herdr and resolve git branches. The
    /// navigator's own pane is always hidden; `also_exclude` hides one more
    /// (a just-closed pane that `pane list` may still report).
    pub fn fetch(api: &dyn HerdrApi, also_exclude: Option<&str>) -> Result<Self> {
        let workspaces = api.workspaces()?;
        let tabs = api.tabs()?;
        let mut panes = api.panes()?;
        if let Some(ex) = also_exclude {
            panes.retain(|p| p.pane_id != ex);
        }
        let mut tree = Self::build(
            workspaces,
            tabs,
            panes,
            crate::herdr_client::own_pane_id().as_deref(),
        );
        tree.resolve_branches();
        tree.resolve_models();
        Ok(tree)
    }

    /// Every pane in the tree, in display order.
    pub fn panes(&self) -> impl Iterator<Item = &PaneNode> {
        self.workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .flat_map(|t| &t.panes)
    }

    /// Resolve each workspace's git branch from its cwd (one git call per
    /// workspace), so rendering never has to invoke git.
    fn resolve_branches(&mut self) {
        for w in &mut self.workspaces {
            w.branch = w.cwd.as_deref().and_then(crate::herdr_client::git_branch);
        }
    }

    /// Resolve each agent pane's model. Claude panes read their transcript by
    /// session id; other agents need one `process-info` call for their argv.
    fn resolve_models(&mut self) {
        use crate::agent_model;
        for p in self
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.tabs)
            .flat_map(|t| &mut t.panes)
        {
            p.model = match p.agent.as_deref() {
                None => None,
                Some("claude") => p
                    .agent_session_id
                    .as_deref()
                    .and_then(|id| agent_model::claude_model(id, p.cwd.as_deref())),
                Some(agent) => {
                    let pick: fn(&[String]) -> Option<String> = if agent == "kiro" {
                        agent_model::kiro_model
                    } else {
                        agent_model::model_from_argv
                    };
                    crate::herdr_client::pane_foreground_argv(&p.pane_id)
                        .iter()
                        .find_map(|argv| pick(argv))
                }
            };
        }
    }

    /// The default label for a new workspace: one past the highest existing
    /// workspace number (falling back to count + 1).
    pub fn next_workspace_number(&self) -> u32 {
        let max = self.workspaces.iter().map(|w| w.number).max().unwrap_or(0);
        max.max(self.workspaces.len() as u32) + 1
    }

    /// Render the tree as indented text. Used by the `--dump-tree` debug command
    /// and handy for assertions.
    pub fn to_indented_text(&self) -> String {
        let mut out = String::new();
        for w in &self.workspaces {
            let label = match &w.branch {
                Some(b) if !b.is_empty() => format!("{} ({})", w.label, b),
                _ => w.label.clone(),
            };
            out.push_str(&format!(
                "{} [{}]{}\n",
                w.workspace_id,
                label,
                if w.focused { " *" } else { "" }
            ));
            for t in &w.tabs {
                out.push_str(&format!("  {} ({})\n", t.tab_id, t.label));
                for p in &t.panes {
                    let agent = p
                        .agent
                        .as_deref()
                        .map(|a| format!(" <{}>", a))
                        .unwrap_or_default();
                    out.push_str(&format!("    {} {}{}\n", p.pane_id, p.title, agent));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::herdr_client::{Pane, Tab, Workspace};

    fn ws(id: &str, label: &str, focused: bool) -> Workspace {
        Workspace {
            workspace_id: id.into(),
            label: label.into(),
            number: 0,
            active_tab_id: None,
            tab_count: 0,
            pane_count: 0,
            focused,
            agent_status: None,
        }
    }

    fn tab(id: &str, ws: &str, label: &str) -> Tab {
        Tab {
            tab_id: id.into(),
            workspace_id: ws.into(),
            label: label.into(),
            number: 0,
            pane_count: 0,
            focused: false,
            agent_status: None,
        }
    }

    fn pane(id: &str, tab: &str, ws: &str, title: &str) -> Pane {
        Pane {
            pane_id: id.into(),
            tab_id: tab.into(),
            workspace_id: ws.into(),
            label: None,
            terminal_title_stripped: Some(title.into()),
            terminal_title: None,
            agent: None,
            agent_status: None,
            focused: false,
            cwd: None,
            agent_session: None,
        }
    }

    #[test]
    fn builds_nested_structure() {
        let tree = Tree::build(
            vec![ws("w2", "second", false), ws("w1", "first", true)],
            vec![
                tab("w1:t1", "w1", "a"),
                tab("w1:t2", "w1", "b"),
                tab("w2:t1", "w2", "c"),
            ],
            vec![
                pane("w1:p1", "w1:t1", "w1", "p1"),
                pane("w1:p2", "w1:t2", "w1", "p2"),
                pane("w2:p1", "w2:t1", "w2", "p3"),
            ],
            None,
        );

        // Grouped by label: "first" (w1) before "second" (w2).
        assert_eq!(tree.workspaces.len(), 2);
        assert_eq!(tree.workspaces[0].workspace_id, "w1");
        assert!(tree.workspaces[0].focused);
        assert_eq!(tree.workspaces[1].workspace_id, "w2");

        // w1 has two tabs each with one pane.
        assert_eq!(tree.workspaces[0].tabs.len(), 2);
        assert_eq!(tree.workspaces[0].tabs[0].tab_id, "w1:t1");
        assert_eq!(tree.workspaces[0].tabs[0].panes.len(), 1);
        assert_eq!(tree.workspaces[0].tabs[0].panes[0].pane_id, "w1:p1");

        // w2 has one tab with one pane.
        assert_eq!(tree.workspaces[1].tabs.len(), 1);
        assert_eq!(tree.workspaces[1].tabs[0].panes[0].pane_id, "w2:p1");
    }

    #[test]
    fn tab_with_multiple_panes() {
        let tree = Tree::build(
            vec![ws("w1", "x", false)],
            vec![tab("w1:t1", "w1", "a")],
            vec![
                pane("w1:p2", "w1:t1", "w1", "second"),
                pane("w1:p1", "w1:t1", "w1", "first"),
            ],
            None,
        );
        let panes = &tree.workspaces[0].tabs[0].panes;
        assert_eq!(panes.len(), 2);
        // Sorted by pane_id.
        assert_eq!(panes[0].pane_id, "w1:p1");
        assert_eq!(panes[1].pane_id, "w1:p2");
    }

    #[test]
    fn exclude_pane_removes_own_overlay() {
        let tree = Tree::build(
            vec![ws("w1", "x", false)],
            vec![tab("w1:t1", "w1", "a")],
            vec![
                pane("w1:p1", "w1:t1", "w1", "real"),
                pane("w1:p9", "w1:t1", "w1", "overlay"),
            ],
            Some("w1:p9"),
        );
        let panes = &tree.workspaces[0].tabs[0].panes;
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].pane_id, "w1:p1");
    }

    #[test]
    fn empty_inputs() {
        let tree = Tree::build(vec![], vec![], vec![], None);
        assert!(tree.workspaces.is_empty());
        assert_eq!(tree.to_indented_text(), "");
        // Default number for the first workspace is 1.
        assert_eq!(tree.next_workspace_number(), 1);
    }

    #[test]
    fn next_workspace_number_is_one_past_max() {
        let mut w1 = ws("w1", "a", false);
        w1.number = 3;
        let mut w2 = ws("w2", "b", false);
        w2.number = 7;
        let tree = Tree::build(vec![w1, w2], vec![], vec![], None);
        assert_eq!(tree.next_workspace_number(), 8);
    }

    #[test]
    fn workspace_without_tabs_and_tab_without_panes() {
        let tree = Tree::build(
            vec![ws("w1", "x", false)],
            vec![tab("w1:t1", "w1", "a")],
            vec![],
            None,
        );
        assert_eq!(tree.workspaces[0].tabs.len(), 1);
        assert!(tree.workspaces[0].tabs[0].panes.is_empty());
    }

    #[test]
    fn indented_text_shows_hierarchy() {
        let tree = Tree::build(
            vec![ws("w1", "proj", true)],
            vec![tab("w1:t1", "w1", "main")],
            vec![pane("w1:p1", "w1:t1", "w1", "shell")],
            None,
        );
        let text = tree.to_indented_text();
        assert!(text.contains("w1 [proj] *"));
        assert!(text.contains("  w1:t1 (main)"));
        assert!(text.contains("    w1:p1 shell"));
    }

    #[test]
    fn group_key_strips_branch_suffix_and_counter() {
        assert_eq!(workspace_group_key("sptv-video", "w1"), "sptv-video");
        assert_eq!(workspace_group_key("sptv-video-2", "w1"), "sptv-video");
        assert_eq!(
            workspace_group_key("sptv-video (develop)", "w1"),
            "sptv-video"
        );
        assert_eq!(
            workspace_group_key("sptv-video (chore/x) (develop)", "w1"),
            "sptv-video"
        );
        assert_eq!(workspace_group_key("Memo 3", "w1"), "memo");
        // Numbers that are the whole name or part of it are kept.
        assert_eq!(workspace_group_key("12", "w1"), "12");
        assert_eq!(workspace_group_key("app2", "w1"), "app2");
        assert_eq!(workspace_group_key("", "wX"), "wx");
    }

    #[test]
    fn similar_workspaces_are_grouped_then_ordered_by_number() {
        let mut a = ws("w1", "sptv-video", false);
        a.number = 1;
        let mut b = ws("w2", "memo", false);
        b.number = 2;
        let mut c = ws("w3", "sptv-video (develop)", false);
        c.number = 3;
        let mut d = ws("w4", "memo-2", false);
        d.number = 4;
        let mut e = ws("w5", "api", false);
        e.number = 5;
        let tree = Tree::build(vec![a, b, c, d, e], vec![], vec![], None);
        let labels: Vec<&str> = tree.workspaces.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "api",
                "memo",
                "memo-2",
                "sptv-video",
                "sptv-video (develop)"
            ]
        );
    }
}
