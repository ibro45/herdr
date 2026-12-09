use super::unified_sidebar::{
    folded_summaries, ordinary_pane_label, record_sidebar_tab_hit, render_pane_highlight,
    render_pin_badge, render_settled_toggle, render_sidebar_cursor, render_unified_heading,
    FoldedSummary,
};
pub(in crate::client::shell) use super::unified_sidebar::{
    space_rows, space_rows_with_inbox, workspace_has_children, PaneInboxView, SpaceChild,
};
use super::*;
use ratatui::{
    text::Line,
    widgets::{Paragraph, Widget},
};

pub(in crate::client::shell) fn workspace_selection_background(
    palette: &Palette,
) -> ratatui::style::Color {
    if palette.selection_bg == ratatui::style::Color::Reset {
        palette.active_row_bg
    } else {
        palette.selection_bg
    }
}

pub(in crate::client::shell) fn workspace_active_background(
    palette: &Palette,
    navigating: bool,
) -> ratatui::style::Color {
    // The fallback cursor shares the active-row color; only fill the cursor while navigating.
    if navigating && palette.selection_bg == ratatui::style::Color::Reset {
        palette.sidebar_bg
    } else {
        palette.active_row_bg
    }
}

pub(in crate::client::shell) fn collapsed_sidebar_sections(
    area: Rect,
) -> (Rect, Option<u16>, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.is_empty() {
        return (Rect::default(), None, Rect::default());
    }
    if content.height < 7 {
        return (content, None, Rect::default());
    }
    let workspace_height = content.height.div_ceil(2);
    let divider_y = content.y + workspace_height;
    let detail_height = content.height.saturating_sub(workspace_height + 1);
    (
        Rect::new(content.x, content.y, content.width, workspace_height),
        Some(divider_y),
        Rect::new(content.x, divider_y + 1, content.width, detail_height),
    )
}

