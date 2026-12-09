use crossterm::event::KeyModifiers;

use super::*;
use crate::input::{KeybindAction, KeybindMatch};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientCommandPaletteAction {
    Keybind(KeybindAction),
    Command {
        command_id: String,
        action: crate::protocol::ClientShellCommandAction,
    },
    TogglePinFocusedPane,
    ToggleSettleFocusedPane,
    NewAgentInWorktree(String),
    ReuseLastWorktree,
    ReviewDiff,
    FocusTarget(ClientNavigatorTarget),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientCommandPaletteItem {
    pub(super) label: String,
    pub(super) category: &'static str,
    pub(super) shortcut: Option<String>,
    pub(super) action: ClientCommandPaletteAction,
}

#[derive(Debug)]
pub(super) struct ClientCommandPaletteOverlay {
    pub(super) query: TextEditor,
    pub(super) items: Vec<ClientCommandPaletteItem>,
    pub(super) selected: usize,
    pub(super) scroll: usize,
}

impl ClientCommandPaletteOverlay {
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        filtered_command_palette_indices(&self.items, &self.query)
    }

    pub(super) fn selected_item_index(&self) -> Option<usize> {
        let filtered = self.filtered_indices();
        if filtered.is_empty() {
            return None;
        }
        Some(filtered[self.selected.min(filtered.len() - 1)])
    }
}

fn fuzzy_word_score(haystack: &str, word: &str) -> Option<u32> {
    if word.is_empty() {
        return Some(0);
    }
    if haystack.starts_with(word) {
        return Some(300);
    }
    if let Some(pos) = haystack.find(word) {
        let bonus: u32 = if pos == 0
            || haystack.as_bytes()[pos - 1]
                .is_ascii_whitespace()
            || matches!(haystack.as_bytes()[pos - 1], b'/' | b'-' | b'_')
        {
            220
        } else {
            160
        };
        return Some(bonus.saturating_sub((pos as u32).min(60)));
    }
    // Ordered subsequence fuzzy match.
    let mut chars = word.chars();
    let mut target = chars.next()?;
    let mut matched = 0u32;
    let mut consecutive = 0u32;
    let mut score = 0u32;
    for ch in haystack.chars() {
        if ch == target {
            matched += 1;
            consecutive += 1;
            score += 10 + consecutive.min(6) * 4;
            match chars.next() {
                Some(next) => target = next,
                None => return Some(score.min(140) + matched.min(10)),
            }
        } else {
            consecutive = 0;
        }
    }
    None
}

pub(super) fn filtered_command_palette_indices(
    items: &[ClientCommandPaletteItem],
    query: &str,
) -> Vec<usize> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|word| word.to_lowercase())
        .collect();
    if words.is_empty() {
        return (0..items.len()).collect();
    }
    let mut scored: Vec<(u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let label_lower = item.label.to_lowercase();
            let full = format!(
                "{} {} {}",
                label_lower,
                item.category,
                item.shortcut.as_deref().unwrap_or_default().to_lowercase()
            );
            let mut total = 0u32;
            for word in &words {
                if let Some(score) = fuzzy_word_score(&label_lower, word) {
                    total += score + 50;
                } else if let Some(score) = fuzzy_word_score(&full, word) {
                    total += score;
                } else {
                    return None;
                }
            }
            Some((total, index))
        })
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored.into_iter().map(|(_, index)| index).collect()
}

