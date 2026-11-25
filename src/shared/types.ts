/** Shape of the trpc bridge exposed via contextBridge in the preload script */
export interface TrpcApi {
  invoke: (type: 'query' | 'mutation', path: string, input: unknown) => Promise<unknown>
  subscribe: (
    path: string,
    input: unknown,
    callbacks: {
      onData: (data: unknown) => void
      onError: (error: { message: string; code: string }) => void
      onComplete: () => void
    }
  ) => () => void
}

/** Context menu item shape */
export interface ContextMenuItem {
  id: string
  label: string
  type?: string
  enabled?: boolean
}

/** Terminal zoom IPC listeners */
export interface TerminalZoomApi {
  onZoomIn: (callback: () => void) => () => void
  onZoomOut: (callback: () => void) => () => void
  onZoomReset: (callback: () => void) => () => void
}

/** Full window.api shape exposed by the preload script */
export interface WindowApi {
  trpc: TrpcApi
  showContextMenu: (items: ContextMenuItem[]) => Promise<string | null>
  terminalZoom: TerminalZoomApi
}

/**
 * Re-export path for AppRouter type.
 * Import directly from the router module for type inference:
 *
 *   import type { AppRouter } from '../../main/lib/trpc/router'
 *
 * This file exists so renderer code can import shared interfaces
 * without pulling in main-process Node.js code at runtime.
 */
export type { WindowApi as WindowApiType, TrpcApi as TrpcApiType }

// ── Backend settings types (mirrors Rust AppSettings) ─────────────────

export interface TerminalSettingsBackend {
  fontFamily: string
  fontSize: number
  cursorStyle: 'bar' | 'block' | 'underline'
  scrollback: number
  naturalTextEditing: boolean
  /** k2-ptyd (P67): `on` = agents keep running through daemon updates and
   *  restarts. Absent/`off`/`auto` = off (0.46.4 opt-in). */
  ptyd?: 'on' | 'off' | 'auto'
}

export interface TimerSettingsBackend {
  visible: boolean
  skipMemo: boolean
  timezone: string
  // NOTE: the daemon's Rust TimerSettings still serializes legacy
  // countdown fields (countdownEnabled/countdownTheme/customThemes);
  // the renderer ignores them since the countdown feature was removed
  // (stopwatch rework, presence/multiplayer S0).
}

/** Matches Rust `AppSettings` (camelCase via serde rename) */
/** Wire values of `app_settings.connect_login_ingress` (S1). */
export type ConnectLoginIngress = 'edge' | 'any' | 'off'

