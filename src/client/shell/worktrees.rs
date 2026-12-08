use super::*;

fn checkout_path_preview(root: &str, repo: &str, branch: &str) -> String {
    // This is an endpoint path, not a path on the machine drawing the dialog.
    let separator = if !root.starts_with('/') && root.contains('\\') {
        '\\'
    } else {
        '/'
    };
    format!(
        "{}{separator}{repo}{separator}{}",
        root.trim_end_matches(separator),
        crate::worktree::branch_to_path_slug(branch)
    )
}

impl ClientShellState {
    fn worktree_siblings(
        &self,
        source_id: &str,
    ) -> Option<(
        usize,
        impl DoubleEndedIterator<Item = (usize, &ClientShellWorkspace)> + Clone,
    )> {
        let snapshot = self.snapshot.as_deref()?;
        let source = snapshot
            .workspaces
            .iter()
            .position(|workspace| workspace.workspace_id == source_id)?;
        let worktree = snapshot.workspaces[source]
            .worktree
            .as_ref()
            .filter(|worktree| worktree.is_linked_worktree)?;
        if self.group_is_collapsed(&self.active_endpoint_id, &worktree.key)
            || !snapshot.workspaces.iter().any(|workspace| {
                workspace
                    .worktree
                    .as_ref()
                    .is_some_and(|parent| parent.key == worktree.key && !parent.is_linked_worktree)
            })
        {
            return None;
        }
        let siblings = snapshot
            .workspaces
            .iter()
            .enumerate()
            .filter(move |(index, workspace)| {
                *index != source
                    && workspace.worktree.as_ref().is_some_and(|candidate| {
                        candidate.key == worktree.key && candidate.is_linked_worktree
                    })
            });
        Some((source, siblings))
    }

    pub(super) fn worktree_sibling_neighbors(
        &self,
        source_id: &str,
    ) -> (Option<&str>, Option<&str>) {
        let Some((source, mut siblings)) = self.worktree_siblings(source_id) else {
            return (None, None);
        };
        let up = siblings
            .clone()
            .rfind(|(index, _)| *index < source)
            .map(|(_, workspace)| workspace.workspace_id.as_str());
        let down = siblings
            .find(|(index, _)| *index > source)
            .map(|(_, workspace)| workspace.workspace_id.as_str());
        (up, down)
    }

    pub(super) fn worktree_sibling_destination(
        &self,
        source_id: &str,
        target_id: &str,
    ) -> Option<(usize, bool)> {
        let (source, mut siblings) = self.worktree_siblings(source_id)?;
        let (target, _) = siblings.find(|(_, workspace)| workspace.workspace_id == target_id)?;
        let after = source < target;
        Some((target + usize::from(after), after))
    }

    pub(super) fn move_worktree_sibling(
        &mut self,
        source_id: String,
        target_id: &str,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, WorkspaceMoveParams};