fn shortcut_for_action(keybinds: &LiveKeybindConfig, action: KeybindAction) -> Option<String> {
    let k = &keybinds.keybinds;
    let bindings = match action {
        KeybindAction::CommandPalette => &k.command_palette,
        KeybindAction::ToggleDrawer => &k.toggle_drawer,
        KeybindAction::NextAttention => &k.next_attention,
        KeybindAction::NextNeedsInput => &k.next_needs_input,
        KeybindAction::OpenNavigator => &k.goto,
        KeybindAction::LastPane => &k.last_pane,
        KeybindAction::SplitVertical => &k.split_vertical,
        KeybindAction::SplitHorizontal => &k.split_horizontal,
        KeybindAction::Zoom => &k.zoom,
        KeybindAction::NewTab => &k.new_tab,
        KeybindAction::RenameTab => &k.rename_tab,
        KeybindAction::CloseTab => &k.close_tab,
        KeybindAction::RenamePane => &k.rename_pane,
        KeybindAction::ClosePane => &k.close_pane,
        KeybindAction::ClearPane => &k.clear_pane,
        KeybindAction::EditScrollback => &k.edit_scrollback,
        KeybindAction::CopyMode => &k.copy_mode,
        KeybindAction::FoldIdleSpaces => &k.fold_idle_spaces,
        KeybindAction::FoldAllSpaces => &k.fold_all_spaces,
        KeybindAction::ExpandAllSpaces => &k.expand_all_spaces,
        KeybindAction::NewWorkspace => &k.new_workspace,
        KeybindAction::RenameWorkspace => &k.rename_workspace,
        KeybindAction::CloseWorkspace => &k.close_workspace,
        KeybindAction::ToggleSidebar => &k.toggle_sidebar,
        KeybindAction::NewWorktree => &k.new_worktree,
        KeybindAction::OpenWorktree => &k.open_worktree,
        KeybindAction::RemoveWorktree => &k.remove_worktree,
        KeybindAction::ReloadConfig => &k.reload_config,
        KeybindAction::Settings => &k.settings,
        KeybindAction::Help => &k.help,
        KeybindAction::Detach => &k.detach,
        _ => return None,
    };
    bindings.label()
}

