use super::*;
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};

struct TempPrefs(std::path::PathBuf);

impl TempPrefs {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "herdr-space-folds-{name}-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn state(&self) -> ClientShellState {
        let mut config = Config::default();
        config.ui.sidebar.spaces.unified_tree = true;
        ClientShellState::new(
            ClientShellConfig::from_config(&config).with_preferences_path(self.0.clone()),
        )
    }

    fn stored(&self) -> preferences::ClientChromePreferences {
        preferences::load(&self.0).unwrap_or_default()
    }
}

impl Drop for TempPrefs {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn spaces(boot_id: &str, spaces: &[(&str, &str)]) -> Box<ClientShellSnapshot> {
    let mut data = snapshot();
    data.boot_id = boot_id.into();
    let template = data.workspaces[0].clone();
    data.workspaces = spaces
        .iter()
        .enumerate()
        .map(|(index, (id, label))| ClientShellWorkspace {
            workspace_id: (*id).into(),
            number: index + 1,
            label: (*label).into(),
            focused: index == 0,
            ..template.clone()
        })
        .collect();
    let first = spaces[0].0;
    data.focused_workspace_id = Some(first.into());
    for tab in &mut data.tabs {
        tab.workspace_id = first.into();
    }
    for pane in &mut data.panes {
        pane.workspace_id = first.into();
    }
    Box::new(data)
}

fn folded(state: &ClientShellState) -> Vec<String> {
    let mut folded = state.folded_spaces.iter().cloned().collect::<Vec<_>>();
    folded.sort();
    folded
}

fn saved_ids(prefs: &preferences::ClientChromePreferences, endpoint: &str) -> Vec<String> {
    prefs
        .space_folds
        .iter()
        .find(|saved| saved.endpoint == endpoint)
        .map(|saved| saved.workspace_ids.clone())
        .unwrap_or_default()
}

const TWO: &[(&str, &str)] = &[("w1", "api"), ("w2", "web")];

#[test]
fn space_folds_restore_after_client_restart_on_same_boot() {
    let prefs = TempPrefs::new("same-boot");
    let mut state = prefs.state();
    state.set_snapshot(spaces("boot-1", TWO));
    state.toggle_space_fold("w2".into());
    state.persist_chrome_preferences(&mut ClientShellInput::default());
    assert_eq!(saved_ids(&prefs.stored(), "local"), ["w2"]);

    let mut restarted = prefs.state();
    assert!(restarted.folded_spaces.is_empty());
    restarted.set_snapshot(spaces("boot-1", TWO));
    assert_eq!(folded(&restarted), ["w2"]);
    // Within one boot an ID is the workspace even after a rename.
    let mut renamed = prefs.state();
    renamed.set_snapshot(spaces("boot-1", &[("w1", "api"), ("w2", "renamed")]));
    assert_eq!(folded(&renamed), ["w2"]);

    // Ordinary snapshots in the same boot never rewrite preferences.
    std::fs::remove_file(&prefs.0).expect("remove preferences");
    let mut next = spaces("boot-1", TWO);
    next.revision = 2;
    renamed.set_snapshot(next);
    assert_eq!(folded(&renamed), ["w2"]);
    assert!(!prefs.0.exists());
}

#[test]
fn space_folds_are_not_inherited_by_a_new_boot_with_identical_spaces() {
    let prefs = TempPrefs::new("new-boot");
    let mut state = prefs.state();
    let mut first = spaces("boot-1", TWO);
    for workspace in &mut first.workspaces {
        workspace.worktree = Some(ClientShellWorktree {
            key: "/repo".into(),
            label: "repo".into(),
            is_linked_worktree: false,
        });
    }
    state.set_snapshot(first.clone());
    state.toggle_space_fold("w1".into());
    state.toggle_space_fold("w2".into());
    assert_eq!(saved_ids(&prefs.stored(), "local"), ["w1", "w2"]);

    // Same IDs, labels and worktrees, but a new boot may have reused every ID.
    let mut rebooted = prefs.state();
    let mut second = first.clone();
    second.boot_id = "boot-2".into();
    rebooted.set_snapshot(second);
    assert!(rebooted.folded_spaces.is_empty());
    assert!(prefs.stored().space_folds.is_empty());

    // The discarded record cannot come back, even for the original boot ID.
    let mut again = prefs.state();
    again.set_snapshot(first);
    assert!(again.folded_spaces.is_empty());
}

#[test]
fn space_folds_forget_lost_workspaces() {
    let prefs = TempPrefs::new("lost");
    let mut state = prefs.state();
    state.set_snapshot(spaces("boot-1", TWO));
    state.toggle_space_fold("w2".into());
    state.persist_chrome_preferences(&mut ClientShellInput::default());

    let mut next = spaces("boot-1", &[("w1", "api")]);
    next.revision = 2;
    state.set_snapshot(next);
    assert!(state.folded_spaces.is_empty());
    assert!(saved_ids(&prefs.stored(), "local").is_empty());
}

#[test]
fn space_folds_stay_with_their_endpoint() {
    let prefs = TempPrefs::new("endpoints");
    let remote = preferences::ClientSpaceFolds {
        endpoint: "ssh:remote".into(),
        boot_id: "boot-1".into(),
        workspace_ids: vec!["w1".into()],
    };
    preferences::store(
        &prefs.0,
        preferences::ClientChromePreferences {
            space_folds: vec![remote.clone()],
            ..Default::default()
        },
    )
    .expect("store preferences");

    // The local endpoint shares the boot and IDs but not the remote's folds.
    let mut state = prefs.state();
    state.set_snapshot(spaces("boot-1", TWO));
    assert!(state.folded_spaces.is_empty());
    state.toggle_space_fold("w2".into());
    state.persist_chrome_preferences(&mut ClientShellInput::default());
    let stored = prefs.stored();
    assert_eq!(saved_ids(&stored, "local"), ["w2"]);
    assert_eq!(
        stored
            .space_folds
            .iter()
            .find(|saved| saved.endpoint == "ssh:remote"),
        Some(&remote)
    );
}

#[test]
fn space_folds_ignore_preferences_written_before_folds_were_saved() {
    let prefs = TempPrefs::new("legacy");
    std::fs::write(
        &prefs.0,
        r#"{"sidebar_width":30,"collapsed_groups":["/repo"]}"#,
    )
    .expect("write legacy preferences");
    let mut state = prefs.state();
    state.set_snapshot(spaces("boot-1", TWO));
    assert!(state.folded_spaces.is_empty());
    assert_eq!(state.sidebar_width, 30);
    assert!(prefs.stored().space_folds.is_empty());
}

#[test]
fn toggling_space_heading_beside_scrollbar_persists_fold() {
    let prefs = TempPrefs::new("scrollbar");
    let mut state = prefs.state();
    state.config.spaces.show_other_panes = true;
    let names = (1..=30)
        .map(|index| (format!("w{index}"), format!("space-{index}")))
        .collect::<Vec<_>>();
    let refs = names
        .iter()
        .map(|(id, label)| (id.as_str(), label.as_str()))
        .collect::<Vec<_>>();
    state.set_snapshot(spaces("boot-1", &refs));
    state.set_pane_surface(surface());
    state.compose(106, 24).unwrap();
    let scrollbar = state.hits.workspace_scrollbar;
    assert!(scrollbar.width > 0, "fixture must scroll");
    let hit = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.rect.y >= scrollbar.y && hit.rect.y < scrollbar.bottom())
        .map(|hit| (hit.rect, hit.workspace_id.clone()))
        .expect("heading beside scrollbar");
    let (rect, workspace_id) = hit;
    let click = |state: &mut ClientShellState, column| {
        let event = |kind| {
            RawInputEvent::Mouse(MouseEvent {
                kind,
                column,
                row: rect.y,
                modifiers: KeyModifiers::empty(),
            })
        };
        state.handle_raw_events(vec![
            event(MouseEventKind::Down(MouseButton::Left)),
            event(MouseEventKind::Up(MouseButton::Left)),
        ])
    };
    // The scrollbar column scrolls; it never folds the heading under it.
    click(&mut state, scrollbar.x);
    assert!(state.folded_spaces.is_empty());
    click(&mut state, scrollbar.x - 1);
    assert_eq!(folded(&state), std::slice::from_ref(&workspace_id));
    assert_eq!(
        saved_ids(&prefs.stored(), "local"),
        std::slice::from_ref(&workspace_id)
    );
    click(&mut state, scrollbar.x - 1);
    assert!(state.folded_spaces.is_empty());
    assert!(saved_ids(&prefs.stored(), "local").is_empty());
}

