//! Tests for what `k2 setup` prints (`?format=text`): the CLI's own
//! wording, byte for byte.

use super::*;
use crate::first_run::{KesselDefaults, KesselStatus, KesselView, Row};

/// The CLI's words in this brand: brand k2's text with the brand's command
/// where a verb follows (`k2 setup` → `k5 setup`) and its product name
/// (`runs K2:`), as `render_text` writes them. Brand k2: the text itself.
fn ours(k2_text: &str) -> String {
    k2_text
        .replace("k2 ", &format!("{} ", crate::brand::CLI_NAME))
        .replace("runs K2:", &format!("runs {}:", crate::brand::PRODUCT_NAME))
}

fn row(id: &'static str, state: State, opens: Option<&'static str>, note: Option<&'static str>) -> Row {
    Row { id, state, opens, note }
}

fn status(rows: Vec<Row>) -> Status {
    Status {
        enabled: true,
        hidden: false,
        finished: false,
        rows,
        kessel: None,
        kessel_first_run: false,
        kessel_seat: crate::first_run::KesselSeat::default(),
        offers: Vec::new(),
        tours: Vec::new(),
        newly_finished: false,
    }
}

fn kessel(offer: bool, live: bool) -> Option<KesselStatus> {
    Some(KesselStatus {
        offer: offer.then_some(OFFER_MEET_KESSEL),
        kessel: live.then(|| KesselView { workspace_id: "ws-kessel".into(), name: "Kessel".into(), path: "/Users/me/k2-agents/kessel".into() }),
        kessel_defaults: KesselDefaults { name: "Kessel".into(), handle: "kessel".into(), path: "/Users/me/k2-agents/kessel".into() },
    })
}

#[test]
fn first_run_text_each_state_and_the_count() {
    let s = status(vec![
        row("llm_sign_in", State::Done, Some("llm_sign_in"), None),
        row("first_agent", State::Todo, Some("add_workspace"), None),
        row("tunnel", State::Skipped, Some("tunnel"), None),
    ]);
    assert_eq!(
        render_text(&s),
        "Setup: 1 of 3 done\n  [x] Sign in to an AI tool\n  [ ] Make your first agent\n  [-] Link your subdomain\n"
    );
}

#[test]
fn first_run_text_every_label_and_an_unknown_id() {
    let ids = ["dev_tools", "llm_sign_in", "agent_reports", "first_agent", "chief_of_staff", "tunnel", "phone", "own_sign_in", "k2_cli"];
    let s = status(ids.iter().map(|id| row(id, State::Done, None, None)).collect());
    assert_eq!(
        render_text(&s),
        "Setup: 9 of 9 done\n  [x] Install developer tools\n  [x] Sign in to an AI tool\n  [x] Agent reports\n  [x] Make your first agent\n  [x] Hire your Chief of Staff\n  [x] Link your subdomain\n  [x] Connect your phone\n  [x] Make your own sign-in\n  [x] k2_cli\n"
    );
}

#[test]
fn first_run_text_notes_show_until_done() {
    let s = status(vec![
        row("chief_of_staff", State::Todo, Some("kessel_sheet"), Some(NOTE_NEEDS_KESSEL)),
        row("phone", State::Todo, Some("phone"), Some(NOTE_NEEDS_TUNNEL)),
        row("own_sign_in", State::Skipped, Some("owner_account_prompt"), Some("some_new_note")),
    ]);
    assert_eq!(
        render_text(&s),
        "Setup: 0 of 3 done\n  [ ] Hire your Chief of Staff (You will meet Kessel first.)\n  [ ] Connect your phone (Away from home, your phone needs your subdomain first.)\n  [-] Make your own sign-in\n"
    );
    // A done row prints no note; a skipped one still does.
    let s = status(vec![
        row("phone", State::Done, Some("phone"), Some(NOTE_NEEDS_TUNNEL)),
        row("chief_of_staff", State::Skipped, Some("kessel_sheet"), Some(NOTE_NEEDS_KESSEL)),
    ]);
    assert_eq!(
        render_text(&s),
        "Setup: 1 of 2 done\n  [x] Connect your phone\n  [-] Hire your Chief of Staff (You will meet Kessel first.)\n"
    );
}

