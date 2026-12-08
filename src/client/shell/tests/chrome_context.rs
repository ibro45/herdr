use super::*;

#[test]
fn tab_overflow_controls_scroll_the_client_owned_tab_bar() {
    let mut snapshot = snapshot();
    snapshot.tabs.extend((2..=8).map(|number| ClientShellTab {
        tab_id: format!("tab_{number}"),
        workspace_id: "ws_1".into(),
        number,
        label: number.to_string(),
        custom_label: false,
        zoomed: false,
        focused: false,
        agent_status: AgentStatus::Idle,
    }));
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface());
    state.compose(80, 20).expect("overflow tab bar");

    assert!(state.hits.tab_scroll_right.width > 0);
    let scroll_right = state.hits.tab_scroll_right;
    let outcome =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: scroll_right.x + 1,
            row: scroll_right.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(outcome.repaint);
    assert_eq!(state.tab_scroll, 1);

    let mut update = state.snapshot.as_deref().expect("snapshot").clone();
    update.focused_tab_id = Some("tab_8".into());
    for tab in &mut update.tabs {
        tab.focused = tab.tab_id == "tab_8";
    }
    state.set_snapshot(Box::new(update));
    state.compose(80, 20).expect("focused overflow tab");
    assert!(state.hits.tabs.iter().any(|(_, tab_id)| tab_id == "tab_8"));

    state.compose(300, 20).expect("tabs without overflow");
    assert_eq!(state.tab_scroll, 0);
    assert_eq!(state.hits.tabs.len(), 8);
    state.compose(80, 20).expect("focused tab after narrowing");
    assert!(state.hits.tabs.iter().any(|(_, tab_id)| tab_id == "tab_8"));
}

#[test]
fn focused_last_overflow_tab_shows_its_full_label() {
    let mut projected = snapshot();
    let labels = [
        "1",
        "Laiza Portfolio Site",
        "linkedin posts",
        "update cv",
        "nvim",
        "brother",
        "day organiser",
        "nvim test",
    ];
    projected.tabs = labels
        .iter()
        .enumerate()
        .map(|(index, label)| ClientShellTab {
            tab_id: format!("tab_{}", index + 1),
            workspace_id: "ws_1".into(),
            number: index + 1,
            label: (*label).into(),
            custom_label: index > 0,
            zoomed: false,
            focused: index == 7,
            agent_status: AgentStatus::Idle,
        })
        .collect();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    for number in [8, 7, 8] {
        let tab_id = format!("tab_{number}");
        projected.focused_tab_id = Some(tab_id.clone());
        projected.workspaces[0].active_tab_id = tab_id.clone();
        projected.panes[0].tab_id = tab_id.clone();
        for tab in &mut projected.tabs {
            tab.focused = tab.tab_id == tab_id;
        }
        state.set_snapshot(Box::new(projected.clone()));
        state.set_pane_surface(surface());
        let frame = state
            .compose(133, 20)
            .expect("reporter's overflowing strip");
        assert_eq!(
            state.hits.new_tab.right() - state.hits.tab_scroll_left.x,
            107
        );
        let rect = state
            .hits
            .tabs
            .iter()
            .find(|(_, id)| id == &tab_id)
            .expect("focused tab")
            .0;
        let text = (rect.x..rect.right())
            .map(|x| {
                frame.cells[(rect.y * frame.width + x) as usize]
                    .symbol
                    .as_str()
            })
            .collect::<String>();
        assert!(
            text.contains(labels[number - 1]),
            "focused tab rendered as {text:?}, rect={rect:?}"
        );
    }

    // Manual scrolling must be able to reveal the rest of a partially drawn last tab.
    let end_scroll = state.tab_scroll;
    let left = state.hits.tab_scroll_left;
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: left.x + 1,
        row: left.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let frame = state.compose(133, 20).expect("manual scroll left");
    assert_eq!(state.tab_scroll, end_scroll - 1);
    let right = state.hits.tab_scroll_right;
    assert_eq!(
        frame.cells[(right.y * frame.width + right.x + 1) as usize].fg,
        crate::protocol::color_to_u32(state.config.palette.overlay1),
        "right arrow stays enabled while the final tab is clipped"
    );
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: right.x + 1,
        row: right.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let frame = state.compose(133, 20).expect("manual scroll right");
    assert_eq!(state.tab_scroll, end_scroll);
    assert!(frame_rows(&frame)[0].contains("nvim test"));
    assert_eq!(
        frame.cells[(right.y * frame.width + right.x + 1) as usize].fg,
        crate::protocol::color_to_u32(state.config.palette.overlay0),
        "right arrow dims at the useful scroll limit"
    );
}

