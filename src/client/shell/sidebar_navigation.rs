use super::*;
use sidebar::SpaceChild;

pub(super) struct SidebarCursor {
    pub(super) workspace: WorkspaceNavigationTarget,
    pub(super) target: ClientEndpointFocusTarget,
    pub(super) paused_by_scroll: bool,
}

impl SidebarCursor {
    pub(super) fn matches_row(&self, workspace_id: &str, child: Option<&SpaceChild<'_>>) -> bool {
        if self.paused_by_scroll || self.workspace.workspace_id != workspace_id {
            return false;
        }
        match (&self.target, child) {
            (ClientEndpointFocusTarget::Workspace(_), None) => true,
            (ClientEndpointFocusTarget::Pane(id), Some(SpaceChild::Agent(row, _))) => {
                id == &row.pane_id
            }
            (ClientEndpointFocusTarget::Pane(id), Some(SpaceChild::Pane(pane, _))) => {
                id == &pane.pane_id
            }
            (ClientEndpointFocusTarget::Tab(id), Some(SpaceChild::Tab(tab))) => id == &tab.tab_id,
            _ => false,
        }
    }
}

impl ClientShellState {
    pub(super) fn sidebar_cursor_for_render(&self) -> Option<&SidebarCursor> {
        self.sidebar_cursor.as_ref().filter(|cursor| {
            self.mode == ClientShellMode::Navigate
                && self.unified_sidebar_visible()
                && cursor.workspace.endpoint_id == self.active_endpoint_id
                && self.navigation_target_valid(&cursor.workspace)
        })
    }

    pub(super) fn unified_sidebar_visible(&self) -> bool {
        self.config.spaces.unified_tree
            && !self.sidebar_collapsed
            && !self.multi_endpoint_active()
            && self
                .last_composed_size
                .is_none_or(|(cols, rows)| !self.layout(cols, rows).sidebar.is_empty())
    }

    pub(super) fn reconcile_sidebar_cursor(&mut self) {
        if self.sidebar_cursor.is_some() && !self.unified_sidebar_visible() {
            self.sidebar_cursor = None;
            if self.mode == ClientShellMode::Navigate && self.navigate_workspace_id.is_none() {
                self.navigate_workspace_id = self.focused_navigation_target();
            }
        }
    }

    fn sidebar_rows<'a>(
        &self,
        snapshot: &'a ClientShellSnapshot,
    ) -> Vec<(WorkspaceEntry, Option<SpaceChild<'a>>)> {
        sidebar::space_rows_with_inbox(
            snapshot,
            self.navigation_workspace_entries(snapshot),
            &self.config,
            &self.folded_spaces,
            Some(sidebar::PaneInboxView {
                pinned: &self.pinned_panes,
                settled: &self.settled_panes,
                expanded_settled: &self.expanded_settled_spaces,
            }),
        )
    }

    pub(super) fn visible_sidebar_cursor(&self) -> Option<&SidebarCursor> {
        let cursor = self
            .sidebar_cursor_for_render()
            .filter(|cursor| !cursor.paused_by_scroll)?;
        let snapshot = self.snapshot.as_deref()?;
        self.sidebar_rows(snapshot)
            .iter()
            .any(|(entry, child)| {
                cursor.matches_row(
                    &snapshot.workspaces[entry.index].workspace_id,
                    child.as_ref(),
                )
            })
            .then_some(cursor)
    }

    pub(super) fn move_sidebar_cursor(&mut self, delta: isize) {
        if !self.unified_sidebar_visible() {
            return;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let rows = self.sidebar_rows(snapshot);
        if rows.is_empty() {
            return;
        }
        let cursor = self.sidebar_cursor_for_render();
        let needs_seed = delta == 0 || (cursor.is_none() && self.sidebar_cursor.is_some());
        let current = cursor.and_then(|cursor| {
            rows.iter().position(|(entry, child)| {
                cursor.matches_row(
                    &snapshot.workspaces[entry.index].workspace_id,
                    child.as_ref(),
                )
            })
        });
        let index = match current {
            Some(current) => (current as isize + delta).rem_euclid(rows.len() as isize) as usize,
            None if needs_seed => rows
                .iter()
                .position(|(entry, child)| {
                    child.is_none() && snapshot.workspaces[entry.index].focused
                })
                .unwrap_or(0),
            None if self
                .sidebar_cursor
                .as_ref()
                .is_some_and(|cursor| cursor.paused_by_scroll) =>
            {
                self.workspace_scroll.min(rows.len() - 1)
            }
            None => {
                if let Some(heading) = cursor.and_then(|cursor| {
                    rows.iter().position(|(entry, child)| {
                        child.is_none()
                            && snapshot.workspaces[entry.index].workspace_id
                                == cursor.workspace.workspace_id
                    })
                }) {
                    (heading as isize + delta).rem_euclid(rows.len() as isize) as usize
                } else if delta < 0 {
                    rows.len() - 1
                } else {
                    0
                }
            }
        };
        let (entry, child) = &rows[index];
        let workspace_id = &snapshot.workspaces[entry.index].workspace_id;
        let Some(workspace) = self.navigation_target(&self.active_endpoint_id, workspace_id) else {
            return;
        };
        let target = match child {
            None | Some(SpaceChild::SettledToggle { .. }) => {
                ClientEndpointFocusTarget::Workspace(workspace_id.clone())
            }
            Some(SpaceChild::Agent(row, _)) => ClientEndpointFocusTarget::Pane(row.pane_id.clone()),
            Some(SpaceChild::Pane(pane, _)) => ClientEndpointFocusTarget::Pane(pane.pane_id.clone()),
            Some(SpaceChild::Tab(tab)) => ClientEndpointFocusTarget::Tab(tab.tab_id.clone()),
        };
        self.sidebar_cursor = Some(SidebarCursor {
            workspace,
            target,
            paused_by_scroll: false,
        });
        self.reveal_navigation_workspace = true;
    }

    pub(super) fn activate_sidebar_target(
        &mut self,
        endpoint_id: ClientEndpointId,
        target: ClientEndpointFocusTarget,
        outcome: &mut ClientShellInput,
    ) {
        if let ClientEndpointFocusTarget::Workspace(workspace_id) = target {
            if endpoint_id == self.active_endpoint_id {
                let foldable = self.folded_spaces.contains(&workspace_id)
                    || self.snapshot.as_deref().is_some_and(|snapshot| {
                        sidebar::workspace_has_children(snapshot, &workspace_id, &self.config)
                    });
                if foldable {
                    self.toggle_space_fold(workspace_id);
                    outcome.repaint = true;
                } else {
                    if self.mode == ClientShellMode::Navigate && self.sidebar_cursor.is_some() {
                        self.cancel_navigate(outcome);
                    }
                    self.focus_or_activate(
                        endpoint_id,
                        ClientEndpointFocusTarget::Workspace(workspace_id),
                        outcome,
                    );
                }
            }
        } else {
            if self.mode == ClientShellMode::Navigate && self.sidebar_cursor.is_some() {
                self.cancel_navigate(outcome);
            }
            self.focus_or_activate(endpoint_id, target, outcome);
        }
    }
}
