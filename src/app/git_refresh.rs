use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use tracing::warn;

use super::{App, GIT_REMOTE_STATUS_REFRESH_INTERVAL, GIT_REPO_DISCOVERY_REFRESH_INTERVAL};
use crate::events::AppEvent;
use crate::workspace::{
    GitStatusCacheEntry, GitStatusRefreshDemand, PaneGitStatus, WorkspaceGitStatus,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceGitRefreshItem {
    workspace_id: String,
    resolved_identity_cwd: PathBuf,
    cache_key_hint: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceGitRefreshTarget {
    workspace_id: String,
    resolved_identity_cwd: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceGitRefreshJob {
    cache_key: PathBuf,
    cached: Option<GitStatusCacheEntry>,
    targets: Vec<WorkspaceGitRefreshTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PaneGitRefreshItem {
    terminal_id: crate::terminal::TerminalId,
    cwd: PathBuf,
    cache_key_hint: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PaneGitRefreshOutput {
    results: Vec<PaneGitStatus>,
    cache_updates: Vec<(PathBuf, GitStatusCacheEntry)>,
    /// Checkout probes performed; discovery of a cwd's checkout is separate.
    probes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceGitRefreshOutput {
    results: Vec<WorkspaceGitStatus>,
    cache_updates: Vec<(PathBuf, GitStatusCacheEntry)>,
}

impl App {
    pub(crate) fn refresh_restored_workspace_git_metadata(&mut self) {
        if self.state.workspaces.is_empty() {
            return;
        }
        self.pending_restored_worktree_spaces = self
            .state
            .workspaces
            .iter()
            .filter_map(|workspace| {
                workspace
                    .worktree_space
                    .clone()
                    .map(|space| (workspace.id.clone(), space))
            })
            .collect();
        let now = Instant::now();
        self.start_restored_worktree_validation(now);
        self.request_git_identity_refresh(now);
        // Start once even without an attached TUI or sidebar Git tokens. Reuse
        // the single detached worker so stalled I/O cannot block server shutdown.
        self.start_git_status_refresh_if_due(now);
    }

    pub(crate) fn start_restored_worktree_validation(&mut self, now: Instant) {
        self.restored_worktree_validation_retry_at = None;
        let jobs = Arc::new(self.pending_restored_worktree_spaces.clone());
        let next = Arc::new(AtomicUsize::new(0));
        let worker_count = jobs.len().min(4);
        let mut started = 0;
        // These one-shot checks are independent of the optional Git cache. A
        // stalled checkout keeps its slot; never retry it on each refresh tick.
        for _ in 0..worker_count {
            let jobs = Arc::clone(&jobs);
            let next = Arc::clone(&next);
            let event_tx = self.event_tx.clone();
            let spawned = crate::thread_spawn::spawn_named("herdr-worktree-check", move || {
                while let Some((workspace_id, expected)) =
                    jobs.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let valid =
                        crate::persist::restored_worktree_space_membership(Some(expected.clone()))
                            .is_some();
                    if event_tx
                        .blocking_send(AppEvent::RestoredWorktreeSpaceChecked {
                            workspace_id: workspace_id.clone(),
                            expected: expected.clone(),
                            valid,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            match spawned {
                Ok(_) => started += 1,
                Err(err) => {
                    warn!(err = %err, "failed to spawn restored worktree check thread");
                }
            }
        }
        // Any started worker drains the shared queue. With none, memberships
        // stay unvalidated (worktree actions keep waiting) and we retry later.
        if worker_count > 0 && started == 0 {
            self.restored_worktree_validation_retry_at =
                Some(now + GIT_REMOTE_STATUS_REFRESH_INTERVAL);
        }
    }

    pub(crate) fn start_git_status_refresh_if_due(&mut self, now: Instant) {
        let Some(deadline) = self.git_refresh_deadline() else {
            return;
        };

        if now < deadline {
            return;
        }

        let refresh_repo_discovery = self.git_identity_refresh_requested
            || now.saturating_duration_since(self.last_git_repo_discovery_refresh)
                >= GIT_REPO_DISCOVERY_REFRESH_INTERVAL;
        let refresh_diffstat = self.git_diffstat_demand()
            && now.saturating_duration_since(self.last_git_diffstat_refresh)
                >= std::time::Duration::from_secs(5);
        let workspaces = self.workspace_git_refresh_items(refresh_repo_discovery);
        // An agent's current checkout is an endpoint fact: remote clients may
        // render it even when this server's own sidebar config does not.
        let (pane_items, agents_present) = self.pane_git_refresh_items(refresh_repo_discovery);
        self.pane_git_agents_present = agents_present;

        if workspaces.is_empty() && pane_items.is_empty() {
            self.last_git_remote_status_refresh = now;
            self.git_identity_refresh_requested = false;
            self.git_refresh_spawn_retry_pending = false;
            return;
        }

        let event_tx = self.event_tx.clone();
        let cache = self.git_status_cache.clone();
        let mut workspace_demand = self.git_refresh_demand();
        if self.git_identity_refresh_requested {
            workspace_demand.branch = true;
        }
        let spawned = crate::thread_spawn::spawn_named("herdr-git-refresh", move || {
            let mut output = refresh_workspace_git_statuses_with_cache_and_demand(
                workspaces,
                &cache,
                workspace_demand,
            );
            // Reuse checkouts whose branch was already probed for Spaces in this pass.
            let mut probed = if workspace_demand.branch {
                output
                    .results
                    .iter()
                    .map(|status| (status.status_cache_key.clone(), status.branch.clone()))
                    .collect()
            } else {
                HashMap::new()
            };
            let panes = refresh_pane_git_branches(pane_items, &cache, &mut probed);
            if refresh_diffstat {
                let mut seen_roots = std::collections::HashSet::new();
                let mut diffstats = Vec::new();
                for root in output
                    .results
                    .iter()
                    .filter(|status| status.branch.is_some() || status.space.is_some())
                    .map(|status| &status.status_cache_key)
                    .chain(
                        panes
                            .results
                            .iter()
                            .filter(|status| status.branch.is_some())
                            .map(|status| &status.status_cache_key),
                    )
                {
                    if seen_roots.insert(root.clone()) {
                        if let Some(stat) = crate::workspace::probe_git_diffstat(root) {
                            diffstats.push((root.clone(), stat));
                        }
                    }
                }
                let _ = event_tx.blocking_send(AppEvent::GitDiffStatRefreshed { diffstats });
            }
            output.cache_updates.extend(panes.cache_updates);
            let _ = event_tx.blocking_send(AppEvent::GitStatusRefreshed {
                results: output.results,
                cache_updates: output.cache_updates,
                pane_results: panes.results,
            });
        });
        if let Err(err) = spawned {
            // Keep the pending requests and retry after the normal interval.
            warn!(err = %err, "failed to spawn git refresh thread; retrying later");
            self.last_git_remote_status_refresh = now;
            self.git_refresh_spawn_retry_pending = true;
            return;
        }
        self.git_refresh_spawn_retry_pending = false;
        self.git_refresh_in_flight = true;
        self.git_identity_refresh_requested = false;
        if refresh_repo_discovery {
            self.last_git_repo_discovery_refresh = now;
        }
        if refresh_diffstat {
            self.last_git_diffstat_refresh = now;
        }
    }

    pub(crate) fn request_git_identity_refresh(&mut self, now: Instant) {
        self.git_identity_refresh_requested = true;
        self.mark_git_status_refresh_due(now);
    }

    pub(crate) fn mark_git_status_refresh_due(&mut self, now: Instant) {
        self.git_status_cache
            .retain(|_, entry| entry.fingerprint.is_some());
        if self.git_refresh_in_flight {
            self.git_refresh_due_after_in_flight = true;
            return;
        }
        self.last_git_remote_status_refresh = now
            .checked_sub(GIT_REMOTE_STATUS_REFRESH_INTERVAL)
            .unwrap_or(now);
        self.git_refresh_due_after_in_flight = false;
    }

    pub(crate) fn git_refresh_deadline(&self) -> Option<Instant> {
        (!self.git_refresh_in_flight
            && !self.state.workspaces.is_empty()
            && (self.git_identity_refresh_requested
                || !self.git_refresh_demand().is_empty()
                || self.git_diffstat_demand()
                || self.pane_git_agents_present))
            .then_some(self.last_git_remote_status_refresh + GIT_REMOTE_STATUS_REFRESH_INTERVAL)
    }

    fn git_diffstat_demand(&self) -> bool {
        self.state
            .sidebar_spaces
            .rows
            .iter()
            .flatten()
            .any(|token| matches!(token.parts().0, crate::config::SpaceSidebarToken::GitDiff))
            || std::iter::once(&self.state.sidebar_agents.rows)
                .chain(self.state.sidebar_agents.rows_by_agent.values())
                .flatten()
                .flatten()
                .any(|token| matches!(token.parts().0, crate::config::AgentSidebarToken::GitDiff))
    }

    pub(crate) fn handle_git_diffstat_refreshed(
        &mut self,
        diffstats: Vec<(PathBuf, crate::workspace::GitDiffStat)>,
    ) -> bool {
        let mut changed = false;
        for (key, stat) in diffstats {
            if self.git_diffstats.get(&key) != Some(&stat) {
                self.git_diffstats.insert(key, stat);
                changed = true;
            }
        }
        if changed {
            self.render_dirty.request_generic();
            self.render_notify.notify_one();
        }
        changed
    }

    pub(crate) fn cached_git_diffstat(
        &self,
        cache_key: &std::path::Path,
    ) -> Option<crate::workspace::GitDiffStat> {
        self.git_diffstats
            .get(cache_key)
            .copied()
            .filter(|stat| !stat.is_empty())
    }

    pub(crate) fn cached_pane_git_diffstat(
        &self,
        terminal_id: &str,
        current_cwd: &std::path::Path,
    ) -> Option<crate::workspace::GitDiffStat> {
        let status = self
            .pane_git_statuses
            .get(terminal_id)
            .filter(|status| status.cwd == current_cwd)?;
        self.cached_git_diffstat(&status.status_cache_key)
    }

    fn git_refresh_demand(&self) -> GitStatusRefreshDemand {
        let mut demand = GitStatusRefreshDemand::default();
        for token in self.state.sidebar_spaces.rows.iter().flatten() {
            match token.parts().0 {
                crate::config::SpaceSidebarToken::Branch => demand.branch = true,
                crate::config::SpaceSidebarToken::GitStatus => demand.ahead_behind = true,
                _ => {}
            }
        }
        demand
    }

    /// Re-arms periodic agent checkout refresh when a pane gains an agent.
    /// The next refresh scan clears it again if no agent remains.
    pub(crate) fn note_pane_agent_identity_change(
        &mut self,
        update: &crate::app::actions::PaneStateUpdate,
    ) {
        if update.agent_label.is_some() || update.agent_name_changed {
            self.pane_git_agents_present = true;
        }
    }

    /// Branch for an agent pane, from the latest background probe. Never does
    /// I/O; returns nothing when the probe was for a different directory.
    pub(crate) fn cached_pane_git_branch(
        &self,
        terminal_id: &str,
        current_cwd: &std::path::Path,
    ) -> Option<&str> {
        self.pane_git_statuses
            .get(terminal_id)
            .filter(|status| status.cwd == current_cwd)?
            .branch
            .as_deref()
    }

    pub(crate) fn apply_pane_git_statuses(&mut self, results: Vec<PaneGitStatus>) -> bool {
        let terminals = &self.state.terminals;
        let is_active_agent = |terminal_id: &crate::terminal::TerminalId| {
            terminals
                .get(terminal_id)
                .is_some_and(|terminal| terminal.is_agent_terminal())
        };
        let before = self.pane_git_statuses.len();
        self.pane_git_statuses
            .retain(|terminal_id, _| is_active_agent(terminal_id));
        let mut changed = self.pane_git_statuses.len() != before;
        for status in results {
            if !is_active_agent(&status.terminal_id) {
                continue;
            }
            if self.pane_git_statuses.get(&status.terminal_id) != Some(&status) {
                changed = true;
                self.pane_git_statuses
                    .insert(status.terminal_id.clone(), status);
            }
        }
        changed
    }

    pub(crate) fn prune_git_status_cache(&mut self) {
        let active_keys: std::collections::HashSet<&std::path::Path> = self
            .state
            .workspaces
            .iter()
            .map(|ws| ws.cached_git_status_key.as_path())
            .chain(
                self.pane_git_statuses
                    .values()
                    .map(|status| status.status_cache_key.as_path()),
            )
            .collect();
        self.git_status_cache
            .retain(|key, _| active_keys.contains(key.as_path()));
        self.git_diffstats
            .retain(|key, _| active_keys.contains(key.as_path()));
    }

    /// Agent panes and the directory their foreground process works in,
    /// falling back to the pane cwd, plus whether any agent pane exists (even
    /// one without a known cwd yet). Runs once per refresh, never per render.
    fn pane_git_refresh_items(
        &self,
        refresh_repo_discovery: bool,
    ) -> (Vec<PaneGitRefreshItem>, bool) {
        let mut items = Vec::new();
        let mut agents_present = false;
        for tab in self.state.workspaces.iter().flat_map(|ws| ws.tabs.iter()) {
            for pane_id in tab.layout.pane_ids() {
                let Some(terminal_id) = tab.terminal_id(pane_id) else {
                    continue;
                };
                if !self
                    .state
                    .terminals
                    .get(terminal_id)
                    .is_some_and(|terminal| terminal.is_agent_terminal())
                {
                    continue;
                }
                agents_present = true;
                let Some(cwd) = tab
                    .foreground_cwd_for_pane(pane_id, &self.terminal_runtimes)
                    .or_else(|| {
                        tab.cwd_for_pane(pane_id, &self.state.terminals, &self.terminal_runtimes)
                    })
                else {
                    continue;
                };
                let cache_key_hint = (!refresh_repo_discovery)
                    .then(|| self.pane_git_statuses.get(terminal_id))
                    .flatten()
                    .filter(|status| status.cwd == cwd)
                    .map(|status| status.status_cache_key.clone());
                items.push(PaneGitRefreshItem {
                    terminal_id: terminal_id.clone(),
                    cwd,
                    cache_key_hint,
                });
            }
        }
        (items, agents_present)
    }

    fn workspace_git_refresh_items(
        &self,
        refresh_repo_discovery: bool,
    ) -> Vec<WorkspaceGitRefreshItem> {
        self.state
            .workspaces
            .iter()
            .filter_map(|ws| {
                let cwd =
                    ws.resolved_identity_cwd_from(&self.state.terminals, &self.terminal_runtimes)?;
                let cache_key_hint = (!refresh_repo_discovery && ws.cached_identity_cwd == cwd)
                    .then(|| ws.cached_git_status_key.clone());
                Some(WorkspaceGitRefreshItem {
                    workspace_id: ws.id.clone(),
                    resolved_identity_cwd: cwd,
                    cache_key_hint,
                })
            })
            .collect()
    }
}

fn deduplicate_git_refresh_items(
    items: Vec<WorkspaceGitRefreshItem>,
    cache: &HashMap<PathBuf, GitStatusCacheEntry>,
) -> Vec<WorkspaceGitRefreshJob> {
    let mut indexes = HashMap::<PathBuf, usize>::new();
    let mut jobs = Vec::<WorkspaceGitRefreshJob>::new();

    for item in items {
        let reconcile = item.cache_key_hint.is_none();
        let cache_key = item.cache_key_hint.unwrap_or_else(|| {
            crate::workspace::git_status_cache_key(&item.resolved_identity_cwd)
                .unwrap_or_else(|| item.resolved_identity_cwd.clone())
        });
        let target = WorkspaceGitRefreshTarget {
            workspace_id: item.workspace_id,
            resolved_identity_cwd: item.resolved_identity_cwd,
        };
        if let Some(&index) = indexes.get(&cache_key) {
            jobs[index].cached = jobs[index].cached.take().filter(|_| !reconcile);
            jobs[index].targets.push(target);
            continue;
        }

        let cached = cache.get(&cache_key).filter(|_| !reconcile).cloned();
        indexes.insert(cache_key.clone(), jobs.len());
        jobs.push(WorkspaceGitRefreshJob {
            cache_key,
            cached,
            targets: vec![target],
        });
    }

    jobs
}

/// Resolves each pane's checkout once per distinct cwd and probes each
/// checkout once (branch only, never ahead/behind), reusing results in `probed`.
fn refresh_pane_git_branches(
    items: Vec<PaneGitRefreshItem>,
    cache: &HashMap<PathBuf, GitStatusCacheEntry>,
    probed: &mut HashMap<PathBuf, Option<String>>,
) -> PaneGitRefreshOutput {
    let demand = GitStatusRefreshDemand {
        branch: true,
        ahead_behind: false,
    };
    let mut keys = HashMap::<PathBuf, PathBuf>::new();
    let mut output = PaneGitRefreshOutput {
        results: Vec::with_capacity(items.len()),
        cache_updates: Vec::new(),
        probes: 0,
    };
    for item in items {
        let reconcile = item.cache_key_hint.is_none();
        let cache_key = match item.cache_key_hint {
            Some(key) => key,
            None => keys
                .entry(item.cwd.clone())
                .or_insert_with(|| {
                    crate::workspace::git_status_cache_key(&item.cwd)
                        .unwrap_or_else(|| item.cwd.clone())
                })
                .clone(),
        };
        let branch = match probed.get(&cache_key) {
            Some(branch) => branch.clone(),
            None => {
                output.probes += 1;
                let (snapshot, entry) = crate::workspace::git_status_snapshot_for_cwd_with_demand(
                    &cache_key,
                    cache.get(&cache_key).filter(|_| !reconcile),
                    demand,
                );
                if let Some(entry) = entry {
                    output.cache_updates.push((cache_key.clone(), entry));
                }
                probed.insert(cache_key.clone(), snapshot.branch.clone());
                snapshot.branch
            }
        };
        output.results.push(PaneGitStatus {
            terminal_id: item.terminal_id,
            cwd: item.cwd,
            status_cache_key: cache_key,
            branch,
        });
    }
    output
}

fn refresh_workspace_git_statuses_with_cache_and_demand(
    items: Vec<WorkspaceGitRefreshItem>,
    cache: &HashMap<PathBuf, GitStatusCacheEntry>,
    demand: GitStatusRefreshDemand,
) -> WorkspaceGitRefreshOutput {
    let mut results = Vec::new();
    let mut cache_updates = Vec::new();

    for job in deduplicate_git_refresh_items(items, cache) {
        let (snapshot, cache_entry) = crate::workspace::git_status_snapshot_for_cwd_with_demand(
            &job.cache_key,
            job.cached.as_ref(),
            demand,
        );
        if let Some(cache_entry) = cache_entry {
            cache_updates.push((job.cache_key.clone(), cache_entry));
        }
        results.extend(job.targets.into_iter().map(move |target| {
            snapshot.clone().into_workspace_status(
                target.workspace_id,
                target.resolved_identity_cwd,
                job.cache_key.clone(),
                demand,
            )
        }));
    }

    WorkspaceGitRefreshOutput {
        results,
        cache_updates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    #[test]
    fn git_refresh_deduplicates_workspaces_with_same_cache_key() {
        let repo =
            std::env::temp_dir().join(format!("herdr-git-refresh-dedupe-{}", std::process::id()));
        let nested = repo.join("nested");
        let other = repo.join("other");
        std::fs::create_dir_all(&nested).expect("create nested dir");
        std::fs::create_dir_all(&other).expect("create other dir");
        std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .arg("init")
            .output()
            .expect("run git init");

        let output = refresh_workspace_git_statuses_with_cache_and_demand(
            vec![
                WorkspaceGitRefreshItem {
                    workspace_id: "one".into(),
                    resolved_identity_cwd: nested.clone(),
                    cache_key_hint: None,
                },
                WorkspaceGitRefreshItem {
                    workspace_id: "two".into(),
                    resolved_identity_cwd: other.clone(),
                    cache_key_hint: None,
                },
            ],
            &HashMap::new(),
            GitStatusRefreshDemand::ALL,
        );

        assert_eq!(output.cache_updates.len(), 1);
        assert_eq!(
            output.cache_updates[0].0,
            std::fs::canonicalize(&repo).expect("canonical repo path")
        );
        assert_eq!(output.results.len(), 2);
        assert_eq!(output.results[0].workspace_id, "one");
        assert_eq!(output.results[0].resolved_identity_cwd, nested);
        assert_eq!(output.results[1].workspace_id, "two");
        assert_eq!(output.results[1].resolved_identity_cwd, other);

        let _ = std::fs::remove_dir_all(repo);
    }

    #[test]
    fn shared_root_repo_refresh_keeps_workspace_specific_fallback_labels() {
        let cache_key = PathBuf::from("/");
        let cached = GitStatusCacheEntry {
            fingerprint: None,
            retry_after: Some(Instant::now() + std::time::Duration::from_secs(30)),
            snapshot: crate::workspace::WorkspaceGitStatusSnapshot {
                auto_label: "/".into(),
                branch: Some("main".into()),
                ahead_behind: None,
                space: Some(crate::workspace::GitSpaceMetadata {
                    key: "/.git".into(),
                    checkout_key: "/".into(),
                    repo_name: "repo".into(),
                    repo_root: cache_key.clone(),
                    is_linked_worktree: false,
                }),
            },
        };
        let items = ["alpha", "beta"]
            .into_iter()
            .map(|name| WorkspaceGitRefreshItem {
                workspace_id: name.into(),
                resolved_identity_cwd: cache_key.join(name),
                cache_key_hint: Some(cache_key.clone()),
            })
            .collect();

        let output = refresh_workspace_git_statuses_with_cache_and_demand(
            items,
            &HashMap::from([(cache_key, cached)]),
            GitStatusRefreshDemand::ALL,
        );

        assert_eq!(output.cache_updates.len(), 1);
        assert_eq!(output.results.len(), 2);
        assert_eq!(output.results[0].auto_label, "alpha");
        assert_eq!(output.results[1].auto_label, "beta");
        assert_eq!(output.results[0].branch.as_deref(), Some("main"));
        assert_eq!(output.results[1].branch.as_deref(), Some("main"));
    }

    #[test]
    fn git_refresh_item_collection_does_not_discover_uncached_cwd() {
        let mut app = test_app(&crate::config::Config::default());
        let cwd = std::env::temp_dir().join(format!("herdr-uncached-cwd-{}", std::process::id()));
        let mut ws = Workspace::test_new("test");
        ws.identity_cwd = cwd.clone();
        ws.tabs.clear();
        app.state.workspaces.push(ws);

        let items = app.workspace_git_refresh_items(false);

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].resolved_identity_cwd, cwd);
        assert_eq!(items[0].cache_key_hint, None);
    }

    #[test]
    fn git_refresh_item_collection_reuses_matching_cached_key() {
        let mut app = test_app(&crate::config::Config::default());
        let cwd = PathBuf::from("/repo/deep/nested");
        let cache_key = PathBuf::from("/repo");
        let mut ws = Workspace::test_new("test");
        ws.identity_cwd = cwd.clone();
        ws.cached_identity_cwd = cwd;
        ws.cached_git_status_key = cache_key.clone();
        ws.tabs.clear();
        app.state.workspaces.push(ws);

        let items = app.workspace_git_refresh_items(false);

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].cache_key_hint, Some(cache_key));
    }

    #[test]
    fn periodic_repo_discovery_ignores_cached_key_hints() {
        let mut app = test_app(&crate::config::Config::default());
        let cwd = PathBuf::from("/repo/deep/nested");
        let mut ws = Workspace::test_new("test");
        ws.identity_cwd = cwd.clone();
        ws.cached_identity_cwd = cwd;
        ws.cached_git_status_key = PathBuf::from("/repo");
        ws.tabs.clear();
        app.state.workspaces.push(ws);

        let items = app.workspace_git_refresh_items(true);

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].cache_key_hint, None);
        let cache_key = items[0].resolved_identity_cwd.clone();
        let cached = GitStatusCacheEntry {
            fingerprint: None,
            retry_after: None,
            snapshot: crate::workspace::WorkspaceGitStatusSnapshot {
                auto_label: "stale".into(),
                branch: None,
                ahead_behind: None,
                space: None,
            },
        };
        let jobs = deduplicate_git_refresh_items(items, &HashMap::from([(cache_key, cached)]));
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].cached, None);
    }

    #[test]
    fn failed_git_refresh_spawn_retries_after_interval() {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = test_app(&config);
        app.state.workspaces.push(Workspace::test_new("test"));
        let now = Instant::now();
        app.request_git_identity_refresh(now);

        crate::thread_spawn::test_hook::fail_next_spawns(1);
        app.start_git_status_refresh_if_due(now);

        assert!(!app.git_refresh_in_flight);
        assert!(app.git_identity_refresh_requested);
        assert_eq!(
            app.git_refresh_deadline(),
            Some(now + GIT_REMOTE_STATUS_REFRESH_INTERVAL)
        );

        let retry_at = now + GIT_REMOTE_STATUS_REFRESH_INTERVAL;
        app.start_git_status_refresh_if_due(retry_at);
        assert!(app.git_refresh_in_flight);
        assert!(!app.git_identity_refresh_requested);
    }

    #[test]
    fn failed_restored_worktree_check_spawns_keep_spaces_pending_and_retry() {
        let mut app = test_app(&crate::config::Config::default());
        let mut workspace = Workspace::test_new("restored");
        let membership = crate::workspace::WorktreeSpaceMembership {
            key: "repo".into(),
            label: "repo".into(),
            repo_root: "/nonexistent/repo".into(),
            checkout_path: "/nonexistent/repo".into(),
            is_linked_worktree: false,
        };
        workspace.worktree_space = Some(membership.clone());
        app.pending_restored_worktree_spaces
            .push((workspace.id.clone(), membership.clone()));
        app.state.workspaces.push(workspace);

        let now = Instant::now();
        crate::thread_spawn::test_hook::fail_next_spawns(1);
        app.start_restored_worktree_validation(now);

        assert_eq!(app.pending_restored_worktree_spaces.len(), 1);
        let retry_at = now + GIT_REMOTE_STATUS_REFRESH_INTERVAL;
        assert_eq!(app.restored_worktree_validation_retry_at, Some(retry_at));
        assert!(app
            .next_headless_loop_deadline_with_git_refresh(now, false, false)
            .is_some_and(|deadline| deadline <= retry_at));

        app.start_restored_worktree_validation(retry_at);
        assert_eq!(app.restored_worktree_validation_retry_at, None);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let event = loop {
            match app.event_rx.try_recv() {
                Ok(event @ AppEvent::RestoredWorktreeSpaceChecked { .. }) => break event,
                Ok(_) => {}
                Err(_) => {
                    assert!(Instant::now() < deadline, "validation retry never reported");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };
        app.handle_internal_event(event);
        assert!(app.pending_restored_worktree_spaces.is_empty());
        assert_eq!(app.state.workspaces[0].worktree_space, Some(membership));
    }

    #[test]
    fn cwd_identity_refresh_runs_once_without_sidebar_git_tokens() {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = test_app(&config);
        app.state.workspaces.push(Workspace::test_new("test"));
        let now = Instant::now();

        app.request_git_identity_refresh(now);

        assert!(app.git_refresh_deadline().is_some());
        app.start_git_status_refresh_if_due(now);
        assert!(app.git_refresh_in_flight);
        assert!(!app.git_identity_refresh_requested);
    }

    #[tokio::test]
    async fn restored_workspace_metadata_refresh_runs_once_without_sidebar_git_tokens() {
        let repo =
            std::env::temp_dir().join(format!("herdr-restored-git-refresh-{}", std::process::id()));
        let nested = repo.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = test_app(&config);
        let mut workspace = Workspace::test_new("restored");
        workspace.identity_cwd = nested.clone();
        workspace.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "replaced-repo".into(),
            label: "old".into(),
            repo_root: repo.clone(),
            checkout_path: repo.clone(),
            is_linked_worktree: false,
        });
        app.state.workspaces.push(workspace);
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        for terminal in app.state.terminals.values_mut() {
            terminal.cwd = nested.clone();
        }
        app.state.assert_invariants_for_test();

        app.refresh_restored_workspace_git_metadata();
        assert!(app.git_refresh_in_flight);
        assert_eq!(app.pending_restored_worktree_spaces.len(), 1);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while app.git_refresh_in_flight || !app.pending_restored_worktree_spaces.is_empty() {
                let event = app.event_rx.recv().await.expect("Git worker completion");
                app.handle_internal_event(event);
            }
        })
        .await
        .expect("restored Git metadata refresh completes");

        let workspace = &app.state.workspaces[0];
        assert_eq!(workspace.cached_git_branch.as_deref(), Some("main"));
        assert_eq!(
            workspace.cached_auto_label,
            repo.file_name().unwrap().to_string_lossy()
        );
        assert!(workspace.cached_git_space.is_some());
        assert!(workspace.worktree_space.is_none());
        assert!(app.pending_restored_worktree_spaces.is_empty());
        assert!(app.state.session_dirty);
        assert_eq!(app.git_refresh_deadline(), None);
        app.start_git_status_refresh_if_due(Instant::now());
        assert!(!app.git_refresh_in_flight);
        app.state.assert_invariants_for_test();
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn due_git_refresh_does_not_start_without_sidebar_consumer() {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = test_app(&config);
        app.state.workspaces.push(Workspace::test_new("test"));
        let now = Instant::now();
        app.last_git_remote_status_refresh = now - GIT_REMOTE_STATUS_REFRESH_INTERVAL;

        app.start_git_status_refresh_if_due(now);

        assert!(!app.git_refresh_in_flight);
        assert!(app.event_rx.try_recv().is_err());
    }

    #[test]
    fn restored_worktree_validation_notifies_only_matching_rejections() {
        let mut app = test_app(&crate::config::Config::default());
        app.state = crate::app::AppState::test_with_adversarial_identity_state();
        let workspace_id = app.state.workspaces[0].id.clone();
        let expected = crate::workspace::WorktreeSpaceMembership {
            key: "saved".into(),
            label: "saved".into(),
            repo_root: "/repo".into(),
            checkout_path: "/checkout".into(),
            is_linked_worktree: true,
        };
        app.state.workspaces[0].worktree_space = Some(expected.clone());
        app.pending_restored_worktree_spaces
            .push((workspace_id.clone(), expected.clone()));
        app.handle_internal_event(AppEvent::RestoredWorktreeSpaceChecked {
            workspace_id: workspace_id.clone(),
            expected: expected.clone(),
            valid: true,
        });
        assert!(app.pending_restored_worktree_spaces.is_empty());
        assert!(app.event_hub.events_after(0).is_empty());
        assert_eq!(
            app.state.workspaces[0].worktree_space,
            Some(expected.clone())
        );

        let stale = crate::workspace::WorktreeSpaceMembership {
            key: "stale".into(),
            ..expected.clone()
        };
        app.handle_internal_event(AppEvent::RestoredWorktreeSpaceChecked {
            workspace_id: workspace_id.clone(),
            expected: stale,
            valid: false,
        });
        assert!(app.event_hub.events_after(0).is_empty());
        app.handle_internal_event(AppEvent::RestoredWorktreeSpaceChecked {
            workspace_id,
            expected,
            valid: false,
        });
        let events = app.event_hub.events_after(0);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].1.event,
            crate::api::schema::EventKind::WorkspaceUpdated
        );
        assert!(app.state.workspaces[0].worktree_space.is_none());
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn git_refresh_demand_matches_sidebar_rows() {
        let cases = [
            (
                crate::config::SpaceSidebarToken::Workspace,
                GitStatusRefreshDemand::default(),
            ),
            (
                crate::config::SpaceSidebarToken::Branch,
                GitStatusRefreshDemand {
                    branch: true,
                    ahead_behind: false,
                },
            ),
            (
                crate::config::SpaceSidebarToken::GitStatus,
                GitStatusRefreshDemand {
                    branch: false,
                    ahead_behind: true,
                },
            ),
        ];

        for (token, expected) in cases {
            let mut config = crate::config::Config::default();
            config.ui.sidebar.spaces.rows = vec![vec![token.clone()]];
            let mut app = test_app(&config);
            app.state.workspaces.push(Workspace::test_new("test"));

            assert_eq!(app.git_refresh_demand(), expected, "token: {token:?}");
            assert_eq!(
                app.git_refresh_deadline().is_some(),
                !expected.is_empty(),
                "token: {token:?}"
            );
        }
    }

    #[test]
    fn unnamed_linked_worktree_does_not_force_periodic_branch_refresh() {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = test_app(&config);
        let mut child = Workspace::test_new("test");
        child.custom_name = None;
        child.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo".into(),
            label: "repo".into(),
            repo_root: "/repo".into(),
            checkout_path: "/repo-worktree".into(),
            is_linked_worktree: true,
        });
        app.state.workspaces.push(child);

        assert_eq!(app.git_refresh_deadline(), None);
    }

    #[test]
    fn custom_named_linked_worktree_does_not_require_branch_refresh() {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        let mut app = test_app(&config);
        let mut child = Workspace::test_new("custom");
        child.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo".into(),
            label: "repo".into(),
            repo_root: "/repo".into(),
            checkout_path: "/repo-worktree".into(),
            is_linked_worktree: true,
        });
        app.state.workspaces.push(child);

        assert_eq!(app.git_refresh_deadline(), None);
    }

    #[test]
    fn headless_deadline_can_suppress_git_refresh_timer() {
        let mut app = test_app(&crate::config::Config::default());
        app.state.workspaces.push(Workspace::test_new("test"));
        let now = Instant::now();
        app.last_git_remote_status_refresh = now - GIT_REMOTE_STATUS_REFRESH_INTERVAL;

        assert_eq!(
            app.next_headless_loop_deadline_with_git_refresh(now, false, false),
            None
        );
        assert_eq!(
            app.next_headless_loop_deadline_with_git_refresh(now, false, true),
            Some(now)
        );
    }

    #[test]
    fn explicit_git_refresh_invalidates_cached_non_git_results() {
        let mut app = test_app(&crate::config::Config::default());
        let cwd = std::env::temp_dir().join(format!("herdr-git-miss-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).unwrap();
        let (_, entry) = crate::workspace::git_status_snapshot_for_cwd_with_demand(
            &cwd,
            None,
            GitStatusRefreshDemand::ALL,
        );
        app.git_status_cache
            .insert(cwd.clone(), entry.expect("non-Git cache entry"));

        app.mark_git_status_refresh_due(Instant::now());

        assert!(app.git_status_cache.is_empty());
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[test]
    fn git_refresh_due_request_survives_in_flight_refresh() {
        let mut app = test_app(&crate::config::Config::default());
        let now = Instant::now();
        app.git_refresh_in_flight = true;

        app.mark_git_status_refresh_due(now);
        assert!(app.git_refresh_due_after_in_flight);

        app.handle_internal_event(AppEvent::GitStatusRefreshed {
            results: Vec::new(),
            cache_updates: Vec::new(),
            pane_results: Vec::new(),
        });

        assert!(!app.git_refresh_in_flight);
        assert!(!app.git_refresh_due_after_in_flight);
        assert_eq!(app.git_refresh_deadline(), None);

        app.state.workspaces.push(Workspace::test_new("test"));
        let deadline = app
            .git_refresh_deadline()
            .expect("refresh should be due once a workspace exists");
        assert!(deadline <= Instant::now());
    }

    fn run_git(cwd: &std::path::Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Returns (base, main checkout, linked `feature` checkout, non-repo dir).
    fn two_branch_worktrees(name: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "herdr-pane-branch-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = base.join("repo");
        let feature = base.join("feature");
        let plain = base.join("plain");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        run_git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        run_git(&repo, &["config", "user.email", "herdr@example.invalid"]);
        run_git(&repo, &["config", "user.name", "Herdr Test"]);
        run_git(
            &repo,
            &["commit", "--quiet", "--allow-empty", "-m", "initial"],
        );
        run_git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "feature",
                feature.to_str().unwrap(),
                "HEAD",
            ],
        );
        (base, repo, feature, plain)
    }

    async fn run_git_refresh(app: &mut super::super::App) {
        app.request_git_identity_refresh(Instant::now());
        app.start_git_status_refresh_if_due(Instant::now());
        assert!(app.git_refresh_in_flight, "refresh should start");
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while app.git_refresh_in_flight {
                let event = app.event_rx.recv().await.expect("Git worker completion");
                app.handle_internal_event(event);
            }
        })
        .await
        .expect("Git refresh completes");
    }

    fn branch_token_config() -> crate::config::Config {
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        config.ui.sidebar.agents.rows = vec![vec![
            crate::config::AgentSidebarToken::StateIcon,
            crate::config::AgentSidebarToken::Branch,
        ]];
        config
    }

    fn pane_terminal(
        app: &super::super::App,
        pane_id: crate::layout::PaneId,
    ) -> crate::terminal::TerminalId {
        app.state.workspaces[0]
            .pane_state(pane_id)
            .expect("pane")
            .attached_terminal_id
            .clone()
    }

    fn set_pane_cwd(
        app: &mut super::super::App,
        pane_id: crate::layout::PaneId,
        cwd: &std::path::Path,
    ) {
        let terminal_id = pane_terminal(app, pane_id);
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = cwd.to_path_buf();
    }

    fn shown_branch(app: &super::super::App, pane_id: crate::layout::PaneId) -> Option<String> {
        let terminal_id = pane_terminal(app, pane_id);
        let cwd = app.state.terminals[&terminal_id].cwd.clone();
        app.cached_pane_git_branch(terminal_id.as_str(), &cwd)
            .map(str::to_owned)
    }

    #[tokio::test]
    async fn pane_branch_tracks_foreground_checkout() {
        let (base, repo, feature, plain) = two_branch_worktrees("tracks");
        let mut app = test_app(&branch_token_config());
        let mut workspace = Workspace::test_new("space");
        let first = workspace.tabs[0].root_pane;
        let second = workspace.test_split(ratatui::layout::Direction::Horizontal);
        app.state.workspaces.push(workspace);
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        for terminal in app.state.terminals.values_mut() {
            terminal.agent_name = Some(format!("agent-{}", terminal.id));
        }
        set_pane_cwd(&mut app, first, &repo);
        set_pane_cwd(&mut app, second, &feature.join("."));

        run_git_refresh(&mut app).await;
        assert!(
            app.git_refresh_deadline().is_some(),
            "agent panes keep periodic refresh armed"
        );
        assert_eq!(shown_branch(&app, first).as_deref(), Some("main"));
        assert_eq!(shown_branch(&app, second).as_deref(), Some("feature"));

        // A checkout switch in the same directory refreshes the label.
        run_git(&feature, &["switch", "--quiet", "-c", "topic"]);
        run_git_refresh(&mut app).await;
        assert_eq!(shown_branch(&app, second).as_deref(), Some("topic"));
        assert_eq!(shown_branch(&app, first).as_deref(), Some("main"));

        // Moving the pane never shows the old checkout's branch, even before
        // a refresh, and a late result probed for the old directory is ignored.
        set_pane_cwd(&mut app, second, &repo);
        assert_eq!(shown_branch(&app, second), None);
        let second_terminal = pane_terminal(&app, second);
        app.git_refresh_in_flight = true;
        app.handle_internal_event(AppEvent::GitStatusRefreshed {
            results: Vec::new(),
            cache_updates: Vec::new(),
            pane_results: vec![crate::workspace::PaneGitStatus {
                terminal_id: second_terminal.clone(),
                cwd: feature.join("."),
                status_cache_key: feature.clone(),
                branch: Some("topic".into()),
            }],
        });
        assert_eq!(shown_branch(&app, second), None);
        run_git_refresh(&mut app).await;
        assert_eq!(shown_branch(&app, second).as_deref(), Some("main"));

        // A non-repository directory omits the branch.
        set_pane_cwd(&mut app, second, &plain);
        run_git_refresh(&mut app).await;
        assert_eq!(shown_branch(&app, second), None);
        assert_eq!(shown_branch(&app, first).as_deref(), Some("main"));

        // Closing a pane drops its cached result.
        app.state.terminals.remove(&second_terminal);
        run_git_refresh(&mut app).await;
        assert!(!app.pane_git_statuses.contains_key(&second_terminal));

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn pane_branch_probes_once_per_shared_checkout() {
        let (base, repo, feature, _) = two_branch_worktrees("dedupe");
        let nested = repo.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let mut items = (0..20)
            .map(|index| PaneGitRefreshItem {
                terminal_id: crate::terminal::TerminalId::alloc(),
                cwd: if index % 2 == 0 {
                    repo.clone()
                } else {
                    nested.clone()
                },
                cache_key_hint: None,
            })
            .collect::<Vec<_>>();
        items.push(PaneGitRefreshItem {
            terminal_id: crate::terminal::TerminalId::alloc(),
            cwd: feature.clone(),
            cache_key_hint: None,
        });

        let mut probed = HashMap::new();
        let output = refresh_pane_git_branches(items, &HashMap::new(), &mut probed);

        assert_eq!(output.probes, 2, "one probe per checkout");
        assert_eq!(output.results.len(), 21);
        assert!(output.results[..20]
            .iter()
            .all(|result| result.branch.as_deref() == Some("main")));
        assert_eq!(output.results[20].branch.as_deref(), Some("feature"));

        // Checkouts already probed for Spaces in the same pass are reused.
        let reused = refresh_pane_git_branches(
            vec![PaneGitRefreshItem {
                terminal_id: crate::terminal::TerminalId::alloc(),
                cwd: nested,
                cache_key_hint: None,
            }],
            &HashMap::new(),
            &mut probed,
        );
        assert_eq!(reused.probes, 0);
        assert_eq!(reused.results[0].branch.as_deref(), Some("main"));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[tokio::test]
    async fn pane_branch_refresh_idles_without_agents_and_rearms_on_detection() {
        // Server UI shows no branch anywhere; agent checkouts are still an
        // endpoint fact, so demand follows agent presence, not this config.
        let mut config = crate::config::Config::default();
        config.ui.sidebar.spaces.rows = vec![vec![crate::config::SpaceSidebarToken::Workspace]];
        config.ui.sidebar.agents.rows = vec![vec![crate::config::AgentSidebarToken::Agent]];
        let mut app = test_app(&config);
        app.state.workspaces.push(Workspace::test_new("test"));
        app.state.active = Some(0);
        app.state.ensure_test_terminals();

        assert_eq!(app.git_refresh_deadline(), None, "no agents: idle");

        // A detected agent re-arms the existing periodic refresh.
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        app.handle_internal_event(AppEvent::HookStateReported {
            pane_id,
            source: "custom:test".into(),
            agent_label: "pi".into(),
            state: crate::detect::AgentState::Idle,
            message: None,
            seq: Some(1),
            session_ref: None,
        });
        assert!(app.git_refresh_deadline().is_some());
        run_git_refresh(&mut app).await;
        assert!(app.pane_git_agents_present, "scan still sees the agent");

        // Once the agent is gone, one scan returns the endpoint to idle and drops cached branch.
        for terminal in app.state.terminals.values_mut() {
            terminal.clear_agent_runtime_identity_after_respawn();
        }
        run_git_refresh(&mut app).await;
        assert!(!app.pane_git_agents_present);
        assert!(app.pane_git_statuses.is_empty());
        assert_eq!(app.git_refresh_deadline(), None);
    }

    fn test_app(config: &crate::config::Config) -> super::super::App {
        super::super::App::new(
            config,
            crate::app::AppPolicy::TEST,
            None,
            tokio::sync::mpsc::unbounded_channel().1,
            crate::api::EventHub::default(),
        )
    }

    #[test]
    fn probe_git_diffstat_reports_clean_untracked_and_line_counts() {
        let (base, repo, _, _) = two_branch_worktrees("diffstat");
        // Clean repo -> empty diffstat.
        let clean = crate::workspace::probe_git_diffstat(&repo).unwrap();
        assert!(clean.is_empty());

        // Untracked file -> dirty with untracked = 1, 0 insertions/deletions.
        std::fs::write(repo.join("notes.txt"), "hello\n").unwrap();
        let untracked = crate::workspace::probe_git_diffstat(&repo).unwrap();
        assert!(untracked.dirty);
        assert_eq!(untracked.untracked, 1);
        assert_eq!(untracked.insertions, 0);
        assert_eq!(untracked.deletions, 0);

        // Tracked modification -> insertions & deletions counted.
        std::fs::write(repo.join("tracked.txt"), "line1\nline2\n").unwrap();
        run_git(&repo, &["add", "tracked.txt"]);
        run_git(&repo, &["commit", "--quiet", "-m", "add tracked"]);
        std::fs::write(repo.join("tracked.txt"), "line1\nchanged\nextra\n").unwrap();
        let modified = crate::workspace::probe_git_diffstat(&repo).unwrap();
        assert!(modified.dirty);
        assert_eq!(modified.insertions, 2);
        assert_eq!(modified.deletions, 1);

        std::fs::remove_dir_all(base).unwrap();
    }
}