#[test]
fn focused_workspace_change_reveals_new_workspace_in_full_sidebar() {
    let mut initial = snapshot();
    let template = initial.workspaces[0].clone();
    initial.workspaces = (1..=12)
        .map(|number| ClientShellWorkspace {
            workspace_id: format!("ws_{number}"),
            number,
            label: format!("space-{number}"),
            branch: None,
            focused: number == 1,
            ..template.clone()
        })
        .collect();

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(initial));
    state.set_pane_surface(surface());
    state.compose(106, 20).expect("full sidebar");
    assert!(state.hits.workspace_max_scroll > 0);
    assert!(state
        .hits
        .workspaces
        .iter()
        .all(|hit| hit.workspace_id != "ws_12"));

    let mut update = state.snapshot.as_deref().expect("snapshot").clone();
    update.revision = 2;
    update.focused_workspace_id = Some("ws_12".into());
    for workspace in &mut update.workspaces {
        workspace.focused = workspace.workspace_id == "ws_12";
    }
    let mut updated_surface = surface();
    updated_surface.projection_revision = 2;
    state.set_snapshot(Box::new(update));
    state.set_pane_surface(updated_surface);
    state.compose(106, 2).expect("zero-height workspace body");
    assert!(state.reveal_focused_workspace);
    state.compose(106, 20).expect("updated full sidebar");

    assert!(state
        .hits
        .workspaces
        .iter()
        .any(|hit| hit.workspace_id == "ws_12"));
}

#[test]
fn client_owned_sidebar_dividers_resize_live() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("expanded sidebar");
    assert!(state.hits.machines.is_empty());
    let workspace_body = state.hits.workspace_body;
    let needless_scroll =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: workspace_body.x,
            row: workspace_body.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert_eq!(state.hits.workspace_max_scroll, 0);
    assert_eq!(state.workspace_scroll, 0);
    assert!(!needless_scroll.repaint);
    let width_divider = state.hits.sidebar_divider;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: width_divider.x,
        row: width_divider.y + 2,
        modifiers: KeyModifiers::empty(),
    })]);
    let resize =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 31,
            row: width_divider.y + 2,
            modifiers: KeyModifiers::empty(),
        })]);
    assert_eq!(state.sidebar_width, 32);
    assert!(state.sidebar_width_manual);
    assert!(resize.repaint);
    assert!(resize.resize);
    let waiting_frame = state.compose(106, 30).expect("waiting for resized surface");
    let waiting_text: String = waiting_frame
        .cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect();
    assert!(
        waiting_text.contains(" spaces"),
        "local sidebar must keep spaces while resizing: {waiting_text}"
    );
    assert!(!waiting_text.contains(" machines"));
    assert!(!waiting_text.contains("Select a connected machine"));
    assert!(!waiting_text.contains("LIVE"));
    assert!(waiting_frame.cursor.is_none());
    assert!(state.pane_surface.is_none());
    assert!(state.hits.panes.is_empty());
    assert!(state.hits.pane_splits.is_empty());
    assert!(state.hits.machines.is_empty());
    assert_eq!(state.hits.sidebar_divider.x, 31);
    assert_eq!(state.hits.workspaces[0].workspace_id, "ws_1");

    let next_resize =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 32,
            row: width_divider.y + 2,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(next_resize.resize);
    state.compose(106, 30).expect("continued resize");
    assert_eq!(state.hits.sidebar_divider.x, 32);
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: 32,
        row: width_divider.y + 2,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(state.chrome_drag.is_none());

    state.set_pane_surface(surface());
    let recovered_frame = state.compose(106, 30).expect("resized sidebar");
    let recovered_text: String = recovered_frame
        .cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect();
    assert!(recovered_text.contains(" spaces"));
    assert!(recovered_text.contains("LIVE"));
    assert!(!state.hits.panes.is_empty());
    let section_divider = state.hits.sidebar_section_divider;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: section_divider.x + 2,
        row: section_divider.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let split = state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: section_divider.x + 2,
        row: 20,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(state.sidebar_section_split > 0.6);
    assert!(split.repaint);
    assert!(!split.resize);
}