pub(crate) fn render_collapsed_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    let selected_workspace_id = state
        .selected_workspace_id
        .map(|target| target.workspace_id.as_str());
    let selection_background = workspace_selection_background(palette);
    let active_background = workspace_active_background(palette, selected_workspace_id.is_some());
    render_sidebar_background(buffer, area, palette);
    let (workspace_area, divider_y, detail_area) = collapsed_sidebar_sections(area);
    let entries = config
        .spaces
        .unified_tree
        .then(|| workspace_entries(snapshot, state.collapsed_groups));
    let height = usize::from(workspace_area.height);
    let count = entries.as_ref().map_or(snapshot.workspaces.len(), Vec::len);
    let mut start = 0;
    if let Some(entries) = &entries {
        hits.workspace_body = workspace_area;
        hits.workspace_max_scroll = count.saturating_sub(height);
        start = (*state.workspace_scroll).min(hits.workspace_max_scroll);
        if height > 0 {
            let selected = std::mem::take(state.reveal_navigation_workspace)
                .then_some(selected_workspace_id)
                .flatten();
            let focused = std::mem::take(state.reveal_focused_workspace)
                .then_some(snapshot.focused_workspace_id.as_deref())
                .flatten();
            if let Some(row) = selected.or(focused).and_then(|id| {
                entries
                    .iter()
                    .position(|entry| snapshot.workspaces[entry.index].workspace_id == id)
            }) {
                start = start.clamp((row + 1).saturating_sub(height), row);
            }
        }
        *state.workspace_scroll = start;
    }
    for (row, position) in (start..count).take(height).enumerate() {
        let (index, number) = entries
            .as_ref()
            .map_or((position, position + 1), |entries| {
                let entry = entries[position];
                (entry.index, entry.number)
            });
        let workspace = &snapshot.workspaces[index];
        let rect = Rect::new(
            workspace_area.x,
            workspace_area.y + row as u16,
            workspace_area.width,
            1,
        );
        let selected = selected_workspace_id == Some(workspace.workspace_id.as_str());
        if selected {
            buffer.set_style(rect, Style::default().bg(selection_background));
        } else if workspace.focused {
            buffer.set_style(rect, Style::default().bg(active_background));
        }
        let number_style = if selected {
            Style::default()
                .fg(palette.overlay1)
                .bg(selection_background)
        } else if workspace.focused {
            Style::default().fg(palette.text).bg(active_background)
        } else {
            Style::default().fg(palette.overlay0)
        };
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width.min(2),
            &format!("{number:<2}"),
            number_style,
        );
        let status = if config.spaces.unified_tree {
            displayed_workspace_status(snapshot, workspace, state.collapsed_groups)
        } else {
            workspace.agent_status
        };
        put_text(
            buffer,
            rect.x.saturating_add(2),
            rect.y,
            rect.width.saturating_sub(2),
            status_icon(status, config.status_indicators),
            Style::default().fg(status_color(status, palette)),
        );
        hits.workspaces.push(WorkspaceHit {
            rect,
            endpoint_id: state.active_endpoint_id.clone(),
            workspace_id: workspace.workspace_id.clone(),
            indented: false,
            group_toggle: None,
        });
    }

    if let Some(divider_y) = divider_y {
        put_text(
            buffer,
            workspace_area.x,
            divider_y,
            workspace_area.width,
            &"─".repeat(workspace_area.width as usize),
            Style::default().fg(palette.surface_dim),
        );
    }

    let detail_content = Rect::new(
        detail_area.x,
        detail_area.y,
        detail_area.width,
        detail_area.height.saturating_sub(1),
    );
    for (index, pane_id) in super::ordered_agent_pane_ids(snapshot, config.agent_panel_sort)
        .into_iter()
        .take(detail_content.height as usize)
        .enumerate()
    {
        let Some(agent) = snapshot
            .agents
            .iter()
            .find(|agent| agent.pane_id == pane_id)
        else {
            continue;
        };
        let rect = Rect::new(
            detail_content.x,
            detail_content.y + index as u16,
            detail_content.width,
            1,
        );
        if agent.focused {
            buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
        }
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width.min(2),
            &format!("{:<2}", index + 1),
            Style::default().fg(if agent.focused {
                palette.text
            } else {
                palette.overlay0
            }),
        );
        put_text(
            buffer,
            rect.x.saturating_add(2),
            rect.y,
            rect.width.saturating_sub(2),
            status_icon(agent.agent_status, config.status_indicators),
            Style::default().fg(status_color(agent.agent_status, palette)),
        );
        hits.agents.push((rect, pane_id));
    }
    hits.sidebar_toggle = if area.is_empty() || workspace_area.width == 0 {
        Rect::default()
    } else {
        Rect::new(
            workspace_area.x + workspace_area.width / 2,
            area.bottom().saturating_sub(1),
            1,
            1,
        )
    };
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "»",
        if super::super::global_menu::global_menu_attention(snapshot) {
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.overlay0)
        },
    );
}