pub(super) fn build_command_palette_items(
    snapshot: Option<&ClientShellSnapshot>,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    keybinds: &LiveKeybindConfig,
    focused_pinned: bool,
    focused_settled: bool,
    last_worktree_label: Option<&str>,
    worktree_agents: &[String],
    git_diff_command: Option<&str>,
) -> Vec<ClientCommandPaletteItem> {
    let mut items = Vec::new();
    let keybind_item = |category: &'static str, label: &str, action: KeybindAction| {
        ClientCommandPaletteItem {
            label: label.to_owned(),
            category,
            shortcut: shortcut_for_action(keybinds, action),
            action: ClientCommandPaletteAction::Keybind(action),
        }
    };

    // Focus & triage
    items.push(keybind_item("focus", "Next attention (blocked → done)", KeybindAction::NextAttention));
    items.push(keybind_item("focus", "Next needs input (blocked)", KeybindAction::NextNeedsInput));
    items.push(keybind_item("focus", "Go to agent or terminal", KeybindAction::OpenNavigator));
    items.push(keybind_item("focus", "Last pane", KeybindAction::LastPane));

    // Layout & terminal drawer
    items.push(keybind_item("layout", "Toggle terminal drawer", KeybindAction::ToggleDrawer));
    items.push(keybind_item("layout", "Split right", KeybindAction::SplitVertical));
    items.push(keybind_item("layout", "Split down", KeybindAction::SplitHorizontal));
    items.push(keybind_item("layout", "Zoom pane", KeybindAction::Zoom));
    items.push(keybind_item("layout", "New tab", KeybindAction::NewTab));
    items.push(keybind_item("layout", "Rename tab", KeybindAction::RenameTab));
    items.push(keybind_item("layout", "Close tab", KeybindAction::CloseTab));
    items.push(keybind_item("layout", "Rename pane", KeybindAction::RenamePane));
    items.push(keybind_item("layout", "Close pane", KeybindAction::ClosePane));
    items.push(keybind_item("layout", "Clear pane", KeybindAction::ClearPane));
    items.push(keybind_item("layout", "Edit scrollback", KeybindAction::EditScrollback));
    items.push(keybind_item("layout", "Copy mode", KeybindAction::CopyMode));

    // Spaces & sidebar
    items.push(keybind_item("spaces", "Fold idle spaces", KeybindAction::FoldIdleSpaces));
    items.push(keybind_item("spaces", "Fold all spaces", KeybindAction::FoldAllSpaces));
    items.push(keybind_item("spaces", "Expand all spaces", KeybindAction::ExpandAllSpaces));
    items.push(keybind_item("spaces", "New space", KeybindAction::NewWorkspace));
    items.push(keybind_item("spaces", "Rename space", KeybindAction::RenameWorkspace));
    items.push(keybind_item("spaces", "Close space", KeybindAction::CloseWorkspace));
    items.push(keybind_item("spaces", "Toggle sidebar", KeybindAction::ToggleSidebar));

    // Pane inbox
    if snapshot.and_then(|s| s.focused_pane_id.as_ref()).is_some() {
        items.push(ClientCommandPaletteItem {
            label: if focused_pinned {
                "Unpin focused pane".to_owned()
            } else {
                "Pin focused pane".to_owned()
            },
            category: "inbox",
            shortcut: None,
            action: ClientCommandPaletteAction::TogglePinFocusedPane,
        });
        items.push(ClientCommandPaletteItem {
            label: if focused_settled {
                "Unsettle focused pane".to_owned()
            } else {
                "Settle focused pane".to_owned()
            },
            category: "inbox",
            shortcut: None,
            action: ClientCommandPaletteAction::ToggleSettleFocusedPane,
        });
    }

    // Worktrees & quick agent launches
    items.push(keybind_item("worktree", "New worktree", KeybindAction::NewWorktree));
    for agent in worktree_agents {
        let trimmed = agent.trim();
        if !trimmed.is_empty() {
            items.push(ClientCommandPaletteItem {
                label: format!("New {trimmed} in worktree"),
                category: "worktree",
                shortcut: None,
                action: ClientCommandPaletteAction::NewAgentInWorktree(trimmed.to_owned()),
            });
        }
    }
    items.push(keybind_item("worktree", "Open worktree...", KeybindAction::OpenWorktree));
    items.push(ClientCommandPaletteItem {
        label: match last_worktree_label {
            Some(label) => format!("Reuse last worktree ({label})"),
            None => "Reuse last worktree".to_owned(),
        },
        category: "worktree",
        shortcut: None,
        action: ClientCommandPaletteAction::ReuseLastWorktree,
    });
    items.push(keybind_item("worktree", "Delete worktree checkout...", KeybindAction::RemoveWorktree));

    if let Some(cmd_id) = git_diff_command.map(str::trim).filter(|id| !id.is_empty()) {
        let shortcut = snapshot.and_then(|snap| {
            snap.commands
                .iter()
                .find(|cmd| cmd.command_id == cmd_id)
                .and_then(|cmd| {
                    cmd.binding_labels
                        .first()
                        .cloned()
                        .or_else(|| (!cmd.binding_label.is_empty()).then(|| cmd.binding_label.clone()))
                })
        });
        items.push(ClientCommandPaletteItem {
            label: "Review diff".to_owned(),
            category: "review",
            shortcut,
            action: ClientCommandPaletteAction::ReviewDiff,
        });
    }

    // Configured commands & plugin actions from the active server snapshot
    if let Some(snapshot) = snapshot {
        for command in &snapshot.commands {
            let label = command
                .description
                .as_deref()
                .map(str::trim)
                .filter(|desc| !desc.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| command.command_id.clone());
            let shortcut = command
                .binding_labels
                .first()
                .cloned()
                .or_else(|| (!command.binding_label.is_empty()).then(|| command.binding_label.clone()));
            items.push(ClientCommandPaletteItem {
                label,
                category: match command.action {
                    crate::protocol::ClientShellCommandAction::PluginAction => "plugin",
                    crate::protocol::ClientShellCommandAction::Popup => "popup",
                    crate::protocol::ClientShellCommandAction::Pane => "pane",
                    crate::protocol::ClientShellCommandAction::Shell
                    | crate::protocol::ClientShellCommandAction::Unknown => "command",
                },
                shortcut,
                action: ClientCommandPaletteAction::Command {
                    command_id: command.command_id.clone(),
                    action: command.action,
                },
            });
        }
    }

    // Herdr controls
    items.push(keybind_item("herdr", "Reload configuration", KeybindAction::ReloadConfig));
    items.push(keybind_item("herdr", "Settings", KeybindAction::Settings));
    items.push(keybind_item("herdr", "Keybinds", KeybindAction::Help));
    items.push(keybind_item("herdr", "Detach", KeybindAction::Detach));

    // Unified Go-To: spaces & agents across all online endpoints
    let multi_endpoint = endpoints.len() > 1;
    let endpoint_snapshots: Vec<(ClientEndpointId, Option<&str>, &ClientShellSnapshot)> = if endpoints.is_empty() {
        snapshot
            .map(|snap| vec![(active_endpoint_id.clone(), None, snap)])
            .unwrap_or_default()
    } else {
        endpoints
            .iter()
            .filter(|ep| ep.status == ClientEndpointStatus::Online)
            .filter_map(|ep| {
                let snap = if ep.endpoint_id == *active_endpoint_id {
                    snapshot.or(ep.snapshot.as_deref())
                } else {
                    ep.snapshot.as_deref()
                }?;
                Some((
                    ep.endpoint_id.clone(),
                    multi_endpoint.then_some(ep.label.as_str()),
                    snap,
                ))
            })
            .collect()
    };
    for (endpoint_id, machine, snap) in endpoint_snapshots {
        for ws in &snap.workspaces {
            let mut label = ws.label.clone();
            if let Some(branch) = ws.branch.as_deref().filter(|b| !b.is_empty() && *b != ws.label) {
                label.push_str(" (");
                label.push_str(branch);
                label.push(')');
            }
            if let Some(host) = machine {
                label = format!("{host} / {label}");
            }
            items.push(ClientCommandPaletteItem {
                label,
                category: "space",
                shortcut: None,
                action: ClientCommandPaletteAction::FocusTarget(ClientNavigatorTarget::Workspace {
                    endpoint_id: endpoint_id.clone(),
                    workspace_id: ws.workspace_id.clone(),
                }),
            });
        }
        for agent in &snap.agents {
            let ws_label = snap
                .workspaces
                .iter()
                .find(|ws| ws.workspace_id == agent.workspace_id)
                .map(|ws| ws.label.as_str())
                .unwrap_or("");
            let title = agent
                .terminal_title_stripped
                .as_deref()
                .or(agent.title.as_deref())
                .or(agent.name.as_deref())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(ws_label);
            let agent_name = agent
                .display_agent
                .as_deref()
                .or(agent.agent.as_deref())
                .unwrap_or("agent");
            let status_tag = match agent.agent_status {
                crate::api::schema::AgentStatus::Blocked => Some("blocked"),
                crate::api::schema::AgentStatus::Working => Some("working"),
                crate::api::schema::AgentStatus::Done => Some("done"),
                _ => None,
            };
            let mut label = if title == ws_label || ws_label.is_empty() {
                format!("{title} · {agent_name}")
            } else {
                format!("{title} · {ws_label} · {agent_name}")
            };
            if let Some(host) = machine {
                label = format!("{host} / {label}");
            }
            items.push(ClientCommandPaletteItem {
                label,
                category: "agent",
                shortcut: status_tag.map(str::to_owned),
                action: ClientCommandPaletteAction::FocusTarget(ClientNavigatorTarget::Pane {
                    endpoint_id: endpoint_id.clone(),
                    pane_id: agent.pane_id.clone(),
                }),
            });
        }
    }

    items
}

