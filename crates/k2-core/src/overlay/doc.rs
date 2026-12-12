//! Overlay document JSON (redb `docs/{id}` heap). Collections store ids only.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChoiceOption {
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChoiceBody {
    pub prompt: String,
    pub options: Vec<ChoiceOption>,
    pub allow_custom: bool,
    /// `pending` | `answered` | `voided` | `expired`
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Who answered or dismissed the card, from the caller's credential
    /// (never the body), like a post's `author`. None while pending, for
    /// an agent's own answer, and on docs from before this field.
    #[serde(default, rename = "answeredBy", skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<PostAuthor>,
    /// Unix seconds the card was answered, dismissed or expired.
    #[serde(default, rename = "answeredAt", skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
    /// Unix seconds when a still-pending card expires (status `expired`,
    /// set by the daemon's sweep, never a client timer). Choice cards
    /// default to 7 days; a secret card shows its vault request's 7 days.
    /// None: open until answered or voided (`--no-expiry`, older cards).
    #[serde(default, rename = "expiresAt", skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// 0.46.3: an action card (agents present settings cards). K2 runs the
    /// action when a PERSON taps an option; an agent, a K2 terminal, a
    /// Garden widget or an App guest is refused. None on every other card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<CardAction>,
    /// How a `voided` card was closed (prd-popup-close-and-card-dismiss-v1
    /// B1): [`CLOSED_DISMISSED`] (a person it was for) or
    /// [`CLOSED_WITHDRAWN`] (the agent that asked). None while pending, on
    /// the daemon's own closes (a newer card replaced it, a switch turned
    /// off) and on cards from before 0.46.11. The status stays `voided` so
    /// every client already draws it closed.
    #[serde(default, rename = "closedAs", skip_serializing_if = "Option::is_none")]
    pub closed_as: Option<String>,
    /// The one-line reason given with a dismiss or withdraw.
    #[serde(default, rename = "closeReason", skip_serializing_if = "Option::is_none")]
    pub close_reason: Option<String>,
    /// The asker's metadata map (`k2 thread ask --meta`, 0.46.17): keys to
    /// strings, numbers or booleans, within [`super::card_meta`]'s limits,
    /// for an App to read back. Shown to whoever can see the card, so never
    /// a secret. None on every card asked without one and on older cards,
    /// so their bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<super::card_meta::CardMeta>,
    /// Why the card exists, when it isn't the asker's own question
    /// (prd-permission-card-tiers-v1, the answer record's `card_origin`):
    /// `harness_approval` (a coding harness's approval request drawn as a
    /// choice card) or `sample` (a sample card, `k2 thread card-sample`:
    /// answering it does nothing but write the record). Set only by the
    /// daemon, never from a request body. None on every other card, so
    /// their bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The reserved general kinds' drawing hints (prd-permission-card-tiers-v1
    /// §2.5): `{kind, …}`; today only on sample cards (`{kind, sample:
    /// true}`). The prompt and options are always complete without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub general: Option<serde_json::Value>,
    /// Who the card is for (`k2 thread ask --for`, prd-permission-card-tiers-v1
    /// §5): only that person answers it (403 `card_not_for_you` for anyone
    /// else). None: anyone today's rules allow on the Thread. Set only by
    /// the daemon after its own checks.
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub card_for: Option<CardFor>,
}

/// [`ChoiceBody::card_for`]: `kind` is `person` (a Connect login, `id` its
/// stable account id), `app_user` (an App user, `id` `app:<app>:<principal
/// id>`) or `room` (any App user in the room, `id` the room); `name` is for a
/// "For <name>" line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardFor {
    pub kind: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// [`ChoiceBody::closed_as`] / [`SecretBody::closed_as`]: a person the card
/// was for closed it without answering.
pub const CLOSED_DISMISSED: &str = "dismissed";
/// The agent that asked took the card back.
pub const CLOSED_WITHDRAWN: &str = "withdrawn";
/// The longest dismiss or withdraw reason (one line).
pub const CLOSE_REASON_MAX_CHARS: usize = 200;

/// What an action card does when a person answers it: the daemon's action
/// `id` (e.g. `zen.widget.keep`) with its `params`. `dedupe` keys "one
/// pending card per thing" (a widget, a setting).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CardAction {
    pub id: String,
    #[serde(default)]
    pub params: serde_json::Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dedupe: String,
    /// What the action did, once a person answered: `{message, ...}`.
    /// Clients show `message` under the chosen option ("Kept as yours.
    /// Undo in Settings → Gardens → Local Data."). None while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Permission cards (prd-agent-settings-cards-v1 rev 3.1 §4.1, §17.2):
    /// the daemon-written card view, `k2_core::permission::card::{PermissionView,
    /// BatchView}` as JSON. Written only by the daemon and projected per
    /// viewer at the serve doors (`cards=2` people only). None on every other
    /// action card (keep-as-mine), so their docs are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SecretBody {
    pub name: String,
    /// `pending` | `set` | `voided` | `expired`
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// K2 vault (prd-k2-vault-v1 §10.1, KV9): what the asking agent
    /// proposes. People can change all of it on the card. Never a value.
    /// `workspace` | `server` | `session`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Proposed sites (exact hosts, normalised origins).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// `fetch` | `file` | `env`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<String>,
    /// `api_key` | `password` | …
    #[serde(default, rename = "secretKind", skip_serializing_if = "Option::is_none")]
    pub secret_kind: Option<String>,
    /// After a person saved it: the `k2v://` reference (never the value).
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Who answered or dismissed the card, from the caller's credential
    /// (never the body), like a post's `author`. None while pending, for
    /// an agent's own answer, and on docs from before this field.
    #[serde(default, rename = "answeredBy", skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<PostAuthor>,
    /// Unix seconds the card was answered, dismissed or expired.
    #[serde(default, rename = "answeredAt", skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
    /// Unix seconds when a still-pending card expires (status `expired`,
    /// set by the daemon's sweep, never a client timer). Choice cards
    /// default to 7 days; a secret card shows its vault request's 7 days.
    /// None: open until answered or voided (`--no-expiry`, older cards).
    #[serde(default, rename = "expiresAt", skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// How K2 will send it (prd-secret-card-injection-v1 §1, SC-A10): a
    /// header, a Basic login or a query parameter, and the format. Display
    /// only: the answer is checked against the sealed vault request, never
    /// this. Save echoes it back (`inject`); a client that can't show it
    /// gets `card_inject_unseen` ("Update K2 to answer this card").
    /// None: the card names none (K2's default for the key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject: Option<SecretInject>,
    /// The environment variable the agent gets if this is delivered by env
    /// (`hetzner-robot` → `HETZNER_ROBOT`). The card shows it for env.
    #[serde(default, rename = "envName", skip_serializing_if = "Option::is_none")]
    pub env_name: Option<String>,
    /// A secret by this name already exists where the card proposes to keep
    /// it, so Save replaces it (SC-A16; best-effort: the person may pick
    /// another scope, and the answer checks again).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaces: bool,
    /// `--once` (prd-vault-for-agents-v1 §3.5): a one-time code, read once
    /// with `k2 vault file`, then deleted. The card says so and offers no
    /// other way to keep it. Display only: the vault request is what binds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once: bool,
    /// As [`ChoiceBody::closed_as`].
    #[serde(default, rename = "closedAs", skip_serializing_if = "Option::is_none")]
    pub closed_as: Option<String>,
    /// As [`ChoiceBody::close_reason`].
    #[serde(default, rename = "closeReason", skip_serializing_if = "Option::is_none")]
    pub close_reason: Option<String>,
    /// As [`ChoiceBody::card_for`]: the one person who may answer it
    /// (`k2 thread secret --person`), listed only to them.
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub card_for: Option<CardFor>,
}

/// How a secret card says K2 sends the secret: the vault's injection
/// destination and format, as text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SecretInject {
    /// `header:<Name>` | `basic` | `query:<param>`
    pub dst: String,
    /// Exactly one `{}` where the value goes (`{}`, `Bearer {}`, `ws123:{}`).
    pub fmt: String,
}