pub(crate) fn render_sidebar(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    render_sidebar_background(buffer, area, palette);
    hits.sidebar_divider = if area.is_empty() {
        Rect::default()
    } else {
        Rect::new(area.right().saturating_sub(1), area.y, 1, area.height)
    };
    let (workspace_area, detail_area) = if config.spaces.unified_tree {
        (
            Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height),
            Rect::default(),
        )
    } else {
        hits.sidebar_section_divider =
            crate::ui::sidebar_section_divider_rect(area, state.sidebar_section_split);
        crate::ui::expanded_sidebar_sections(area, state.sidebar_section_split)
    };
    put_text(
        buffer,
        workspace_area.x,
        workspace_area.y,
        workspace_area.width,
        " spaces",
        Style::default()
            .fg(palette.overlay0)
            .add_modifier(Modifier::BOLD),
    );

    let entries = space_rows_with_inbox(
        snapshot,
        workspace_entries(snapshot, state.collapsed_groups),
        config,
        state.folded_spaces,
        Some(PaneInboxView {
            pinned: state.pinned_panes,
            settled: state.settled_panes,
            expanded_settled: state.expanded_settled_spaces,
        }),
    );
    let header_rows = if config.spaces.unified_tree && !config.agent_header_rows.is_empty() {
        let max_rows = workspace_area
            .height
            .saturating_sub(WORKSPACE_HEADER_ROWS + 2) as usize;
        let count = config.agent_header_rows.len().min(max_rows);
        for (index, row) in config.agent_header_rows.iter().take(count).enumerate() {
            Paragraph::new(Line::from(row.as_str()))
                .style(Style::default().fg(palette.text))
                .render(
                    Rect::new(
                        workspace_area.x,
                        workspace_area.y + WORKSPACE_HEADER_ROWS + index as u16,
                        workspace_area.width,
                        1,
                    ),
                    buffer,
                );
        }
        if count > 0 {
            (count as u16).saturating_add(1)
        } else {
            0
        }
    } else {
        0
    };
    let body_offset = WORKSPACE_HEADER_ROWS.saturating_add(header_rows);
    let body = Rect::new(
        workspace_area.x,
        workspace_area.y.saturating_add(body_offset),
        workspace_area.width,
        workspace_area.height.saturating_sub(body_offset + 1),
    );
    hits.workspace_body = body;
    hits.unified_spaces = config.spaces.unified_tree;
    let row_heights = entries
        .iter()
        .map(|(entry, tab)| {
            match tab {
                Some(SpaceChild::Agent(row, _)) => {
                    return row.rows.len().clamp(1, u16::MAX as usize) as u16
                }
                Some(
                    SpaceChild::Pane(..)
                    | SpaceChild::Tab(_)
                    | SpaceChild::SettledToggle { .. },
                ) => return 1,
                None if config.spaces.unified_tree => return 1,
                None => {}
            }
            snapshot
                .workspaces
                .get(entry.index)
                .map(|workspace| {
                    workspace_rows(
                        workspace,
                        displayed_workspace_status(snapshot, workspace, state.collapsed_groups),
                        entry.indented,
                        &config.spaces,
                    )
                    .len()
                    .max(1)
                    .min(u16::MAX as usize) as u16
                })
                .unwrap_or(1)
        })
        .collect::<Vec<_>>();
    let gaps = entries
        .iter()
        .enumerate()
        .map(|(index, _)| {
            entries.get(index + 1).map_or(0, |(next, tab)| match tab {
                None if !next.indented => config.spaces.row_gap,
                None if entries[index].1.is_some() => config.agents.row_gap,
                Some(_) if entries[index].1.is_none() => config.spaces.row_gap.saturating_sub(1),
                Some(_) if entries[index].1.is_some() => config.agents.row_gap,
                _ => 0,
            })
        })
        .collect::<Vec<_>>();
    let mut metrics = super::scroll::list_scroll_metrics(
        &row_heights,
        &gaps,
        body.height,
        *state.workspace_scroll,
    );
    let reveal_navigation = config.spaces.unified_tree
        && !body.is_empty()
        && std::mem::take(state.reveal_navigation_workspace);
    let reveal_focus = !body.is_empty() && std::mem::take(state.reveal_focused_workspace);
    if reveal_focus || reveal_navigation {
        let selected = state
            .sidebar_cursor
            .filter(|_| reveal_navigation)
            .and_then(|cursor| {
                entries.iter().position(|(entry, tab)| {
                    cursor.matches_row(&snapshot.workspaces[entry.index].workspace_id, tab.as_ref())
                })
            })
            .or_else(|| {
                let target = state.selected_workspace_id.filter(|_| reveal_navigation)?;
                entries.iter().position(|(entry, tab)| {
                    tab.is_none()
                        && target.matches(
                            state.active_endpoint_id,
                            &snapshot.workspaces[entry.index].workspace_id,
                        )
                })
            });
        let target = selected.or_else(|| {
            if reveal_focus {
                entries
                    .iter()
                    .position(|(_, child)| match child {
                        Some(SpaceChild::Agent(row, _)) => {
                            snapshot.focused_pane_id.as_deref() == Some(&row.pane_id)
                        }
                        Some(SpaceChild::Pane(pane, _)) => pane.focused,
                        Some(SpaceChild::Tab(tab)) => tab.focused,
                        Some(SpaceChild::SettledToggle { .. }) | None => false,
                    })
                    .or_else(|| {
                        entries.iter().position(|(entry, child)| {
                            child.is_none() && snapshot.workspaces[entry.index].focused
                        })
                    })
            } else {
                None
            }
        });
        if let Some(target) = target {
            *state.workspace_scroll = super::scroll::list_scroll_start_to_reveal(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
                target,
            );
            metrics = super::scroll::list_scroll_metrics(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
            );
        }
    }
    hits.workspace_max_scroll = metrics.max_offset_from_bottom;
    hits.workspace_scroll_metrics = Some(metrics);
    *state.workspace_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let folded_summaries = folded_summaries(snapshot, state.folded_spaces, config);
    let focused_workspace_has_highlighted_child = config.spaces.unified_tree
        && entries.iter().any(|(entry, child)| {
            snapshot.workspaces[entry.index].focused
                && match child {
                    Some(SpaceChild::Agent(row, _)) => row.focused,
                    Some(SpaceChild::Pane(pane, _)) => {
                        snapshot.focused_tab_id.as_deref() == Some(pane.tab_id.as_str())
                    }
                    Some(SpaceChild::Tab(tab)) => {
                        snapshot.focused_tab_id.as_deref() == Some(tab.tab_id.as_str())
                    }
                    Some(SpaceChild::SettledToggle { .. }) | None => false,
                }
        });
    let mut y = body.y;
    for (entry_position, (entry, tab)) in entries.iter().enumerate().skip(*state.workspace_scroll) {
        if y >= body.bottom() {
            break;
        }
        let cursor = state.sidebar_cursor.is_some_and(|cursor| {
            cursor.matches_row(&snapshot.workspaces[entry.index].workspace_id, tab.as_ref())
        });
        if let Some(SpaceChild::Agent(row, tab_id)) = tab {
            let height = row_heights[entry_position].min(body.height);
            if y.saturating_add(height) > body.bottom() {
                break;
            }
            let rect = Rect::new(body.x, y, content_width, height);
            let indent = content_width.min(if entry.indented { 3 } else { 1 });
            let pinned = state.pinned_panes.contains(&row.pane_id);
            let nested = Rect::new(
                rect.x + indent,
                y,
                (content_width - indent).saturating_sub(if pinned { 2 } else { 0 }),
                height,
            );
            if row.focused {
                render_pane_highlight(buffer, rect, indent, palette);
            }
            if let Some(diff_rect) =
                super::super::agent_sidebar::render_agent_row(buffer, nested, row, config)
            {
                if config.git_diff_command.is_some() {
                    hits.git_diff_badges.push((
                        diff_rect,
                        state.active_endpoint_id.clone(),
                        ClientEndpointFocusTarget::Pane(row.pane_id.clone()),
                    ));
                }
            }
            if pinned {
                render_pin_badge(buffer, rect, palette);
            }
            if cursor {
                render_sidebar_cursor(buffer, rect, row.focused, palette);
            }
            hits.agents.push((rect, row.pane_id.clone()));
            record_sidebar_tab_hit(hits, rect, tab_id);
            y = y
                .saturating_add(height)
                .saturating_add(gaps[entry_position]);
            continue;
        }
        if let Some(SpaceChild::SettledToggle {
            workspace_id,
            count,
            expanded,
        }) = tab
        {
            let rect = Rect::new(body.x, y, content_width, 1);
            render_settled_toggle(buffer, rect, entry.indented, *count, *expanded, palette);
            hits.settled_toggles.push((rect, (*workspace_id).to_owned()));
            y = y.saturating_add(1).saturating_add(gaps[entry_position]);
            continue;
        }
        if let Some(child) = tab {
            let rect = Rect::new(body.x, y, content_width, 1);
            let (label, focused, pinned) = match child {
                SpaceChild::Pane(pane, tab) => {
                    hits.agents.push((rect, pane.pane_id.clone()));
                    record_sidebar_tab_hit(hits, rect, &pane.tab_id);
                    (
                        ordinary_pane_label(pane, tab),
                        snapshot.focused_tab_id.as_deref() == Some(&pane.tab_id),
                        state.pinned_panes.contains(&pane.pane_id),
                    )
                }
                SpaceChild::Tab(tab) => {
                    hits.space_tabs.push((rect, tab.tab_id.clone()));
                    record_sidebar_tab_hit(hits, rect, &tab.tab_id);
                    (
                        tab.label.as_str(),
                        snapshot.focused_tab_id.as_deref() == Some(&tab.tab_id),
                        false,
                    )
                }
                SpaceChild::Agent(..) | SpaceChild::SettledToggle { .. } => {
                    unreachable!("agent and settled rows render above")
                }
            };
            let viewed = focused && snapshot.workspaces[entry.index].focused;
            if viewed {
                let indent = content_width.min(if entry.indented { 3 } else { 1 });
                render_pane_highlight(buffer, rect, indent, palette);
            }
            let x = rect.x.saturating_add(if entry.indented { 6 } else { 4 });
            let style = Style::default().fg(if viewed {
                palette.text
            } else {
                palette.subtext0
            });
            put_segment(buffer, x - 2, y, rect.right(), "·", style);
            put_segment(buffer, x, y, rect.right(), label, style);
            if pinned {
                render_pin_badge(buffer, rect, palette);
            }
            if cursor {
                render_sidebar_cursor(buffer, rect, viewed, palette);
            }
            y = y.saturating_add(1).saturating_add(gaps[entry_position]);
            continue;
        }
        let Some(workspace) = snapshot.workspaces.get(entry.index) else {
            continue;
        };
        let row_height = row_heights[entry_position].min(body.height);
        if y.saturating_add(row_height) > body.bottom() {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, row_height);
        let selected = state.selected_workspace_id.is_some_and(|target| {
            target.matches(state.active_endpoint_id, &workspace.workspace_id)
        });
        let dragged = state.dragged_workspace_id == Some(workspace.workspace_id.as_str());
        let folded =
            config.spaces.unified_tree && state.folded_spaces.contains(&workspace.workspace_id);
        if selected {
            buffer.set_style(
                rect,
                Style::default().bg(workspace_selection_background(palette)),
            );
        } else if dragged {
            buffer.set_style(rect, Style::default().bg(palette.surface1));
        } else if workspace.focused && !config.spaces.unified_tree {
            buffer.set_style(
                rect,
                Style::default().bg(workspace_active_background(
                    palette,
                    state.selected_workspace_id.is_some(),
                )),
            );
        }
        let group_toggle = if config.spaces.unified_tree {
            let empty = FoldedSummary::default();
            let summary = folded.then(|| {
                folded_summaries
                    .get(workspace.workspace_id.as_str())
                    .unwrap_or(&empty)
            });
            render_unified_heading(
                buffer,
                rect,
                workspace,
                entry.indented,
                workspace.focused && !focused_workspace_has_highlighted_child,
                summary,
                config,
            );
            if cursor {
                render_sidebar_cursor(buffer, rect, false, palette);
            }
            // Reorder uses the group key. Group collapse is available in the context menu.
            parent_group_key(snapshot, entry.index).map(|key| (Rect::default(), key))
        } else {
            let status = displayed_workspace_status(snapshot, workspace, state.collapsed_groups);
            let rows = workspace_rows(workspace, status, entry.indented, &config.spaces);
            render_workspace_rows(
                buffer,
                rect,
                status,
                config.status_indicators,
                entry,
                rows,
                workspace.focused,
                selected,
                state.selected_workspace_id.is_some(),
                dragged,
                palette,
            );
            render_parent_group_toggle(
                buffer,
                rect,
                snapshot,
                entry.index,
                state.collapsed_groups,
                palette,
            )
        };
        hits.workspaces.push(WorkspaceHit {
            rect,
            endpoint_id: state.active_endpoint_id.clone(),
            workspace_id: workspace.workspace_id.clone(),
            indented: entry.indented,
            group_toggle,
        });
        y = y
            .saturating_add(row_height)
            .saturating_add(gaps[entry_position]);
    }

    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.workspace_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, palette);
    }

    let footer_area = Rect {
        width: workspace_area
            .width
            .saturating_sub(u16::from(config.spaces.unified_tree)),
        ..workspace_area
    };
    let footer_y = footer_area.bottom().saturating_sub(1);
    if config.mouse_capture {
        hits.new_workspace = Rect::new(
            footer_area.x,
            footer_y,
            5.min(footer_area.width),
            u16::from(footer_area.height > 0),
        );
        put_text(
            buffer,
            footer_area.x,
            footer_y,
            footer_area.width,
            " new",
            Style::default().fg(palette.overlay0),
        );
        let attention = super::super::global_menu::global_menu_attention(snapshot);
        let launcher_width = if attention { 8 } else { 6 }.min(footer_area.width);
        hits.global_launcher = Rect::new(
            footer_area.right().saturating_sub(launcher_width),
            footer_y,
            launcher_width,
            1,
        );
        if attention {
            let start_x = footer_area.right().saturating_sub(6);
            put_text(
                buffer,
                start_x,
                footer_y,
                2,
                "● ",
                Style::default()
                    .fg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            );
            put_text(
                buffer,
                start_x.saturating_add(2),
                footer_y,
                4,
                "menu",
                Style::default().fg(palette.overlay0),
            );
        } else {
            put_right_text(
                buffer,
                footer_area,
                footer_y,
                "menu",
                Style::default().fg(palette.overlay0),
            );
        }
    }

    super::render_agent_panel(
        buffer,
        detail_area,
        snapshot,
        config,
        state.agent_scroll,
        hits,
    );

    hits.sidebar_toggle = Rect::new(
        area.right().saturating_sub(2),
        area.bottom().saturating_sub(1),
        u16::from(area.width > 1),
        u16::from(area.height > 0),
    );
    put_text(
        buffer,
        hits.sidebar_toggle.x,
        hits.sidebar_toggle.y,
        hits.sidebar_toggle.width,
        "«",
        Style::default().fg(palette.overlay0),
    );
}

