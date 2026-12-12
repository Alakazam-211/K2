//! `k2-daemon` implementation of [`k2_docs::host_bridge::DocsHost`].
//!
//! Keeps `k2-docs` decoupled from daemon-only runtime hubs (`session_events`,
//! `activity_store`, `overlay_routes`, `workspace_msg`, `sidecar_routes`,
//! `socket_access`) and embeds the release `k2-export` binary from
//! `k2-daemon/build.rs` so `k2-docs` stays cached across `K2_EXPORT_EMBED`
//! rebuilds.

use std::sync::OnceLock;
use std::time::Duration;

use k2_docs::docs::caller::SessionCaller;
use k2_docs::docs::live::LiveLoginCheck;
use k2_docs::events::DocsEvent;
use k2_docs::host_bridge::{ChatterSender, DocsHost};

use crate::overlay_routes::sender::ChatterFrom;
use crate::session_events::SessionEvent;
use crate::sidecar_routes::Caller;

include!(concat!(env!("OUT_DIR"), "/export_embed.rs"));

struct DaemonDocsHost;

impl DocsHost for DaemonDocsHost {
    fn export_embed(&self) -> Result<Option<(&'static [u8], &'static str)>, String> {
        k2_embed::reader::resolve_current_or_fallback(EXPORT_EMBED, k2_embed::format::EmbedKind::Export)
    }

    fn emit_event(&self, event: DocsEvent) {
        let ev = match event {
            DocsEvent::DocCoresChanged { cores, core, on, by } => {
                SessionEvent::DocCoresChanged { cores, core, on, by }
            }
            DocsEvent::BoardFileChanged { workspace, rel, hash, by } => {
                SessionEvent::BoardFileChanged { workspace, rel, hash, by }
            }
            DocsEvent::DocStructureChanged {
                project_id,
                workspace,
                rel,
                change,
                version,
                seq,
                thread,
            } => SessionEvent::DocStructureChanged {
                project_id,
                workspace,
                rel,
                change,
                version,
                seq,
                thread,
            },
            DocsEvent::DocConflictCopy {
                project_id,
                workspace,
                rel,
                current,
                kept,
                copy,
                text,
            } => SessionEvent::DocConflictCopy {
                project_id,
                workspace,
                rel,
                current,
                kept,
                copy,
                text,
            },
            DocsEvent::DocVersionChanged {
                project_id,
                workspace,
                rel,
                version,
                by,
            } => SessionEvent::DocVersionChanged {
                project_id,
                workspace,
                rel,
                version,
                by,
            },
            DocsEvent::OpenDoc {
                person,
                project_id,
                workspace,
                rel,
                by,
                by_name,
                focus,
            } => SessionEvent::OpenDoc {
                person,
                project_id,
                workspace,
                rel,
                by,
                by_name,
                focus,
            },
        };
        let _ = crate::session_events::emit(ev);
    }

    fn emit_fs_changed(&self, paths: Vec<String>) {
        crate::session_events::emit_fs_changed_for_paths(paths);
    }

    fn spawn_fs_changed_listener(&self) {
        let mut rx = crate::session_events::subscribe();
        let _ = std::thread::Builder::new().name("k2-docs-fs".into()).spawn(move || loop {
            use tokio::sync::broadcast::error::RecvError;
            match rx.blocking_recv() {
                Ok(SessionEvent::FsChanged { paths, .. }) => {
                    if k2_docs::docs::watch::is_released() {
                        return;
                    }
                    k2_docs::docs::watch::notify_fs_changed(&paths);
                }
                Ok(_) => {
                    if k2_docs::docs::watch::is_released() {
                        return;
                    }
                }
                Err(RecvError::Lagged(n)) => k2_docs::docs::watch::on_fs_lagged(n),
                Err(RecvError::Closed) => return,
            }
        });
    }

    fn session_turn(&self, session_id: &str) -> Option<String> {
        crate::activity_store::with_row(session_id, k2_docs::docs::turn::of_row).flatten()
    }

    fn record_inject_chatter(
        &self,
        to: &str,
        sender: ChatterSender<'_>,
        text: &str,
        via: &str,
        summary: Option<&str>,
    ) {
        let from = match sender {
            ChatterSender::Person { key, display } => ChatterFrom::person(key, display),
            ChatterSender::Caller { from, identity } => ChatterFrom::Caller { from, identity },
            ChatterSender::Server => ChatterFrom::Server,
        };
        crate::overlay_routes::record_inject_chatter(to, from, text, via, None, summary);
    }

    fn deliver_server_note(
        &self,
        to: &str,
        text: &str,
        timeout: Duration,
        via: &str,
    ) -> Result<(), Option<String>> {
        let r = crate::workspace_msg::deliver_server_note(to, text, false, timeout, via);
        if r.success {
            Ok(())
        } else {
            Err(r.reason)
        }
    }

    fn post_workspace_note(
        &self,
        workspace: &str,
        line: &str,
        via: &str,
        notice: k2_core::overlay::SystemNotice,
    ) -> Result<(), String> {
        crate::overlay_routes::post_workspace_note(workspace, line, via, notice)
    }
}

static HOST: DaemonDocsHost = DaemonDocsHost;

