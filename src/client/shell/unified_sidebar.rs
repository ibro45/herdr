use super::sidebar::{workspace_label, workspace_selection_background};
use super::*;
use crate::api::schema::AgentStatus;

pub(in crate::client::shell) enum SpaceChild<'a> {
    Agent(super::super::agent_sidebar::AgentRow, &'a str),
    Pane(&'a crate::protocol::ClientShellPane, &'a ClientShellTab),
    Tab(&'a ClientShellTab),
    SettledToggle {
        workspace_id: &'a str,
        count: usize,
        expanded: bool,
    },
}

#[derive(Clone, Copy)]
pub(in crate::client::shell) struct PaneInboxView<'a> {
    pub(in crate::client::shell) pinned: &'a HashSet<String>,
    pub(in crate::client::shell) settled: &'a HashSet<String>,
    pub(in crate::client::shell) expanded_settled: &'a HashSet<String>,
}

impl SpaceChild<'_> {
    fn pane_id(&self) -> Option<&str> {
        match self {
            Self::Agent(row, _) => Some(row.pane_id.as_str()),
            Self::Pane(pane, _) => Some(pane.pane_id.as_str()),
            Self::Tab(_) | Self::SettledToggle { .. } => None,
        }
    }
}

const FOLDED_STATUSES: [AgentStatus; 3] = [
    AgentStatus::Blocked,
    AgentStatus::Working,
    AgentStatus::Done,
];

#[derive(Default)]
pub(in crate::client::shell) struct FoldedSummary {
    pub(in crate::client::shell) panes: usize,
    pub(in crate::client::shell) statuses: [usize; FOLDED_STATUSES.len()],
}

pub(in crate::client::shell) fn record_sidebar_tab_hit(
    hits: &mut ShellHitMap,
    rect: Rect,
    tab_id: &str,
) {
    if let Some((group, id)) = hits.sidebar_tab_groups.last_mut() {
        if id == tab_id {
            *group = group.union(rect);
            return;
        }
    }
    hits.sidebar_tab_groups.push((rect, tab_id.to_owned()));
}

pub(in crate::client::shell) fn render_pane_highlight(
    buffer: &mut Buffer,
    rect: Rect,
    indent: u16,
    palette: &Palette,
) {
    if indent == 0 {
        return;
    }
    buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
    for line in rect.y..rect.bottom() {
        put_text(
            buffer,
            rect.x + indent - 1,
            line,
            1,
            "▌",
            Style::default().fg(palette.accent),
        );
    }
}

pub(super) fn render_sidebar_cursor(buffer: &mut Buffer, rect: Rect, focused: bool, palette: &Palette) {
    let style = Style::default().add_modifier(Modifier::UNDERLINED);
    buffer.set_style(
        rect,
        if focused {
            style
        } else {
            style.bg(workspace_selection_background(palette))
        },
    );
}

pub(in crate::client::shell) fn workspace_has_children(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    config: &ClientShellConfig,
) -> bool {
    if !config.spaces.unified_tree {
        return false;
    }
    if config.spaces.show_other_panes {
        return snapshot
            .tabs
            .iter()
            .any(|tab| tab.workspace_id == workspace_id);
    }
    let agents: HashSet<&str> = snapshot
        .agents
        .iter()
        .filter(|agent| agent.workspace_id == workspace_id)
        .map(|agent| agent.pane_id.as_str())
        .collect();
    if agents.is_empty() {
        return false;
    }
    let tabs: HashSet<&str> = snapshot
        .tabs
        .iter()
        .filter(|tab| tab.workspace_id == workspace_id)
        .map(|tab| tab.tab_id.as_str())
        .collect();
    snapshot.panes.iter().any(|pane| {
        pane.workspace_id == workspace_id
            && tabs.contains(pane.tab_id.as_str())
            && agents.contains(pane.pane_id.as_str())
    })
}

pub(in crate::client::shell) fn space_rows<'a>(
    snapshot: &'a ClientShellSnapshot,
    workspaces: Vec<WorkspaceEntry>,
    config: &ClientShellConfig,
    folded_spaces: &HashSet<String>,
) -> Vec<(WorkspaceEntry, Option<SpaceChild<'a>>)> {
    space_rows_with_inbox(snapshot, workspaces, config, folded_spaces, None)
}