/// The vault-side proposal on a secret card (KV9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecretProposal {
    pub scope: Option<String>,
    pub hosts: Vec<String>,
    pub delivery: Option<String>,
    pub kind: Option<String>,
    /// How it is sent (prd-secret-card-injection-v1 §1).
    pub inject: Option<SecretInject>,
    /// The env name an env delivery uses (shown on the card).
    pub env_name: Option<String>,
    /// Save replaces an existing secret of this name (SC-A16).
    pub replaces: bool,
    /// `--once`: a one-time code, read once with `k2 vault file`, then
    /// deleted (prd-vault-for-agents-v1 §3.5).
    pub once: bool,
    /// The one person the card is for ([`SecretBody::card_for`]).
    pub card_for: Option<CardFor>,
}

/// A Thread post a Garden widget sent for the person (prd-zen-user-widgets-v2
/// UWB12a). The post is still the person's own message (`via: "compose"`);
/// this records which widget sent it, so the Thread can say
/// "You · via <widget>" and the daemon can keep it out of the compose
/// history. Wire: `origin: {widget, garden}` on `POST /cli/thread/post`;
/// stored on the doc as `widget`. Feature key `thread-widget-origin`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WidgetOrigin {
    /// The widget's name as the person sees it (its manifest `name`).
    pub widget: String,
    /// The Garden it sits in (a Garden id).
    pub garden: String,
}

/// Longest `widget` / `garden` text a [`WidgetOrigin`] keeps.
pub const WIDGET_ORIGIN_MAX_CHARS: usize = 80;

impl WidgetOrigin {
    /// Parse and check the `origin` object of a post body: both fields
    /// present, trimmed, 1–80 characters, no control characters.
    pub fn parse(v: &serde_json::Value) -> Result<Self, String> {
        let o: WidgetOrigin = serde_json::from_value(v.clone())
            .map_err(|e| format!("origin must be {{widget, garden}}: {e}"))?;
        let check = |field: &str, s: &str| -> Result<String, String> {
            let t = s.trim();
            if t.is_empty() || t.chars().count() > WIDGET_ORIGIN_MAX_CHARS || t.chars().any(char::is_control) {
                return Err(format!("origin.{field} must be 1-{WIDGET_ORIGIN_MAX_CHARS} characters with no control characters"));
            }
            Ok(t.to_string())
        };
        Ok(WidgetOrigin { widget: check("widget", &o.widget)?, garden: check("garden", &o.garden)? })
    }

    /// Parse a post's `origin` with the placement claim (0.46.1): the
    /// label ([`WidgetOrigin::parse`]) plus `placement` and `hash`, both or
    /// neither. The app sends them on a post to an agent on this computer,
    /// so the daemon can check the placement's approved caps; a post to
    /// another server carries the label only (its Garden's own daemon
    /// checked it). The claim is never stored on the doc.
    pub fn parse_claim(v: &serde_json::Value) -> Result<(Self, Option<WidgetPlacementClaim>), String> {
        let Some(obj) = v.as_object() else {
            return Err("origin must be {widget, garden, placement?, hash?}".into());
        };
        let mut label = obj.clone();
        let placement = label.remove("placement");
        let hash = label.remove("hash");
        let origin = Self::parse(&serde_json::Value::Object(label))?;
        let claim = match (placement, hash) {
            (None, None) => None,
            (Some(p), Some(h)) => {
                let p = p.as_str().map(str::trim).unwrap_or_default().to_string();
                let h = h.as_str().map(str::trim).unwrap_or_default().to_string();
                if p.is_empty() || p.chars().count() > WIDGET_ORIGIN_MAX_CHARS || p.chars().any(char::is_control) {
                    return Err(format!(
                        "origin.placement must be 1-{WIDGET_ORIGIN_MAX_CHARS} characters with no control characters"
                    ));
                }
                if h.is_empty() || h.len() > 128 || !h.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return Err("origin.hash must be the widget's bundle hash (hex)".into());
                }
                Some(WidgetPlacementClaim { placement: p, hash: h })
            }
            _ => return Err("origin.placement and origin.hash go together".into()),
        };
        Ok((origin, claim))
    }
}

/// The placement a widget's post claims (`origin.placement`, `origin.hash`):
/// which slot of the Garden the widget sits in and the bundle hash its
/// frame runs. Checked by the daemon that holds the Garden
/// (`crate::zen::widget_access::check_placement_cap`); never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetPlacementClaim {
    pub placement: String,
    pub hash: String,
}

/// The Board context chip (thread-context-v1, prd-garden-column-collapse-
/// and-agent-list-v1 §4): one line a Garden widget set
/// (`k2.conversation.setContext`) that rode the person's own compose send,
/// shown to the person as a removable chip before they sent. It is the
/// widget's words, never the person's: it is stored as its own field (the
/// body stays exactly what the person typed) and the agent gets it on K2's
/// own quoted line BEFORE the `[from <user>]` stamp, never inside it.
///
/// Wire in: `context: {text, origin: {widget, garden, placement, hash?}}` on
/// `POST /cli/thread/post` (unbound `via=compose` only). Stored: the text and
/// where it came from; never the hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadContext {
    /// One line, at most [`THREAD_CONTEXT_MAX_CHARS`], plain text.
    pub text: String,
    /// The widget's folder (manifest) name: author-chosen.
    pub widget: String,
    /// The Garden it sits in (a Garden id).
    pub garden: String,
    /// The placement (the widget's id on the page).
    pub placement: String,
}

/// Longest context line, in characters.
pub const THREAD_CONTEXT_MAX_CHARS: usize = 120;

/// Text a context line may never hold (ASCII case-insensitive): the
/// markers of K2's own stamps, so a widget can't forge one.
pub const THREAD_CONTEXT_FORBIDDEN: &[&str] = &["[thread:", "[from", "[guest", "[context"];

/// Unicode that breaks a line or reorders what the person sees: line and
/// paragraph separators, bidi embeddings, overrides and isolates.
fn context_breaks_line(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Check a context line (the renderer runs the same rule first): trimmed,
/// 1–120 characters, one line, no control or bidi characters, none of
/// [`THREAD_CONTEXT_FORBIDDEN`]. Returns the trimmed text.
pub fn check_context_text(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("context.text is empty".into());
    }
    if t.chars().count() > THREAD_CONTEXT_MAX_CHARS {
        return Err(format!("context.text is one line of at most {THREAD_CONTEXT_MAX_CHARS} characters"));
    }
    if t.chars().any(|c| c.is_control() || context_breaks_line(c)) {
        return Err("context.text is one line of plain text (no line breaks or control characters)".into());
    }
    let lower = t.to_ascii_lowercase();
    if let Some(m) = THREAD_CONTEXT_FORBIDDEN.iter().find(|m| lower.contains(*m)) {
        return Err(format!("context.text may not contain '{m}'"));
    }
    Ok(t.to_string())
}

impl ThreadContext {
    /// Parse a post's `context` (`{text, origin}`): the text checked
    /// ([`check_context_text`]), the origin's label and placement claim as
    /// [`WidgetOrigin::parse_claim`] takes them. `origin.placement` is
    /// required; `origin.hash` rides only to this computer's daemon (a post
    /// to another server carries the label and placement, its Garden's own
    /// daemon checked it first).
    pub fn parse(v: &serde_json::Value) -> Result<(Self, WidgetOrigin, Option<WidgetPlacementClaim>), String> {
        let Some(obj) = v.as_object() else {
            return Err("context must be {text, origin}".into());
        };
        if let Some(k) = obj.keys().find(|k| k.as_str() != "text" && k.as_str() != "origin") {
            return Err(format!("context has no field '{k}' (it is {{text, origin}})"));
        }
        let text = check_context_text(obj.get("text").and_then(|t| t.as_str()).ok_or("context.text is a string")?)?;
        let Some(raw) = obj.get("origin").and_then(|o| o.as_object()) else {
            return Err("context.origin must be {widget, garden, placement, hash?}".into());
        };
        let mut origin = raw.clone();
        let placement = match (origin.get("placement"), origin.contains_key("hash")) {
            (Some(p), true) => p.as_str().map(str::trim).unwrap_or_default().to_string(),
            (Some(p), false) => {
                let p = p.as_str().map(str::trim).unwrap_or_default().to_string();
                origin.remove("placement");
                p
            }
            (None, _) => return Err("context.origin.placement is required".into()),
        };
        if placement.is_empty() || placement.chars().count() > WIDGET_ORIGIN_MAX_CHARS || placement.chars().any(char::is_control) {
            return Err(format!(
                "context.origin.placement must be 1-{WIDGET_ORIGIN_MAX_CHARS} characters with no control characters"
            ));
        }
        let (label, claim) = WidgetOrigin::parse_claim(&serde_json::Value::Object(origin)).map_err(|e| format!("context.{e}"))?;
        let ctx = ThreadContext { text, widget: label.widget.clone(), garden: label.garden.clone(), placement };
        Ok((ctx, label, claim))
    }
}