        if let Some((insert_index, _)) = self.worktree_sibling_destination(&source_id, target_id) {
            self.push_endpoint_method(
                Method::WorkspaceMove(WorkspaceMoveParams {
                    workspace_id: source_id,
                    insert_index,
                }),
                outcome,
            );
        }
    }

    pub(super) fn visible_workspace_block(&self, workspace_id: &str) -> Option<Rect> {
        let heading = self
            .hits
            .workspaces
            .iter()
            .find(|hit| {
                hit.endpoint_id == self.active_endpoint_id && hit.workspace_id == workspace_id
            })
            .map(|hit| hit.rect);
        if !self.hits.unified_spaces {
            return heading;
        }
        let snapshot = self.snapshot.as_deref()?;
        let pane_ids: HashSet<_> = snapshot
            .panes
            .iter()
            .filter(|pane| pane.workspace_id == workspace_id)
            .map(|pane| pane.pane_id.as_str())
            .collect();
        let tab_ids: HashSet<_> = snapshot
            .tabs
            .iter()
            .filter(|tab| tab.workspace_id == workspace_id)
            .map(|tab| tab.tab_id.as_str())
            .collect();
        let pane_rows = self
            .hits
            .agents
            .iter()
            .filter(|(_, id)| pane_ids.contains(id.as_str()));
        let tab_rows = self
            .hits
            .space_tabs
            .iter()
            .filter(|(_, id)| tab_ids.contains(id.as_str()));
        pane_rows.chain(tab_rows).fold(heading, |block, (row, _)| {
            Some(block.map_or(*row, |block| block.union(*row)))
        })
    }

    fn endpoint_worktree_directory(&self) -> Option<String> {
        self.snapshot
            .as_deref()
            .map(|snapshot| snapshot.worktree_directory.clone())
    }

    pub(super) fn insert_worktree_overlay_text(&mut self, text: &str) -> bool {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::WorktreeCreate(create)) if !create.creating => {
                if create.branch.insert(text) {
                    self.sync_worktree_create_path();
                }
                true
            }
            Some(ClientShellOverlay::WorktreeOpen(open))
                if open.search_focused && !open.opening =>
            {
                if open.query.insert(text) {
                    if let Some(first) = open.filtered_indices().first().copied() {
                        open.selected = first;
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_worktree_overlay_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match self.overlay.as_ref() {
            Some(ClientShellOverlay::WorktreeCreate(_)) => {
                let creating = matches!(
                    self.overlay,
                    Some(ClientShellOverlay::WorktreeCreate(
                        ClientWorktreeCreateOverlay { creating: true, .. }
                    ))
                );
                if !creating {
                    if let Some(ClientShellOverlay::WorktreeCreate(create)) = self.overlay.as_mut()
                    {
                        if let Some(content_changed) = create.branch.handle_key(key) {
                            if content_changed {
                                self.sync_worktree_create_path();
                            }
                            outcome.repaint = true;
                            return true;
                        }
                    }
                }
                match code {
                    KeyCode::Esc if !creating => {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                    KeyCode::Enter => self.submit_worktree_create(outcome),
                    _ => {}
                }
                true
            }
            Some(ClientShellOverlay::WorktreeOpen(_)) => {
                let opening = matches!(
                    self.overlay,
                    Some(ClientShellOverlay::WorktreeOpen(
                        ClientWorktreeOpenOverlay { opening: true, .. }
                    ))
                );
                let search_focused = matches!(
                    self.overlay,
                    Some(ClientShellOverlay::WorktreeOpen(
                        ClientWorktreeOpenOverlay {
                            search_focused: true,
                            ..
                        }
                    ))
                );
                if !opening && search_focused {
                    if let Some(ClientShellOverlay::WorktreeOpen(open)) = self.overlay.as_mut() {
                        if let Some(content_changed) = open.query.handle_key(key) {
                            if content_changed {
                                if let Some(first) = open.filtered_indices().first().copied() {
                                    open.selected = first;
                                }
                            }
                            outcome.repaint = true;
                            return true;
                        }
                    }
                }
                match code {
                    KeyCode::Esc if !opening => {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                    KeyCode::Enter => self.submit_worktree_open(outcome),
                    KeyCode::Up if !opening => {
                        self.move_worktree_open_selection(-1);
                        outcome.repaint = true;
                    }
                    KeyCode::Down if !opening => {
                        self.move_worktree_open_selection(1);
                        outcome.repaint = true;
                    }
                    KeyCode::Char('n' | 'p')
                        if !opening && modifiers == crossterm::event::KeyModifiers::CONTROL =>
                    {
                        self.move_worktree_open_selection(if code == KeyCode::Char('n') {
                            1
                        } else {
                            -1
                        });
                        outcome.repaint = true;
                    }
                    KeyCode::Char('/') if !opening && !search_focused => {
                        if let Some(ClientShellOverlay::WorktreeOpen(open)) = self.overlay.as_mut()
                        {
                            open.search_focused = true;
                        }
                        outcome.repaint = true;
                    }
                    _ => {}
                }
                true
            }
            Some(ClientShellOverlay::WorktreeRemove(_)) => {
                let removing = matches!(
                    self.overlay,
                    Some(ClientShellOverlay::WorktreeRemove(
                        ClientWorktreeRemoveOverlay { removing: true, .. }
                    ))
                );
                match code {
                    KeyCode::Esc if !removing => {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                    KeyCode::Enter => self.submit_worktree_remove(outcome),
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn begin_worktree_action(
        &mut self,
        action: crate::input::KeybindAction,
        outcome: &mut ClientShellInput,
    ) {
        let Some(workspace_id) = self.workspace_action_id() else {
            return;
        };
        self.begin_worktree_action_for(action, workspace_id, outcome);
    }

    pub(super) fn begin_worktree_action_for(
        &mut self,
        action: crate::input::KeybindAction,
        workspace_id: String,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, WorktreeListParams};
        use crate::input::KeybindAction;

        let workspace = self.snapshot.as_deref().and_then(|snapshot| {
            snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == workspace_id)
        });
        let linked = workspace
            .and_then(|workspace| workspace.worktree.as_ref())
            .is_some_and(|worktree| worktree.is_linked_worktree);
        let kind = match action {
            KeybindAction::NewWorktree | KeybindAction::OpenWorktree if linked => {
                self.set_endpoint_error(
                    "New and open worktree actions start from the repo parent workspace.",
                );
                outcome.repaint = true;
                return;
            }
            KeybindAction::NewWorktree => PendingEndpointKind::PrepareWorktreeCreate {
                workspace_id: workspace_id.clone(),
                launch_agent: None,
            },
            KeybindAction::OpenWorktree => PendingEndpointKind::PrepareWorktreeOpen {
                workspace_id: workspace_id.clone(),
            },
            KeybindAction::RemoveWorktree if !linked => {
                self.set_endpoint_error("This workspace is not a Herdr-managed worktree checkout.");
                outcome.repaint = true;
                return;
            }
            KeybindAction::RemoveWorktree => PendingEndpointKind::PrepareWorktreeRemove {
                workspace_id: workspace_id.clone(),
            },
            _ => return,
        };
        self.push_endpoint_method_with_kind(
            Method::WorktreeList(WorktreeListParams {
                workspace_id: Some(workspace_id),
                cwd: None,
                trust_repository: false,
            }),
            kind,
            outcome,
        );
    }

    pub(super) fn begin_agent_worktree_create(
        &mut self,
        agent: &str,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, WorktreeListParams};

        let Some(workspace_id) = self.workspace_action_id() else {
            return;
        };
        let parent_workspace_id = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| {
                let current = snapshot
                    .workspaces
                    .iter()
                    .find(|ws| ws.workspace_id == workspace_id)?;
                if let Some(worktree) = current
                    .worktree
                    .as_ref()
                    .filter(|wt| wt.is_linked_worktree)
                {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|candidate| {
                            candidate.worktree.as_ref().is_some_and(|wt| {
                                wt.key == worktree.key && !wt.is_linked_worktree
                            })
                        })
                        .map(|parent| parent.workspace_id.clone())
                } else {
                    Some(workspace_id.clone())
                }
            })
            .unwrap_or(workspace_id);
        self.push_endpoint_method_with_kind(
            Method::WorktreeList(WorktreeListParams {
                workspace_id: Some(parent_workspace_id.clone()),
                cwd: None,
                trust_repository: false,
            }),
            PendingEndpointKind::PrepareWorktreeCreate {
                workspace_id: parent_workspace_id,
                launch_agent: Some(agent.to_owned()),
            },
            outcome,
        );
    }

    pub(super) fn resolved_last_worktree_workspace_id(&self) -> Option<String> {
        let snapshot = self.snapshot.as_deref()?;
        if let Some(last_id) = self.last_worktree_workspace_id.as_deref() {
            if snapshot.workspaces.iter().any(|ws| {
                ws.workspace_id == last_id
                    && ws
                        .worktree
                        .as_ref()
                        .is_some_and(|wt| wt.is_linked_worktree)
            }) {
                return Some(last_id.to_owned());
            }
        }
        let focused_repo_key = snapshot
            .focused_workspace_id
            .as_deref()
            .and_then(|id| snapshot.workspaces.iter().find(|ws| ws.workspace_id == id))
            .and_then(|ws| ws.worktree.as_ref())
            .map(|wt| wt.key.as_str());
        if let Some(repo_key) = focused_repo_key {
            if let Some(ws) = snapshot.workspaces.iter().rev().find(|ws| {
                ws.worktree
                    .as_ref()
                    .is_some_and(|wt| wt.key == repo_key && wt.is_linked_worktree)
            }) {
                return Some(ws.workspace_id.clone());
            }
        }
        snapshot
            .workspaces
            .iter()
            .rev()
            .find(|ws| {
                ws.worktree
                    .as_ref()
                    .is_some_and(|wt| wt.is_linked_worktree)
            })
            .map(|ws| ws.workspace_id.clone())
    }

    pub(super) fn reuse_last_worktree(&mut self, outcome: &mut ClientShellInput) {
        let Some(workspace_id) = self.resolved_last_worktree_workspace_id() else {
            self.set_endpoint_error("No active worktree to reuse.");
            outcome.repaint = true;
            return;
        };
        self.last_worktree_workspace_id = Some(workspace_id.clone());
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

    pub(super) fn sync_worktree_create_path(&mut self) {
        let Some(worktree_directory) = self.endpoint_worktree_directory() else {
            return;
        };
        let Some(ClientShellOverlay::WorktreeCreate(create)) = self.overlay.as_mut() else {
            return;
        };
        create.checkout_path =
            checkout_path_preview(&worktree_directory, &create.repo_name, &create.branch);
        create.error = None;
    }

    pub(super) fn submit_worktree_create(&mut self, outcome: &mut ClientShellInput) {
        let Some(worktree_directory) = self.endpoint_worktree_directory() else {
            return;
        };
        let Some(ClientShellOverlay::WorktreeCreate(create)) = self.overlay.as_mut() else {
            return;
        };
        if create.creating {
            return;
        }
        let branch = create.branch.trim().to_owned();
        if branch.is_empty() {
            create.error = Some("branch is required".to_owned());
            outcome.repaint = true;
            return;
        }
        create.branch.trim_and_accept();
        create.checkout_path =
            checkout_path_preview(&worktree_directory, &create.repo_name, &branch);
        create.creating = true;
        create.error = None;
        let workspace_id = create.source_workspace_id.clone();
        let launch_agent = create.launch_agent.clone();
        if !self.push_endpoint_method_with_kind(
            crate::api::schema::Method::WorktreeCreate(crate::api::schema::WorktreeCreateParams {
                workspace_id: Some(workspace_id),
                cwd: None,
                branch: Some(branch),
                base: Some("HEAD".to_owned()),
                path: None,
                label: None,
                focus: false,
                trust_repository: false,
            }),
            PendingEndpointKind::WorktreeCreate { launch_agent },
            outcome,
        ) {
            if let Some(ClientShellOverlay::WorktreeCreate(create)) = self.overlay.as_mut() {
                create.creating = false;
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn move_worktree_open_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::WorktreeOpen(open)) = self.overlay.as_mut() else {
            return;
        };
        let filtered = open.filtered_indices();
        if filtered.is_empty() {
            open.selected = 0;
            return;
        }
        let current = filtered
            .iter()
            .position(|index| *index == open.selected)
            .unwrap_or(0);
        let next = (current as isize + delta).clamp(0, filtered.len() as isize - 1) as usize;
        open.selected = filtered[next];
    }

    pub(super) fn submit_worktree_open(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::WorktreeOpen(open)) = self.overlay.as_mut() else {
            return;
        };
        if open.opening {
            return;
        }
        let Some(index) = open.selected_entry_index() else {
            return;
        };
        let Some(entry) = open.entries.get(index) else {
            return;
        };
        let workspace_id = open.source_workspace_id.clone();
        let path = entry.path.clone();
        open.selected = index;
        open.opening = true;
        open.error = None;
        if !self.push_endpoint_method_with_kind(
            crate::api::schema::Method::WorktreeOpen(crate::api::schema::WorktreeOpenParams {
                workspace_id: Some(workspace_id),
                cwd: None,
                path: Some(path),
                branch: None,
                label: None,
                focus: true,
                trust_repository: false,
            }),
            PendingEndpointKind::WorktreeOpen,
            outcome,
        ) {
            if let Some(ClientShellOverlay::WorktreeOpen(open)) = self.overlay.as_mut() {
                open.opening = false;
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn submit_worktree_remove(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::WorktreeRemove(remove)) = self.overlay.as_mut() else {
            return;
        };
        if remove.removing {
            return;
        }
        let workspace_id = remove.workspace_id.clone();
        let forced = remove.force_confirmation;
        remove.removing = true;
        remove.error = None;
        if !self.push_endpoint_method_with_kind(
            crate::api::schema::Method::WorktreeRemove(crate::api::schema::WorktreeRemoveParams {
                workspace_id,
                force: forced,
                trust_repository: false,
            }),
            PendingEndpointKind::WorktreeRemove { forced },
            outcome,
        ) {
            if let Some(ClientShellOverlay::WorktreeRemove(remove)) = self.overlay.as_mut() {
                remove.removing = false;
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn handle_worktree_endpoint_result(
        &mut self,
        kind: PendingEndpointKind,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
        outcome: &mut ClientShellInput,
    ) -> bool {
        use crate::api::schema::ResponseResult;

        match (kind, result) {
            (
                PendingEndpointKind::PrepareWorktreeCreate {
                    workspace_id,
                    launch_agent,
                },
                Ok(ResponseResult::WorktreeList { source, .. }),
            ) => {
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_micros().min(u128::from(u64::MAX)) as u64)
                    .unwrap_or(0);
                let branch = crate::worktree::generated_branch_slug(seed);
                let Some(worktree_directory) = self.endpoint_worktree_directory() else {
                    return false;
                };
                let checkout_path =
                    checkout_path_preview(&worktree_directory, &source.repo_name, &branch);
                self.overlay = Some(ClientShellOverlay::WorktreeCreate(
                    ClientWorktreeCreateOverlay {
                        source_workspace_id: workspace_id,
                        repo_name: source.repo_name,
                        branch: TextEditor::new(&branch, true),
                        checkout_path,
                        launch_agent,
                        error: None,
                        creating: false,
                    },
                ));
                true
            }
            (
                PendingEndpointKind::PrepareWorktreeOpen { workspace_id },
                Ok(ResponseResult::WorktreeList { worktrees, .. }),
            ) => {
                let entries = worktrees
                    .into_iter()
                    .filter(|entry| !entry.is_bare && !entry.is_prunable)
                    .map(|entry| {
                        let label = entry.branch.clone().unwrap_or_else(|| entry.label.clone());
                        ClientWorktreeOpenEntry {
                            path: entry.path,
                            branch: entry.branch,
                            is_linked_worktree: entry.is_linked_worktree,
                            is_detached: entry.is_detached,
                            open_workspace_id: entry.open_workspace_id,
                            label,
                        }
                    })
                    .collect::<Vec<_>>();
                if entries.is_empty() {
                    self.set_endpoint_error("No Git worktrees found for this repo.");
                } else {
                    self.overlay = Some(ClientShellOverlay::WorktreeOpen(
                        ClientWorktreeOpenOverlay {
                            source_workspace_id: workspace_id,
                            entries,
                            selected: 0,
                            query: TextEditor::default(),
                            search_focused: false,
                            error: None,
                            opening: false,
                        },
                    ));
                }
                true
            }
            (
                PendingEndpointKind::PrepareWorktreeRemove { workspace_id },
                Ok(ResponseResult::WorktreeList { worktrees, .. }),
            ) => {
                let path = worktrees
                    .into_iter()
                    .find(|entry| entry.open_workspace_id.as_deref() == Some(&workspace_id))
                    .map(|entry| entry.path);
                if let Some(path) = path {
                    self.overlay = Some(ClientShellOverlay::WorktreeRemove(
                        ClientWorktreeRemoveOverlay {
                            workspace_id,
                            path,
                            error: None,
                            removing: false,
                            force_confirmation: false,
                        },
                    ));
                } else {
                    self.set_endpoint_error(
                        "This workspace is not a Herdr-managed worktree checkout.",
                    );
                }
                true
            }
            (
                PendingEndpointKind::WorktreeCreate { launch_agent },
                Ok(ResponseResult::WorktreeCreated {
                    workspace,
                    tab,
                    root_pane,
                    ..
                }),
            ) => {
                self.overlay = None;
                self.last_worktree_workspace_id = Some(workspace.workspace_id);
                self.push_endpoint_method(
                    crate::api::schema::Method::TabFocus(crate::api::schema::TabTarget {
                        tab_id: tab.tab_id,
                    }),
                    outcome,
                );
                if let Some(agent_command) = launch_agent {
                    self.push_endpoint_method(
                        crate::api::schema::Method::PaneSendInput(
                            crate::api::schema::PaneSendInputParams {
                                pane_id: root_pane.pane_id,
                                text: agent_command,
                                keys: vec!["Enter".to_owned()],
                            },
                        ),
                        outcome,
                    );
                }
                true
            }
            (
                PendingEndpointKind::WorktreeOpen,
                Ok(ResponseResult::WorktreeOpened {
                    workspace,
                    worktree,
                    ..
                }),
            ) => {
                self.overlay = None;
                if worktree.is_linked_worktree {
                    self.last_worktree_workspace_id = Some(workspace.workspace_id);
                }
                true
            }
            (
                PendingEndpointKind::WorktreeRemove { .. },
                Ok(ResponseResult::WorktreeRemoved { .. }),
            ) => {
                self.overlay = None;
                true
            }
            (PendingEndpointKind::WorktreeCreate { .. }, Err(error)) => {
                if let Some(ClientShellOverlay::WorktreeCreate(create)) = self.overlay.as_mut() {
                    create.creating = false;
                    create.error = Some(error.message);
                }
                true
            }
            (PendingEndpointKind::WorktreeOpen, Err(error)) => {
                if let Some(ClientShellOverlay::WorktreeOpen(open)) = self.overlay.as_mut() {
                    open.opening = false;
                    open.error = Some(error.message);
                }
                true
            }
            (PendingEndpointKind::WorktreeRemove { forced: false }, Err(error))
                if error.code.as_deref() == Some("dirty_worktree_requires_force")
                    || (error.code.as_deref() == Some("worktree_remove_failed")
                        && crate::worktree::is_not_working_tree_remove_error(&error.message)) =>
            {
                if let Some(ClientShellOverlay::WorktreeRemove(remove)) = self.overlay.as_mut() {
                    remove.removing = false;
                    remove.force_confirmation = true;
                    remove.error = None;
                }
                true
            }
            (PendingEndpointKind::WorktreeRemove { .. }, Err(error)) => {
                if let Some(ClientShellOverlay::WorktreeRemove(remove)) = self.overlay.as_mut() {
                    remove.removing = false;
                    remove.error = Some(error.message);
                }
                true
            }
            (
                PendingEndpointKind::PrepareWorktreeCreate { .. }
                | PendingEndpointKind::PrepareWorktreeOpen { .. }
                | PendingEndpointKind::PrepareWorktreeRemove { .. },
                Err(_),
            ) => true,
            (_, Ok(_)) => {
                self.set_endpoint_error("endpoint returned an unexpected worktree result");
                true
            }
            (
                PendingEndpointKind::Generic
                | PendingEndpointKind::ProductAnnouncementDismiss { .. }
                | PendingEndpointKind::ReleaseNotesDismiss
                | PendingEndpointKind::PopupCommand
                | PendingEndpointKind::ReloadConfig
                | PendingEndpointKind::IntegrationList
                | PendingEndpointKind::IntegrationInstall
                | PendingEndpointKind::SelectionCopy
                | PendingEndpointKind::PaneScroll { .. }
                | PendingEndpointKind::WordSelection { .. }
                | PendingEndpointKind::PaneLinkActivate { .. }
                | PendingEndpointKind::PaneLinkResolve { .. }
                | PendingEndpointKind::CopyMotion { .. }
                | PendingEndpointKind::CopySearch { .. },
                Err(_),
            ) => true,
        }
    }
}

#[cfg(test)]
mod path_tests {
    use super::checkout_path_preview;

    #[test]
    fn endpoint_path_style_is_independent_of_the_client_os() {
        assert_eq!(
            checkout_path_preview("/worktrees/", "repo", "feature/a"),
            "/worktrees/repo/feature-a"
        );
        assert_eq!(
            checkout_path_preview(r"C:\worktrees\", "repo", "feature/a"),
            r"C:\worktrees\repo\feature-a"
        );
        assert_eq!(
            checkout_path_preview(r"\\server\share", "repo", "feature/a"),
            r"\\server\share\repo\feature-a"
        );
    }
}