pub(crate) fn workspace_entries(
    snapshot: &ClientShellSnapshot,
    collapsed_groups: &HashSet<String>,
) -> Vec<WorkspaceEntry> {
    let mut members = HashMap::<&str, Vec<usize>>::new();
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        if let Some(worktree) = &workspace.worktree {
            members.entry(&worktree.key).or_default().push(index);
        }
    }
    let grouped = members
        .iter()
        .filter(|(_, indices)| {
            indices.iter().any(|index| {
                snapshot.workspaces[*index]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.is_linked_worktree)
            }) && indices.iter().any(|index| {
                snapshot.workspaces[*index]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| !worktree.is_linked_worktree)
            })
        })
        .map(|(key, _)| *key)
        .collect::<HashSet<_>>();
    let mut emitted = HashSet::<&str>::new();
    let mut entries = Vec::with_capacity(snapshot.workspaces.len());
    let mut number = 0;
    // Number the full tree even when a family fold hides some of its rows.
    let mut add_entry = |index, indented, last_child, visible| {
        number += 1;
        if visible {
            entries.push(WorkspaceEntry {
                index,
                number,
                indented,
                last_child,
            });
        }
    };
    for (index, workspace) in snapshot.workspaces.iter().enumerate() {
        let Some(worktree) = workspace
            .worktree
            .as_ref()
            .filter(|worktree| grouped.contains(worktree.key.as_str()))
        else {
            add_entry(index, false, false, true);
            continue;
        };
        if !emitted.insert(&worktree.key) {
            continue;
        }
        let Some(group_members) = members.get(worktree.key.as_str()) else {
            continue;
        };
        for parent in group_members.iter().copied().filter(|member| {
            snapshot.workspaces[*member]
                .worktree
                .as_ref()
                .is_some_and(|worktree| !worktree.is_linked_worktree)
        }) {
            add_entry(parent, false, false, true);
        }
        let children = group_members
            .iter()
            .copied()
            .filter(|member| {
                snapshot.workspaces[*member]
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.is_linked_worktree)
            })
            .collect::<Vec<_>>();
        let collapsed = collapsed_groups.contains(&worktree.key);
        let visible_child = if collapsed {
            children
                .iter()
                .copied()
                .find(|child| snapshot.workspaces[*child].focused)
        } else {
            None
        };
        for (child_index, child) in children.iter().enumerate() {
            add_entry(
                *child,
                true,
                collapsed || child_index + 1 == children.len(),
                !collapsed || Some(*child) == visible_child,
            );
        }
    }
    entries
}