pub(in crate::client::shell) fn space_rows_with_inbox<'a>(
    snapshot: &'a ClientShellSnapshot,
    workspaces: Vec<WorkspaceEntry>,
    config: &ClientShellConfig,
    folded_spaces: &HashSet<String>,
    inbox: Option<PaneInboxView<'_>>,
) -> Vec<(WorkspaceEntry, Option<SpaceChild<'a>>)> {
    let mut children = HashMap::<&str, Vec<SpaceChild>>::new();
    if config.spaces.unified_tree {
        let show_other_panes = config.spaces.show_other_panes;
        let agents_by_pane: HashMap<_, _> = snapshot
            .agents
            .iter()
            .map(|agent| (agent.pane_id.as_str(), agent))
            .collect();
        let mut panes_by_tab = HashMap::<&str, Vec<_>>::new();
        for pane in &snapshot.panes {
            if !folded_spaces.contains(&pane.workspace_id) {
                panes_by_tab.entry(&pane.tab_id).or_default().push(pane);
            }
        }
        for tab in &snapshot.tabs {
            if folded_spaces.contains(&tab.workspace_id) {
                continue;
            }
            let rows = children.entry(&tab.workspace_id).or_default();
            if let Some(panes) = panes_by_tab.remove(tab.tab_id.as_str()) {
                rows.extend(panes.into_iter().filter_map(|pane| {
                    agents_by_pane
                        .get(pane.pane_id.as_str())
                        .and_then(|agent| {
                            super::super::agent_sidebar::unified_agent_row(snapshot, agent, config)
                        })
                        .map(|mut row| {
                            row.focused = snapshot.focused_tab_id.as_deref() == Some(&tab.tab_id)
                                && snapshot.focused_workspace_id.as_deref()
                                    == Some(tab.workspace_id.as_str());
                            SpaceChild::Agent(row, &tab.tab_id)
                        })
                        .or_else(|| show_other_panes.then_some(SpaceChild::Pane(pane, tab)))
                }));
            } else if show_other_panes {
                rows.push(SpaceChild::Tab(tab));
            }
        }
    }
    let mut rows = Vec::with_capacity(workspaces.len());
    for entry in workspaces {
        let workspace_id = snapshot.workspaces[entry.index].workspace_id.as_str();
        rows.push((entry, None));
        if let Some(space_children) = children.remove(workspace_id) {
            if let Some(inbox) = inbox.filter(|inbox| {
                !inbox.pinned.is_empty() || !inbox.settled.is_empty()
            }) {
                let mut pinned = Vec::new();
                let mut normal = Vec::new();
                let mut settled = Vec::new();
                for child in space_children {
                    if child.pane_id().is_some_and(|id| inbox.pinned.contains(id)) {
                        pinned.push(child);
                    } else if child.pane_id().is_some_and(|id| inbox.settled.contains(id)) {
                        settled.push(child);
                    } else {
                        normal.push(child);
                    }
                }
                rows.extend(pinned.into_iter().map(|child| (entry, Some(child))));
                rows.extend(normal.into_iter().map(|child| (entry, Some(child))));
                if !settled.is_empty() {
                    let expanded = inbox.expanded_settled.contains(workspace_id);
                    rows.push((
                        entry,
                        Some(SpaceChild::SettledToggle {
                            workspace_id,
                            count: settled.len(),
                            expanded,
                        }),
                    ));
                    if expanded {
                        rows.extend(settled.into_iter().map(|child| (entry, Some(child))));
                    }
                }
            } else {
                rows.extend(space_children.into_iter().map(|child| (entry, Some(child))));
            }
        }
    }
    rows
}

pub(in crate::client::shell) fn render_pin_badge(
    buffer: &mut Buffer,
    rect: Rect,
    palette: &Palette,
) {
    if rect.width >= 3 {
        put_right_text(buffer, rect, rect.y, "★", Style::default().fg(palette.accent));
    }
}

pub(in crate::client::shell) fn render_settled_toggle(
    buffer: &mut Buffer,
    rect: Rect,
    indented: bool,
    count: usize,
    expanded: bool,
    palette: &Palette,
) {
    let x = rect.x.saturating_add(if indented { 4 } else { 2 });
    let marker = if expanded { "▾" } else { "▸" };
    let text = format!("{marker} settled [{count}]");
    put_segment(
        buffer,
        x,
        rect.y,
        rect.right(),
        &text,
        Style::default().fg(palette.overlay0),
    );
}

pub(in crate::client::shell) fn folded_summaries<'a>(
    snapshot: &'a ClientShellSnapshot,
    folded_spaces: &HashSet<String>,
    config: &ClientShellConfig,
) -> HashMap<&'a str, FoldedSummary> {
    let mut summaries = HashMap::<&'a str, FoldedSummary>::new();
    if !config.spaces.unified_tree || folded_spaces.is_empty() {
        return summaries;
    }
    let agents_by_pane: HashMap<_, _> = snapshot
        .agents
        .iter()
        .filter(|agent| folded_spaces.contains(&agent.workspace_id))
        .map(|agent| (agent.pane_id.as_str(), agent))
        .collect();
    let mut panes_by_tab = HashMap::<&str, Vec<_>>::new();
    for pane in &snapshot.panes {
        if folded_spaces.contains(&pane.workspace_id) {
            panes_by_tab.entry(pane.tab_id.as_str()).or_default().push(pane);
        }
    }
    for tab in &snapshot.tabs {
        if !folded_spaces.contains(&tab.workspace_id) {
            continue;
        }
        let summary = summaries.entry(tab.workspace_id.as_str()).or_default();
        if let Some(panes) = panes_by_tab.remove(tab.tab_id.as_str()) {
            for pane in panes {
                if let Some(agent) = agents_by_pane.get(pane.pane_id.as_str()) {
                    summary.panes += 1;
                    if let Some(index) = FOLDED_STATUSES
                        .iter()
                        .position(|status| *status == agent.agent_status)
                    {
                        summary.statuses[index] += 1;
                    }
                } else if config.spaces.show_other_panes {
                    summary.panes += 1;
                }
            }
        } else if config.spaces.show_other_panes {
            summary.panes += 1;
        }
    }
    summaries
}