#[test]
fn first_run_text_dev_tools_mac_linux_installing_done() {
    let rest = || row("llm_sign_in", State::Todo, Some("llm_sign_in"), None);
    let mac = status(vec![row("dev_tools", State::Todo, Some("dev_tools"), None), rest()]);
    assert_eq!(
        render_text(&mac),
        ours("Setup: 0 of 2 done\n  [ ] Install developer tools (The Apple tools include git, which workspaces need: k2 git-tools install)\n  [ ] Sign in to an AI tool\n")
    );
    let installing = status(vec![row("dev_tools", State::Todo, Some("dev_tools"), Some(NOTE_INSTALLING)), rest()]);
    assert_eq!(
        render_text(&installing),
        "Setup: 0 of 2 done\n  [ ] Install developer tools (The Apple installer is open. Follow it, and this step finishes by itself.)\n  [ ] Sign in to an AI tool\n"
    );
    let linux = status(vec![row("dev_tools", State::Todo, None, Some("sudo apt install git")), rest()]);
    assert_eq!(
        render_text(&linux),
        "Setup: 0 of 2 done\n  [ ] Install developer tools (run: sudo apt install git)\n  [ ] Sign in to an AI tool\n"
    );
    let done = status(vec![row("dev_tools", State::Done, Some("dev_tools"), None), rest()]);
    assert_eq!(render_text(&done), "Setup: 1 of 2 done\n  [x] Install developer tools\n  [ ] Sign in to an AI tool\n");
    let skipped = status(vec![row("dev_tools", State::Skipped, Some("dev_tools"), None)]);
    assert_eq!(
        render_text(&skipped),
        ours("Setup: 0 of 1 done\n  [-] Install developer tools (The Apple tools include git, which workspaces need: k2 git-tools install)\n")
    );
}

#[test]
fn first_run_text_finished_hidden_and_the_switch_off() {
    let one = || vec![row("phone", State::Done, Some("phone"), None)];
    let mut s = status(one());
    s.finished = true;
    s.hidden = true;
    assert_eq!(
        render_text(&s),
        ours("Setup: 1 of 1 done\n  [x] Connect your phone\nFinished: the app no longer shows this list (k2 setup show brings it back).\n")
    );
    let mut s = status(one());
    s.hidden = true;
    assert_eq!(render_text(&s), ours("Setup: 1 of 1 done\n  [x] Connect your phone\nHidden in the app (k2 setup show brings it back).\n"));
    let mut s = status(one());
    s.enabled = false;
    assert_eq!(
        render_text(&s),
        "Setup: 1 of 1 done\n  [x] Connect your phone\nThe app does not show setup lists on this server yet.\n"
    );
}

#[test]
fn first_run_text_no_rows() {
    // An agent never gets a list (403 first_run_person_only, which the CLI
    // prints from the JSON refusal); a person with no rows gets the count.
    assert_eq!(render_text(&status(Vec::new())), "Setup: 0 of 0 done\n");
}

#[test]
fn first_run_text_kessel_offer_and_live_kessel() {
    let mut s = status(vec![row("llm_sign_in", State::Done, Some("llm_sign_in"), None)]);
    s.kessel = kessel(true, false);
    assert_eq!(
        render_text(&s),
        ours("Setup: 1 of 1 done\n  [x] Sign in to an AI tool\nNext: meet Kessel, the agent that runs K2: k2 setup kessel\n")
    );
    s.kessel = kessel(false, true);
    assert_eq!(
        render_text(&s),
        ours("Setup: 1 of 1 done\n  [x] Sign in to an AI tool\nKessel: Kessel at /Users/me/k2-agents/kessel (k2 thread <its handle> to talk to it)\n")
    );
    // kesselFirstRun on, no Kessel and no offer: nothing more.
    s.kessel = kessel(false, false);
    assert_eq!(render_text(&s), "Setup: 1 of 1 done\n  [x] Sign in to an AI tool\n");
}

fn tour(id: &'static str, available: bool, finished: bool) -> crate::first_run::Tour {
    crate::first_run::Tour { id, available, step: 0, finished, started_at: None, stopped_at: None }
}

/// The guided tours: one line, last, counting the tours this person may
/// take and hasn't; none when every one is taken or none is open.
#[test]
fn first_run_text_tours_line_counts_the_open_tours_not_taken() {
    let mut s = status(vec![row("llm_sign_in", State::Done, Some("llm_sign_in"), None)]);
    s.tours = vec![tour("tour_app", true, false), tour("tour_workspace", false, false), tour("tour_make_agent", true, false)];
    assert_eq!(render_text(&s), "Setup: 1 of 1 done\n  [x] Sign in to an AI tool\nTours in the app: 2 not taken\n");
    // The setup list off: no line, so that server prints what it did.
    s.enabled = false;
    assert_eq!(
        render_text(&s),
        "Setup: 1 of 1 done\n  [x] Sign in to an AI tool\nThe app does not show setup lists on this server yet.\n"
    );
    s.enabled = true;
    s.kessel = kessel(true, false);
    assert_eq!(
        render_text(&s),
        ours("Setup: 1 of 1 done\n  [x] Sign in to an AI tool\nNext: meet Kessel, the agent that runs K2: k2 setup kessel\nTours in the app: 2 not taken\n")
    );
    s.kessel = None;
    s.tours[0].finished = true;
    s.tours[1] = tour("tour_workspace", false, true);
    assert_eq!(render_text(&s), "Setup: 1 of 1 done\n  [x] Sign in to an AI tool\nTours in the app: 1 not taken\n");
    s.tours[2].finished = true;
    assert_eq!(render_text(&s), "Setup: 1 of 1 done\n  [x] Sign in to an AI tool\n", "every open tour taken");
    s.tours = crate::first_run::TOUR_IDS.iter().map(|&id| tour(id, false, false)).collect();
    assert_eq!(render_text(&s), "Setup: 1 of 1 done\n  [x] Sign in to an AI tool\n", "none open");
}

