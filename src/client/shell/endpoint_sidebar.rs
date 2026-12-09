use super::render::{display_width, put_right_text, put_text, unified_sidebar, ShellRenderState};
use super::*;
use ratatui::widgets::Widget;

fn collapsed_groups_for_endpoint<'a>(
    state: &'a ShellRenderState<'_>,
    endpoint_id: &ClientEndpointId,
) -> Option<&'a HashSet<String>> {
    if endpoint_id.is_local() {
        Some(state.collapsed_groups)
    } else {
        state.remote_collapsed_groups.get(endpoint_id)
    }
}

pub(super) fn render_collapsed(
    buffer: &mut Buffer,
    area: Rect,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
    let (workspace_area, divider_y, detail_area) = super::sidebar::collapsed_sidebar_sections(area);
    let empty_collapsed_groups = HashSet::new();
    let grouped_entries = if config.spaces.unified_tree {
        hits.workspace_body = workspace_area;
        state
            .endpoints
            .iter()
            .map(|endpoint| {
                endpoint
                    .snapshot
                    .as_deref()
                    .filter(|_| !state.collapsed_endpoints.contains(&endpoint.endpoint_id))
                    .map(|snapshot| {
                        let groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                            .unwrap_or(&empty_collapsed_groups);
                        super::sidebar::workspace_entries(snapshot, groups)
                    })
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mut total_rows = 0usize;
    let mut selected_row = None;
    let reveal = std::mem::take(state.reveal_navigation_workspace);
    let reveal_focus = config.spaces.unified_tree && std::mem::take(state.reveal_focused_workspace);
    for (index, endpoint) in state.endpoints.iter().enumerate() {
        total_rows += 1;
        if state.collapsed_endpoints.contains(&endpoint.endpoint_id) {
            continue;
        }
        if let Some(snapshot) = endpoint.snapshot.as_deref() {
            let entries = grouped_entries.get(index);
            let selected = state
                .selected_workspace_id
                .filter(|target| reveal && target.endpoint_id == endpoint.endpoint_id)
                .map(|target| target.workspace_id.as_str());
            let focused = (reveal_focus && &endpoint.endpoint_id == state.active_endpoint_id)
                .then_some(snapshot.focused_workspace_id.as_deref())
                .flatten();
            if let Some(id) = selected.or(focused) {
                let position = if let Some(entries) = entries {
                    entries
                        .iter()
                        .position(|entry| snapshot.workspaces[entry.index].workspace_id == id)
                } else {
                    snapshot
                        .workspaces
                        .iter()
                        .position(|workspace| workspace.workspace_id == id)
                };
                if selected.is_some() || selected_row.is_none() {
                    selected_row = position.map(|index| total_rows + index);
                }
            }
            total_rows += entries.map_or(snapshot.workspaces.len(), Vec::len);
        }
    }
    let height = usize::from(workspace_area.height);
    let max_scroll = total_rows.saturating_sub(height);
    *state.workspace_scroll = (*state.workspace_scroll).min(max_scroll);
    if let Some(row) = selected_row {
        if row < *state.workspace_scroll {
            *state.workspace_scroll = row;
        } else if row >= state.workspace_scroll.saturating_add(height) {
            *state.workspace_scroll = row.saturating_add(1).saturating_sub(height).min(max_scroll);
        }
    }
    hits.workspace_max_scroll = max_scroll;
    let mut skip = *state.workspace_scroll;
    let mut y = workspace_area.y;
    for (index, endpoint) in state.endpoints.iter().enumerate() {
        if y >= workspace_area.bottom() {
            break;
        }
        let rect = Rect::new(workspace_area.x, y, workspace_area.width, 1);
        let active = &endpoint.endpoint_id == state.active_endpoint_id;
        let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
        if skip > 0 {
            skip -= 1;
        } else {
            if active && collapsed {
                buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
            }
            let label = if endpoint.endpoint_id.is_local() {
                "L".to_owned()
            } else {
                (index + 1).to_string()
            };
            let marker = if collapsed { "▸" } else { "▾" };
            put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width.saturating_sub(1),
                &format!("{marker}{label}"),
                Style::default().fg(if endpoint.status == ClientEndpointStatus::Online {
                    palette.text
                } else {
                    palette.overlay0
                }),
            );
            let mut status_badge = Rect::default();
            if !endpoint.endpoint_id.is_local() {
                let (glyph, _, color) = endpoint_status_presentation(endpoint.status, palette);
                let width = display_width(glyph).min(rect.width);
                status_badge = Rect::new(rect.right().saturating_sub(width), rect.y, width, 1);
                put_right_text(
                    buffer,
                    rect,
                    rect.y,
                    glyph,
                    state.machine_diagnostics.badge_style(
                        endpoint,
                        palette,
                        Style::default().fg(color),
                    ),
                );
            }
            hits.machines.push(MachineHit {
                rect,
                status_badge,
                collapse_toggle: Rect::new(rect.x, rect.y, u16::from(rect.width > 1), 1),
                endpoint_id: endpoint.endpoint_id.clone(),
            });
            y = y.saturating_add(1);
        }
        if collapsed {
            continue;
        }
        let Some(snapshot) = endpoint.snapshot.as_deref() else {
            continue;
        };
        let entries = grouped_entries.get(index);
        let count = entries.map_or(snapshot.workspaces.len(), Vec::len);
        let groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
            .unwrap_or(&empty_collapsed_groups);
        for position in 0..count {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if y >= workspace_area.bottom() {
                break;
            }
            let workspace =
                &snapshot.workspaces[entries.map_or(position, |entries| entries[position].index)];
            let number = entries.map_or(workspace.number, |entries| entries[position].number);
            let rect = Rect::new(workspace_area.x, y, workspace_area.width, 1);
            let focused = active && workspace.focused;
            let selected = state.selected_workspace_id.is_some_and(|target| {
                target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
            });
            let selection_background = if palette.selection_bg == ratatui::style::Color::Reset {
                palette.active_row_bg
            } else {
                palette.selection_bg
            };
            if selected {
                buffer.set_style(rect, Style::default().bg(selection_background));
            } else if focused {
                buffer.set_style(
                    rect,
                    Style::default().bg(super::sidebar::workspace_active_background(
                        palette,
                        state.selected_workspace_id.is_some(),
                    )),
                );
            }
            let stale = endpoint.status != ClientEndpointStatus::Online;
            let number = format!(" {number}");
            let number_width = super::render::display_width(&number).min(rect.width);
            let dim = if stale {
                Modifier::DIM
            } else {
                Modifier::empty()
            };
            let status = if config.spaces.unified_tree {
                super::sidebar::displayed_workspace_status(snapshot, workspace, groups)
            } else {
                workspace.agent_status
            };
            put_text(
                buffer,
                rect.x,
                rect.y,
                number_width,
                &number,
                Style::default()
                    .fg(if focused && !stale {
                        palette.text
                    } else {
                        palette.overlay0
                    })
                    .add_modifier(dim),
            );
            put_text(
                buffer,
                rect.x.saturating_add(number_width),
                rect.y,
                rect.width.saturating_sub(number_width),
                status_icon(status, config.status_indicators),
                Style::default()
                    .fg(if stale {
                        palette.overlay0
                    } else {
                        status_color(status, palette)
                    })
                    .add_modifier(dim),
            );
            hits.workspaces.push(WorkspaceHit {
                rect,
                endpoint_id: endpoint.endpoint_id.clone(),
                workspace_id: workspace.workspace_id.clone(),
                indented: false,
                group_toggle: None,
            });
            y = y.saturating_add(1);
        }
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
    super::endpoint_agents::render_collapsed(
        buffer,
        detail_area,
        state.endpoints,
        state.active_endpoint_id,
        config,
        hits,
    );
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
        Style::default().fg(palette.overlay0),
    );
}

pub(super) fn render_expanded(
    buffer: &mut Buffer,
    area: Rect,
    active_snapshot: Option<&ClientShellSnapshot>,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    super::render::render_sidebar_background(buffer, area, palette);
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
        " machines",
        Style::default()
            .fg(palette.overlay0)
            .add_modifier(Modifier::BOLD),
    );
    let header_rows = if config.spaces.unified_tree && !config.agent_header_rows.is_empty() {
        let max_rows = workspace_area
            .height
            .saturating_sub(WORKSPACE_HEADER_ROWS + 2) as usize;
        let count = config.agent_header_rows.len().min(max_rows);
        for (index, row) in config.agent_header_rows.iter().take(count).enumerate() {
            ratatui::widgets::Paragraph::new(ratatui::text::Line::from(row.as_str()))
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

    let empty_collapsed_groups = HashSet::new();
    let empty_folds = HashSet::new();
    let active_inbox = unified_sidebar::PaneInboxView {
        pinned: state.pinned_panes,
        settled: state.settled_panes,
        expanded_settled: state.expanded_settled_spaces,
    };

    enum Row<'a> {
        Endpoint(usize),
        Workspace {
            endpoint: usize,
            entry: WorkspaceEntry,
        },
        Child {
            endpoint: usize,
            entry: WorkspaceEntry,
            child: unified_sidebar::SpaceChild<'a>,
        },
    }
    let mut rows: Vec<Row<'_>> = Vec::new();
    for (endpoint_index, endpoint) in state.endpoints.iter().enumerate() {
        rows.push(Row::Endpoint(endpoint_index));
        if state.collapsed_endpoints.contains(&endpoint.endpoint_id) {
            continue;
        }
        if let Some(snapshot) = endpoint.snapshot.as_deref() {
            let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                .unwrap_or(&empty_collapsed_groups);
            let entries = super::sidebar::workspace_entries(snapshot, collapsed_groups);
            if config.spaces.unified_tree {
                let is_active = &endpoint.endpoint_id == state.active_endpoint_id;
                let folds = if is_active {
                    state.folded_spaces
                } else {
                    &empty_folds
                };
                for (entry, child) in unified_sidebar::space_rows_with_inbox(
                    snapshot,
                    entries,
                    config,
                    folds,
                    is_active.then_some(active_inbox),
                ) {
                    match child {
                        None => rows.push(Row::Workspace {
                            endpoint: endpoint_index,
                            entry,
                        }),
                        Some(child) => rows.push(Row::Child {
                            endpoint: endpoint_index,
                            entry,
                            child,
                        }),
                    }
                }
            } else {
                rows.extend(entries.into_iter().map(|entry| Row::Workspace {
                    endpoint: endpoint_index,
                    entry,
                }));
            }
        }
    }
    let body_offset = WORKSPACE_HEADER_ROWS.saturating_add(header_rows);
    let body = Rect::new(
        workspace_area.x,
        workspace_area.y.saturating_add(body_offset),
        workspace_area.width,
        workspace_area.height.saturating_sub(body_offset + 1),
    );
    hits.workspace_body = body;
    hits.unified_spaces = config.spaces.unified_tree;
    let row_heights = rows
        .iter()
        .map(|row| match row {
            Row::Endpoint(_) => 1,
            Row::Child { child, .. } => match child {
                unified_sidebar::SpaceChild::Agent(agent_row, _) => {
                    agent_row.rows.len().clamp(1, u16::MAX as usize) as u16
                }
                _ => 1,
            },
            Row::Workspace { .. } if config.spaces.unified_tree => 1,
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[*endpoint];
                let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                    .unwrap_or(&empty_collapsed_groups);
                endpoint
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        let workspace = snapshot.workspaces.get(entry.index)?;
                        Some(
                            super::sidebar::workspace_rows(
                                workspace,
                                super::sidebar::displayed_workspace_status(
                                    snapshot,
                                    workspace,
                                    collapsed_groups,
                                ),
                                entry.indented,
                                &config.spaces,
                            )
                            .len()
                            .max(1)
                            .min(u16::MAX as usize) as u16,
                        )
                    })
                    .unwrap_or(1)
            }
        })
        .collect::<Vec<_>>();
    let gaps = rows
        .iter()
        .enumerate()
        .map(|(index, row)| match (row, rows.get(index + 1)) {
            (
                Row::Workspace { endpoint, .. } | Row::Child { endpoint, .. },
                Some(Row::Workspace {
                    endpoint: next_endpoint,
                    entry,
                }),
            ) if endpoint == next_endpoint => {
                if !entry.indented {
                    config.spaces.row_gap
                } else if matches!(row, Row::Child { .. }) {
                    config.agents.row_gap
                } else {
                    0
                }
            }
            (
                Row::Workspace { endpoint, .. },
                Some(Row::Child {
                    endpoint: next_endpoint,
                    ..
                }),
            ) if endpoint == next_endpoint => config.spaces.row_gap.saturating_sub(1),
            (
                Row::Child { endpoint, .. },
                Some(Row::Child {
                    endpoint: next_endpoint,
                    ..
                }),
            ) if endpoint == next_endpoint => config.agents.row_gap,
            _ => 0,
        })
        .collect::<Vec<_>>();
    let reveal_navigation = !body.is_empty() && std::mem::take(state.reveal_navigation_workspace);
    let reveal_focus = !body.is_empty() && std::mem::take(state.reveal_focused_workspace);
    if reveal_navigation || reveal_focus {
        let selected_row = rows.iter().position(|row| match row {
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[*endpoint];
                endpoint
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.workspaces.get(entry.index))
                    .is_some_and(|workspace| {
                        if reveal_navigation {
                            state.selected_workspace_id.is_some_and(|target| {
                                target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
                            })
                        } else {
                            &endpoint.endpoint_id == state.active_endpoint_id
                                && active_snapshot.is_some_and(|snapshot| {
                                    snapshot.focused_workspace_id.as_deref()
                                        == Some(workspace.workspace_id.as_str())
                                })
                        }
                    })
            }
            Row::Endpoint(_) | Row::Child { .. } => false,
        });
        if let Some(selected_row) = selected_row {
            *state.workspace_scroll = super::scroll::list_scroll_start_to_reveal(
                &row_heights,
                &gaps,
                body.height,
                *state.workspace_scroll,
                selected_row,
            );
        }
    }
    let metrics = super::scroll::list_scroll_metrics(
        &row_heights,
        &gaps,
        body.height,
        *state.workspace_scroll,
    );
    hits.workspace_max_scroll = metrics.max_offset_from_bottom;
    hits.workspace_scroll_metrics = Some(metrics);
    *state.workspace_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let mut y = body.y;
    for (row_index, row) in rows.iter().enumerate().skip(*state.workspace_scroll) {
        match row {
            Row::Endpoint(index) => {
                if y >= body.bottom() {
                    break;
                }
                let endpoint = &state.endpoints[*index];
                let rect = Rect::new(body.x, y, content_width, 1);
                let collapsed = state.collapsed_endpoints.contains(&endpoint.endpoint_id);
                let marker = if collapsed { "▸" } else { "▾" };
                let status_badge = render_endpoint_row(
                    buffer,
                    rect,
                    marker,
                    endpoint,
                    collapsed && &endpoint.endpoint_id == state.active_endpoint_id,
                    state.machine_diagnostics,
                    palette,
                );
                hits.machines.push(MachineHit {
                    rect,
                    status_badge,
                    collapse_toggle: Rect::new(
                        rect.x.saturating_add(1),
                        rect.y,
                        u16::from(rect.width > 1),
                        1,
                    ),
                    endpoint_id: endpoint.endpoint_id.clone(),
                });
                y = y
                    .saturating_add(1)
                    .saturating_add(gaps.get(row_index).copied().unwrap_or(0));
            }
            Row::Child {
                endpoint,
                entry,
                child,
            } => {
                let endpoint = &state.endpoints[*endpoint];
                let Some(snapshot) = endpoint.snapshot.as_deref() else {
                    continue;
                };
                let endpoint_active = &endpoint.endpoint_id == state.active_endpoint_id;
                let height = row_heights[row_index].min(body.height);
                if y.saturating_add(height) > body.bottom() {
                    break;
                }
                let rect = Rect::new(body.x, y, content_width, height);
                match child {
                    unified_sidebar::SpaceChild::Agent(agent_row, _) => {
                        let indent = content_width.min(if entry.indented { 5 } else { 3 });
                        let nested =
                            Rect::new(rect.x + indent, y, content_width - indent, height);
                        let viewed = endpoint_active && agent_row.focused;
                        if viewed {
                            unified_sidebar::render_pane_highlight(
                                buffer, rect, indent, palette,
                            );
                        }
                        let pinned = endpoint_active && state.pinned_panes.contains(&agent_row.pane_id);
                        let render_nested = Rect::new(
                            nested.x,
                            nested.y,
                            nested.width.saturating_sub(if pinned { 2 } else { 0 }),
                            nested.height,
                        );
                        if let Some(diff_rect) = super::agent_sidebar::render_agent_row(
                            buffer,
                            render_nested,
                            agent_row,
                            config,
                        ) {
                            if config.git_diff_command.is_some() {
                                hits.git_diff_badges.push((
                                    diff_rect,
                                    endpoint.endpoint_id.clone(),
                                    ClientEndpointFocusTarget::Pane(agent_row.pane_id.clone()),
                                ));
                            }
                        }
                        if pinned {
                            unified_sidebar::render_pin_badge(buffer, rect, palette);
                        }
                        hits.endpoint_agents.push((
                            rect,
                            endpoint.endpoint_id.clone(),
                            agent_row.pane_id.clone(),
                        ));
                    }
                    unified_sidebar::SpaceChild::SettledToggle {
                        workspace_id,
                        count,
                        expanded,
                    } => {
                        unified_sidebar::render_settled_toggle(
                            buffer,
                            Rect::new(rect.x.saturating_add(2), rect.y, rect.width.saturating_sub(2), 1),
                            entry.indented,
                            *count,
                            *expanded,
                            palette,
                        );
                        if endpoint_active {
                            hits.settled_toggles.push((rect, (*workspace_id).to_owned()));
                        }
                    }
                    unified_sidebar::SpaceChild::Pane(pane, tab) => {
                        let focused = endpoint_active
                            && snapshot.focused_tab_id.as_deref() == Some(pane.tab_id.as_str())
                            && snapshot.workspaces[entry.index].focused;
                        if focused {
                            let indent = content_width.min(if entry.indented { 5 } else { 3 });
                            unified_sidebar::render_pane_highlight(
                                buffer, rect, indent, palette,
                            );
                        }
                        let x = rect.x.saturating_add(if entry.indented { 8 } else { 6 });
                        let style = Style::default().fg(if focused {
                            palette.text
                        } else {
                            palette.subtext0
                        });
                        put_text(buffer, x.saturating_sub(2), y, 1, "·", style);
                        put_text(
                            buffer,
                            x,
                            y,
                            rect.right().saturating_sub(x),
                            unified_sidebar::ordinary_pane_label(pane, tab),
                            style,
                        );
                        if endpoint_active && state.pinned_panes.contains(&pane.pane_id) {
                            unified_sidebar::render_pin_badge(buffer, rect, palette);
                        }
                        hits.endpoint_agents.push((
                            rect,
                            endpoint.endpoint_id.clone(),
                            pane.pane_id.clone(),
                        ));
                    }
                    unified_sidebar::SpaceChild::Tab(tab) => {
                        let focused = endpoint_active
                            && snapshot.focused_tab_id.as_deref() == Some(tab.tab_id.as_str())
                            && snapshot.workspaces[entry.index].focused;
                        if focused {
                            let indent = content_width.min(if entry.indented { 5 } else { 3 });
                            unified_sidebar::render_pane_highlight(
                                buffer, rect, indent, palette,
                            );
                        }
                        let x = rect.x.saturating_add(if entry.indented { 8 } else { 6 });
                        let style = Style::default().fg(if focused {
                            palette.text
                        } else {
                            palette.subtext0
                        });
                        put_text(buffer, x.saturating_sub(2), y, 1, "·", style);
                        put_text(
                            buffer,
                            x,
                            y,
                            rect.right().saturating_sub(x),
                            tab.label.as_str(),
                            style,
                        );
                        hits.endpoint_space_tabs.push((
                            rect,
                            endpoint.endpoint_id.clone(),
                            tab.tab_id.clone(),
                        ));
                    }
                }
                if endpoint.status != ClientEndpointStatus::Online {
                    buffer.set_style(
                        rect,
                        Style::default()
                            .fg(palette.overlay0)
                            .add_modifier(Modifier::DIM),
                    );
                }
                y = y
                    .saturating_add(height)
                    .saturating_add(gaps.get(row_index).copied().unwrap_or(0));
            }
            Row::Workspace { endpoint, entry } => {
                let endpoint = &state.endpoints[*endpoint];
                let Some(snapshot) = endpoint.snapshot.as_deref() else {
                    continue;
                };
                let Some(workspace) = snapshot.workspaces.get(entry.index) else {
                    continue;
                };
                let collapsed_groups = collapsed_groups_for_endpoint(state, &endpoint.endpoint_id)
                    .unwrap_or(&empty_collapsed_groups);
                let height = row_heights[row_index].min(body.height);
                if y.saturating_add(height) > body.bottom() {
                    break;
                }
                let rect = Rect::new(body.x, y, content_width, height);
                let nested = Rect::new(
                    rect.x.saturating_add(2),
                    rect.y,
                    rect.width.saturating_sub(2),
                    rect.height,
                );
                let endpoint_active = &endpoint.endpoint_id == state.active_endpoint_id;
                let selected = state.selected_workspace_id.is_some_and(|target| {
                    target.matches(&endpoint.endpoint_id, &workspace.workspace_id)
                });
                let group_toggle = if config.spaces.unified_tree {
                    if selected {
                        buffer.set_style(
                            rect,
                            Style::default().bg(super::sidebar::workspace_selection_background(palette)),
                        );
                    }
                    let folded = endpoint_active
                        && state.folded_spaces.contains(&workspace.workspace_id);
                    let summaries = if folded {
                        unified_sidebar::folded_summaries(
                            snapshot,
                            state.folded_spaces,
                            config,
                        )
                    } else {
                        HashMap::new()
                    };
                    let empty_summary = unified_sidebar::FoldedSummary::default();
                    let summary = folded.then(|| {
                        summaries
                            .get(workspace.workspace_id.as_str())
                            .unwrap_or(&empty_summary)
                    });
                    unified_sidebar::render_unified_heading(
                        buffer,
                        nested,
                        workspace,
                        entry.indented,
                        endpoint_active && workspace.focused && folded,
                        summary,
                        config,
                    );
                    None
                } else {
                    let status = super::sidebar::displayed_workspace_status(
                        snapshot,
                        workspace,
                        collapsed_groups,
                    );
                    let tokens = super::sidebar::workspace_rows(
                        workspace,
                        status,
                        entry.indented,
                        &config.spaces,
                    );
                    super::sidebar::render_workspace_rows(
                        buffer,
                        nested,
                        status,
                        config.status_indicators,
                        entry,
                        tokens,
                        endpoint_active && workspace.focused,
                        selected,
                        state.selected_workspace_id.is_some(),
                        false,
                        palette,
                    );
                    super::sidebar::render_parent_group_toggle(
                        buffer,
                        rect,
                        snapshot,
                        entry.index,
                        collapsed_groups,
                        palette,
                    )
                };
                if endpoint.status != ClientEndpointStatus::Online {
                    buffer.set_style(
                        rect,
                        Style::default()
                            .fg(palette.overlay0)
                            .add_modifier(Modifier::DIM),
                    );
                }
                hits.workspaces.push(WorkspaceHit {
                    rect,
                    endpoint_id: endpoint.endpoint_id.clone(),
                    workspace_id: workspace.workspace_id.clone(),
                    indented: entry.indented,
                    group_toggle,
                });
                y = y
                    .saturating_add(height)
                    .saturating_add(gaps.get(row_index).copied().unwrap_or(0));
            }
        }
    }
    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.workspace_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, palette);
    }

    let footer_y = workspace_area.bottom().saturating_sub(1);
    if config.mouse_capture {
        let label = format!(" new · {}", active_endpoint_label(state));
        hits.new_workspace = Rect::new(
            workspace_area.x,
            footer_y,
            display_width(&label).min(workspace_area.width),
            u16::from(workspace_area.height > 0),
        );
        put_text(
            buffer,
            workspace_area.x,
            footer_y,
            workspace_area.width,
            &label,
            Style::default().fg(palette.overlay0),
        );
        let attention = active_snapshot.is_some_and(super::global_menu::global_menu_attention);
        let width = if attention { 8 } else { 6 }.min(workspace_area.width);
        hits.global_launcher = Rect::new(
            workspace_area.right().saturating_sub(width),
            footer_y,
            width,
            1,
        );
        put_right_text(
            buffer,
            workspace_area,
            footer_y,
            if attention { "● menu" } else { "menu" },
            Style::default().fg(if attention {
                palette.accent
            } else {
                palette.overlay0
            }),
        );
    }
    if !detail_area.is_empty() {
        super::endpoint_agents::render_expanded(
            buffer,
            detail_area,
            active_snapshot.and_then(|snapshot| snapshot.agent_view_label.as_deref()),
            state.endpoints,
            state.active_endpoint_id,
            config,
            state.agent_scroll,
            hits,
        );
    }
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