/// Install the daemon's `DocsHost` once per process (fast atomic check on
/// subsequent calls).
pub fn ensure_installed() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| k2_docs::host_bridge::install(&HOST));
}

impl LiveLoginCheck for crate::socket_access::LoginCheck {
    fn frame_ok(&mut self) -> bool {
        crate::socket_access::LoginCheck::frame_ok(self)
    }

    fn valid_now(&self) -> bool {
        crate::socket_access::LoginCheck::valid_now(self)
    }
}

/// Convert `k2-daemon`'s `sidecar_routes::Caller` into `k2-docs`'s
/// daemon-agnostic [`SessionCaller`].
pub(crate) fn into_session_caller(caller: Caller) -> SessionCaller {
    match caller {
        Caller::Owner => SessionCaller::Owner,
        Caller::Login { username } => SessionCaller::Login { username },
        Caller::Shell { project_id } => SessionCaller::Shell { project_id },
        Caller::Agent(a) => SessionCaller::Agent {
            project_id: a.project_id,
            sandboxed: a.sandboxed,
        },
        Caller::AdminAgent(_) => SessionCaller::AdminAgent,
        Caller::WrongCredential => SessionCaller::WrongCredential,
        Caller::Invalid => SessionCaller::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_docs::docs::caller::DocCaller;
    use k2_docs::docs::turn::{current, of_row};

    /// The passport's session is the activity row's key: a row registered
    /// under it gives the caller its turn, the same id `of_row` gives, and
    /// a turn start moves it on.
    #[test]
    fn an_agent_gets_its_rows_turn() {
        ensure_installed();
        crate::test_support::with_temp_home(|| {
            let sid = format!("turn-test-{}", uuid::Uuid::new_v4());
            crate::activity_store::register(crate::activity_store::SessionFacts {
                session_id: sid.clone(),
                agent_name: "turn-agent".into(),
                cwd: None,
                program: Some("claude".into()),
            });
            let caller = DocCaller::Agent { project_id: "p1".into(), session: Some(sid.clone()) };
            assert!(current(&caller).is_none(), "registered, no turn yet");
            let hook = |bucket: &str, at: i64| {
                crate::activity_store::apply_at(&sid, k2_core::activity::Evidence::LegacyHook(bucket), at)
            };
            let t0 = chrono::Utc::now().timestamp_millis() + 1_000;
            hook("start", t0);
            let first = current(&caller).expect("a turn");
            let want = crate::activity_store::with_row(&sid, of_row).expect("row").expect("turn");
            assert_eq!(first.as_str(), want);
            assert!(first.as_str().ends_with(".1"), "{first:?}");
            let watching = k2_docs::docs::host_events::subscribe(&k2_docs::mpc_base::store::DocKey {
                space: "p1".into(),
                path: "deck.pptx".into(),
            });
            hook("stop", t0 + 1_000);
            let ended = watching.rx.try_iter().find_map(|e| match e {
                k2_docs::docs::host_events::HostEvent::TurnEnd { turn, actor, at_ms } if turn == first.as_str() => Some((actor, at_ms)),
                _ => None,
            });
            assert_eq!(ended, Some((None, (t0 + 1_000) as u64)), "the stop ended the first turn on the docs sockets");
            let after_stop = current(&caller).expect("a write after the stop");
            assert_eq!(after_stop, first, "a write after the lead stopped is still the last turn's");
            hook("start", t0 + 2_000);
            let second = current(&caller).expect("a turn");
            assert!(second.as_str().ends_with(".2"), "{second:?}");
            assert_eq!(first.as_str().rsplit_once('.').map(|p| p.0), second.as_str().rsplit_once('.').map(|p| p.0));
            crate::activity_store::unregister(&sid);
            assert!(current(&caller).is_none(), "the row went with the session");
        });
    }

    #[test]
    fn macho_export_embed_precedence_fallback_and_corruption_bite() {
        use k2_embed::format::{encode_v1, sha256_hex, EmbedKind};
        use k2_embed::reader::resolve_from_section_or_fallback;

        let ptyd: &'static [u8] = Box::leak(vec![0x11u8; 4200].into_boxed_slice());
        let export: &'static [u8] = Box::leak(vec![0x22u8; 4300].into_boxed_slice());
        let section: &'static [u8] = Box::leak(encode_v1(ptyd, export).expect("encode").into_boxed_slice());
        let fb: Option<(&'static [u8], &'static str)> = Some((b"fallback-export", "1111"));

        let got = resolve_from_section_or_fallback(Some(section), fb, EmbedKind::Export)
            .expect("valid section")
            .expect("present");
        assert_eq!(got.0, export);
        assert_eq!(got.1, sha256_hex(export));

        assert_eq!(resolve_from_section_or_fallback(None, fb, EmbedKind::Export).expect("fallback"), fb);

        // Truncated section fails loudly.
        let truncated: &'static [u8] = &section[..section.len() - 4];
        let err = resolve_from_section_or_fallback(Some(truncated), fb, EmbedKind::Export)
            .expect_err("truncated section must fail loudly");
        assert!(err.contains("total_len mismatch"), "got: {err}");
    }
}