fn parent_group_key(snapshot: &ClientShellSnapshot, index: usize) -> Option<String> {
    let workspace = snapshot.workspaces.get(index)?;
    let worktree = workspace.worktree.as_ref()?;
    if worktree.is_linked_worktree {
        return None;
    }
    snapshot
        .workspaces
        .iter()
        .any(|candidate| {
            candidate.worktree.as_ref().is_some_and(|candidate| {
                candidate.key == worktree.key && candidate.is_linked_worktree
            })
        })
        .then(|| worktree.key.clone())
}

pub(in crate::client::shell) fn workspace_close_is_group(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
) -> bool {
    let Some(worktree) = workspace
        .worktree
        .as_ref()
        .filter(|worktree| !worktree.is_linked_worktree)
    else {
        return false;
    };
    let mut has_child = false;
    for member in &snapshot.workspaces {
        if member.workspace_id == workspace.workspace_id {
            continue;
        }
        if let Some(candidate) = member
            .worktree
            .as_ref()
            .filter(|candidate| candidate.key == worktree.key)
        {
            if !candidate.is_linked_worktree {
                return false;
            }
            has_child = true;
        }
    }
    has_child
}

pub(in crate::client::shell) fn render_parent_group_toggle(
    buffer: &mut Buffer,
    workspace_rect: Rect,
    snapshot: &ClientShellSnapshot,
    workspace_index: usize,
    collapsed_groups: &HashSet<String>,
    palette: &Palette,
) -> Option<(Rect, String)> {
    let key = parent_group_key(snapshot, workspace_index)?;
    let toggle = Rect::new(
        workspace_rect.right().saturating_sub(1),
        workspace_rect.y,
        1,
        1,
    );
    put_text(
        buffer,
        toggle.x,
        toggle.y,
        toggle.width,
        if collapsed_groups.contains(&key) {
            "▸"
        } else {
            "▾"
        },
        Style::default().fg(palette.accent),
    );
    Some((toggle, key))
}

