//! Local presentation only: no server state, events, or protocol fields.
use super::ClientShellState;
use crate::config::AgentHeaderConfig;
use std::{
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt;

const MAX_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub(super) struct HeaderRunner {
    config: Option<AgentHeaderConfig>,
    task: Option<tokio::task::JoinHandle<Result<Vec<String>, String>>>,
    next: Option<Instant>,
    expires_at: Option<Instant>,
}
impl Drop for HeaderRunner {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
impl ClientShellState {
    pub(crate) fn tick_agent_header(&mut self, now: Instant) -> bool {
        let config = self.config.agent_header_config.clone();
        let runner = &mut self.agent_header;
        let mut changed = false;
        if runner.config.as_ref() != Some(&config) {
            if let Some(task) = runner.task.take() {
                task.abort();
            }
            runner.config = Some(config.clone());
            runner.next = None;
            runner.expires_at = None;
            changed = !self.config.agent_header_rows.is_empty();
            self.config.agent_header_rows.clear();
        }
        if runner.task.as_ref().is_some_and(|task| task.is_finished()) {
            let task = runner.task.take().expect("finished task");
            // A finished handle can be inspected without blocking the client loop.
            use futures_util::FutureExt;
            if let Some(Ok(Ok(rows))) = task.now_or_never() {
                changed |= self.config.agent_header_rows != rows;
                self.config.agent_header_rows = rows;
                // Keep healthy rows through their already scheduled refresh. A
                // failed or overdue refresh gets one interval of grace, at most
                // five minutes; failures never move this successful deadline.
                let refresh_due = runner.next.unwrap_or(now).max(now);
                let grace = Duration::from_secs(config.interval_seconds.clamp(1, 300));
                runner.expires_at = Some(refresh_due + grace);
            }
        }
        if runner.expires_at.is_some_and(|deadline| now >= deadline) {
            changed |= !self.config.agent_header_rows.is_empty();
            self.config.agent_header_rows.clear();
        }
        if config.command.first().is_none_or(|arg| arg.is_empty()) {
            return changed;
        }
        if runner.task.is_none() && runner.next.is_none_or(|next| now >= next) {
            runner.next = Some(now + Duration::from_secs(config.interval_seconds.clamp(1, 86400)));
            runner.task = Some(tokio::spawn(run(config)));
        }
        changed
    }
}

async fn run(config: AgentHeaderConfig) -> Result<Vec<String>, String> {
    let mut process = std::process::Command::new(&config.command[0]);
    process
        .args(&config.command[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::configure_status_command(&mut process);
    let mut process = tokio::process::Command::from(process);
    process.kill_on_drop(true);
    let mut child = process.spawn().map_err(|error| error.to_string())?;
    let _group =
        crate::platform::StatusCommandGuard::new(&child).map_err(|error| error.to_string())?;
    let operation = async {
        let mut stdout = child.stdout.take().ok_or("missing stdout")?;
        let read = async {
            let mut bytes = Vec::new();
            let mut chunk = [0; 1024];
            loop {
                let count = stdout
                    .read(&mut chunk)
                    .await
                    .map_err(|error| error.to_string())?;
                if count == 0 {
                    break;
                }
                if bytes.len() + count > MAX_BYTES {
                    return Err("header output exceeds 16 KiB".into());
                }
                bytes.extend_from_slice(&chunk[..count]);
            }
            Ok::<_, String>(bytes)
        };
        let (status, bytes) = tokio::try_join!(
            async { child.wait().await.map_err(|error| error.to_string()) },
            read
        )?;
        if !status.success() {
            return Err(format!("header command exited with {status}"));
        }
        Ok(sanitize(&bytes, config.max_rows.clamp(1, 16)))
    };
    tokio::time::timeout(
        Duration::from_secs(config.timeout_seconds.clamp(1, 60)),
        operation,
    )
    .await
    .map_err(|_| "header command timed out".to_string())?
}

fn sanitize(bytes: &[u8], max_rows: usize) -> Vec<String> {
    let bytes = strip_terminal_control_sequences(bytes);
    let text: String = String::from_utf8_lossy(&bytes)
        .chars()
        .filter(|ch| (*ch == '\n' || !ch.is_control()) && !is_unicode_format_control(*ch))
        .collect();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(max_rows)
        .map(|line| line.chars().take(1024).collect())
        .collect()
}

fn is_unicode_format_control(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

#[derive(Clone, Copy)]
enum ControlSequenceState {
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    Osc,
    StString,
}

fn strip_terminal_control_sequences(value: &[u8]) -> Vec<u8> {
    use ControlSequenceState::*;

    let mut output = Vec::with_capacity(value.len());
    let mut state = Text;
    for &byte in value {
        state = match (state, byte) {
            (Text, b'\x1b') => Escape,
            (Text, _) => {
                output.push(byte);
                Text
            }
            (Escape, b'[') => Csi,
            (Escape, b']') => Osc,
            (Escape, b'P' | b'X' | b'^' | b'_') => StString,
            (Escape, 0x20..=0x2f) => EscapeIntermediate,
            (Escape, 0x30..=0x7e) => Text,
            (Escape, b'\x1b') => Escape,
            (Escape, b'\x18' | b'\x1a') => Text,
            (Escape, byte) if byte.is_ascii_control() => Escape,
            (Escape, _) => {
                output.push(byte);
                Text
            }
            (EscapeIntermediate, 0x20..=0x2f) => EscapeIntermediate,
            (EscapeIntermediate, 0x30..=0x7e) => Text,
            (EscapeIntermediate, b'\x1b') => Escape,
            (EscapeIntermediate, b'\x18' | b'\x1a') => Text,
            (EscapeIntermediate, byte) if byte.is_ascii_control() => EscapeIntermediate,
            (EscapeIntermediate, _) => {
                output.push(byte);
                Text
            }
            (Csi, 0x20..=0x3f) => Csi,
            (Csi, 0x40..=0x7e) => Text,
            (Csi, b'\x1b') => Escape,
            (Csi, b'\x18' | b'\x1a') => Text,
            (Csi, byte) if byte.is_ascii_control() => Csi,
            (Csi, _) => {
                output.push(byte);
                Text
            }
            (Osc, b'\x07') => Text,
            (Osc, b'\x1b') => Escape,
            (Osc, b'\x18' | b'\x1a') => Text,
            (Osc, _) => Osc,
            (StString, b'\x1b') => Escape,
            (StString, b'\x18' | b'\x1a') => Text,
            (StString, _) => StString,
        };
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_strips_controls_and_bounds_rows() {
        assert_eq!(
            sanitize(b"\x1b[31mone\x1b[0m\n\x1b]0;secret\x07two\nthree\n", 2),
            vec!["one", "two"]
        );
        assert!(sanitize(b"\n\r\x07", 6).is_empty());
    }
    #[tokio::test]
    async fn header_reconfiguration_cancels_work_and_expires_stale_rows() {
        let mut shell = ClientShellState::new(super::super::ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        let now = Instant::now();
        shell.tick_agent_header(now);
        shell.config.agent_header_rows = vec!["old".into()];
        shell.agent_header.expires_at = Some(now + Duration::from_secs(120));
        assert!(!shell.tick_agent_header(now + Duration::from_secs(119)));
        assert!(shell.tick_agent_header(now + Duration::from_secs(120)));
        assert!(shell.config.agent_header_rows.is_empty());
        let task = tokio::spawn(std::future::pending::<Result<Vec<String>, String>>());
        let abort = task.abort_handle();
        shell.agent_header.task = Some(task);
        shell.config.agent_header_rows = vec!["obsolete".into()];
        shell.config.agent_header_config.max_rows = 2;
        assert!(shell.tick_agent_header(now));
        tokio::task::yield_now().await;
        assert!(abort.is_finished());
        assert!(shell.config.agent_header_rows.is_empty());
    }

    #[tokio::test]
    async fn header_retains_healthy_rows_until_refresh_and_bounds_failed_refreshes() {
        for interval in [60, 600, 86400] {
            let mut config = crate::config::Config::default();
            config.ui.sidebar.agents.header.interval_seconds = interval;
            let mut shell =
                ClientShellState::new(super::super::ClientShellConfig::from_config(&config));
            let now = Instant::now();
            shell.tick_agent_header(now);
            shell.agent_header.next = Some(now + Duration::from_secs(interval));
            shell.agent_header.task = Some(tokio::spawn(async { Ok(vec!["healthy".into()]) }));
            tokio::task::yield_now().await;
            assert!(shell.tick_agent_header(now));
            let healthy_checks = if interval == 600 {
                vec![301, 599]
            } else {
                vec![interval - 1]
            };
            for seconds in healthy_checks {
                assert!(!shell.tick_agent_header(now + Duration::from_secs(seconds)));
                assert_eq!(shell.config.agent_header_rows, ["healthy"]);
            }
            let expiry = interval + interval.min(300);
            // Multiple failed refreshes must not extend the original deadline.
            for seconds in [interval, expiry - 1] {
                shell.agent_header.task =
                    Some(tokio::spawn(async { Err("refresh failed".into()) }));
                tokio::task::yield_now().await;
                assert!(!shell.tick_agent_header(now + Duration::from_secs(seconds)));
                assert_eq!(shell.config.agent_header_rows, ["healthy"]);
            }
            assert!(shell.tick_agent_header(now + Duration::from_secs(expiry)));
            assert!(shell.config.agent_header_rows.is_empty());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn header_reconfiguration_terminates_real_command_descendants() {
        let root = std::env::temp_dir().join(format!(
            "herdr-header-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let ready = root.join("ready");
        let orphan = root.join("orphan");
        let mut config = crate::config::Config::default();
        config.ui.sidebar.agents.header.command = vec![
            "sh".into(),
            "-c".into(),
            r#"(printf ready > "$1"; sleep 1; printf orphan > "$2") & wait"#.into(),
            "header-test".into(),
            ready.to_string_lossy().into_owned(),
            orphan.to_string_lossy().into_owned(),
        ];
        let mut shell =
            ClientShellState::new(super::super::ClientShellConfig::from_config(&config));
        shell.tick_agent_header(Instant::now());
        tokio::time::timeout(Duration::from_secs(3), async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("descendant started");
        shell.config.agent_header_config.command.clear();
        shell.tick_agent_header(Instant::now());
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let descendant_survived = orphan.exists();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            !descendant_survived,
            "cancelled descendant must not execute delayed side effects"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn header_bounds_timeout_output_and_exit_failure() {
        for command in ["sleep 10", "yes x | head -c 20000", "printf nope; exit 1"] {
            assert!(run(AgentHeaderConfig {
                command: vec!["sh".into(), "-c".into(), command.into()],
                timeout_seconds: 1,
                ..Default::default()
            })
            .await
            .is_err());
        }
        assert_eq!(
            run(AgentHeaderConfig {
                command: vec!["printf".into(), "one\ntwo\n".into()],
                max_rows: 1,
                ..Default::default()
            })
            .await
            .unwrap(),
            vec!["one"]
        );
    }

    #[test]
    fn header_body_geometry_stays_inside_short_and_narrow_panels() {
        let mut config =
            super::super::ClientShellConfig::from_config(&crate::config::Config::default());
        config.agent_header_rows = vec!["one".into(), "two".into()];
        for height in 0..10 {
            for width in 0..3 {
                let area = ratatui::layout::Rect::new(4, 5, width, height);
                let body = super::super::agent_sidebar::agent_body(area, &config);
                assert_eq!(body.y, area.y + height.min(5));
                assert_eq!(body.height, height.saturating_sub(5));
                assert!(body.bottom() <= area.bottom());
            }
        }
    }

    #[tokio::test]
    async fn header_reports_spawn_failure() {
        assert!(run(AgentHeaderConfig {
            command: vec!["/no/such/header-program".into()],
            ..Default::default()
        })
        .await
        .is_err());
    }
}