impl ClientShellState {
    pub(super) fn open_command_palette(&mut self) {
        let focused_pane_id = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_pane_id.as_deref());
        let focused_pinned = focused_pane_id.is_some_and(|id| self.pinned_panes.contains(id));
        let focused_settled = focused_pane_id.is_some_and(|id| self.settled_panes.contains(id));
        let last_worktree_label = self
            .resolved_last_worktree_workspace_id()
            .and_then(|ws_id| {
                self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|ws| ws.workspace_id == ws_id)
                        .map(|ws| ws.branch.as_deref().unwrap_or(&ws.label).to_owned())
                })
            });
        let items = build_command_palette_items(
            self.snapshot.as_deref(),
            &self.endpoints,
            &self.active_endpoint_id,
            &self.config.keybinds,
            focused_pinned,
            focused_settled,
            last_worktree_label.as_deref(),
            &self.config.worktree_agents,
            self.config.git_diff_command.as_deref(),
        );
        self.overlay = Some(ClientShellOverlay::CommandPalette(
            ClientCommandPaletteOverlay {
                query: TextEditor::default(),
                items,
                selected: 0,
                scroll: 0,
            },
        ));
    }

    pub(super) fn insert_command_palette_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return false;
        };
        if palette.query.insert(text) {
            palette.selected = 0;
            palette.scroll = 0;
        }
        true
    }

    pub(super) fn move_command_palette_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() else {
            return;
        };
        let count = palette.filtered_indices().len();
        if count == 0 {
            palette.selected = 0;
            palette.scroll = 0;
            return;
        }
        let next = (palette.selected as isize + delta).clamp(0, count.saturating_sub(1) as isize)
            as usize;
        palette.selected = next;
    }

    pub(super) fn accept_command_palette_selection(&mut self, outcome: &mut ClientShellInput) {
        let action = self.overlay.as_ref().and_then(|overlay| match overlay {
            ClientShellOverlay::CommandPalette(palette) => palette
                .selected_item_index()
                .and_then(|index| palette.items.get(index))
                .map(|item| item.action.clone()),
            _ => None,
        });
        self.overlay = None;
        outcome.repaint = true;
        let Some(action) = action else {
            return;
        };
        self.execute_command_palette_action(action, outcome);
    }

    pub(super) fn execute_command_palette_action(
        &mut self,
        action: ClientCommandPaletteAction,
        outcome: &mut ClientShellInput,
    ) {
        match action {
            ClientCommandPaletteAction::Keybind(keybind) => {
                self.record_binding(KeybindMatch::Action(keybind), outcome);
            }
            ClientCommandPaletteAction::Command { command_id, action } => {
                let Some(snapshot) = self.snapshot.as_deref() else {
                    return;
                };
                let params = crate::api::schema::CommandInvokeParams {
                    command_id,
                    workspace_id: snapshot.focused_workspace_id.clone(),
                    tab_id: snapshot.focused_tab_id.clone(),
                    pane_id: snapshot.focused_pane_id.clone(),
                    selection: None,
                };
                if action == crate::protocol::ClientShellCommandAction::Popup {
                    self.popup_pending = true;
                    self.popup_pending_deadline = None;
                    if !self.push_endpoint_method_with_kind(
                        crate::api::schema::Method::CommandInvoke(params),
                        PendingEndpointKind::PopupCommand,
                        outcome,
                    ) {
                        self.popup_pending = false;
                    }
                } else {
                    self.push_endpoint_method(
                        crate::api::schema::Method::CommandInvoke(params),
                        outcome,
                    );
                }
            }
            ClientCommandPaletteAction::TogglePinFocusedPane => {
                if let Some(pane_id) = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.focused_pane_id.clone())
                {
                    self.toggle_pane_pinned(pane_id);
                }
            }
            ClientCommandPaletteAction::ToggleSettleFocusedPane => {
                if let Some(pane_id) = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.focused_pane_id.clone())
                {
                    self.toggle_pane_settled(pane_id);
                }
            }
            ClientCommandPaletteAction::NewAgentInWorktree(agent) => {
                self.begin_agent_worktree_create(&agent, outcome);
            }
            ClientCommandPaletteAction::ReuseLastWorktree => {
                self.reuse_last_worktree(outcome);
            }
            ClientCommandPaletteAction::ReviewDiff => {
                if let Some(command_id) = self.config.git_diff_command.clone() {
                    if !self.invoke_configured_command(&command_id, outcome) {
                        self.set_endpoint_error(
                            "Configured ui.git_diff_command is not available on this endpoint",
                        );
                    }
                }
            }
            ClientCommandPaletteAction::FocusTarget(target) => match target {
                ClientNavigatorTarget::Machine { endpoint_id } => {
                    self.activate_endpoint(endpoint_id, outcome);
                }
                ClientNavigatorTarget::Workspace {
                    endpoint_id,
                    workspace_id,
                } => {
                    self.focus_or_activate(
                        endpoint_id,
                        ClientEndpointFocusTarget::Workspace(workspace_id),
                        outcome,
                    );
                }
                ClientNavigatorTarget::Pane {
                    endpoint_id,
                    pane_id,
                } => {
                    self.focus_or_activate(
                        endpoint_id,
                        ClientEndpointFocusTarget::Pane(pane_id),
                        outcome,
                    );
                }
            },
        }
    }

    pub(super) fn invoke_configured_command(
        &mut self,
        command_id: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        let Some(command) = snapshot
            .commands
            .iter()
            .find(|cmd| cmd.command_id == command_id)
        else {
            return false;
        };
        let action = command.action;
        let params = crate::api::schema::CommandInvokeParams {
            command_id: command.command_id.clone(),
            workspace_id: snapshot.focused_workspace_id.clone(),
            tab_id: snapshot.focused_tab_id.clone(),
            pane_id: snapshot.focused_pane_id.clone(),
            selection: None,
        };
        if action == crate::protocol::ClientShellCommandAction::Popup {
            self.popup_pending = true;
            self.popup_pending_deadline = None;
            if !self.push_endpoint_method_with_kind(
                crate::api::schema::Method::CommandInvoke(params),
                PendingEndpointKind::PopupCommand,
                outcome,
            ) {
                self.popup_pending = false;
                return false;
            }
            true
        } else {
            self.push_endpoint_method(crate::api::schema::Method::CommandInvoke(params), outcome);
            true
        }
    }

    pub(super) fn route_command_palette_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::CommandPalette(_))) {
            return false;
        }
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if code == KeyCode::Esc {
            self.overlay = None;
            outcome.repaint = true;
            return true;
        }
        if code == KeyCode::Enter {
            self.accept_command_palette_selection(outcome);
            return true;
        }
        if code == KeyCode::Up
            || (code == KeyCode::Char('p') && modifiers == KeyModifiers::CONTROL)
        {
            self.move_command_palette_selection(-1);
            outcome.repaint = true;
            return true;
        }
        if code == KeyCode::Down
            || (code == KeyCode::Char('n') && modifiers == KeyModifiers::CONTROL)
        {
            self.move_command_palette_selection(1);
            outcome.repaint = true;
            return true;
        }
        if code == KeyCode::PageUp {
            self.move_command_palette_selection(-8);
            outcome.repaint = true;
            return true;
        }
        if code == KeyCode::PageDown {
            self.move_command_palette_selection(8);
            outcome.repaint = true;
            return true;
        }
        if let Some(ClientShellOverlay::CommandPalette(palette)) = self.overlay.as_mut() {
            if let Some(content_changed) = palette.query.handle_key(key) {
                if content_changed {
                    palette.selected = 0;
                    palette.scroll = 0;
                }
                outcome.repaint = true;
                return true;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{Method, PaneInfo, ResponseResult, TabInfo, WorkspaceInfo, WorktreeInfo};
    use crate::protocol::{
        ClientShellCommand, ClientShellCommandAction, ClientShellPane, ClientShellSnapshot,
        ClientShellTab, ClientShellWorkspace, ClientShellWorktree,
    };

    fn test_snapshot() -> ClientShellSnapshot {
        let mut snapshot = super::super::tests::snapshot();
        snapshot.focused_workspace_id = Some("ws_1".into());
        snapshot.focused_tab_id = Some("tab_1".into());
        snapshot.focused_pane_id = Some("pane_1".into());
        snapshot.workspaces = vec![
            ClientShellWorkspace {
                workspace_id: "ws_1".into(),
                active_tab_id: "tab_1".into(),
                new_workspace_cwd: "/repo".into(),
                number: 1,
                label: "repo".into(),
                custom_label: false,
                branch: Some("main".into()),
                git_ahead_behind: None,
                git_diff: None,
                tokens: Vec::new(),
                worktree: Some(ClientShellWorktree {
                    key: "repo-key".into(),
                    label: "repo".into(),
                    is_linked_worktree: false,
                }),
                focused: true,
                agent_status: crate::api::schema::AgentStatus::Idle,
            },
            ClientShellWorkspace {
                workspace_id: "ws_wt".into(),
                active_tab_id: "tab_wt".into(),
                new_workspace_cwd: "/repo-wt".into(),
                number: 2,
                label: "feat-auth".into(),
                custom_label: false,
                branch: Some("feat-auth".into()),
                git_ahead_behind: None,
                git_diff: None,
                tokens: Vec::new(),
                worktree: Some(ClientShellWorktree {
                    key: "repo-key".into(),
                    label: "repo".into(),
                    is_linked_worktree: true,
                }),
                focused: false,
                agent_status: crate::api::schema::AgentStatus::Idle,
            },
        ];
        snapshot.tabs = vec![ClientShellTab {
            tab_id: "tab_1".into(),
            workspace_id: "ws_1".into(),
            number: 1,
            label: "1".into(),
            custom_label: false,
            zoomed: false,
            focused: true,
            agent_status: crate::api::schema::AgentStatus::Idle,
        }];
        snapshot.panes = vec![ClientShellPane {
            pane_id: "pane_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            label: None,
            cwd: Some("/repo".into()),
            foreground_cwd: None,
            focused: true,
            right_click_passthrough: false,
        }];
        snapshot.commands = vec![ClientShellCommand {
            command_id: "reviewr".into(),
            binding_label: "r".into(),
            binding_labels: vec!["r".into()],
            action: ClientShellCommandAction::Popup,
            description: Some("Reviewr diff".into()),
        }];
        snapshot
    }

    #[test]
    fn fuzzy_filter_ranks_prefix_and_matches_custom_commands() {
        let snapshot = test_snapshot();
        let config = crate::config::Config::default();
        let keybinds = ClientShellConfig::from_config(&config).keybinds;
        let worktree_agents = vec!["claude".to_owned(), "bodex".to_owned(), "agy".to_owned()];
        let items = build_command_palette_items(
            Some(&snapshot),
            &[],
            &ClientEndpointId::Local,
            &keybinds,
            false,
            false,
            Some("feat-auth"),
            &worktree_agents,
            Some("reviewr"),
        );

        let drawer = filtered_command_palette_indices(&items, "drw");
        assert!(!drawer.is_empty());
        assert!(items[drawer[0]].label.to_lowercase().contains("drawer"));

        let claude_wt = filtered_command_palette_indices(&items, "claude wt");
        assert!(claude_wt.is_empty() || items[claude_wt[0]].label.contains("claude"));
        let bodex_worktree = filtered_command_palette_indices(&items, "bodex work");
        assert_eq!(
            items[bodex_worktree[0]].action,
            ClientCommandPaletteAction::NewAgentInWorktree("bodex".into())
        );

        let custom = filtered_command_palette_indices(&items, "reviewr");
        assert!(!custom.is_empty());
        assert!(matches!(
            items[custom[0]].action,
            ClientCommandPaletteAction::Command { ref command_id, .. } if command_id == "reviewr"
        ));

        let space_match = filtered_command_palette_indices(&items, "feat-auth");
        assert!(space_match.iter().any(|&idx| matches!(
            items[idx].action,
            ClientCommandPaletteAction::FocusTarget(ClientNavigatorTarget::Workspace {
                ref workspace_id, ..
            }) if workspace_id == "ws_wt"
        )));
    }

    #[test]
    fn command_palette_toggles_drawer_and_reuses_last_worktree() {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(test_snapshot()));

        state.open_command_palette();
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::CommandPalette(_))
        ));
        assert!(state.insert_command_palette_text("toggle terminal drawer"));
        let mut outcome = ClientShellInput::default();
        state.accept_command_palette_selection(&mut outcome);
        assert!(state.overlay.is_none());
        assert!(outcome.actions.iter().any(|action| matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(&request.method, Method::TabToggleDrawer(target) if target.tab_id == "tab_1")
        )));

        // Reuse last worktree creates a tab in ws_wt.
        let mut outcome = ClientShellInput::default();
        state.reuse_last_worktree(&mut outcome);
        assert!(outcome.actions.iter().any(|action| matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(
                    &request.method,
                    Method::TabCreate(params)
                        if params.workspace_id.as_deref() == Some("ws_wt") && params.focus
                )
        )));
    }

    #[test]
    fn agent_worktree_create_launches_agent_in_new_root_pane() {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(test_snapshot()));
        let mut outcome = ClientShellInput::default();
        let repaint = state.handle_worktree_endpoint_result(
            PendingEndpointKind::WorktreeCreate {
                launch_agent: Some("claude".into()),
            },
            Ok(ResponseResult::WorktreeCreated {
                workspace: WorkspaceInfo {
                    workspace_id: "ws_new".into(),
                    number: 3,
                    label: "feat-ai".into(),
                    focused: false,
                    pane_count: 1,
                    active_tab_id: "tab_new".into(),
                    tab_count: 1,
                    agent_status: crate::api::schema::AgentStatus::Idle,
                    tokens: Default::default(),
                    worktree: None,
                },
                tab: TabInfo {
                    tab_id: "tab_new".into(),
                    workspace_id: "ws_new".into(),
                    number: 1,
                    label: "1".into(),
                    focused: false,
                    pane_count: 1,
                    agent_status: crate::api::schema::AgentStatus::Idle,
                },
                root_pane: PaneInfo {
                    pane_id: "pane_new".into(),
                    workspace_id: "ws_new".into(),
                    tab_id: "tab_new".into(),
                    terminal_id: "term_new".into(),
                    label: None,
                    focused: true,
                    cwd: Some("/repo-wt-ai".into()),
                    foreground_cwd: None,
                    restore_error: None,
                    agent: None,
                    title: None,
                    terminal_title: None,
                    terminal_title_stripped: None,
                    display_agent: None,
                    agent_status: crate::api::schema::AgentStatus::Idle,
                    state_labels: Default::default(),
                    tokens: Default::default(),
                    agent_session: None,
                    scroll: None,
                    revision: 1,
                },
                worktree: WorktreeInfo {
                    path: "/repo-wt-ai".into(),
                    branch: Some("feat-ai".into()),
                    is_bare: false,
                    is_detached: false,
                    is_prunable: false,
                    is_linked_worktree: true,
                    open_workspace_id: Some("ws_new".into()),
                    label: "feat-ai".into(),
                },
            }),
            &mut outcome,
        );
        assert!(repaint);
        assert_eq!(state.last_worktree_workspace_id.as_deref(), Some("ws_new"));
        assert!(outcome.actions.iter().any(|action| matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(&request.method, Method::TabFocus(target) if target.tab_id == "tab_new")
        )));
        assert!(outcome.actions.iter().any(|action| matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(
                    &request.method,
                    Method::PaneSendInput(params)
                        if params.pane_id == "pane_new"
                            && params.text == "claude"
                            && params.keys == vec!["Enter"]
                )
        )));
    }
}