pub(in crate::client::shell) fn displayed_workspace_status(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
    collapsed_groups: &HashSet<String>,
) -> crate::api::schema::AgentStatus {
    let Some(worktree) = workspace
        .worktree
        .as_ref()
        .filter(|worktree| !worktree.is_linked_worktree)
    else {
        return workspace.agent_status;
    };
    if !collapsed_groups.contains(&worktree.key) {
        return workspace.agent_status;
    }
    snapshot
        .workspaces
        .iter()
        .filter(|candidate| {
            candidate.worktree.as_ref().is_some_and(|member| {
                member.key == worktree.key
                    && (member.is_linked_worktree
                        || candidate.workspace_id == workspace.workspace_id)
            })
        })
        .map(|candidate| candidate.agent_status)
        .max_by_key(|status| status_priority(*status))
        .unwrap_or(workspace.agent_status)
}

pub(super) fn workspace_label(workspace: &ClientShellWorkspace, indented: bool) -> &str {
    if indented && !workspace.custom_label {
        workspace
            .branch
            .as_deref()
            .and_then(|branch| branch.strip_prefix("worktree/").or(Some(branch)))
            .unwrap_or(&workspace.label)
    } else {
        &workspace.label
    }
}

pub(in crate::client::shell) fn workspace_rows(
    workspace: &ClientShellWorkspace,
    status: crate::api::schema::AgentStatus,
    indented: bool,
    config: &SpacesSidebarConfig,
) -> Vec<Vec<crate::ui::ResolvedToken>> {
    let label = workspace_label(workspace, indented);
    let token_values = workspace.tokens.iter().cloned().collect::<HashMap<_, _>>();
    crate::ui::sidebar_space_rows(
        config,
        crate::ui::SpaceTokenContext {
            workspace: label,
            branch: workspace.branch.as_deref(),
            state_text: status_text(status),
            ahead_behind: workspace.git_ahead_behind,
            git_diff: workspace.git_diff,
            tokens: &token_values,
            suppress_git_details: indented,
        },
    )
}