/// A Thread post a Design tab sent for the person (prd-browser-design-mode-v1
/// D-A10): the batched page notes from one Send. Still the person's own
/// message (`via: "compose"`), but set only by `POST /cli/browser/notes`,
/// never by a body field on `/cli/thread/post`, and kept out of the compose
/// history. Wire: `design: {itemId?, url, notes}` on the doc.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DesignOrigin {
    /// The Design tab's item id, when a tab sent it (`k2 browser note` has none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// The page the notes are about (query and hash stripped).
    pub url: String,
    /// How many notes the post carries.
    pub notes: u32,
}

/// Who posted a person's Thread message, stamped by the daemon from the
/// request's credential (never from the request body). A Thread is shared
/// by the owner, Connect logins and app guests, and `from` alone can't say
/// which of them sent a post (an owner display name can equal a Connect
/// username), so a viewer could not tell its own posts from other people's.
///
/// Wire: `author: {kind, login}` on the doc. Optional: agent posts and docs
/// from before this field have none.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostAuthor {
    /// [`AUTHOR_OWNER`] (the owner daemon token) | [`AUTHOR_USER`] (a
    /// Connect login) | [`AUTHOR_GUEST`] (an app pass). A string, so a doc
    /// with a later kind still parses.
    pub kind: String,
    /// `owner` for the owner token, else the Connect username or the app
    /// guest's pass username.
    pub login: String,
    /// The owner's display name, on a card the owner token answered or
    /// dismissed (`answeredBy`), when one is set: the same name an owner's
    /// post carries in `from`, stamped at answer time. None otherwise, so viewers
    /// fall back to "the owner". On a card a guest answered, what the guest's stamp
    /// says (`dana on App shop; login set up by sales's agent`); a Thread shows the
    /// `login`, and an App's own page has the bare name there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// [`PostAuthor::kind`] for the owner daemon token.
pub const AUTHOR_OWNER: &str = "owner";
/// [`PostAuthor::kind`] for a Connect login.
pub const AUTHOR_USER: &str = "user";
/// [`PostAuthor::kind`] for an app guest (`k2skn_` pass).
pub const AUTHOR_GUEST: &str = "guest";
/// [`PostAuthor::kind`] for a person's post that arrived with a clone: a
/// historical name, never "You" on this server (CL7). `login` is the
/// original login, `name` the label shown. Older viewers treat an unknown
/// kind as someone else's post and show its `from` (the same label).
pub const AUTHOR_IMPORTED: &str = "imported";
/// [`PostAuthor::kind`] for an agent: a post, card or Design note an
/// agent's passport made (thread-author-agent-v1, 0.46.13), and an agent's
/// own card answer (`answeredBy`, prd-agent-settings-cards-v1 §6.10).
/// `login` is the agent's stamped address (`handle` or `handle/sidecar`).
/// Agent rows from before 0.46.13 carry no author at all, so a reader
/// treats "no author" as the agent too (K2's own notes are author-less).
pub const AUTHOR_AGENT: &str = "agent";
/// [`PostAuthor::kind`] for K2 itself (thread-system-notice-v1, 0.46.15):
/// a line K2 wrote on a Thread ([`OverlayDoc::system_notice`] is set with
/// it). `login` is always `k2`. Only K2's own code stamps it
/// (`super::post_system_notice` and the card posters beside it): every post
/// door stamps the caller's credential instead, and the core post funnel
/// refuses this kind. An older viewer treats it as an unknown kind (someone
/// else's post) and shows the body, which keeps K2's words.
pub const AUTHOR_SYSTEM: &str = "system";
/// [`PostAuthor::kind`] for a Postal message K2 put on a person's Thread
/// (prd-postal-in-k2-v1 §5.2, P35): `login` is the sender's Postal
/// address, so viewers never show it as the agent's or a person's. Only
/// the daemon's Postal delivery stamps it. An older viewer treats it as
/// an unknown kind and shows its `from` (the same address).
pub const AUTHOR_POSTAL: &str = "postal";
/// [`PostAuthor::kind`] on a ticket message moved from before
/// ticket-thread-v1 (0.46.17) that K2 itself wrote (a notice's author such
/// as `k2-disk`): `login` is `k2`, `name` the original author text. Only
/// the ticket backfill stamps it (`crate::feedback_thread`); it is never a
/// post door's. Older viewers show its `from`.
pub const AUTHOR_K2: &str = "k2";
/// [`PostAuthor::kind`] on a ticket message moved from before
/// ticket-thread-v1 whose writer can't be told (a name that is both, or
/// neither, a Connect login and an App guest): `login` and `name` are the
/// original author text, shown as text, never as a login of this server.
pub const AUTHOR_UNKNOWN: &str = "unknown";

impl PostAuthor {
    pub fn owner() -> Self {
        Self { kind: AUTHOR_OWNER.to_string(), login: "owner".to_string(), name: None }
    }

    /// The owner, carrying `display_name` as its stamp (0.46.0: the shared
    /// stamp rule, `person_name::sender_identity` — the linked account's
    /// username). The bare default `owner` (nothing linked) carries none.
    pub fn owner_named(display_name: &str) -> Self {
        let n = display_name.trim();
        let name = (!n.is_empty() && !n.eq_ignore_ascii_case("owner")).then(|| n.to_string());
        Self { name, ..Self::owner() }
    }

    pub fn user(username: &str) -> Self {
        Self { kind: AUTHOR_USER.to_string(), login: username.trim().to_string(), name: None }
    }

    /// A Postal sender, by its address (see [`AUTHOR_POSTAL`]).
    pub fn postal(address: &str) -> Self {
        Self { kind: AUTHOR_POSTAL.to_string(), login: address.trim().to_string(), name: None }
    }

    pub fn guest(username: &str) -> Self {
        Self { kind: AUTHOR_GUEST.to_string(), login: username.trim().to_string(), name: None }
    }

    /// An agent, by its stamped address (see [`AUTHOR_AGENT`]).
    pub fn agent(address: &str) -> Self {
        Self { kind: AUTHOR_AGENT.to_string(), login: address.trim().to_string(), name: None }
    }

    /// True for an agent's stamp ([`AUTHOR_AGENT`]).
    pub fn is_agent(&self) -> bool {
        self.kind == AUTHOR_AGENT
    }

    /// K2 itself (see [`AUTHOR_SYSTEM`]).
    pub fn system() -> Self {
        Self { kind: AUTHOR_SYSTEM.to_string(), login: AUTHOR_K2.to_string(), name: None }
    }

    /// True for K2's own stamp ([`AUTHOR_SYSTEM`]).
    pub fn is_system(&self) -> bool {
        self.kind == AUTHOR_SYSTEM
    }

    /// A historical person from an imported Thread (see [`AUTHOR_IMPORTED`]).
    pub fn imported(login: &str, label: &str) -> Self {
        let label = label.trim();
        Self {
            kind: AUTHOR_IMPORTED.to_string(),
            login: login.trim().to_string(),
            name: (!label.is_empty()).then(|| label.to_string()),
        }
    }
}