pub(in crate::client::shell) fn ordinary_pane_label<'a>(
    pane: &'a crate::protocol::ClientShellPane,
    tab: &'a ClientShellTab,
) -> &'a str {
    let non_empty = |value: Option<&'a str>| value.map(str::trim).filter(|s| !s.is_empty());
    non_empty(pane.label.as_deref())
        .or_else(|| non_empty(Some(tab.label.as_str())))
        .or_else(|| {
            let cwd = non_empty(pane.foreground_cwd.as_deref())
                .or_else(|| non_empty(pane.cwd.as_deref()))?;
            let name = cwd
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()?;
            Some(if name.is_empty() { cwd } else { name })
        })
        .unwrap_or(&pane.pane_id)
}

pub(in crate::client::shell) fn render_unified_heading(
    buffer: &mut Buffer,
    area: Rect,
    workspace: &ClientShellWorkspace,
    indented: bool,
    focused_without_child: bool,
    summary: Option<&FoldedSummary>,
    config: &ClientShellConfig,
) {
    let palette = &config.palette;
    let label = workspace_label(workspace, indented);
    let style = Style::default().fg(palette.accent);
    let style = config
        .spaces
        .rows
        .iter()
        .flatten()
        .find(|token| matches!(token.parts().0, crate::config::SpaceSidebarToken::Workspace))
        .and_then(|token| token.style_for_value(label))
        .map_or(style, |patch| crate::ui::sidebar_token_style(style, patch));
    let style = if focused_without_child {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    };
    let indent = area.width.min(if indented { 2 } else { 0 });
    let mut width = area.width - indent;
    let mut right_edge = area.right();
    if let Some(summary) = summary {
        let suffix = format!("[{}]", summary.panes);
        let suffix_width = display_width(&suffix);
        if width > suffix_width + 1 {
            put_right_text(
                buffer,
                area,
                area.y,
                &suffix,
                Style::default().fg(palette.overlay0),
            );
            width -= suffix_width + 1;
            right_edge = right_edge.saturating_sub(suffix_width + 1);
        }
    }
    let show_git_status = config
        .spaces
        .rows
        .iter()
        .flatten()
        .any(|token| matches!(token.parts().0, crate::config::SpaceSidebarToken::GitStatus));
    if show_git_status {
        if let Some((ahead, behind)) = workspace
            .git_ahead_behind
            .filter(|(ahead, behind)| *ahead > 0 || *behind > 0)
        {
            let mut git_segments = Vec::new();
            if ahead > 0 {
                git_segments.push((format!("↑{ahead}"), palette.green));
            }
            if ahead > 0 && behind > 0 {
                git_segments.push((" ".to_owned(), palette.overlay0));
            }
            if behind > 0 {
                git_segments.push((format!("↓{behind}"), palette.red));
            }
            let git_width: u16 = git_segments
                .iter()
                .map(|(text, _)| display_width(text))
                .sum();
            if width > git_width + 1
                && width.saturating_sub(git_width + 1) >= display_width(label).min(4)
            {
                let mut gx = right_edge.saturating_sub(git_width);
                for (text, color) in git_segments {
                    gx = put_segment(
                        buffer,
                        gx,
                        area.y,
                        right_edge,
                        &text,
                        Style::default().fg(color),
                    );
                }
                width -= git_width + 1;
            }
        }
    }
    let mut statuses = Vec::new();
    if let Some(summary) = summary {
        for (status, count) in FOLDED_STATUSES.into_iter().zip(summary.statuses) {
            if count > 0 {
                let segment = format!(" {} {count}", status_icon(status, config.status_indicators));
                let segment_width = display_width(&segment);
                if let Some(remaining) = width.checked_sub(segment_width) {
                    if remaining >= display_width(label).min(4) {
                        width = remaining;
                        statuses.push((segment, status_color(status, palette)));
                    }
                }
            }
        }
    }
    let label = crate::ui::truncate_end(label, usize::from(width));
    put_text(buffer, area.x + indent, area.y, width, &label, style);
    let mut x = area.x + indent + display_width(&label);
    for (segment, color) in statuses {
        x = put_segment(
            buffer,
            x,
            area.y,
            area.right(),
            &segment,
            Style::default().fg(color),
        );
    }
}