pub(in crate::client::shell) fn render_workspace_rows(
    buffer: &mut Buffer,
    area: Rect,
    status: crate::api::schema::AgentStatus,
    indicators: crate::config::StatusIndicatorStyle,
    entry: &WorkspaceEntry,
    rows: Vec<Vec<crate::ui::ResolvedToken>>,
    focused: bool,
    selected: bool,
    navigating: bool,
    dragged: bool,
    palette: &Palette,
) {
    for (row_index, row) in rows.iter().enumerate() {
        let y = area.y + row_index as u16;
        if y >= area.bottom() {
            break;
        }
        let mut x = area.x;
        if entry.indented {
            let prefix = if row_index == 0 {
                if entry.last_child {
                    "   └─ "
                } else {
                    "   ├─ "
                }
            } else if entry.last_child {
                "        "
            } else {
                "   │    "
            };
            x = put_segment(
                buffer,
                x,
                y,
                area.right(),
                prefix,
                Style::default().fg(palette.overlay0),
            );
        } else if row_index == 0 {
            x = x.saturating_add(1);
        } else {
            x = x.saturating_add(3);
        }
        let highlighted = focused || dragged;
        let workspace_style = Style::default()
            .fg(if highlighted {
                palette.text
            } else {
                palette.subtext0
            })
            .add_modifier(if highlighted {
                Modifier::BOLD
            } else {
                Modifier::empty()
            });
        let secondary_style = Style::default().fg(if focused {
            palette.mauve
        } else {
            palette.overlay0
        });
        let (spans, diff_range) = crate::ui::resolved_token_spans_with_git_diff_range(
            row,
            (
                status_icon(status, indicators),
                Style::default().fg(status_color(status, palette)),
            ),
            Style::default().fg(status_color(status, palette)),
            workspace_style,
            secondary_style,
            Style::default().fg(palette.overlay1),
            palette,
            area.right().saturating_sub(2).saturating_sub(x) as usize,
        );
        let _ = diff_range;
        Paragraph::new(Line::from(spans)).render(
            Rect::new(x, y, area.right().saturating_sub(2).saturating_sub(x), 1),
            buffer,
        );
    }

    let background = if selected {
        Some(workspace_selection_background(palette))
    } else if dragged {
        Some(palette.surface1)
    } else if focused {
        Some(workspace_active_background(palette, navigating))
    } else {
        None
    };
    if let Some(background) = background {
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                buffer[(x, y)].set_bg(background);
            }
        }
    }
}
