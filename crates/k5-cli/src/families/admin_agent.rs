//! `k5 admin-agent ...`, the K5 Admin Agent family (`cli/src/admin-agent.sh`,
//! `cmd_admin_agent`): the shell CLI answers every form for now.
//!
//! The shell family is hidden while its switch reads off: every form
//! prints what an unknown command prints (`Unknown command: admin-agent`
//! and the help), unless `/boot-status` lists `admin-agents-v1`, or, for
//! `beta`, `GET /cli/admin-agent/beta` answers 200. Its verbs are the
//! people's (`beta`, `on`, `off`, `setup`, `list`, `undo`, `policy` with a
//! workspace) and the admin agent's own (`agents`, `show`, `set`, `cards`,
//! `answer`, `records`, `limits`, `policy`, `policy propose`).
//!
//! Its native port is pending: its forms are on the named allowance
//! (`tests/data/native_port_allowance.tsv`, due: native port) until each
//! is native here. Making it native edits only this module and its tests:
//! the probe of `/boot-status` and of the beta route first, as the shell
//! makes them, then the verbs as `_compute_send`/`_compute_split` send
//! them (`super::app::call`, as [`super::compliance`] does), and the
//! owner check's second send (`_admin_agent_send_checked`,
//! [`crate::confirm`]).
//!
//! `k5 study admin-agent` is the shell's too: the topic exists only inside
//! a K2 cell while the switch reads on (`_admin_agent_study_on`), and its
//! page, `cli/text/study/_admin-agent.txt`, is no topic the binary prints
//! ([`crate::pages`] hands an unknown topic to the shell).

crate::route::shell_family!(&["admin-agent"]);