#[test]
fn context_menus_capture_stable_targets_and_route_actions() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 20).expect("composed frame");

    let workspace = state.hits.workspaces[0].rect;
    let open_workspace_menu =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: workspace.x + 2,
            row: workspace.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(open_workspace_menu.actions.is_empty());
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Workspace { ref workspace_id, .. },
            ..
        })) if workspace_id == "ws_1"
    ));
    let workspace_items = match state.overlay.as_ref() {
        Some(ClientShellOverlay::ContextMenu(menu)) => menu.items(),
        _ => panic!("workspace context menu"),
    };
    assert!(workspace_items
        .iter()
        .any(|item| item.action == ClientContextMenuAction::NewWorktree));
    state.compose(106, 20).expect("workspace context menu");
    let rename = state.hits.context_menu_rows[0].0;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rename.x + 1,
        row: rename.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Rename(ClientRenameOverlay {
            target: ClientRenameTarget::Workspace { ref workspace_id },
            ..
        })) if workspace_id == "ws_1"
    ));

    state.overlay = None;
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].rect;
    state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: pane.x + 1,
        row: pane.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state.compose(106, 20).expect("pane context menu");
    let split_index = match state.overlay.as_ref() {
        Some(ClientShellOverlay::ContextMenu(menu)) => menu
            .items()
            .iter()
            .position(|item| item.action == ClientContextMenuAction::SplitRight)
            .expect("split right item"),
        _ => panic!("pane context menu"),
    };
    let split = state.hits.context_menu_rows[split_index].0;
    let outcome =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: split.x + 1,
            row: split.y,
            modifiers: KeyModifiers::empty(),
        })]);
    let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
        panic!("pane split context action should use endpoint API");
    };
    assert!(matches!(
        &request.method,
        crate::api::schema::Method::PaneSplit(params)
            if params.target_pane_id.as_deref() == Some("pane_1")
                && params.direction == crate::api::schema::SplitDirection::Right
    ));
}

#[test]
fn global_menu_opens_from_sidebar_and_routes_client_actions() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("shell frame");
    let launcher = state.hits.global_launcher;
    assert_ne!(launcher, Rect::default());

    let open = state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: launcher.x,
        row: launcher.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(open.repaint);
    let menu = state.compose(106, 30).expect("global menu");
    let text = menu
        .cells
        .chunks(menu.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("settings"));
    assert!(text.contains("keybinds"));
    assert!(text.contains("reload config"));
    assert!(text.contains("detach"));

    let keybinds = state.hits.global_menu_rows[1].0;
    let help = state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: keybinds.x,
        row: keybinds.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(help.actions.is_empty());
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Help(_))));

    state.overlay = Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
        highlighted: 3,
    }));
    let detach = state.handle_input_bytes(b"\r");
    assert!(detach.detach);
    assert!(state.overlay.is_none());
}

#[test]
fn new_tab_overlay_owns_text_cursor_and_submits_public_api_request() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let mut open = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::NewTab),
        &mut open,
    );
    assert!(open.actions.is_empty());
    let frame = state.compose(106, 20).expect("new tab overlay");
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("new tab"));
    assert!(text.contains("save"));
    let restored = frame.to_ratatui_buffer().expect("overlay frame");
    assert!(!restored
        .cell((26, 7))
        .expect("overlay title cell")
        .modifier
        .contains(Modifier::DIM));
    assert!(frame.cursor.as_ref().is_some_and(|cursor| cursor.visible));

    assert!(state.handle_input_bytes(b"logs").actions.is_empty());
    let create = state.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = &create.actions[..] else {
        panic!("new tab save should use endpoint API");
    };
    assert!(matches!(
        &request.method,
        crate::api::schema::Method::TabCreate(params)
            if params.workspace_id.as_deref() == Some("ws_1")
                && params.label.as_deref() == Some("logs")
    ));
    assert!(state.overlay.is_none());
}