#[test]
fn first_run_text_made_kessel_and_chief_of_staff() {
    let granted = vec!["agents.hire".to_string(), "settings.read".to_string()];
    let left = vec![("organization.manage".to_string(), "owner_floor".to_string())];
    assert_eq!(
        render_made_text(Made::Kessel, "Kessel", "kessel", "/Users/me/k2-agents/kessel", &granted, &left),
        ours("Made Kessel: Kessel (kessel) at /Users/me/k2-agents/kessel\nAllowed from the start: agents.hire, settings.read\nIt asks on a permission card for: organization.manage (owner_floor)\nKessel is starting and will say hello on its Thread: k2 thread kessel\n")
    );
    assert_eq!(
        render_made_text(Made::ChiefOfStaff, "Ada", "ada", "/Users/me/k2-agents/ada", &[], &[]),
        ours("Made your Chief of Staff: Ada (ada) at /Users/me/k2-agents/ada\nTell your person on your Thread, and point them to Ada (k2 msg ada).\n")
    );
}

#[test]
fn first_run_text_agent_reports_says_how_to_answer_until_answered() {
    let s = status(vec![
        row("agent_reports", State::Todo, Some("agent_reports"), None),
        row("first_agent", State::Done, Some("add_workspace"), None),
    ]);
    assert_eq!(
        render_text(&s),
        concat!(
            "Setup: 1 of 2 done\n  [ ] Agent reports: not answered, so agents send none. Answer: ",
            crate::cli_name!(),
            " setup agent-reports --agents off|cli|all\n  [x] Make your first agent\n"
        )
    );
    // Skipped is still unanswered (off); done needs no words.
    let s = status(vec![row("agent_reports", State::Skipped, Some("agent_reports"), None)]);
    assert!(render_text(&s).contains("  [-] Agent reports: not answered, so agents send none."), "{}", render_text(&s));
    let s = status(vec![row("agent_reports", State::Done, Some("agent_reports"), None)]);
    assert_eq!(render_text(&s), "Setup: 1 of 1 done\n  [x] Agent reports\n");
}

/// Every line that names the server's own agent names it as this brand
/// does (`agent.server_name`, the `kesselDefaults` name): Kessel in ours,
/// the brand's own name in a brand that isn't ours, which never prints
/// Kessel. `setup kessel` stays: it is the verb's name. Run for brand/xy by
/// scripts/brand/xy-build.sh (the `brand_rule_` tests).
#[test]
fn brand_rule_first_run_text_names_the_brand_s_agent() {
    use crate::brand::{CLI_NAME, IS_OURS, PRODUCT_NAME, SERVER_AGENT_NAME};
    let agent = SERVER_AGENT_NAME;
    let handle = crate::orchestrator::DEFAULT_HANDLE;
    let path = format!("/home/me/agents/{handle}");
    let defaults = || KesselDefaults { name: agent.into(), handle: handle.into(), path: path.clone() };
    let mut s = status(vec![
        row("llm_sign_in", State::Done, Some("llm_sign_in"), None),
        row("chief_of_staff", State::Todo, Some("kessel_sheet"), Some(NOTE_NEEDS_KESSEL)),
    ]);
    s.kessel = Some(KesselStatus { offer: Some(OFFER_MEET_KESSEL), kessel: None, kessel_defaults: defaults() });
    let offered = render_text(&s);
    assert_eq!(
        offered,
        format!(
            "Setup: 1 of 2 done\n  [x] Sign in to an AI tool\n  [ ] Hire your Chief of Staff (You will meet {agent} first.)\nNext: meet {agent}, the agent that runs {PRODUCT_NAME}: {CLI_NAME} setup kessel\n"
        )
    );
    s.kessel = Some(KesselStatus {
        offer: None,
        kessel: Some(KesselView { workspace_id: "ws-1".into(), name: agent.into(), path: path.clone() }),
        kessel_defaults: defaults(),
    });
    let live = render_text(&s);
    assert!(live.ends_with(&format!("\n{agent}: {agent} at {path} ({CLI_NAME} thread <its handle> to talk to it)\n")), "{live}");
    let made = render_made_text(Made::Kessel, agent, handle, &path, &[], &[]);
    assert_eq!(
        made,
        format!("Made {agent}: {agent} ({handle}) at {path}\n{agent} is starting and will say hello on its Thread: {CLI_NAME} thread {handle}\n")
    );
    let all = [offered.as_str(), live.as_str(), made.as_str()].concat();
    if IS_OURS {
        assert_eq!(agent, "Kessel", "our brands name the agent Kessel");
    } else {
        assert_ne!(agent, "Kessel", "a brand that isn't ours names its own agent");
        assert!(!all.contains("Kessel"), "a brand that isn't ours never prints Kessel:\n{all}");
    }
}
