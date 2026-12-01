//! The notice a password reset leaves its login (0.46.20: the root owner
//! reset and reset links), in the app and on its paired phones.
//!
//! A reset ends every session of the login, and ending a session removes
//! its phones' push rows (`connect_users` → `push_devices::
//! remove_devices_for_sessions`). So the phones are read BEFORE the reset
//! ([`Notices::phones`]), and the notice's push goes to those, the ones
//! that were paired until a moment ago. The notice itself (an `fyi` on the
//! Tickets board, assigned to the login) is filed after the reset landed.

use k2_core::push::PushEvent;
use k2_core::push_devices::PushDevice;

/// The login's phones, per person, read before its sessions end.
pub type Phones = Vec<(String, Vec<PushDevice>)>;

/// How a reset tells its login (a fake in some tests).
pub trait Notices {
    /// The login's phones now (call before the reset).
    fn phones(&self, login: &str) -> Phones;
    /// File the notice and push it to `phones` (after the reset landed).
    fn file(&self, title: &str, body: &str, login: &str, phones: Phones);
}

/// The real notices.
pub struct Real;

fn event_for(login: &str, feedback_id: &str) -> PushEvent {
    PushEvent::FeedbackCreated {
        agent_name: k2_core::brand::CLI_NAME.to_string(),
        feedback_id: feedback_id.to_string(),
        assignees: vec![login.to_string()],
    }
}

impl Notices for Real {
    fn phones(&self, login: &str) -> Phones {
        crate::push_routes::ticket_or_project_targets(&event_for(login, ""))
    }

    fn file(&self, title: &str, body: &str, login: &str, phones: Phones) {
        let _ = file_and_send(title, body, login, phones);
    }
}

/// [`Real`]'s notice: the item's id, once filed and its push sent.
pub(crate) fn file_and_send(title: &str, body: &str, login: &str, phones: Phones) -> Option<String> {
    let item = match file_item(title, body, login) {
        Ok(i) => i,
        Err(e) => {
            k2_core::log_debug!("[reset-notice] WARN notice: {e}");
            return None;
        }
    };
    send(event_for(login, &item.id), phones);
    Some(item.id)
}

/// `file_permission_notice` without its push (the push goes to the phones
/// read before the sign-out instead).
fn file_item(title: &str, body: &str, login: &str) -> Result<k2_core::feedback::FeedbackItem, String> {
    use k2_core::feedback;
    let item = feedback::create(feedback::NewFeedback {
        project_id: k2_core::db::AUDIT_SENTINEL_IDS[0].to_string(),
        agent_name: k2_core::brand::CLI_NAME.to_string(),
        kind: "fyi".to_string(),
        title: title.to_string(),
        body: Some(body.to_string()),
        priority: 2,
        ..Default::default()
    })?;
    let item = feedback::set_assignees(&item.id, &[login.to_string()])?;
    let (_, path) = crate::feedback_routes::project_name_path(&item.project_id);
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::FeedbackCreated,
        serde_json::json!({
            "id": item.id,
            "projectPath": path,
            "title": item.title,
            "kind": item.kind,
            "priority": item.priority,
            "agentName": item.agent_name,
        }),
    );
    crate::feedback_routes::emit_ticket_changed(&item, crate::feedback_routes::CHANGE_CREATED, None);
    Ok(item)
}

fn send(event: PushEvent, phones: Phones) {
    #[cfg(test)]
    {
        test_capture::record(&event, &phones);
    }
    #[cfg(not(test))]
    {
        use k2_core::push::PushTarget;
        if crate::push_routes::airgap_blocks() {
            return;
        }
        let Some(cloud) = crate::push_routes::current_cloud() else { return };
        std::thread::spawn(move || {
            for (person, devices) in phones {
                // Not `dispatch_rechecked`: these rows were removed with the
                // sessions a moment ago, which is why they were read first.
                if let Err(e) = cloud.dispatch(&event, &k2_core::read_state::badge_key_for_shared(&person), &devices) {
                    k2_core::log_debug!("[reset-notice] push failed ({}): {e}", cloud.label());
                }
            }
        });
    }
}

/// Unit tests: a [`Notices`] that reads the login's phone rows when asked
/// (as [`Real`] does, without the bell settings) and records each notice
/// with the device ids it would push to.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Recorder {
    /// (title, login, device ids)
    pub(crate) filed: std::cell::RefCell<Vec<(String, String, Vec<String>)>>,
}

#[cfg(test)]
impl Notices for Recorder {
    fn phones(&self, login: &str) -> Phones {
        let d = k2_core::push_devices::list_devices_for_usernames(&[login.to_string()]).expect("phones");
        vec![(login.to_string(), d)]
    }
    fn file(&self, title: &str, _body: &str, login: &str, phones: Phones) {
        let ids = phones.iter().flat_map(|(_, d)| d.iter().map(|d| d.device_id.clone())).collect();
        self.filed.borrow_mut().push((title.to_string(), login.to_string(), ids));
    }
}

/// A login with a paired phone: a session and a push row tied to it.
/// Returns the session token.
#[cfg(test)]
pub(crate) fn pair_phone(login: &str, device_id: &str) -> String {
    let token = k2_core::connect_users::create_session(login);
    let sid = k2_core::connect_users::session_sid(&token);
    k2_core::push_devices::upsert_device_for_session(device_id, "apns", &format!("tok-{device_id}"), login, None, Some(&sid)).expect("register");
    token
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real notice: on the Tickets board, assigned to the login, and
    /// pushed to the phones it was given (read before the sign-out).
    #[test]
    fn the_real_notice_is_filed_for_the_login_and_pushed_to_the_phones_read_first() {
        let _home = crate::test_support::TempHome::new();
        let device = PushDevice {
            device_id: "pwreset-real-phone".into(),
            platform: "apns".into(),
            token: "tok-pwreset-real-phone".into(),
            username: "rosa-real".into(),
            created_at: 0,
            updated_at: 0,
            last_seen_at: 0,
            previews: true,
            voip_token: None,
        };
        let title = "Your password was reset by an administrator of this server";
        let id = file_and_send(title, "body", "rosa-real", vec![("rosa-real".into(), vec![device])]).expect("filed");
        assert_eq!(test_capture::devices_for("rosa-real"), vec!["pwreset-real-phone".to_string()]);
        let item = k2_core::feedback::get_item(&id).expect("on the board");
        assert_eq!((item.title.as_str(), item.assignees.clone()), (title, vec!["rosa-real".to_string()]));
    }
}

/// Unit tests: the pushes a reset sent (event, device ids).
#[cfg(test)]
pub(crate) mod test_capture {
    use std::sync::Mutex;

    static SENT: Mutex<Vec<(String, Vec<String>)>> = Mutex::new(Vec::new());

    pub(crate) fn record(event: &k2_core::push::PushEvent, phones: &super::Phones) {
        let login = event.target_usernames().and_then(|u| u.first().cloned()).unwrap_or_default();
        let ids = phones.iter().flat_map(|(_, d)| d.iter().map(|d| d.device_id.clone())).collect();
        SENT.lock().expect("capture").push((login, ids));
    }

    /// The device ids pushed for `login` so far.
    pub(crate) fn devices_for(login: &str) -> Vec<String> {
        SENT.lock().expect("capture").iter().filter(|(l, _)| l == login).flat_map(|(_, d)| d.clone()).collect()
    }
}