#[test]
fn close_confirmation_error_becomes_client_owned_overlay_and_stable_workspace_close() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let mut close = ClientShellInput::default();
    // Exercise the server error fallback directly: last-pane keybindings now
    // confirm locally before issuing a request.
    state.push_endpoint_method(
        crate::api::schema::Method::PaneClose(crate::api::schema::PaneTarget {
            pane_id: "pane_1".into(),
        }),
        &mut close,
    );
    let [ClientShellAction::Endpoint { request, .. }] = &close.actions[..] else {
        panic!("pane close should use endpoint API");
    };
    let request_id = request.id.clone();
    assert!(
        state
            .handle_endpoint_result(
                "boot-1",
                &request_id,
                Err(ClientShellEndpointError {
                    code: Some("confirmation_required".into()),
                    message: "confirmation required".into(),
                }),
            )
            .0
    );
    let frame = state.compose(106, 20).expect("confirmation overlay");
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Close workspace?"));
    assert!(text.contains("1 pane"));

    let confirm = state.handle_input_bytes(b"\r");
    let [ClientShellAction::Endpoint { request, .. }] = &confirm.actions[..] else {
        panic!("confirmation should use endpoint API");
    };
    assert!(matches!(
        &request.method,
        crate::api::schema::Method::WorkspaceClose(params)
            if params.workspace_id == "ws_1" && !params.close_group
    ));
}

#[test]
fn workspace_shortcut_reveals_heading_after_scrolled_tab_children() {
    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    config.ui.sidebar.spaces.show_other_panes = true;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let mut data = snapshot();
    let mut other = data.workspaces[0].clone();
    other.workspace_id = "other".into();
    other.active_tab_id = "other:1".into();
    other.focused = false;
    data.workspaces.push(other);
    let template = data.tabs[0].clone();
    for number in 2..=25 {
        data.tabs.push(ClientShellTab {
            tab_id: format!("tab_{number}"),
            number,
            focused: false,
            ..template.clone()
        });
    }
    data.tabs.push(ClientShellTab {
        workspace_id: "other".into(),
        tab_id: "other:1".into(),
        focused: false,
        ..template
    });
    state.set_snapshot(Box::new(data));
    state.set_pane_surface(surface());
    state.compose(106, 20).unwrap();
    assert!(state
        .hits
        .workspaces
        .iter()
        .all(|hit| hit.workspace_id != "other"));
    state.reveal_workspace("other");
    state.compose(106, 20).unwrap();
    assert!(state
        .hits
        .workspaces
        .iter()
        .any(|hit| hit.workspace_id == "other"));
}

#[test]
fn unified_rows_keep_pane_order_across_detection() {
    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    config.ui.sidebar.spaces.show_other_panes = true;
    let mut data = snapshot();
    data.tabs.push(ClientShellTab {
        tab_id: "tab_2".into(),
        number: 2,
        focused: false,
        ..data.tabs[0].clone()
    });
    data.panes.push(ClientShellPane {
        pane_id: "pane_b".into(),
        focused: false,
        ..data.panes[0].clone()
    });
    data.panes.push(ClientShellPane {
        pane_id: "pane_c".into(),
        tab_id: "tab_2".into(),
        focused: false,
        ..data.panes[0].clone()
    });
    let agent = ClientShellAgent {
        pane_id: "pane_b".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: None,
        display_agent: None,
        agent: None,
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        branch: None,
        git_diff: None,
        agent_status: AgentStatus::Working,
        state_change_seq: 1,
        state_changed_at_secs: None,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    };
    let assert_rows = |data: &ClientShellSnapshot, show_other_panes: bool, expected: &[&str]| {
        let mut shell_config = ClientShellConfig::from_config(&config);
        shell_config.spaces.show_other_panes = show_other_panes;
        let mut state = ClientShellState::new(shell_config);
        state.set_snapshot(Box::new(data.clone()));
        state.set_pane_surface(surface());
        state.compose(106, 40).unwrap();
        let mut rows = state.hits.agents;
        rows.extend(state.hits.space_tabs);
        rows.sort_by_key(|(rect, _)| rect.y);
        let ids: Vec<_> = rows.iter().map(|(_, id)| id.as_str()).collect();
        assert_eq!(ids, expected);
    };
    let native_order = ["pane_1", "pane_b", "pane_c"];
    assert_rows(&data, true, &native_order);
    data.agents.push(agent);
    assert_rows(&data, true, &native_order);
    assert_rows(&data, false, &["pane_b"]);
    data.agents[0].agent_status = AgentStatus::Blocked;
    data.agents[0].state_change_seq += 1;
    data.agents[0].title = Some("Updated title".into());
    assert_rows(&data, true, &native_order);
    assert_rows(&data, false, &["pane_b"]);
    data.agents.clear();
    assert_rows(&data, true, &native_order);
    assert_rows(&data, false, &[]);
    data.panes.pop();
    assert_rows(&data, true, &["pane_1", "pane_b", "tab_2"]);
    assert_rows(&data, false, &[]);
}

