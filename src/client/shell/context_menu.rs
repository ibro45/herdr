use super::*;

impl ClientContextMenuOverlay {
    pub(super) fn items(&self) -> Vec<ClientContextMenuItem> {
        use ClientContextMenuAction as Action;

        let item = |label: &'static str, action| ClientContextMenuItem {
            label: label.into(),
            action,
        };
        let mut items = match &self.target {
            ClientContextMenuTarget::New {
                workspace_label,
                is_git,
                has_last_worktree,
                worktree_agents,
                ..
            } => {
                let mut items = vec![
                    ClientContextMenuItem {
                        label: format!("New tab in {workspace_label}").into(),
                        action: Action::NewTab,
                    },
                    item("New space", Action::NewSpace),
                ];
                if *is_git {
                    for (index, agent) in worktree_agents.iter().enumerate() {
                        let trimmed = agent.trim();
                        if !trimmed.is_empty() {
                            items.push(ClientContextMenuItem {
                                label: format!("New {trimmed} in worktree").into(),
                                action: Action::NewAgentWorktree(index),
                            });
                        }
                    }
                }
                if *has_last_worktree {
                    items.push(item("Reuse last worktree", Action::ReuseLastWorktree));
                }
                items
            }
            ClientContextMenuTarget::Workspace { is_git: false, .. } => {
                vec![item("Rename", Action::Rename), item("Close", Action::Close)]
            }
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: false,
                has_worktree_children: false,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("Close", Action::Close),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: true,
                can_move_up,
                can_move_down,
                ..
            } => {
                let mut items = vec![
                    item("Rename", Action::Rename),
                    item("Close", Action::Close),
                    item("Delete worktree checkout...", Action::RemoveWorktree),
                ];
                if *can_move_up {
                    items.push(item("Move up", Action::MoveWorkspaceUp));
                }
                if *can_move_down {
                    items.push(item("Move down", Action::MoveWorkspaceDown));
                }
                items
            }
            ClientContextMenuTarget::Workspace {
                has_worktree_children: true,
                close_group,
                collapsed,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item(
                    if *close_group { "Close group" } else { "Close" },
                    Action::Close,
                ),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
                item(
                    if *collapsed {
                        "Expand worktree group"
                    } else {
                        "Collapse worktree group"
                    },
                    Action::ToggleGroup,
                ),
            ],
            ClientContextMenuTarget::Tab { .. } => vec![
                item("New tab", Action::NewTab),
                item("Rename", Action::Rename),
                item("Close", Action::Close),
            ],
            ClientContextMenuTarget::Pane {
                source_pane_id,
                has_manual_label,
                unread_completion,
                pinned,
                settled,
                right_click_passthrough,
                ..
            } => {
                let mut items = vec![item("Rename pane", Action::RenamePane)];
                if *has_manual_label {
                    items.push(item("Clear pane name", Action::ClearPaneName));
                }
                if unread_completion.is_some() {
                    items.push(item("Mark unread", Action::MarkUnread));
                }
                items.push(item(
                    if *pinned { "Unpin pane" } else { "Pin pane" },
                    Action::PinPane,
                ));
                items.push(item(
                    if *settled { "Unsettle" } else { "Settle" },
                    Action::SettlePane,
                ));
                if source_pane_id.is_some() {
                    items.push(item("Swap with focused pane", Action::SwapWithFocusedPane));
                }
                items.extend([
                    item("Split right", Action::SplitRight),
                    item("Split down", Action::SplitDown),
                    item("Zoom", Action::Zoom),
                    item(
                        if *right_click_passthrough {
                            "Use Herdr right-click menu"
                        } else {
                            "Send right-clicks to pane"
                        },
                        Action::ToggleRightClickPassthrough,
                    ),
                    item("Close pane", Action::ClosePane),
                ]);
                items
            }
        };
        if matches!(
            &self.target,
            ClientContextMenuTarget::Workspace { unified: true, .. }
        ) {
            items.insert(0, item("New tab here", Action::NewTab));
        }
        items
    }
}

impl ClientShellState {
    pub(super) fn open_sidebar_context_menu(
        &mut self,
        target: ClientEndpointFocusTarget,
        x: u16,
        y: u16,
    ) {
        match target {
            ClientEndpointFocusTarget::Workspace(workspace_id) => {
                self.open_workspace_context_menu(workspace_id, x, y);
            }
            ClientEndpointFocusTarget::Tab(tab_id) => self.open_tab_context_menu(tab_id, x, y),
            ClientEndpointFocusTarget::Pane(pane_id) => self.open_pane_context_menu(pane_id, x, y),
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { .. } => {}
        }
    }