/// One overlay document body. Secret **value** never lives here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OverlayDoc {
    pub id: String,
    /// `text` | `choice` | `secret` | `chatter`
    pub kind: String,
    pub from: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// `thread` | `compose` | `card` | `msg` | `talk` | `inbox` | `v1`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<ChoiceBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretBody>,
    /// Set when a Garden widget sent this post for the person (UWB12a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget: Option<WidgetOrigin>,
    /// Set when a Design tab (or `k2 browser note`) sent this post (D-A10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<DesignOrigin>,
    /// thread-context-v1: the Board context line that rode the person's
    /// compose send (shown to them as a chip). Never part of `body`. None
    /// on every other doc and on docs from before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ThreadContext>,
    /// Who sent it, from the credential (never the body): a person
    /// (`owner` / `user`, whatever the `via`), an app guest (`guest`), or
    /// since 0.46.13 an agent (`agent`, thread-author-agent-v1). None on
    /// K2's own notes and notices, and on agent posts written before
    /// 0.46.13 (so "no author" still reads as the agent). See
    /// [`OverlayDoc::by_person`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<PostAuthor>,
    /// Set on a line K2 collected from an outside agent product (a local
    /// Grok Bot): where it came from and how to draw it. None on every
    /// other doc and on docs from before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<CollectedMeta>,
    /// Set on a line that arrived with a clone (or `k2 thread import`):
    /// where it came from and the originals of every field the import
    /// rewrote. Read-only history. None on every other doc and on docs
    /// from before this field. Never a secret value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<ImportedMeta>,
    /// Chatter only: the `m_…` id of this live message's `msg_deliveries`
    /// receipt (`k2 msg who <id>`). Just the id: sender, via and actor stay
    /// on the receipt. None on every other doc, on a send with no receipt
    /// and on docs written before this field.
    #[serde(default, rename = "deliveryId", skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    /// Kind `handoff` only (prd-agent-secret-handoff-v1 §10.1, H18): a
    /// secret another agent sent, waiting for a person. Names only, never
    /// a value. Answered through `/cli/vault/incoming/decide` (people
    /// only), never the card answer route, so a passport can't take it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<HandoffCardBody>,
    /// File objects riding the message (0.46.1, `thread-attachments-v1`):
    /// workspace-relative pointers with a send-time snapshot, written only
    /// by the daemon after its own checks (`super::attachments`). Never a
    /// copy, never a grant. Empty on every other doc and on older docs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<super::attachments::ThreadAttachment>,
    /// Chatter only (0.46.3): one line for people — the sender's
    /// (`k2 msg --summary`) or derived from the body's first line
    /// (`super::summary`). Redacted like the body. None elsewhere and on
    /// older docs (filled at read time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// `sender` | `derived`.
    #[serde(default, rename = "summarySource", skip_serializing_if = "Option::is_none")]
    pub summary_source: Option<String>,
    /// Kind `changes` only (workbench-v1 B7, 0.46.7): K2's changed-files
    /// card for one agent turn, read from git at the turn's start and end
    /// (never the agent's transcript). `body` carries the plain summary for
    /// renderers that don't draw the card. None on every other doc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<ThreadChanges>,
    /// A mail notice for the people on this Thread (0.46.11): who it's from
    /// and what it's about, kept apart from `body`, which older renderers
    /// show as text and carries no mail words at all (W34). None on every
    /// other doc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<ThreadNotice>,
    /// Kind `approval` only (prd-signed-approvals-v1 S1): a signed approval an
    /// agent asked a person for. Ids and state only, never the payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<super::approval::ApprovalCardBody>,
    /// thread-system-notice-v1 (0.46.15): set on every line K2 itself
    /// writes on a Thread (a delivery that didn't reach the agent, a job or
    /// test guest added, a reminder, a CI monitor, a changes card, a mail
    /// notice, ...), together with `author: {kind: "system", login: "k2"}`
    /// and `from: "k2"`. What it is ([`SystemNotice::kind`]), a stable
    /// [`SystemNotice::code`] and the buttons it offers. `body` keeps K2's
    /// whole text (with its `K2: ` lead where it has one), so an older
    /// client still shows it. Only K2's own code sets it: no post door
    /// reads it from a request (they refuse a `systemNotice` field), and an
    /// import drops it. None on every other doc and on docs from before it.
    #[serde(default, rename = "systemNotice", skip_serializing_if = "Option::is_none")]
    pub system_notice: Option<SystemNotice>,
    /// post-idempotency-v1 (0.46.8): the id the sender's client gave this
    /// post (1–64 of `[A-Za-z0-9_-]`), echoed so its outbox can settle.
    /// Opaque, and only meaningful under the sender's own namespace, so it
    /// goes to every reader. None on posts sent without one.
    #[serde(default, rename = "clientMsgId", skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
    /// thread-message-delete-v1 (0.46.11): the person who sent this post
    /// deleted it (or the server owner did). The doc is a tombstone: no
    /// body, attachments, summary, context or options; the id and seq stay,
    /// so ordering and read cursors still work. False on every other doc.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// When (seconds since the epoch). Set with `deleted`.
    #[serde(default, rename = "deletedAt", skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<i64>,
    /// Who deleted it, from the credential. Set with `deleted`.
    #[serde(default, rename = "deletedBy", skip_serializing_if = "Option::is_none")]
    pub deleted_by: Option<PostAuthor>,
    /// ticket-thread-v1 (0.46.17): the ticket id on every message of a
    /// ticket's discussion (`ticket:<id>`), for search and links. None on
    /// every other doc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// thread-reply-to-v1 (0.46.18): the message or card in this same
    /// Thread that this post replies to, written only by the daemon from
    /// the stored target (`replyTo` on a post). `body` still starts with
    /// the visible `↩ #N <from>:` header and its `> ` quote, so an older
    /// client (and the phone before it reads this) shows the same reply.
    /// None on every other doc and on docs from before it.
    #[serde(default, rename = "replyTo", skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplyTo>,
    /// link-preview-v1 (prd-link-previews-v1 §3): the card for one link in
    /// the sender's own words, fetched once by the sender's side. Cleaned
    /// text and an image *reference* only (`lp:sha256-<hex>`); the JPEG
    /// lives in the overlay store's `link_preview_images` table, read
    /// through `/cli/thread/link-preview-image`. Untrusted sender text: a
    /// receiver always shows the real host from `url`. A tombstone drops
    /// it; an import keeps the text without the image. None on every other
    /// doc and on docs from before it.
    #[serde(default, rename = "linkPreview", skip_serializing_if = "Option::is_none")]
    pub link_preview: Option<super::link_preview::LinkPreview>,
    /// thread-delivery-state-v1 (0.47.5): a person's message that isn't in
    /// the agent's terminal yet, or never got there ([`DocDelivery`]).
    /// Gone once it is typed in, so a message with nothing to say has no
    /// field, like every other doc and those from before it. Everyone who
    /// reads the Thread sees it. A tombstone and an import drop it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<DocDelivery>,
    /// Chatter only: the sender as it was sent, when the daemon showed
    /// another name in `from` (the CLI's reserved default sender, an empty
    /// one or `owner` read as the owner's display name). For audit; no
    /// client shows it. None on every other doc and on docs from before it.
    #[serde(default, rename = "fromRaw", skip_serializing_if = "Option::is_none")]
    pub from_raw: Option<String>,
    /// Chatter only: `system` ([`AUTHOR_SYSTEM`]) on a note the daemon
    /// wrote itself, whose `from` is the product's name, never a person's.
    /// None on every other doc and on docs from before it.
    #[serde(default, rename = "senderKind", skip_serializing_if = "Option::is_none")]
    pub sender_kind: Option<String>,
    /// Chatter only: the id of the API key that sent this line, whose
    /// `from` then says `(via API key <name>)` so a key can label its
    /// lines but never pass as an agent or a person. None on every other
    /// doc and on docs from before it.
    #[serde(default, rename = "apiKeyId", skip_serializing_if = "Option::is_none")]
    pub api_key_id: Option<String>,
}