#[test]
fn split_snapshot_and_native_pane_cycle_share_layout_order() {
    use ratatui::layout::Direction;

    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = crate::app::App::new(
        &Config::default(),
        crate::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    let mut workspace = crate::workspace::Workspace::test_new("split");
    let first = workspace.tabs[0].root_pane;
    let right = workspace.test_split(Direction::Horizontal);
    workspace.tabs[0].layout.focus_pane(first);
    let below = workspace.test_split(Direction::Vertical);
    workspace.test_add_tab(None);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();

    let tab_id = app.public_tab_id(0, 0).unwrap();
    let expected_order = [first, below, right].map(|id| app.public_pane_id(0, id).unwrap());
    let snapshot_order: Vec<_> = app
        .session_metadata_snapshot()
        .panes
        .into_iter()
        .filter(|pane| pane.tab_id == tab_id)
        .map(|pane| pane.pane_id)
        .collect();
    assert_eq!(snapshot_order, expected_order);

    // The server projects this order into surface.panes for the native cycle binding.
    let layout = crate::ui::compute_tab_surface(
        &app.state,
        &app.terminal_runtimes,
        Rect::new(0, 0, 80, 25),
        false,
        crate::kitty_graphics::HostCellSize::default(),
    );
    let cycle_order: Vec<_> = layout
        .pane_infos
        .iter()
        .map(|pane| app.public_pane_id(0, pane.id).unwrap())
        .collect();
    assert_eq!(cycle_order, expected_order);
}

#[test]
fn unified_headings_show_names_and_folded_pane_counts_without_indicators() {
    let config: Config = toml::from_str(r##"
[ui.sidebar.spaces]
unified_tree = true
show_other_panes = true
row_gap = 2
rows = [["state_icon", {token = "workspace", rules = [{equals = "Project", fg = "#129abc"}]}], ["branch"]]
"##).unwrap();
    let mut data = snapshot();
    data.workspaces[0].label = "Project".into();
    data.workspaces[0].agent_status = AgentStatus::Blocked;
    data.tabs[0].label = "Dev server".into();
    for id in ["second", "third"] {
        let mut pane = data.panes[0].clone();
        pane.pane_id = id.into();
        data.panes.push(pane);
    }
    let panes = std::mem::take(&mut data.panes);
    let mut other = data.workspaces[0].clone();
    other.workspace_id = "other".into();
    other.label = "Other".into();
    other.focused = false;
    data.workspaces.push(other);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(data));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 40).unwrap();
    let header = state.hits.workspaces[0].rect;
    let tab = state.hits.space_tabs[0].0;
    let row = |frame: &FrameData, rect: Rect| -> String {
        frame_rows(frame)[rect.y as usize]
            .chars()
            .skip(rect.x as usize)
            .take(rect.width as usize)
            .collect()
    };
    assert_eq!(header.height, 1);
    assert_eq!(row(&frame, header).trim_end(), "Project");
    assert_eq!(
        frame.cells[(header.y * frame.width + header.x) as usize].fg,
        crate::protocol::color_to_u32(ratatui::style::Color::Rgb(0x12, 0x9a, 0xbc))
    );
    let heading_cell = |frame: &FrameData, rect: Rect| {
        frame.cells[usize::from(rect.y * frame.width + rect.x)].clone()
    };
    let other = state.hits.workspaces[1].rect;
    assert_eq!(tab.y, header.bottom() + 1);
    assert_eq!(other.y, tab.bottom() + 2);
    assert_eq!(
        heading_cell(&frame, other).fg,
        crate::protocol::color_to_u32(state.config.palette.accent)
    );
    assert_eq!(
        heading_cell(&frame, header).modifier & crate::protocol::modifier_to_u16(Modifier::BOLD),
        0
    );
    assert_eq!(row(&frame, tab).trim(), "▌ · Dev server");
    let cell = |x| &frame.cells[usize::from(tab.y * frame.width + tab.x + x)];
    assert_eq!(cell(2).fg, cell(4).fg);
    state.toggle_space_fold("ws_1".into());
    let mut updated = state.snapshot.as_deref().unwrap().clone();
    updated.panes = panes;
    updated.revision += 1;
    let mut next_surface = surface();
    next_surface.projection_revision = updated.revision;
    state.set_snapshot(Box::new(updated));
    state.set_pane_surface(next_surface);
    let folded = state.compose(106, 40).unwrap();
    assert_eq!(
        heading_cell(&folded, header).bg,
        heading_cell(&frame, header).bg
    );
    let line = row(&folded, header);
    assert!(line.starts_with("Project"));
    assert!(line.ends_with("[3]"));
    let count_cell = |frame: &FrameData| {
        frame.cells[usize::from(header.y * frame.width + header.right() - 1)].fg
    };
    assert_eq!(
        count_cell(&folded),
        crate::protocol::color_to_u32(state.config.palette.overlay0)
    );
    let mut updated = state.snapshot.as_deref().unwrap().clone();
    updated.panes.truncate(1);
    updated.workspaces[0].agent_status = AgentStatus::Done;
    updated.revision += 1;
    let mut next_surface = surface();
    next_surface.projection_revision = updated.revision;
    state.set_snapshot(Box::new(updated));
    state.set_pane_surface(next_surface);
    let completed = state.compose(106, 40).unwrap();
    assert!(row(&completed, header).ends_with("[1]"));
    assert_eq!(
        count_cell(&completed),
        crate::protocol::color_to_u32(state.config.palette.overlay0)
    );
}