    pub(super) fn open_sidebar_cursor_context_menu(&mut self, target: ClientEndpointFocusTarget) {
        let rect = match &target {
            ClientEndpointFocusTarget::Workspace(id) => self
                .hits
                .workspaces
                .iter()
                .find(|hit| hit.workspace_id == *id && hit.endpoint_id == self.active_endpoint_id)
                .map(|hit| hit.rect),
            ClientEndpointFocusTarget::Tab(id) => self
                .hits
                .space_tabs
                .iter()
                .find_map(|(rect, tab_id)| (tab_id == id).then_some(*rect)),
            ClientEndpointFocusTarget::Pane(id) => self
                .hits
                .agents
                .iter()
                .find_map(|(rect, pane_id)| (pane_id == id).then_some(*rect)),
            #[cfg(windows)]
            ClientEndpointFocusTarget::Notification { .. } => None,
        }
        .unwrap_or(self.hits.workspace_body);
        self.open_sidebar_context_menu(target, rect.x, rect.y);
        if let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() {
            menu.from_sidebar_cursor = true;
        }
    }

    pub(super) fn open_sidebar_new_menu(&mut self, outcome: &mut ClientShellInput) {
        let workspace = self.snapshot.as_deref().and_then(|snapshot| {
            let focused = snapshot.focused_workspace_id.as_deref()?;
            snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == focused)
        });
        if let Some(workspace) = workspace.filter(|_| self.hits.unified_spaces) {
            let button = self.hits.new_workspace;
            let is_git = workspace.worktree.is_some() || workspace.branch.is_some();
            let has_last_worktree = self.resolved_last_worktree_workspace_id().is_some();
            let worktree_agents: Vec<String> = self
                .config
                .worktree_agents
                .iter()
                .map(|agent| agent.trim().to_owned())
                .filter(|agent| !agent.is_empty())
                .collect();
            let item_count = 2
                + if is_git { worktree_agents.len() } else { 0 }
                + usize::from(has_last_worktree);
            self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
                target: ClientContextMenuTarget::New {
                    workspace_id: workspace.workspace_id.clone(),
                    workspace_label: workspace.label.clone(),
                    is_git,
                    has_last_worktree,
                    worktree_agents,
                },
                from_sidebar_cursor: false,
                x: button.x,
                y: button.y.saturating_sub((item_count as u16) + 2),
                highlighted: 0,
            }));
            outcome.repaint = true;
        } else {
            self.record_binding(
                crate::input::KeybindMatch::Action(crate::input::KeybindAction::NewWorkspace),
                outcome,
            );
        }
    }

    pub(super) fn open_workspace_context_menu(&mut self, workspace_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let worktree = workspace.worktree.as_ref();
        let has_worktree_children = worktree.is_some_and(|worktree| {
            !worktree.is_linked_worktree
                && snapshot.workspaces.iter().any(|candidate| {
                    candidate.worktree.as_ref().is_some_and(|candidate| {
                        candidate.key == worktree.key && candidate.is_linked_worktree
                    })
                })
        });
        let close_group = super::sidebar::workspace_close_is_group(snapshot, workspace);
        let collapsed = worktree.is_some_and(|worktree| {
            self.group_is_collapsed(&self.active_endpoint_id, &worktree.key)
        });
        let (up, down) = self.worktree_sibling_neighbors(&workspace_id);
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Workspace {
                workspace_id,
                is_git: worktree.is_some() || workspace.branch.is_some(),
                is_linked_worktree: worktree.is_some_and(|worktree| worktree.is_linked_worktree),
                has_worktree_children,
                close_group,
                collapsed,
                can_move_up: up.is_some(),
                can_move_down: down.is_some(),
                unified: self.hits.unified_spaces,
            },
            from_sidebar_cursor: false,
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_tab_context_menu(&mut self, tab_id: String, x: u16, y: u16) {
        let Some(tab) = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id))
        else {
            return;
        };
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id: tab.workspace_id.clone(),
            },
            from_sidebar_cursor: false,
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_pane_context_menu(&mut self, pane_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(pane) = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id) else {
            return;
        };
        let source_pane_id = snapshot
            .focused_pane_id
            .as_ref()
            .filter(|focused| {
                **focused != pane_id
                    && snapshot.panes.iter().any(|source| {
                        source.pane_id == **focused
                            && source.workspace_id == pane.workspace_id
                            && source.tab_id == pane.tab_id
                    })
            })
            .cloned();
        let unread_completion = self
            .navigation_target(&self.active_endpoint_id, &pane.workspace_id)
            .zip(self.seen_pane_completion(&pane_id));
        let pinned = self.pinned_panes.contains(&pane_id);
        let settled = self.settled_panes.contains(&pane_id);
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Pane {
                pane_id,
                workspace_id: pane.workspace_id.clone(),
                source_pane_id,
                has_manual_label: pane.label.is_some(),
                unread_completion,
                pinned,
                settled,
                right_click_passthrough: pane.right_click_passthrough,
            },
            from_sidebar_cursor: false,
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn move_context_menu_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        let item_count = menu.items().len();
        if item_count == 0 {
            return;
        }
        menu.highlighted = (menu.highlighted as isize + delta)
            .clamp(0, item_count.saturating_sub(1) as isize) as usize;
    }

    pub(super) fn activate_context_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.take() else {
            return;
        };
        if menu.from_sidebar_cursor && self.visible_sidebar_cursor().is_none() {
            self.cancel_navigate(outcome);
            return;
        }
        let Some(action) = menu.items().get(index).map(|item| item.action) else {
            outcome.repaint = true;
            return;
        };
        match menu.target {
            ClientContextMenuTarget::New {
                workspace_id,
                worktree_agents,
                ..
            } => match action {
                ClientContextMenuAction::NewTab => {
                    self.create_context_tab(workspace_id, outcome);
                }
                ClientContextMenuAction::NewAgentWorktree(index) => {
                    if let Some(agent) = worktree_agents.get(index) {
                        self.begin_agent_worktree_create(agent, outcome);
                    }
                }
                ClientContextMenuAction::ReuseLastWorktree => {
                    self.reuse_last_worktree(outcome);
                }
                _ => {
                    self.record_binding(
                        crate::input::KeybindMatch::Action(
                            crate::input::KeybindAction::NewWorkspace,
                        ),
                        outcome,
                    );
                }
            },
            ClientContextMenuTarget::Workspace {
                workspace_id,
                close_group,
                ..
            } => self.activate_workspace_context_action(workspace_id, close_group, action, outcome),
            ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id,
            } => self.activate_tab_context_action(tab_id, workspace_id, action, outcome),
            ClientContextMenuTarget::Pane {
                pane_id,
                unread_completion,
                ..
            } if action == ClientContextMenuAction::MarkUnread => {
                if let Some((_, sequence)) = unread_completion.filter(|(target, _)| {
                    target.endpoint_id == self.active_endpoint_id
                        && self.navigation_target_valid(target)
                }) {
                    self.mark_pane_unread(&pane_id, sequence);
                }
            }
            ClientContextMenuTarget::Pane { pane_id, .. }
                if action == ClientContextMenuAction::PinPane =>
            {
                self.toggle_pane_pinned(pane_id);
            }
            ClientContextMenuTarget::Pane { pane_id, .. }
                if action == ClientContextMenuAction::SettlePane =>
            {
                self.toggle_pane_settled(pane_id);
            }
            ClientContextMenuTarget::Pane {
                pane_id,
                workspace_id,
                source_pane_id,
                right_click_passthrough,
                ..
            } => self.activate_pane_context_action(
                pane_id,
                workspace_id,
                source_pane_id,
                right_click_passthrough,
                action,
                outcome,
            ),
        }
        outcome.repaint = true;
    }

    fn activate_workspace_context_action(
        &mut self,
        workspace_id: String,
        close_group: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::input::KeybindAction;

        match action {
            ClientContextMenuAction::NewTab => self.create_context_tab(workspace_id, outcome),
            ClientContextMenuAction::Rename => {
                let label = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        snapshot
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.workspace_id == workspace_id)
                    })
                    .map(|workspace| workspace.label.clone());
                if let Some(label) = label {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "rename workspace",
                        input: TextEditor::new(&label, false),
                        target: ClientRenameTarget::Workspace { workspace_id },
                    }));
                }
            }
            ClientContextMenuAction::Close => {
                self.request_workspace_close(workspace_id, Some(close_group), outcome);
            }
            ClientContextMenuAction::NewWorktree => {
                self.begin_worktree_action_for(KeybindAction::NewWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::OpenWorktree => {
                self.begin_worktree_action_for(KeybindAction::OpenWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::RemoveWorktree => {
                self.begin_worktree_action_for(KeybindAction::RemoveWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::MoveWorkspaceUp
            | ClientContextMenuAction::MoveWorkspaceDown => {
                let (up, down) = self.worktree_sibling_neighbors(&workspace_id);
                let sibling = if action == ClientContextMenuAction::MoveWorkspaceUp {
                    up
                } else {
                    down
                };
                if let Some(target_id) = sibling.map(str::to_owned) {
                    self.move_worktree_sibling(workspace_id, &target_id, outcome);
                }
            }
            ClientContextMenuAction::ToggleGroup => {
                let key = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == workspace_id)
                        .and_then(|workspace| workspace.worktree.as_ref())
                        .map(|worktree| worktree.key.clone())
                });
                if let Some(key) = key {
                    let endpoint_id = self.active_endpoint_id.clone();
                    self.toggle_collapsed_group(&endpoint_id, key);
                    self.persist_chrome_preferences(outcome);
                }
            }
            _ => {}
        }
    }

    fn create_context_tab(&mut self, workspace_id: String, outcome: &mut ClientShellInput) {
        if !self.snapshot.as_deref().is_some_and(|snapshot| {
            snapshot
                .workspaces
                .iter()
                .any(|workspace| workspace.workspace_id == workspace_id)
        }) {
            return;
        }
        if self.config.prompt_new_tab_name {
            self.open_new_tab_overlay_for(workspace_id);
        } else {
            self.push_endpoint_method(
                crate::api::schema::Method::TabCreate(crate::api::schema::TabCreateParams {
                    workspace_id: Some(workspace_id),
                    cwd: None,
                    focus: true,
                    label: None,
                    env: Default::default(),
                }),
                outcome,
            );
        }
    }

    fn activate_tab_context_action(
        &mut self,
        tab_id: String,
        workspace_id: String,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, TabTarget};

        if action == ClientContextMenuAction::NewTab {
            self.create_context_tab(workspace_id, outcome);
            return;
        }
        self.push_endpoint_method(
            Method::TabFocus(TabTarget {
                tab_id: tab_id.clone(),
            }),
            outcome,
        );
        match action {
            ClientContextMenuAction::Rename => {
                let tab = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id));
                if let Some(tab) = tab {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "rename tab",
                        input: TextEditor::new(&tab.label, false),
                        target: ClientRenameTarget::Tab {
                            tab_id,
                            auto_name: !tab.custom_label,
                            original_name: tab.label.clone(),
                        },
                    }));
                }
            }
            ClientContextMenuAction::Close => {
                self.request_tab_close(tab_id, outcome);
            }
            _ => {}
        }
    }

    fn activate_pane_context_action(
        &mut self,
        pane_id: String,
        workspace_id: String,
        source_pane_id: Option<String>,
        right_click_passthrough: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{
            Method, PaneInputSetParams, PaneRenameParams, PaneRightClickTarget, PaneSplitParams,
            PaneSwapParams, PaneTarget, PaneZoomMode, PaneZoomParams, SplitDirection,
        };

        match action {
            ClientContextMenuAction::RenamePane => {
                let label = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .panes
                        .iter()
                        .find(|pane| pane.pane_id == pane_id)
                        .and_then(|pane| pane.label.clone())
                });
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    title: "rename pane",
                    input: TextEditor::new(label.as_deref().unwrap_or_default(), label.is_none()),
                    target: ClientRenameTarget::Pane { pane_id },
                }));
            }
            ClientContextMenuAction::ClearPaneName => self.push_endpoint_method(
                Method::PaneRename(PaneRenameParams {
                    pane_id,
                    label: None,
                }),
                outcome,
            ),
            ClientContextMenuAction::SwapWithFocusedPane => {
                if let Some(source_pane_id) = source_pane_id {
                    self.push_endpoint_method(
                        Method::PaneSwap(PaneSwapParams {
                            pane_id: None,
                            direction: None,
                            source_pane_id: Some(source_pane_id.clone()),
                            target_pane_id: Some(pane_id),
                        }),
                        outcome,
                    );
                    self.push_endpoint_method(
                        Method::PaneFocus(PaneTarget {
                            pane_id: source_pane_id,
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::SplitRight | ClientContextMenuAction::SplitDown => {
                self.push_endpoint_method(
                    Method::PaneSplit(PaneSplitParams {
                        workspace_id: Some(workspace_id),
                        target_pane_id: Some(pane_id),
                        direction: if action == ClientContextMenuAction::SplitRight {
                            SplitDirection::Right
                        } else {
                            SplitDirection::Down
                        },
                        ratio: None,
                        cwd: None,
                        focus: true,
                        right_click: Default::default(),
                        env: Default::default(),
                    }),
                    outcome,
                );
            }
            ClientContextMenuAction::Zoom => self.push_endpoint_method(
                Method::PaneZoom(PaneZoomParams {
                    pane_id: Some(pane_id),
                    mode: PaneZoomMode::Toggle,
                }),
                outcome,
            ),
            ClientContextMenuAction::ToggleRightClickPassthrough => self.push_endpoint_method(
                Method::PaneInputSet(PaneInputSetParams {
                    pane_id,
                    right_click: if right_click_passthrough {
                        PaneRightClickTarget::Herdr
                    } else {
                        PaneRightClickTarget::Pane
                    },
                }),
                outcome,
            ),
            ClientContextMenuAction::ClosePane => self.request_pane_close(pane_id, outcome),
            _ => {}
        }
    }
}