/// [`OverlayDoc::delivery`]. `state` is an open set (a client shows nothing
/// for one it doesn't know):
/// - [`DELIVERY_HELD_AT_PROMPT`]: the agent has a prompt or a question open
///   on its screen; it goes in when that is answered;
/// - [`DELIVERY_HELD_IN_TURN`]: the agent's pane holds it until its turn
///   ends (written from 0.47.7; clients know it before);
/// - [`DELIVERY_IN_INBOX`]: the agent never took it; it is in the agent's
///   inbox. Final;
/// - [`DELIVERY_FAILED`]: it reached neither. Final.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocDelivery {
    pub state: String,
    /// When that state began: unix **milliseconds** (the doc's own times
    /// are seconds).
    pub since: i64,
    /// Why, for a final state: one short plain sentence in the product's
    /// words, at most [`DELIVERY_REASON_MAX_CHARS`] characters. Never any
    /// of the message's text. Absent when there is nothing to add.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub const DELIVERY_HELD_AT_PROMPT: &str = "held_at_prompt";
pub const DELIVERY_HELD_IN_TURN: &str = "held_in_turn";
pub const DELIVERY_IN_INBOX: &str = "in_inbox";
pub const DELIVERY_FAILED: &str = "failed";
/// The longest [`DocDelivery::reason`], in characters.
pub const DELIVERY_REASON_MAX_CHARS: usize = 200;

impl DocDelivery {
    /// A state that begins now. `reason` is kept on a final state only, on
    /// one line and cut to its length.
    pub fn now(state: &str, reason: Option<&str>) -> Self {
        let mut d = Self { state: state.to_string(), since: chrono::Utc::now().timestamp_millis(), reason: None };
        if d.is_final() {
            let line = reason.unwrap_or("").split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
            let cut = if line.chars().count() > DELIVERY_REASON_MAX_CHARS {
                format!("{}…", line.chars().take(DELIVERY_REASON_MAX_CHARS - 1).collect::<String>().trim_end())
            } else {
                line
            };
            d.reason = Some(cut).filter(|r| !r.is_empty());
        }
        d
    }

    /// Neither changes afterwards: sending again posts a new message.
    pub fn is_final(&self) -> bool {
        matches!(self.state.as_str(), DELIVERY_IN_INBOX | DELIVERY_FAILED)
    }
}

/// [`OverlayDoc::reply_to`]: what a reply points at. `seq` is the target's
/// Thread seq (a card's number is its seq); `card_id` is the card's id when
/// the target is a card (any kind but `text`). A reply to part of the
/// target (rev 2) has `part` and `quote`: the selected words, whitespace
/// squashed to single spaces, which the daemon checked are in the target,
/// so a client can find and highlight them there.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplyTo {
    pub seq: i64,
    #[serde(default, rename = "cardId", skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub part: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}

/// [`SystemNotice::kind`]: something K2 says (a job was added, a reminder fired).
pub const NOTICE_INFO: &str = "info";
/// [`SystemNotice::kind`]: a message may not have reached the agent.
pub const NOTICE_DELIVERY: &str = "delivery";
/// [`SystemNotice::kind`]: something waits on a person (review a proposal).
pub const NOTICE_ACTION: &str = "action";
/// [`NoticeAction::id`]: send the original message again
/// (`POST` [`NOTICE_RESEND_ROUTE`] with the action's `body`).
pub const NOTICE_ACTION_RESEND: &str = "resend";
/// [`NoticeAction::id`]: open the agent's terminal. The client does it
/// itself (no route); `workspace` names the agent's address.
pub const NOTICE_ACTION_OPEN_TERMINAL: &str = "open_terminal";
/// The route a `resend` action posts to.
pub const NOTICE_RESEND_ROUTE: &str = "/cli/thread/resend";
/// [`SystemNotice::code`] of K2's changed-files card (kind `changes`).
pub const NOTICE_CODE_TURN_CHANGES: &str = "turn.changes";
/// [`SystemNotice::code`] of a VIP mail notice (the `notice` card).
pub const NOTICE_CODE_MAIL_VIP: &str = "mail.vip";
/// [`SystemNotice::code`] of the "Imported from ..." line above a Thread
/// that came with a clone (or `k2 thread import`).
pub const NOTICE_CODE_THREAD_IMPORTED: &str = "thread.imported";

/// K2's own notice on a Thread (thread-system-notice-v1). Wire:
/// `systemNotice: {kind, code, actions?}` on the doc.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemNotice {
    /// [`NOTICE_INFO`] | [`NOTICE_DELIVERY`] | [`NOTICE_ACTION`]. A string,
    /// so a later kind still parses (draw it as info).
    pub kind: String,
    /// A stable id for what happened (`delivery.not_taken.never_read_in`,
    /// `job.added`, ...): clients key copy and icons on it, never on `body`.
    pub code: String,
    /// The buttons it offers, in order. Empty on most notices.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NoticeAction>,
    /// What it is about, by name (a job's notice: the job's name), so a
    /// client can group notices without reading the words. Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Who did it, shaped like an action's `doneBy` (`{kind, login,
    /// name?}`, the [`PostAuthor`] kinds): the owner, a login (`user`), an
    /// agent (`login` its handle), or K2 itself (`system`). Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<PostAuthor>,
}

/// One button on a [`SystemNotice`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoticeAction {
    /// [`NOTICE_ACTION_RESEND`] | [`NOTICE_ACTION_OPEN_TERMINAL`] | a later id
    /// (a client hides one it doesn't know).
    pub id: String,
    /// What the button says (`Send again`).
    pub label: String,
    /// A daemon route the client POSTs `body` to. None: the client handles
    /// it itself (`open_terminal`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// The JSON body for `route` (`{thread, doc}` for `resend`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Value>,
    /// `open_terminal`: the agent's address whose terminal to open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Unix seconds the action ran (a `resend` runs once; then the client
    /// shows it done instead of the button). None until then.
    #[serde(default, rename = "doneAt", skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    /// Who pressed it, from the credential.
    #[serde(default, rename = "doneBy", skip_serializing_if = "Option::is_none")]
    pub done_by: Option<PostAuthor>,
}

impl SystemNotice {
    pub fn new(kind: &str, code: &str) -> Self {
        Self { kind: kind.to_string(), code: code.to_string(), actions: Vec::new(), subject: None, actor: None }
    }

    /// The same notice, naming what it is about and who did it.
    pub fn about(mut self, subject: &str, actor: PostAuthor) -> Self {
        self.subject = Some(subject.to_string());
        self.actor = Some(actor);
        self
    }

    /// A [`NOTICE_INFO`] notice.
    pub fn info(code: &str) -> Self {
        Self::new(NOTICE_INFO, code)
    }

    /// A [`NOTICE_DELIVERY`] notice.
    pub fn delivery(code: &str) -> Self {
        Self::new(NOTICE_DELIVERY, code)
    }

    /// A [`NOTICE_ACTION`] notice.
    pub fn action(code: &str) -> Self {
        Self::new(NOTICE_ACTION, code)
    }

    /// Add an "Open its terminal" button for the agent at `workspace`.
    pub fn with_open_terminal(mut self, workspace: &str) -> Self {
        self.actions.push(NoticeAction {
            id: NOTICE_ACTION_OPEN_TERMINAL.to_string(),
            label: "Open its terminal".to_string(),
            route: None,
            body: None,
            workspace: Some(workspace.trim().to_string()),
            done_at: None,
            done_by: None,
        });
        self
    }

    /// The `resend` button, when it has one.
    pub fn resend(&self) -> Option<&NoticeAction> {
        self.actions.iter().find(|a| a.id == NOTICE_ACTION_RESEND)
    }
}

impl NoticeAction {
    /// "Send again" for the notice `doc` on the Thread `thread`.
    pub fn resend(thread: &str, doc: &str) -> Self {
        Self {
            id: NOTICE_ACTION_RESEND.to_string(),
            label: "Send again".to_string(),
            route: Some(NOTICE_RESEND_ROUTE.to_string()),
            body: Some(serde_json::json!({"thread": thread, "doc": doc})),
            workspace: None,
            done_at: None,
            done_by: None,
        }
    }
}

