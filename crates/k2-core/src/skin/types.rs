use serde::{Deserialize, Serialize};

use super::{RoomPathScope, RoomPaths, RoomPolicy};

// ── Types ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinPrincipal {
    pub id: String,
    pub username: String,
    pub created_at: i64,
    #[serde(default)]
    pub default_rooms: Vec<String>,
    #[serde(default)]
    pub default_room_handles: Vec<String>,
    /// True when a K2-login password is set. Never the hash.
    #[serde(default)]
    pub has_password: bool,
    /// Assigned skin role id. `None` = unassigned (I6 Thread-only).
    #[serde(default)]
    pub role_id: Option<String>,
    /// Assigned skin role name. `None` when unassigned.
    #[serde(default)]
    pub role_name: Option<String>,
    /// Optional guest email. Serialized `null` when unset. Not a username.
    #[serde(default)]
    pub email: Option<String>,
    /// Optional guest full name. Serialized `null` when unset. Not a username.
    /// Owner-only writes sanitize via `sanitize_owner_display_name` (cap 64).
    #[serde(default)]
    pub full_name: Option<String>,
    /// Owner-only mark: this guest principal is the agent of one workspace
    /// (`projects.id`). Its brokered db calls stamp actor kind `agent`.
    /// `None` = a person (actor kind `guest`).
    #[serde(default)]
    pub agent_workspace: Option<String>,
    /// Display only: live handle of `agent_workspace` (skip when gone).
    #[serde(default)]
    pub agent_handle: Option<String>,
}

/// Per-room functions on the wire: `{handle, caps, folders?}`. `folders`
/// is the role line's path scope (room-scope R3); absent = the whole room.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinRoomAccess {
    pub handle: String,
    pub caps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<RoomPathScope>,
}

/// Named bundle of per-room functions for Skin Access guests (not Connect roles).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinRole {
    pub id: String,
    pub name: String,
    /// Union of caps across rooms (display / naive SPA).
    pub caps: Vec<String>,
    /// Stored ACL: `projects.id` UUIDs. Empty = Thread dark.
    #[serde(default)]
    pub rooms: Vec<String>,
    /// Display-only, resolved live from `projects.handle`. Skip missing.
    #[serde(default)]
    pub room_handles: Vec<String>,
    /// Per-room functions. Handle is live; skip missing projects.
    #[serde(default)]
    pub room_access: Vec<SkinRoomAccess>,
    pub created_at: i64,
    /// App this role belongs to. `None` = host-wide (every existing row).
    #[serde(default)]
    pub app_id: Option<String>,
    /// SSOT map `project_id → caps[]`. Not on the wire.
    #[serde(skip)]
    pub room_policy: RoomPolicy,
    /// `project_id → folders` (room-scope R3). Not on the wire as a map:
    /// each `room_access` line carries its own `folders`.
    #[serde(skip)]
    pub room_paths: RoomPaths,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinTokenMeta {
    pub id: String,
    /// Platform label (`session=0`) or session stamp username (`session=1`).
    pub name: String,
    /// Display prefix (`k2skn_…ab12`). Never the secret.
    pub prefix: String,
    pub caps: Vec<String>,
    /// Stored ACL: `projects.id` UUIDs.
    #[serde(default)]
    pub rooms: Vec<String>,
    /// Display-only, resolved live from `projects.handle`. Skip missing.
    #[serde(default)]
    pub room_handles: Vec<String>,
    /// Per-room functions (session snapshot). Empty on platform tokens.
    #[serde(default)]
    pub room_access: Vec<SkinRoomAccess>,
    pub created_at: i64,
    pub revoked_at: Option<i64>,
}

/// One workspace a skin pass may Thread. Wire `{handle, projectId,
/// displayName, color, image}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkinAgent {
    pub handle: String,
    pub project_id: String,
    /// Guest-facing label. Handle stays the id.
    pub display_name: String,
    /// The agent's color, `#rrggbb` (0.45.5). `None` only for a row read
    /// before the color was known.
    #[serde(default)]
    pub color: Option<String>,
    /// The agent's picture as a PNG/JPEG/WebP/GIF data URL, or `None` (no
    /// picture, or one an App is never sent: SVG, oversize). 0.45.5.
    #[serde(default)]
    pub image: Option<String>,
}

/// Who, beyond the actor label, made an App guest (agent-app-users S2).
#[derive(Debug, Clone, Copy, Default)]
pub struct AddedBy<'a> {
    /// The workspace whose agent added the guest: its creator stamp
    /// ([`super::creators`]) is written in the same transaction as the principal
    /// and its grant, so there is never a moment when the guest exists
    /// unstamped (read as the owner's). It is also tied to that workspace
    /// (`created`, [`super::ties`]) in the same transaction.
    pub agent_workspace: Option<&'a str>,
    /// The workspace of the App whose App key made the guest: tied to it
    /// (`app_key`, Q3), no creator stamp.
    pub app_key_workspace: Option<&'a str>,
    /// The workspace whose agent this login is (a hire's App login, named
    /// after that agent's handle by default): that workspace's handle is
    /// allowed as the name ([`super::creators::reserved_for_everyone`]).
    pub own_login_of: Option<&'a str>,
}