export interface AppSettingsResponse {
  terminal: TerminalSettingsBackend
  keybindings: Record<string, string>
  projectSettings: Record<string, Record<string, string>>
  focusGroupsEnabled: boolean
  activeFocusGroupId: string | null
  sidebarCollapsed: boolean
  leftPanelOpen: boolean
  rightPanelOpen: boolean
  leftPanelActiveTab: string
  rightPanelActiveTab: string
  leftPanelTabs: string[]
  rightPanelTabs: string[]
  defaultAgent: string
  /** 0.46.13: the server's default model per harness (`claude` → `opus`);
   *  absent while none is set. Owner or Admin to change. */
  defaultModels?: Record<string, string>
  timer: TimerSettingsBackend
  /** Always true — agentic systems are GA; kept for settings.json wire compat. */
  agenticSystemsEnabled: boolean
  lastActiveProjectId: string | null
  lastActiveWorkspaceId: string | null
  editor: EditorSettingsBackend
  // Optional: the daemon's `/cli/settings/get` includes this flag, but
  // older snapshots / partial responses may omit it. Read defensively.
  keepDaemonOnQuit?: boolean
  // P1.C — how long (hours) a workspace stays in the Active Bar after the
  // user last interacted with it (rule 2). Optional: older settings.json
  // snapshots omit it, so readers default to 24. Persisted via the
  // daemon's deep-merge of `settings.json` (no Rust struct field needed —
  // the JSON store keeps unknown keys verbatim).
  activeWindowHours?: number
  // "Your display name" — the name K2 agents recognize the OWNER by.
  // Resolved server-side as the composer `from` attribution (the
  // daemon NEVER reads `from` from the request body, D3). Optional +
  // nullable: older snapshots omit it and the Rust field is
  // `Option<String>` (serializes to `null` when unset), so readers
  // treat unset/null/blank as "owner".
  ownerDisplayName?: string | null
  // Composer 1c (D4) — per-host opt-in that lets a CONNECT-USER instruct
  // agents via the composer route. The OWNER is always allowed regardless;
  // this gates ONLY remote multi-user instruction and DEFAULTS OFF (the
  // route instructs an agent running --dangerously-skip-permissions). The
  // renderer hides the composer when this is off on a remote host, but the
  // daemon enforces the gate server-side (renderer-hide is defense-in-depth).
  // Optional: older snapshots omit it → readers treat absent as false.
  allowRemoteInstruct?: boolean
  // DNS K1 — per-host opt-in that lets agents manage DNS records.
  // DEFAULTS OFF (deny-by-default). Optional: older snapshots omit it →
  // readers treat absent as false.
  dnsManageEnabled?: boolean
  // C1 (0.40.45) — per-host opt-in that lets agents add/remove connections.
  // DEFAULTS OFF (deny-by-default). Optional: older snapshots omit it →
  // readers treat absent as false. Owner always may manage connections.
  agentsCanCreateConnections?: boolean
  // PRD connect-login-edge-only S1 — where password sign-in
  // (`POST /cli/auth/login`) is answered on TUNNEL ingress:
  //   'edge' (default) — only requests attested by a K2 first-party edge
  //   'any'            — any client (pre-0.40.144 behaviour; self-hosters
  //                      not behind the K2 edge)
  //   'off'            — never on the tunnel (local/LAN + tokens still work)
  // Owner/Admin-only to write (REMOTE_ACCESS_KEYS). Optional: older
  // snapshots omit it → readers treat absent as 'edge'.
  connectLoginIngress?: ConnectLoginIngress
  // PRD boot-status-ghost (0.46.3): what strangers see on `/boot-status`,
  // 'compat' | 'ghost'. Absent = the release default (compat in 0.46.3).
  // Owner/Admin-only to write (REMOTE_ACCESS_KEYS).
  bootStatusPublic?: 'compat' | 'ghost' | null
  // Federation (0.40.14+) — whether cross-server messaging is enabled on
  // this host. Optional: older snapshots omit it → readers treat absent
  // as false (the store reads it with `?? false`).
  federationEnabled?: boolean
  // K2 compute nodes preview (prd-k2-compute-nodes-v1 CN30) — Owner-only.
  // While off every /cli/compute/* route 404s `compute_disabled`. Optional:
  // older snapshots omit it → readers treat absent as false.
  computePreview?: boolean
  // The control-host fallback switch (Owner-only, default off): on, each
  // control endpoint's k5 twin is tried when its k2 host fails to connect.
  // Optional: older snapshots omit it, read as false.
  controlHostFallback?: boolean
  // CI on K2 Compute preview (0.46.17 Settings → Compute row): `k2 ci`, node
  // rosters, lanes, seats. Owner-only; needs computePreview on too. Optional:
  // older snapshots omit it → readers treat absent as false.
  ciPreview?: boolean
  // Voice rooms previews (prd-k2-voice-rooms-v1), Owner-only, default off:
  // the K2 Admin Space + rooms, and voice through the tunnel. Optional:
  // an older daemon omits them → readers treat absent as false.
  voiceRoomsPreview?: boolean
  videoRoomsPreview?: boolean
  /** Board files preview. Dogfood only: doesn't turn on for customers until held edits survive a restart. */
  boardFilePreview?: boolean
  /** The Org Chart (prd-org-chart-v1): the tab, orgs and the daily bulletin. Off by default; Owner/Admin. */
  orgChart?: boolean
  /** The Org Chart's night, in the owner's timezone ("HH:MM"). Owner/Admin. */
  orgChartNight?: { runAt: string; lastCallAt: string; dayStartsAt: string }
  voiceTunnelPreview?: boolean
  // How many voice rooms this server hosts (0–10, default 1). Owner/Admin.
  voiceRoomsCount?: number
  // How compute auto-placement ranks nodes (prd-compute-auto-placement-v1):
  // `v2` (default) or `v1`. Owner-only; `k2 compute placement v1|v2`.
  computePlacement?: 'v1' | 'v2'
  // Apps (beta) — the App runtime switch (Settings → Apps → This server),
  // Owner-only, default ON since 0.46.3. 0.46.2 and older daemons answered
  // `appsPreview` instead (default off). See `appsSwitchFrom`.
  apps?: boolean
  appsPreview?: boolean
  // The unwalled process engine (Owner-only opt-in, default off).
  appsProcessEngine?: boolean
  // 0.46.3: K2 prepares the box for walled Apps by itself through the
  // owner's root helper (Owner-only; default off until reviewed).
  appsAutoPrepare?: boolean
  // 0.40.43 (1c) — public /v1 API master switch (K2 Connect → Enable
  // public API). ORed with the K2_API env flag server-side and checked
  // per request, so flipping it needs NO daemon restart. Owner/Admin-only
  // to write (the daemon 403s a Member touching it). Optional: older
  // snapshots omit it → readers treat absent as false (surface dark).
  apiEnabled?: boolean
  // F4 — play a soft chime when an agent finishes while its pane isn't
  // being watched (the unseen-done fire; see completion-sound.ts).
  // Backed by typed `AppSettings.completion_sound_enabled`. Optional:
  // older snapshots omit it → readers treat absent as true (default ON).
  completionSoundEnabled?: boolean
  // 0.46.1 — completion chime loudness 0–100 (50 = the pre-0.46.1 level)
  // and which built-in chime plays (`chime` | `soft` | `pop` | `ding` |
  // `tick`). Typed `AppSettings.completion_sound_{volume,}` in k2-core.
  // Optional: older daemons omit them → readers use 50 / `chime`.
  completionSoundVolume?: number
  completionSound?: string
  // Style System P3 — the persisted Style selection. Backed by the typed
  // Rust `StyleSettings` struct in k2-core/app_settings.rs (a typed field
  // is REQUIRED there: AppSettings round-trips through serde and drops
  // unknown keys). Optional: daemons older than the style arc omit it →
  // readers fall back to the Square/charcoal/dark defaults.
  style?: StyleSettingsBackend
}