#[test]
fn unified_new_menu_creates_in_the_chosen_space() {
    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    config.ui.prompt_new_tab_name = false;
    config.ui.prompt_new_workspace_name = false;
    let mut data = snapshot();
    let mut other = data.workspaces[0].clone();
    other.workspace_id = "ws_2".into();
    other.label = "Other".into();
    other.focused = false;
    data.workspaces.push(other);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(data));
    state.set_pane_surface(surface());
    state.compose(106, 30).unwrap();
    let button = state.hits.new_workspace;
    let open = |state: &mut ClientShellState| {
        state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.x,
            row: button.y,
            modifiers: KeyModifiers::empty(),
        })])
    };
    assert!(open(&mut state).actions.is_empty());
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("expected sidebar creation menu");
    };
    assert_eq!(menu.items()[0].label, "New tab in client-shell");
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(0, &mut outcome);
    assert!(
        matches!(&outcome.actions[..], [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, crate::api::schema::Method::TabCreate(params)
            if params.workspace_id.as_deref() == Some("ws_1")))
    );

    state.open_workspace_context_menu("ws_2".into(), 0, 0);
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(0, &mut outcome);
    assert!(
        matches!(&outcome.actions[..], [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, crate::api::schema::Method::TabCreate(params)
            if params.workspace_id.as_deref() == Some("ws_2")))
    );

    open(&mut state);
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(1, &mut outcome);
    assert!(
        matches!(&outcome.actions[..], [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, crate::api::schema::Method::WorkspaceCreate(_)))
    );
}