/// A mail notice (0.46.11): plain fields a renderer draws as text, never as
/// Markdown or links (W34). Everything here was sanitized by the mail watcher.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadNotice {
    /// `mail`.
    pub source: String,
    pub inbox: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_name: Option<String>,
    pub from_addr: String,
    /// `DMARC pass`, `this server`.
    pub auth: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// `k2 mail read m_…`.
    pub read_command: String,
    /// The session line reached the agent.
    pub delivered: bool,
    /// Why not, when it didn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The notice's id, for a retry.
    pub notice_id: i64,
}

/// One file in a [`ThreadChanges`] card: relative to the agent's worktree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChangedFile {
    pub file: String,
    #[serde(default)]
    pub old_file: Option<String>,
    /// `added` | `modified` | `deleted` | `renamed` | `untracked`.
    pub status: String,
    #[serde(default)]
    pub additions: Option<u32>,
    #[serde(default)]
    pub deletions: Option<u32>,
}

/// The catalog's `ThreadChanges` (workbench-v1): what one turn changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChanges {
    /// At most [`THREAD_CHANGES_MAX_FILES`], by path; `truncated` past it.
    pub files: Vec<ThreadChangedFile>,
    /// Every file the turn changed.
    pub total: u32,
    pub additions: u32,
    pub deletions: u32,
    /// Commits the agent made during the turn.
    pub commits: u32,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    pub truncated: bool,
}

/// The most files one changes card lists.
pub const THREAD_CHANGES_MAX_FILES: usize = 50;

/// The body of a `handoff` card. `body` on the doc carries a plain line
/// for renderers that don't draw the card (H18).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct HandoffCardBody {
    /// `hd_…`.
    pub delivery_id: String,
    /// The name it lands under.
    pub name: String,
    /// The sender: `sales` (this server) or `sales::rosita.k2.dev`.
    pub from: String,
    /// The sender's server, cross server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// `api_key` | `password` | …
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Why it waits (`not_allowed`, `clash`, `person_given`, …).
    #[serde(default)]
    pub reason: String,
    /// The receiving workspace already has a secret of that name.
    #[serde(default)]
    pub clash: bool,
    /// `pending` | `landed` | `declined` | `expired` | `unsent`
    pub status: String,
    /// After it landed: the `k2v://` reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<PostAuthor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// The receiving workspace's id.
    #[serde(default)]
    pub workspace: String,
    /// The sender's `--ttl` (seconds): the copy is kept that long after it
    /// was sent, then destroyed. Absent: no expiry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<i64>,
    /// How the receiving agent gets it once accepted (`file`, `env`,
    /// `fetch`, `agent`), 2026-10-30. Absent on older cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<String>,
    /// The most its agents may take it as after the accept, with no owner
    /// confirm (accepting is consent, 2026-10-30). Absent on older cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<String>,
}

/// Provenance of an imported Thread line (prd-clone-carries-threads-and-
/// vault-v1 §5.3). Holds the originals of the fields the import rewrote
/// (author, via, from, to), so nothing about the source line is lost.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportedMeta {
    /// The clone (manifest `clone_id`) or export id this line came with.
    pub clone_id: String,
    /// The server it was written on (`rosita.k2.dev`).
    pub source_host: String,
    /// The source workspace's handle (`sales`).
    pub source_handle: String,
    /// The doc id on the source (empty on the divider line).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_doc_id: String,
    /// Unix seconds the line was imported here.
    pub imported_at: i64,
    /// The original `author` (a person's post), before the rewrite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<PostAuthor>,
    /// The original `via`, when the import changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The original `from`, when the import changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The original `to`, when the import changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The original card `answeredBy`, when the import changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<PostAuthor>,
    /// A card that was still open on the source: closed here, with this
    /// note ("carried over: answer on the source").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The "Imported from … on …" line placed above the imported history.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub divider: bool,
}

/// [`CollectedMeta::origin`]: the product's own local chat store (imported).
pub const ORIGIN_STORE: &str = "store";
/// [`CollectedMeta::origin`]: the product's live roster summary (its
/// latest line at one of the daemon's checks).
pub const ORIGIN_ROSTER: &str = "roster";
/// [`CollectedMeta::origin`]: a message K2 sent to the product's agent.
pub const ORIGIN_K2: &str = "k2";
/// [`CollectedMeta::origin`]: a note K2 added (a gap marker).
pub const ORIGIN_SYSTEM: &str = "system";

/// A Thread line K2 collected from an outside agent product (0.46.0: local
/// Grok Bots, address `gb:<name>`). These conversations belong to no
/// workspace: they never wake an agent, never reach a PTY and never
/// federate. Holds chat text only, never a token or a secret value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CollectedMeta {
    /// The product (`grokbot`).
    pub source: String,
    /// [`ORIGIN_STORE`] | [`ORIGIN_ROSTER`] | [`ORIGIN_K2`] | [`ORIGIN_SYSTEM`].
    pub origin: String,
    /// The product's id for the line (dedupe key); `k2-<nonce>` for a K2
    /// send; `gap:<id of the next line>` for a gap marker.
    pub entry_id: String,
    /// `human` | `agent` | `peer` | `system`.
    pub author: String,
    /// When the line was written (ms since epoch), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    /// Sent from K2.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub via_k2: bool,
    /// The text is the product's one-line preview (may be cut short).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview_only: bool,
    /// The line has no text of its own: `body` is a label for readers
    /// (`k2 thread gb:<name>`), and the chat view draws `detail` instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub body_is_label: bool,
    /// Product-specific drawing detail (peer chips, a read-only card, what
    /// to open in the product). Never a secret value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

impl OverlayDoc {
    /// A person's (or an app guest's, or an imported person's) doc: it
    /// carries an `author` that is not an agent's. An agent's doc (the
    /// `agent` author, or no author on a row from before 0.46.13) and K2's
    /// own notes are not.
    pub fn by_person(&self) -> bool {
        self.author.as_ref().is_some_and(|a| !a.is_agent() && !a.is_system())
    }

    /// K2's own line (thread-system-notice-v1): the `system` stamp.
    pub fn by_system(&self) -> bool {
        self.author.as_ref().is_some_and(PostAuthor::is_system)
    }

    /// A settings (action) card: a choice card carrying `choice.action`
    /// (keep-as-mine today; permission cards later). An owner/admin ask: App
    /// guests never see one, neither as a card nor as any fallback text.
    /// A signed-approval card (`approval`) counts too: it is for one person.
    pub fn is_action_card(&self) -> bool {
        self.choice.as_ref().is_some_and(|c| c.action.is_some()) || self.kind == super::approval::KIND
    }

    pub fn text(id: String, from: String, to: String, body: String, via: &str) -> Self {
        Self {
            id,
            kind: "text".to_string(),
            from,
            to: Some(to),
            created_at: now_secs(),
            body: Some(crate::redaction::redact(&body)),
            via: Some(via.to_string()),
            inject: None,
            choice: None,
            secret: None,
            widget: None,
            design: None,
            context: None,
            author: None,
            external: None,
            imported: None,
            delivery_id: None,
            handoff: None,
            attachments: Vec::new(),
            summary: None,
            summary_source: None,
            client_msg_id: None,
            deleted: false,
            deleted_at: None,
            deleted_by: None,
            ticket: None,
            changes: None,
            notice: None,
            approval: None,
            system_notice: None,
            reply_to: None,
            link_preview: None,
            delivery: None,
            from_raw: None,
            sender_kind: None,
            api_key_id: None,
        }
    }

    pub fn choice(
        id: String,
        from: String,
        to: String,
        prompt: String,
        options: Vec<String>,
        allow_custom: bool,
    ) -> Self {
        Self {
            id,
            kind: "choice".to_string(),
            from,
            to: Some(to),
            created_at: now_secs(),
            body: Some(prompt.clone()),
            via: Some("card".to_string()),
            inject: None,
            choice: Some(ChoiceBody {
                prompt,
                options: options
                    .into_iter()
                    .map(|label| ChoiceOption { label })
                    .collect(),
                allow_custom,
                status: "pending".to_string(),
                answer: None,
                answered_by: None,
                answered_at: None,
                expires_at: None,
                action: None,
                closed_as: None,
                close_reason: None,
                meta: None,
                origin: None,
                general: None,
                card_for: None,
            }),
            secret: None,
            widget: None,
            design: None,
            context: None,
            author: None,
            external: None,
            imported: None,
            delivery_id: None,
            handoff: None,
            attachments: Vec::new(),
            summary: None,
            summary_source: None,
            client_msg_id: None,
            deleted: false,
            deleted_at: None,
            deleted_by: None,
            ticket: None,
            changes: None,
            notice: None,
            approval: None,
            system_notice: None,
            reply_to: None,
            link_preview: None,
            delivery: None,
            from_raw: None,
            sender_kind: None,
            api_key_id: None,
        }
    }