/** Matches Rust `StyleSettings` (camelCase via serde rename).
 *  `scheme` is the user's MODE ('dark' | 'light' | 'auto') — 'auto'
 *  resolution against the OS appearance happens renderer-side.
 *  `gaps` is '' (the style's base density) or one of the style's
 *  declared gap presets (e.g. 'regular' / 'spacious'). */
export interface StyleSettingsBackend {
  id: string
  palette: string
  scheme: string
  gaps: string
}

export interface EditorSettingsBackend {
  tabSize: number
  wordWrap: boolean
  showWhitespace: boolean
  fontSize: number
  indentGuides: boolean
  foldGutter: boolean
  autocomplete: boolean
  bracketMatching: boolean
  lineNumbers: boolean
  highlightActiveLine: boolean
  // Phase 6
  stickyScroll: boolean
  minimap: boolean
  // Phase 7
  theme: string
  fontFamily: string
  fontLigatures: boolean
  cursorStyle: 'bar' | 'block' | 'underline'
  cursorBlink: boolean
  // Phase 8
  scrollPastEnd: boolean
  scrollbarAnnotations: boolean
  diffStyle: 'gutter' | 'inline'
  formatOnSave: boolean
  vimMode: boolean
}

export type EditorThemeId = 'follow-app' | 'k2-dark' | 'one-dark' | 'dracula' | 'nord' | 'github-dark' | 'gruvbox-dark' | 'ayu-mirage' | 'parchment'