#[test]
fn ordinary_sidebar_rows_prefer_pane_then_tab_label_and_empty_folded_heading_does_not_panic() {
    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    config.ui.sidebar.spaces.show_other_panes = true;
    let mut data = snapshot();
    data.workspaces[0].label = String::new();
    data.tabs[0].label = "1".into();
    data.panes[0].label = None;
    data.panes[0].foreground_cwd = Some(String::new());
    data.panes[0].cwd = Some("/repo/work".into());
    let mut named_tab = data.tabs[0].clone();
    named_tab.tab_id = "tab_2".into();
    named_tab.number = 2;
    named_tab.label = "logs".into();
    named_tab.custom_label = true;
    named_tab.focused = false;
    data.tabs.push(named_tab);
    let mut second_pane = data.panes[0].clone();
    second_pane.pane_id = "pane_2".into();
    second_pane.tab_id = "tab_2".into();
    second_pane.focused = false;
    data.panes.push(second_pane);
    let mut named_pane = data.panes[0].clone();
    named_pane.pane_id = "pane_3".into();
    named_pane.tab_id = "tab_2".into();
    named_pane.label = Some("viewer".into());
    named_pane.focused = false;
    data.panes.push(named_pane);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(data.clone()));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 24).unwrap();
    let rows = frame_rows(&frame);
    let row_for = |pane_id: &str| {
        let rect = state
            .hits
            .agents
            .iter()
            .find(|(_, id)| id == pane_id)
            .unwrap()
            .0;
        rows[usize::from(rect.y)].clone()
    };
    assert!(row_for("pane_1").contains("· 1"), "{}", row_for("pane_1"));
    assert!(
        !row_for("pane_1").contains("work"),
        "numbered tab should not display folder basename: {}",
        row_for("pane_1")
    );
    assert!(
        row_for("pane_2").contains("· logs"),
        "{}",
        row_for("pane_2")
    );
    assert!(
        row_for("pane_3").contains("· viewer"),
        "{}",
        row_for("pane_3")
    );

    // Narrow folded heading with empty workspace label + active status must not underflow.
    data.agents.push(ClientShellAgent {
        pane_id: "pane_1".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: None,
        display_agent: None,
        agent: None,
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        branch: None,
        git_diff: None,
        agent_status: AgentStatus::Blocked,
        state_change_seq: 1,
        state_changed_at_secs: None,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: true,
    });
    data.revision += 1;
    state.set_snapshot(Box::new(data));
    state.toggle_space_fold("ws_1".into());
    state.sidebar_width = 8;
    let mut next_surface = surface();
    next_surface.projection_revision = 2;
    state.set_pane_surface(next_surface);
    state
        .compose(80, 20)
        .expect("narrow empty folded heading must not panic");
}

#[test]
fn unified_sidebar_renders_client_agent_header_rows_above_space_body() {
    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    let mut shell_config = ClientShellConfig::from_config(&config);
    shell_config.agent_header_rows = vec!["Claude 42%".into(), "Codex 18%".into()];
    let mut state = ClientShellState::new(shell_config);
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 24).unwrap();
    let rows = frame_rows(&frame);
    assert!(rows[2].contains("Claude 42%"), "{}", rows[2]);
    assert!(rows[3].contains("Codex 18%"), "{}", rows[3]);
    assert!(state.hits.workspace_body.y >= 5);
    assert_eq!(state.hits.workspaces[0].rect.y, state.hits.workspace_body.y);
}