    pub fn secret_card(
        id: String,
        from: String,
        to: String,
        name: String,
        prompt: Option<String>,
        proposal: SecretProposal,
    ) -> Self {
        Self {
            id,
            kind: "secret".to_string(),
            from,
            to: Some(to),
            created_at: now_secs(),
            body: prompt.clone(),
            via: Some("card".to_string()),
            inject: None,
            choice: None,
            secret: Some(SecretBody {
                name,
                status: "pending".to_string(),
                prompt,
                scope: proposal.scope,
                hosts: proposal.hosts,
                delivery: proposal.delivery,
                secret_kind: proposal.kind,
                reference: None,
                answered_by: None,
                answered_at: None,
                expires_at: None,
                inject: proposal.inject,
                env_name: proposal.env_name,
                replaces: proposal.replaces,
                once: proposal.once,
                closed_as: None,
                close_reason: None,
                card_for: proposal.card_for,
            }),
            widget: None,
            design: None,
            context: None,
            author: None,
            external: None,
            imported: None,
            delivery_id: None,
            handoff: None,
            attachments: Vec::new(),
            summary: None,
            summary_source: None,
            client_msg_id: None,
            deleted: false,
            deleted_at: None,
            deleted_by: None,
            ticket: None,
            changes: None,
            notice: None,
            approval: None,
            system_notice: None,
            reply_to: None,
            link_preview: None,
            delivery: None,
            from_raw: None,
            sender_kind: None,
            api_key_id: None,
        }
    }

    pub fn chatter(
        id: String,
        from: String,
        to: String,
        body: String,
        via: &str,
        inject: &str,
    ) -> Self {
        Self {
            id,
            kind: "chatter".to_string(),
            from,
            to: Some(to),
            created_at: now_secs(),
            body: Some(crate::redaction::redact(&body)),
            via: Some(via.to_string()),
            inject: Some(inject.to_string()),
            choice: None,
            secret: None,
            widget: None,
            design: None,
            context: None,
            author: None,
            external: None,
            imported: None,
            delivery_id: None,
            handoff: None,
            attachments: Vec::new(),
            summary: None,
            summary_source: None,
            client_msg_id: None,
            deleted: false,
            deleted_at: None,
            deleted_by: None,
            ticket: None,
            changes: None,
            notice: None,
            approval: None,
            system_notice: None,
            reply_to: None,
            link_preview: None,
            delivery: None,
            from_raw: None,
            sender_kind: None,
            api_key_id: None,
        }
    }

    /// A `handoff` card (H18). `body` is the plain line older renderers show.
    /// K2's changed-files card for one turn (workbench-v1 B7).
    /// It is K2's own line (thread-system-notice-v1): from `k2`, the
    /// `system` stamp and `notice`.
    pub fn system_text(id: String, to: String, body: String, via: &str, notice: SystemNotice) -> Self {
        let mut doc = Self::text(id, "k2".to_string(), to, body, via);
        doc.author = Some(PostAuthor::system());
        doc.system_notice = Some(notice);
        doc
    }

    pub fn changes_card(id: String, from: String, to: String, body: String, changes: ThreadChanges) -> Self {
        let mut doc = Self::text(id, from, to, body, "k2");
        doc.kind = "changes".to_string();
        doc.changes = Some(changes);
        // K2's card, read from git (thread-system-notice-v1).
        doc.author = Some(PostAuthor::system());
        doc.system_notice = Some(SystemNotice::info(NOTICE_CODE_TURN_CHANGES));
        doc
    }

    /// A mail notice. `body` is the plain fallback an older renderer shows;
    /// it carries the sender's address and nothing else from the mail.
    pub fn mail_notice_card(id: String, to: String, body: String, notice: ThreadNotice) -> Self {
        let mut doc = Self::system_text(id, to, body, "k2", SystemNotice::info(NOTICE_CODE_MAIL_VIP));
        doc.notice = Some(notice);
        doc
    }

    pub fn handoff_card(id: String, from: String, to: String, body: String, card: HandoffCardBody) -> Self {
        Self {
            id,
            kind: "handoff".to_string(),
            from,
            to: Some(to),
            created_at: now_secs(),
            body: Some(crate::redaction::redact(&body)),
            via: Some("card".to_string()),
            inject: None,
            choice: None,
            secret: None,
            widget: None,
            design: None,
            context: None,
            author: None,
            external: None,
            imported: None,
            delivery_id: None,
            handoff: Some(card),
            attachments: Vec::new(),
            summary: None,
            summary_source: None,
            client_msg_id: None,
            deleted: false,
            deleted_at: None,
            deleted_by: None,
            ticket: None,
            changes: None,
            notice: None,
            approval: None,
            system_notice: None,
            reply_to: None,
            link_preview: None,
            delivery: None,
            from_raw: None,
            sender_kind: None,
            api_key_id: None,
        }
    }

    pub fn is_pending_handoff(&self) -> bool {
        self.kind == "handoff" && self.handoff.as_ref().is_some_and(|h| h.status == "pending")
    }

    pub fn is_pending_choice(&self) -> bool {
        self.kind == "choice"
            && self
                .choice
                .as_ref()
                .is_some_and(|c| c.status == "pending")
    }

    /// A pending card whose `expiresAt` has passed (`now` in unix seconds).
    pub fn is_due(&self, now: i64) -> bool {
        let at = if self.is_pending_choice() {
            self.choice.as_ref().and_then(|c| c.expires_at)
        } else if self.is_pending_secret() {
            self.secret.as_ref().and_then(|s| s.expires_at)
        } else {
            None
        };
        at.is_some_and(|t| t <= now)
    }

    pub fn is_pending_secret(&self) -> bool {
        self.kind == "secret"
            && self
                .secret
                .as_ref()
                .is_some_and(|s| s.status == "pending")
    }