fn active_endpoint_label<'a>(state: &'a ShellRenderState<'_>) -> &'a str {
    state
        .endpoints
        .iter()
        .find(|endpoint| &endpoint.endpoint_id == state.active_endpoint_id)
        .map_or("Local", |endpoint| endpoint.label.as_str())
}

fn render_endpoint_row(
    buffer: &mut Buffer,
    rect: Rect,
    marker: &str,
    endpoint: &ClientShellEndpoint,
    highlighted: bool,
    auth: &super::machine_diagnostics::MachineDiagnostics,
    palette: &Palette,
) -> Rect {
    if highlighted {
        buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
    }
    let (glyph, state, color) = endpoint_status_presentation(endpoint.status, palette);
    let state = if endpoint.status == ClientEndpointStatus::Online {
        ""
    } else {
        state
    };
    let signal = if auth.required_for(endpoint) {
        "! auth".to_owned()
    } else if endpoint.status == ClientEndpointStatus::Attention {
        "! error".to_owned()
    } else if endpoint.endpoint_id.is_local() {
        String::new()
    } else if state.is_empty() {
        glyph.to_owned()
    } else {
        format!("{glyph} {state}")
    };
    let signal_width = display_width(&signal).min(rect.width);
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width.saturating_sub(signal_width.saturating_add(1)),
        &format!(" {marker} {}", endpoint.label),
        Style::default()
            .fg(
                if matches!(endpoint.status, ClientEndpointStatus::Disabled) {
                    palette.overlay0
                } else {
                    palette.text
                },
            )
            .add_modifier(Modifier::BOLD),
    );
    put_right_text(
        buffer,
        rect,
        rect.y,
        &signal,
        auth.badge_style(endpoint, palette, Style::default().fg(color)),
    );
    Rect::new(
        rect.right().saturating_sub(signal_width),
        rect.y,
        signal_width,
        1,
    )
}