#[test]
fn unified_sidebar_pin_settle_auto_unsettle_and_fold_idle_spaces() {
    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    config.ui.sidebar.spaces.show_other_panes = true;
    config.keys.fold_idle_spaces = crate::config::BindingConfig::One("prefix+f".into());
    config.keys.next_attention = crate::config::BindingConfig::One("prefix+a".into());
    let mut data = snapshot();
    let mut ws2 = data.workspaces[0].clone();
    ws2.workspace_id = "ws_2".into();
    ws2.active_tab_id = "tab_2".into();
    ws2.number = 2;
    ws2.label = "Idle Space".into();
    ws2.focused = false;
    data.workspaces.push(ws2);
    let mut tab2 = data.tabs[0].clone();
    tab2.tab_id = "tab_2".into();
    tab2.workspace_id = "ws_2".into();
    tab2.focused = false;
    data.tabs.push(tab2);
    let mut pane2 = data.panes[0].clone();
    pane2.pane_id = "pane_2".into();
    pane2.tab_id = "tab_1".into();
    pane2.focused = false;
    data.panes.push(pane2);
    let mut pane3 = data.panes[0].clone();
    pane3.pane_id = "pane_3".into();
    pane3.workspace_id = "ws_2".into();
    pane3.tab_id = "tab_2".into();
    pane3.focused = false;
    data.panes.push(pane3);
    data.agents.push(ClientShellAgent {
        pane_id: "pane_2".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: None,
        display_agent: Some("claude".into()),
        agent: Some("claude".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: Some("Worker".into()),
        branch: None,
        git_diff: None,
        agent_status: AgentStatus::Idle,
        state_change_seq: 1,
        state_changed_at_secs: Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                .saturating_sub(240),
        ),
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    });
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(data.clone()));
    state.set_pane_surface(surface());

    // Pin pane_2 -> moves ahead of pane_1 with ★ badge.
    state.toggle_pane_pinned("pane_2".into());
    let frame = state.compose(106, 24).unwrap();
    let rows = frame_rows(&frame);
    let p2_y = state.hits.agents.iter().find(|(_, id)| id == "pane_2").unwrap().0.y;
    let p1_y = state.hits.agents.iter().find(|(_, id)| id == "pane_1").unwrap().0.y;
    assert!(p2_y < p1_y, "pinned pane should appear before unpinned pane");
    assert!(rows[usize::from(p2_y)].contains('★'), "{}", rows[usize::from(p2_y)]);

    // Settle pane_2 -> collapses into `▸ settled [1]` tray; click expands it.
    state.toggle_pane_settled("pane_2".into());
    let frame = state.compose(106, 24).unwrap();
    assert!(!state.hits.agents.iter().any(|(_, id)| id == "pane_2"));
    assert_eq!(state.hits.settled_toggles.len(), 1);
    let toggle = state.hits.settled_toggles[0].0;
    assert!(frame_rows(&frame)[usize::from(toggle.y)].contains("▸ settled [1]"));

    // Auto-unsettle when pane_2 becomes Working/Blocked!
    data.revision += 1;
    data.agents[0].agent_status = AgentStatus::Working;
    data.agents[0].state_change_seq = 2;
    state.set_snapshot(Box::new(data.clone()));
    assert!(!state.settled_panes.contains("pane_2"));

    // Fold idle spaces folds ws_2 (idle, unfocused) while keeping ws_1 expanded.
    let outcome = state.handle_input_bytes(b"\x02f");
    assert!(outcome.repaint);
    assert!(state.folded_spaces.contains("ws_2"));
    assert!(!state.folded_spaces.contains("ws_1"));

    // NextAttention jumps to unread Done agent when no Blocked agent exists.
    data.revision += 1;
    data.agents[0].agent_status = AgentStatus::Idle;
    data.agents[0].state_change_seq = 3;
    state.set_snapshot(Box::new(data));
    let attn = state.handle_input_bytes(b"\x02a");
    assert!(matches!(
        &attn.actions[..],
        [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, crate::api::schema::Method::PaneFocus(target) if target.pane_id == "pane_2")
    ));
}

#[test]
fn multi_endpoint_unified_sidebar_renders_and_clicks_remote_panes() {
    use crate::client::endpoint::{ProfileId, SavedSshEndpoint};

    let mut config = Config::default();
    config.ui.sidebar.spaces.unified_tree = true;
    config.ui.sidebar.spaces.show_other_panes = true;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote_id = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&ClientEndpointId::Local, ClientEndpointStatus::Online);
    state.set_endpoint_status(&remote_id, ClientEndpointStatus::Online);
    state.set_endpoint_snapshot(&ClientEndpointId::Local, Box::new(snapshot()));
    let mut remote = snapshot();
    remote.boot_id = "remote-boot".into();
    remote.workspaces[0].label = "RemoteRepo".into();
    remote.panes[0].label = Some("remote-shell".into());
    state.set_endpoint_snapshot(&remote_id, Box::new(remote));
    state.set_pane_surface(surface());

    let frame = state.compose(106, 24).unwrap();
    assert!(state.hits.sidebar_section_divider.is_empty());
    assert!(state.hits.agent_body.is_empty());
    let rows = frame_rows(&frame);
    assert!(rows.iter().any(|row| row.contains("RemoteRepo")));
    assert!(rows.iter().any(|row| row.contains("remote-shell")));
    let remote_hit = state
        .hits
        .endpoint_agents
        .iter()
        .find(|(_, endpoint, pane)| *endpoint == remote_id && pane == "pane_1")
        .expect("remote pane hit in unified multi-endpoint sidebar")
        .0;
    let click = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: remote_hit.x + 2,
        row: remote_hit.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        &click.actions[..],
        [ClientShellAction::ActivateEndpoint {
            endpoint_id,
            target: Some(ClientEndpointFocusTarget::Pane(pane_id)),
        }] if *endpoint_id == remote_id && pane_id == "pane_1"
    ));
}