    /// thread-message-delete-v1: this doc as a tombstone. Everything the
    /// person wrote or attached goes (body, inject, attachments, context,
    /// summary, options, the widget and design origins); what places it
    /// stays (id, kind, from, to, created_at, via, author), so the Thread
    /// keeps its order and a viewer can still say whose message it was.
    pub fn tombstone(&self, at: i64, by: PostAuthor) -> Self {
        Self {
            id: self.id.clone(),
            kind: self.kind.clone(),
            from: self.from.clone(),
            to: self.to.clone(),
            created_at: self.created_at,
            body: None,
            via: self.via.clone(),
            inject: None,
            choice: None,
            secret: None,
            widget: None,
            design: None,
            context: None,
            author: self.author.clone(),
            external: None,
            imported: None,
            delivery_id: None,
            handoff: None,
            attachments: Vec::new(),
            summary: None,
            summary_source: None,
            changes: None,
            notice: None,
            approval: None,
            system_notice: None,
            reply_to: None,
            from_raw: self.from_raw.clone(),
            sender_kind: self.sender_kind.clone(),
            api_key_id: self.api_key_id.clone(),
            client_msg_id: self.client_msg_id.clone(),
            deleted: true,
            deleted_at: Some(at),
            deleted_by: Some(by),
            ticket: self.ticket.clone(),
            link_preview: None,
            delivery: None,
        }
    }
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A collection pointer plus the resolved body (GET snapshot item).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OverlayItem {
    pub collection: String,
    pub seq: i64,
    pub id: String,
    pub doc: OverlayDoc,
    /// Named conversation this pointer belongs to (`chatterlog` is empty).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
}

/// One collection index write (WS frame source).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayLink {
    pub collection: &'static str,
    pub conversation_id: Option<String>,
    pub seq: i64,
    pub id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn widget_origin_round_trips_and_old_docs_still_parse() {
        let mut d = OverlayDoc::text("i".into(), "alice".into(), "k2/1".into(), "hi".into(), "compose");
        assert!(!serde_json::to_string(&d).expect("json").contains("widget"), "absent field is not written");
        d.widget = Some(WidgetOrigin { widget: "Agent Arcade".into(), garden: "g-test0001".into() });
        let s = serde_json::to_string(&d).expect("json");
        assert!(s.contains(r#""widget":{"widget":"Agent Arcade","garden":"g-test0001"}"#), "{s}");
        assert_eq!(serde_json::from_str::<OverlayDoc>(&s).expect("parse"), d);
        let old = r#"{"id":"i","kind":"text","from":"alice","to":"k2/1","created_at":1,"body":"hi","via":"compose"}"#;
        assert_eq!(serde_json::from_str::<OverlayDoc>(old).expect("old doc").widget, None);
    }

    #[test]
    fn post_author_round_trips_and_old_docs_still_parse() {
        let mut d = OverlayDoc::text("i".into(), "alice".into(), "k2/1".into(), "hi".into(), "compose");
        let plain = serde_json::to_string(&d).expect("json");
        assert!(!plain.contains("author"), "absent author is not written: {plain}");
        d.author = Some(PostAuthor::user("  alice "));
        let s = serde_json::to_string(&d).expect("json");
        assert!(s.contains(r#""author":{"kind":"user","login":"alice"}"#), "{s}");
        // Every field the Companion reads keeps its name and value.
        let v: serde_json::Value = serde_json::from_str(&s).expect("value");
        assert_eq!(v["from"], "alice");
        assert_eq!(v["via"], "compose");
        assert_eq!(v["kind"], "text");
        assert_eq!(serde_json::from_str::<OverlayDoc>(&s).expect("parse"), d);
        let old = r#"{"id":"i","kind":"text","from":"alice","to":"k2/1","created_at":1,"body":"hi","via":"compose"}"#;
        assert_eq!(serde_json::from_str::<OverlayDoc>(old).expect("old doc").author, None);
        let later = r#"{"id":"i","kind":"text","from":"x","created_at":1,"author":{"kind":"robot","login":"x"}}"#;
        assert_eq!(
            serde_json::from_str::<OverlayDoc>(later).expect("later kind").author,
            Some(PostAuthor { kind: "robot".into(), login: "x".into(), name: None })
        );
        assert_eq!(PostAuthor::owner(), PostAuthor { kind: "owner".into(), login: "owner".into(), name: None });
        assert_eq!(PostAuthor::guest("g1"), PostAuthor { kind: "guest".into(), login: "g1".into(), name: None });
        // A post's author never carries a name (its `from` already does).
        assert!(!serde_json::to_string(&PostAuthor::owner()).unwrap().contains("name"));
    }

    /// The owner's display name rides an owner `answeredBy`, so viewers can
    /// say "Rosita" instead of "owner"; the unset default carries none.
    #[test]
    fn owner_answered_by_carries_the_display_name() {
        let a = PostAuthor::owner_named("  Rosita Long ");
        assert_eq!((a.kind.as_str(), a.login.as_str(), a.name.as_deref()), ("owner", "owner", Some("Rosita Long")));
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::json!({"kind": "owner", "login": "owner", "name": "Rosita Long"})
        );
        assert_eq!(PostAuthor::owner_named("owner"), PostAuthor::owner(), "the unset default names nobody");
        assert_eq!(PostAuthor::owner_named("  "), PostAuthor::owner());
        let back: PostAuthor = serde_json::from_str(r#"{"kind":"owner","login":"owner","name":"Rosita"}"#).unwrap();
        assert_eq!(back.name.as_deref(), Some("Rosita"));
        let old: PostAuthor = serde_json::from_str(r#"{"kind":"owner","login":"owner"}"#).unwrap();
        assert_eq!(old, PostAuthor::owner(), "older cards still parse");
    }

    #[test]
    fn card_answered_by_round_trips_and_old_cards_still_parse() {
        let mut d = OverlayDoc::choice("c".into(), "k2".into(), "k2/1".into(), "Ship?".into(), vec!["Go".into()], false);
        let plain = serde_json::to_string(&d).expect("json");
        assert!(!plain.contains("answeredBy") && !plain.contains("answeredAt"), "pending card writes neither: {plain}");
        let c = d.choice.as_mut().expect("choice");
        c.status = "answered".into();
        c.answer = Some("Go".into());
        c.answered_by = Some(PostAuthor::guest("g1"));
        c.answered_at = Some(42);
        let s = serde_json::to_string(&d).expect("json");
        assert!(s.contains(r#""answeredBy":{"kind":"guest","login":"g1"}"#), "{s}");
        assert!(s.contains(r#""answeredAt":42"#), "{s}");
        assert_eq!(serde_json::from_str::<OverlayDoc>(&s).expect("parse"), d);
        let old = r#"{"id":"c","kind":"choice","from":"k2","created_at":1,"choice":{"prompt":"?","options":[{"label":"Go"}],"allow_custom":false,"status":"answered","answer":"Go"}}"#;
        let old = serde_json::from_str::<OverlayDoc>(old).expect("old card");
        let oc = old.choice.expect("choice");
        assert_eq!((oc.answered_by, oc.answered_at), (None, None));
        let old_secret = r#"{"id":"s","kind":"secret","from":"k2","created_at":1,"secret":{"name":"T","status":"set"}}"#;
        let os = serde_json::from_str::<OverlayDoc>(old_secret).expect("old secret").secret.expect("secret");
        assert_eq!((os.answered_by, os.answered_at), (None, None));
    }

    #[test]
    fn widget_origin_parse_checks_shape_and_length() {
        let ok = WidgetOrigin::parse(&json!({"widget": "  Agent Arcade ", "garden": "g-test0001"})).expect("ok");
        assert_eq!(ok, WidgetOrigin { widget: "Agent Arcade".into(), garden: "g-test0001".into() });
        for bad in [
            json!({"widget": "A"}),
            json!({"garden": "g"}),
            json!({"widget": "", "garden": "g"}),
            json!({"widget": "A", "garden": "   "}),
            json!({"widget": "A\u{0007}", "garden": "g"}),
            json!({"widget": "x".repeat(81), "garden": "g"}),
            json!({"widget": "A", "garden": "g", "extra": 1}),
            json!({"widget": 3, "garden": "g"}),
            json!("Agent Arcade"),
        ] {
            assert!(WidgetOrigin::parse(&bad).is_err(), "{bad}");
        }
        assert!(WidgetOrigin::parse(&json!({"widget": "x".repeat(80), "garden": "g"})).is_ok());
    }

    #[test]
    fn widget_origin_claim_takes_placement_and_hash_together() {
        let (o, c) = WidgetOrigin::parse_claim(&json!({"widget": "board", "garden": "g-1"})).expect("label only");
        assert_eq!(o, WidgetOrigin { widget: "board".into(), garden: "g-1".into() });
        assert_eq!(c, None);
        let (o, c) =
            WidgetOrigin::parse_claim(&json!({"widget": "board", "garden": "g-1", "placement": " b1 ", "hash": "ab12"}))
                .expect("with claim");
        assert_eq!(o, WidgetOrigin { widget: "board".into(), garden: "g-1".into() });
        assert_eq!(c, Some(WidgetPlacementClaim { placement: "b1".into(), hash: "ab12".into() }));
        for bad in [
            json!({"widget": "board", "garden": "g-1", "placement": "b1"}),
            json!({"widget": "board", "garden": "g-1", "hash": "ab12"}),
            json!({"widget": "board", "garden": "g-1", "placement": "", "hash": "ab12"}),
            json!({"widget": "board", "garden": "g-1", "placement": "b1", "hash": "../x"}),
            json!({"widget": "board", "garden": "g-1", "placement": 1, "hash": "ab12"}),
            json!({"widget": "board", "garden": "g-1", "placement": "b1", "hash": "ab12", "x": 1}),
            json!("board"),
        ] {
            assert!(WidgetOrigin::parse_claim(&bad).is_err(), "{bad}");
        }
    }
}