#[test]
fn clicking_agentless_space_without_other_panes_focuses_instead_of_folding() {
    let prefs = TempPrefs::new("focus-agentless");
    let mut state = prefs.state();
    state.set_snapshot(spaces("boot-1", TWO));
    state.set_pane_surface(surface());
    state.compose(106, 24).unwrap();
    let second = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.workspace_id == "w2")
        .unwrap()
        .rect;
    let outcome = state.handle_raw_events(vec![
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: second.x + 1,
            row: second.y,
            modifiers: KeyModifiers::empty(),
        }),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: second.x + 1,
            row: second.y,
            modifiers: KeyModifiers::empty(),
        }),
    ]);
    assert!(state.folded_spaces.is_empty());
    assert!(matches!(
        &outcome.actions[..],
        [ClientShellAction::Endpoint { request, .. }]
        if matches!(
            &request.method,
            crate::api::schema::Method::WorkspaceFocus(target) if target.workspace_id == "w2"
        )
    ));
}

#[test]
fn unified_space_heading_renders_git_ahead_behind_commits() {
    let prefs = TempPrefs::new("heading-git-status");
    let mut state = prefs.state();
    let mut snapshot = spaces("boot-1", TWO);
    snapshot.workspaces[0].git_ahead_behind = Some((5, 2));
    state.set_snapshot(snapshot);
    state.set_pane_surface(surface());
    let composed = state.compose(106, 24).unwrap();
    let heading_row = state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.workspace_id == "w1")
        .unwrap()
        .rect;
    let rows = frame_rows(&composed);
    let line = &rows[heading_row.y as usize];
    assert!(line.contains("↑5 ↓2"), "expected commit status in heading: {line:?}");
}
