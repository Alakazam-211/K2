import { create } from 'zustand'
import { effectiveKeybinding } from '@shared/hotkeys'
import { isMacPlatform } from '@/lib/desktop-chrome'
import type { ConnectLoginIngress, EditorSettingsBackend, StyleSettingsBackend } from '@shared/types'

/** S1: coerce the daemon echo to a known mode; absent/unknown → 'edge'
 *  (the daemon default). Exported for the Settings row + tests. */
export function normalizeConnectLoginIngress(raw: unknown): ConnectLoginIngress {
  return raw === 'any' || raw === 'off' ? raw : 'edge'
}
/** What strangers see on `/boot-status` (PRD boot-status-ghost). Absent =
 *  the release default, `compat` in 0.46.3. */
export type BootStatusPublic = 'compat' | 'ghost'
export function normalizeBootStatusPublic(raw: unknown): BootStatusPublic {
  return raw === 'ghost' ? 'ghost' : 'compat'
}
// Style System — live selection is per-client view state in style.ts
// (localStorage SSOT). settings.ts only keeps a convenience mirror of
// the selection for the settings store shape; it must NEVER POST style
// to the daemon or restamp from a daemon read-back after migration.
// One-way import (style.ts must never import us).
import {
  markStyleMigrated,
  migrateStyleFromDaemon,
  styleSelectionToBackend,
  useStyleStore,
} from '@/stores/style'
import { parseSchemeMode } from '@/lib/style-resolve'
import {
  normalizeNewAgentView,
  readNewAgentView,
  writeNewAgentView,
  type NewAgentViewPref,
} from '@/components/SessionView/sessionViewTab'
import {
  normalizeThreadTextWidth,
  readThreadTextWidth,
  writeThreadTextWidth,
  type ThreadTextWidthPref,
} from '@/components/SessionView/threadTextWidth'
import { readLinkPreviewsSend, writeLinkPreviewsSend } from '@/lib/link-preview-setting'
// Phase 2 Unit 7a — settings live in the daemon; renderer hits
// `/cli/settings/{get,update,reset}` directly. The Tauri `settings_*`
// proxy commands still exist (back-compat for any caller not yet
// migrated) but the renderer prefers the daemon-direct path.
import {
  settingsGet,
  settingsUpdate,
  settingsReset,
} from '@/lib/daemon-settings'
// #625 — re-fetch settings against the NEW host on a host switch so the
// client is a pure view of the active host's daemon. Style is NOT part
// of that view — host switch must not change appearance.
import { onActiveHostChange } from '@/stores/connect-host'
import { onDaemonConnected } from '@/lib/daemon-reconnect'
import { setControlHostFallback } from '@/lib/control-hosts'
import { routeSettingsOpen } from '@/components/Settings/settings-open-route'
import { effectiveKeybindings, followKeybindings, keybindingsFrom, saveKeybindings } from '@/lib/local-keybindings'
import {
  clampCompletionSoundVolume,
  normalizeCompletionSound,
  DEFAULT_COMPLETION_SOUND,
  DEFAULT_COMPLETION_SOUND_VOLUME,
  type CompletionSoundId,
} from '@/lib/completion-sound-options'

// NOTE the naming collision: 'projects' is the LEGACY workspaces section
// (label "Workspaces" — ProjectsSection.tsx); 'project-groups' is the
// Projects-V1 groups section (label "Projects" — Projects/ProjectSettings).
export type SettingsSection =
  | 'general'
  /** Settings → LLMs → Token Usage (daily token charts). Third leaf of the
   *  LLMs group from 0.45.7; before, a top-level page. */
  | 'token-usage'
  | 'styles'
  | 'terminal'
  | 'code-editor'
  | 'editors'
  /** Settings → LLMs → LLMs (default agent, launch bar, presets, CLI
   *  install). The LLMs group's first leaf from 0.45.7, so
   *  `openSettings('agents')` still lands on the LLMs group. */
  | 'agents'
  /** Settings → LLMs → Tokens (this server's subscriptions and API tokens:
   *  server default, switching, Sign in again, per-token usage). Its own
   *  page from 0.45.7; before, the right half of the LLMs page. */
  | 'llm-tokens'
  /** @deprecated Split into `editors` + `agents`; kept so old deep-links still resolve. */
  | 'editors-agents'
  | 'keybindings'
  | 'projects'
  | 'project-groups'
  /** Settings → Tickets (0.45.4): server ticket rules + the person's landing tab. */
  | 'tickets'
  /** Settings → Notifications (0.45.5, prd-thread-push-notifications-v1 §9):
   *  your phone pushes, workspace defaults, people. Needs `thread-push-v1`. */
  | 'notifications'
  /** Settings → Getting started (plan-getting-started-settings-v1): start
   *  the setup list again, and Kessel on a server already in use. */
  | 'getting-started'
  /** Settings → Gardens → Gardens (this computer's Zen Gardens: list, lock,
   *  sync, theme, folder; desktop only, like the Zen toggle). The Gardens
   *  group's first page, so `openSettings('zen-gardens')` lands here (0.45.7). */
  | 'zen-gardens'
  /** Settings → Gardens → Local Data (each custom widget's data on this
   *  computer: grants, It's mine, export, delete). Its own page from 0.45.7;
   *  before, a block under the Gardens list. */
  | 'zen-widget-data'
  | 'context-catalog'
  | 'timer'
  /** @deprecated Help guide lives under Workspaces / Agents → Workspace settings. Deep-links redirect. */
  | 'agent-skills'
  | 'heartbeats'
  | 'companion'
  /** Settings → Network → Homes Sync (homes-sync-v1, 0.46.1): this
   *  computer's Homes sync and the devices syncing from this server. */
  | 'homes-sync'
  | 'wake-scheduler'
  /** Settings → Logs → Jobs (Beta, prd-heartbeat-when-v1 + K2 Design's
   *  jobs-beside-heartbeats): every job on the server. Opened with a
   *  workspace id, it scrolls to that workspace's jobs. */
  | 'jobs'
  /** Settings → Logs → Access Audit (GET /cli/users/audit). */
  | 'access-audit'
  /** Settings → Logs → Compliance: the SOC 2 report card over
   *  /cli/compliance/*. */
  | 'compliance'
  | 'permissions'
  | 'dictation-lab'
  | 'connections'
  | 'k2-connect'
  /** Settings → Network → Custom Domains (custom-domain inventory + certs). */
  | 'domains'
  /** Settings → Access → Admin Access (K2 Connect people/roles). */
  | 'k2-access'
  /** Settings → Access → User Access (skin principals). Not Connect users. */
  | 'people'
  /** Settings → Access → User Templates (access_templates recipes). */
  | 'user-templates'
  | 'api-tokens'
  /** Settings → Access → Permission Cards (Beta, prd-agent-settings-cards-v1
   *  §2.1): the owner's global switch, agents' switches, Waiting on you. */
  | 'permission-cards'
  /** Settings → Access → Vault (prd-k2-vault-v1 §16.1, KV39). */
  | 'vault'
  /** Settings → Gardens → External Data (contract-sources-v1 §8). */
  | 'data-sources'
  /** Settings → 3rd Party Bots → Grok Bot (0.45.7). */
  | 'local-grokbots'
  /** Settings → 3rd Party Bots → Hermes / Instinct / Muse / Dots (0.45.7):
   *  "coming soon" placeholder pages (ComingSoonBotSection). */
  | 'bots-hermes'
  | 'bots-instinct'
  | 'bots-muse'
  | 'bots-dots'
  | 'email-hosting'
  /** Settings → Cores → Email Notifications (part 2, N8). */
  | 'email-notifications'
  /** Settings → Cores → Email Reader Log (prd-ocmail-admin-in-k2-v1 OA2). */
  | 'email-reader-log'
  | 'email-link'
  | 'data'
  /** Settings → Cores → Apps (route id skin-access; per-app roles and users). */
  | 'skin-access'
  /** Settings → Cores → App Approvals (0.46.1 door, prd-k2-app-runtime-v1 §5.6):
   *  held App requests the owner approves in person or denies. */
  | 'app-approvals'
  /** Settings → Cores → Chat Hosting (Sew S32 K27): the Sew server on this box. */
  | 'sew'
  /** Settings → Cores → Voice Rooms (prd-k2-voice-rooms-v1 §3.3; shown while
   *  the window's server reports `voice-rooms-v1`). */
  | 'voice-rooms'
  /** Settings → Voice: this computer's microphone in calls (noise removal,
   *  Sew 0.10.2). */
  | 'voice'
  /** Settings → Compute (K2 compute nodes preview: this server's nodes + this computer as a node). */
  | 'compute'
  /** Settings → Cores → Multiplayer (Beta, prd-multiplayer-cores-settings-v1
   *  §1): one switch per core (Markdown, Text and code, Any other file).
   *  Needs `docs-cores-v1`. */
  | 'multiplayer'
  /** Settings → Access → Remote Desktop (Beta, prd-remote-desktop-tab-v1
   *  §8): the switch, hidden apps, grants, viewers, the access log. Needs
   *  `remote-desktop-v1`. */
  | 'remote-desktop'
  /** Settings → Org Chart (prd-org-chart-v1 §6.5): the server's switch and the night times. */
  | 'org-chart'
  /** Settings → Your profile: who you are on this server (the profile
   *  modal's rows as a page). Only with the profile panel switch on. */
  | 'your-profile'

export interface TerminalSettings {
  fontFamily: string
  fontSize: number
  cursorStyle: 'bar' | 'block' | 'underline'
  scrollback: number
  naturalTextEditing: boolean
}

/** Sub-tabs inside Settings → General. (The Workspaces tab moved to
 *  Workspaces / Agents → Workspace settings in 0.46.5.) */
export type GeneralSubTab = 'general' | 'server'

/** A page of Settings → Workspaces / Agents that is not one workspace. */
export type ProjectsPage = 'workspace-settings' | 'list'

interface SettingsState {
  settingsOpen: boolean
  activeSection: SettingsSection
  /**
   * One-shot: when set, GeneralSection opens this sub-tab then clears it.
   * Used by search results for a General row.
   */
  generalSubTab: GeneralSubTab | null
  /**
   * One-shot: when set, ProjectsSection (Workspaces / Agents) opens this
   * page instead of a workspace, then clears it. Used by deep-links
   * (`agent-skills`) and by search results for the Workspace settings rows.
   */
  projectsPage: ProjectsPage | null

  // Terminal settings
  terminal: TerminalSettings

  // Keybindings: id -> key combo (overrides only; empty = use defaults)
  keybindings: Record<string, string>

  // Per-project settings
  projectSettings: Record<string, Record<string, any>>

  // Legacy wire field — agentic systems are always on (out of beta).
  // Kept for settings.json / daemon API compat; never used to hide UI.
  agenticSystemsEnabled: boolean

  // P1.C — how long (hours) a workspace stays in the Active Bar after the
  // user last interacted with it (Active-Bar rule 2). Read by ActiveBar
  // (and a future reaper). Default 24, min 1.
  activeWindowHours: number

  // "Your display name" — the name K2 agents recognize you (the owner)
  // by. Used server-side as the composer `from` attribution. Empty
  // string = unset (the daemon falls back to "owner").
  ownerDisplayName: string

  // Composer 1c (D4) — per-host opt-in letting CONNECT-USERS instruct
  // agents via the composer. Owner is always allowed regardless; this
  // gates only remote multi-user instruction. DEFAULTS OFF. The daemon
  // enforces it server-side; the renderer-hide reads this same signal.
  allowRemoteInstruct: boolean

  // DNS K1 — per-host opt-in letting agents manage DNS records.
  // DEFAULTS OFF (deny-by-default). Effective gate is app master OR
  // per-workspace (`dns_manage_allowed_for_path`).
  dnsManageEnabled: boolean

  // C1 (0.40.45) — per-host opt-in letting agents add/remove connections.
  // DEFAULTS OFF (deny-by-default). Effective gate is app master OR
  // per-workspace (`agents_can_create_connections_for_path`). Owner always
  // may manage connections regardless.
  agentsCanCreateConnections: boolean

  // PRD connect-login-edge-only S1 — password sign-in over the tunnel:
  // 'edge' (default, K2-edge-attested only) | 'any' | 'off'. Owner/admin
  // gated via REMOTE_ACCESS_KEYS server-side; the daemon enforces the gate
  // per request on tunnel ingress.
  connectLoginIngress: ConnectLoginIngress

  // PRD boot-status-ghost §2.3 — what strangers see on `/boot-status`:
  // 'compat' (the 0.46.3 default; version + features stay visible for older
  // phones) | 'ghost' (phase + protocol range + restart id only). Signed-in
  // clients always get the full body. Owner/admin gated (REMOTE_ACCESS_KEYS).
  bootStatusPublic: BootStatusPublic

  // Cross-server federation master switch (K2 Connect → Enable federation).
  // Persisted per-server; the daemon's /cli/federation/* gate honors it via
  // federation::set_enabled(). DEFAULTS OFF (dark by default).
  federationEnabled: boolean

  // K2 compute nodes (preview) on the focused server (Settings → Compute).
  // Owner-only server-side. DEFAULTS OFF: every /cli/compute/* route 404s
  // `compute_disabled` until it is on (or K2_COMPUTE=1).
  computePreview: boolean

  // The control-host fallback switch on the focused server (Owner-only,
  // DEFAULTS OFF): on, a Connect call the app makes itself tries
  // connect.k5.dev when connect.k2.dev fails to connect (lib/control-hosts).
  controlHostFallback: boolean

  // The voice rooms preview on the focused server: Settings → Voice Rooms shows
  // while it's on, even when the server can't host (it says why). DEFAULTS
  // OFF; the owner sets it (`k2 settings set voiceRoomsPreview true`).
  voiceRoomsPreview: boolean
  /** Board files in a tab (the `board_file_preview` setting). Off by default. */
  boardFilePreview: boolean
  // The Org Chart on the focused server (prd-org-chart-v1): the top-bar tab
  // shows only while it is on. DEFAULTS OFF; Owner or Admin turns it on in
  // Settings → Org Chart (the daemon enforces the Admin floor).
  orgChart: boolean
  /** Video in voice rooms (the `video_rooms_preview` setting): camera and screen share in the call panel. On by default (the owner can turn it off). */
  videoRoomsPreview: boolean

  // Apps (beta) on the focused server (Settings → Apps → This server).
  // Owner-only server-side, default ON since 0.46.3. While off every
  // /cli/app/* runtime route 404s `apps_disabled` (unless K2_APPS=1).
  apps: boolean

  // 0.40.43 (1c) — public /v1 API master switch (K2 Connect → Enable
  // public API). Persisted per-server; the daemon's misc_routes::
  // api_enabled() gate ORs it with the K2_API env flag and checks it PER
  // REQUEST, so the toggle takes effect live — no daemon restart, no
  // confirm+reboot dialog. Owner/Admin-only server-side (the daemon 403s
  // a Member touching apiEnabled). DEFAULTS OFF (surface dark by default).
  apiEnabled: boolean

  // F4 — completion chime for UNSEEN agent completions only (an agent
  // finished while its pane wasn't being watched). The amber ActiveBar
  // dot always shows; this gates only the sound. DEFAULTS ON.
  completionSoundEnabled: boolean
  // 0.46.1 — completion chime loudness 0–100 (50 = the pre-0.46.1 level)
  // and which built-in chime plays. Daemon settings, so every client —
  // local or remote — plays the same chime at the same level.
  completionSoundVolume: number
  completionSound: CompletionSoundId

  // When switching workspaces, which input to auto-focus. `"terminal"`
  // (default; today's behavior) | `"composer"` (the compose bar).
  // Thin-client view state — localStorage on THIS install, not the daemon.
  workspaceSwitchFocus: WorkspaceSwitchFocus

  // "New agents open in" — the view (and Split sides) a conversation opens
  // in when this client has no remembered view for it. Thin-client view
  // state — localStorage `k2.newAgentView` on THIS install, not the daemon.
  newAgentView: NewAgentViewPref

  // "Thread text width" — how wide Thread view's text column may get.
  // Thin-client view state — localStorage `k2.threadTextWidth` on THIS
  // install, not the daemon.
  threadTextWidth: ThreadTextWidthPref

  // "Show link previews for links I send" (link-preview-v1): the Thread
  // message box offers a preview of a link, and sends "auto" for one never
  // asked about. Thin-client view state — localStorage `k2.linkPreviewsSend`
  // on THIS install, not the daemon. On by default.
  linkPreviewsSend: boolean

  // Editor settings
  editor: EditorSettingsBackend

  // Style System — convenience mirror of the per-client Style selection
  // (style / palette / scheme mode / gaps preset). SSOT is localStorage
  // via stores/style.ts; this field is kept in sync on local commits and
  // after migration. Daemon read-backs must NOT overwrite live appearance.
  style: StyleSettingsBackend

  // Default AI agent. Canonically an agent_presets id (UUID); legacy
  // settings.json values hold a command first-token like 'claude'.
  // Never compare this field directly — resolve it via @/lib/agent-resolve
  // (resolveAgentPreset / useResolvedAgentCommand), which accepts both.
  defaultAgent: string

  // Pre-select a specific project in the projects section
  initialProjectId: string | null
  /** Workspace settings sub-tab (agent | context | schedule | …). One-shot. */
  initialWorkspaceTab: string | null

  // Pre-select a specific project GROUP in the project-groups section
  // (the Projects-page gear / right-click deep-link — prd-projects-v1 §6.5)
  initialProjectGroupId: string | null

  // 0.39.0: last-active project/workspace IDs cached here so projects.ts
  // doesn't re-invoke settings_get on hydration. Source of truth is the
  // daemon's settings.json — the persist path still goes through
  // settings_update (see useProjectsStore.setActiveProject).
  lastActiveProjectId: string | null
  lastActiveWorkspaceId: string | null

  // Loading state
  loaded: boolean

  // When true, GeneralSection should auto-trigger an update check on mount
  pendingUpdateCheck: boolean

  // Actions
  openSettings: (
    section?: SettingsSection,
    projectId?: string,
    workspaceTab?: string,
  ) => void
  closeSettings: () => void
  setSection: (section: SettingsSection) => void
  updateTerminalSettings: (partial: Partial<TerminalSettings>) => void
  updateKeybinding: (id: string, combo: string) => void
  resetKeybinding: (id: string) => void
  resetAllKeybindings: () => void
  updateProjectSetting: (projectId: string, key: string, value: string) => void
  setActiveWindowHours: (hours: number) => void
  setOwnerDisplayName: (name: string) => void
  setAllowRemoteInstruct: (enabled: boolean) => void
  setDnsManageEnabled: (enabled: boolean) => void
  setAgentsCanCreateConnections: (enabled: boolean) => void
  setConnectLoginIngress: (mode: ConnectLoginIngress) => void
  setBootStatusPublic: (mode: BootStatusPublic) => void
  setFederationEnabled: (enabled: boolean) => void
  setComputePreview: (enabled: boolean) => void
  setApps: (enabled: boolean) => void
  setApiEnabled: (enabled: boolean) => void
  setCompletionSoundEnabled: (enabled: boolean) => void
  /** Optimistic now; the daemon write waits for the slider to rest
   *  ({@link COMPLETION_SOUND_VOLUME_SAVE_DELAY_MS}). */
  setCompletionSoundVolume: (volume: number) => void
  setCompletionSound: (sound: CompletionSoundId) => void
  setWorkspaceSwitchFocus: (value: WorkspaceSwitchFocus) => void
  setNewAgentView: (pref: NewAgentViewPref) => void
  setThreadTextWidth: (pref: ThreadTextWidthPref) => void
  setLinkPreviewsSend: (on: boolean) => void
  updateEditorSettings: (partial: Partial<EditorSettingsBackend>) => void
  updateStyleSettings: (partial: Partial<StyleSettingsBackend>) => void
  setDefaultAgent: (agent: string) => void
  /** Rejects when the server refuses (a non-Owner gets 403). */
  resetAllSettings: () => Promise<void>
  fetchSettings: () => Promise<void>
}

/** P1.C — Active-Bar tenure window default (hours) and floor. Mirrors the
 *  daemon's `default_active_window_hours()` (24) and the min-1 UI clamp. */
export const DEFAULT_ACTIVE_WINDOW_HOURS = 24
export function clampActiveWindowHours(h: number): number {
  if (!Number.isFinite(h)) return DEFAULT_ACTIVE_WINDOW_HOURS
  return Math.max(1, Math.floor(h))
}

/** `off` = never move the caret on a switch (the 200ms idle refocus
 *  still recovers the terminal, as before this setting existed). */
export type WorkspaceSwitchFocus = 'terminal' | 'composer' | 'off'

/** Per-install caret target after a workspace switch. Not daemon SSOT. */
export const LS_WORKSPACE_SWITCH_FOCUS = 'k2.workspaceSwitchFocus'

/** The target when this install has never picked one: "Message agent"
 *  (Rosson 2026-11-07, for 0.46.10: new agents open in Split view with the
 *  Thread on the right, so a switch lands in its message box). It was
 *  `'terminal'` before 0.46.10. A stored pick, `'terminal'` included, keeps
 *  winning: only an unset (or unreadable) key reads as this default. */
export const WORKSPACE_SWITCH_FOCUS_DEFAULT: WorkspaceSwitchFocus = 'composer'

/** Coerce any stored / UI value to a legal target. Blank, missing, or
 *  garbage → `WORKSPACE_SWITCH_FOCUS_DEFAULT`. */
export function normalizeWorkspaceSwitchFocus(value: unknown): WorkspaceSwitchFocus {
  return value === 'terminal' || value === 'composer' || value === 'off'
    ? value
    : WORKSPACE_SWITCH_FOCUS_DEFAULT
}

export function readWorkspaceSwitchFocus(): WorkspaceSwitchFocus {
  try {
    return normalizeWorkspaceSwitchFocus(
      typeof localStorage !== 'undefined'
        ? localStorage.getItem(LS_WORKSPACE_SWITCH_FOCUS)
        : null,
    )
  } catch {
    return WORKSPACE_SWITCH_FOCUS_DEFAULT
  }
}

export function writeWorkspaceSwitchFocus(value: WorkspaceSwitchFocus): void {
  try {
    if (typeof localStorage === 'undefined') return
    localStorage.setItem(LS_WORKSPACE_SWITCH_FOCUS, value)
  } catch {
    // Private mode / blocked storage — in-memory store still works this session.
  }
}

/** "Your display name" — max length, mirrors the daemon's 64-char cap
 *  (`OWNER_DISPLAY_NAME_MAX` / `validate_display_name`). */
export const OWNER_DISPLAY_NAME_MAX = 64

/** Light client-side sanitize that MIRRORS the daemon's
 *  `sanitize_owner_display_name`: strip ESC + control chars (newlines,
 *  CR, tab), trim, cap length. The daemon re-sanitizes server-side
 *  regardless (D3 is enforced there); this just keeps the UI honest. */
export function sanitizeOwnerDisplayName(raw: string): string {
  // Drop C0 controls (incl. ESC 0x1b, newline, CR, tab) + DEL (0x7f),
  // then trim + cap. Char-code filter avoids embedding raw control bytes
  // in a regex literal.
  const stripped = Array.from(raw)
    .filter((ch) => {
      const code = ch.codePointAt(0) ?? 0
      return code >= 0x20 && code !== 0x7f
    })
    .join('')
  return stripped.trim().slice(0, OWNER_DISPLAY_NAME_MAX)
}

const DEFAULT_TERMINAL: TerminalSettings = {
  fontFamily: 'MesloLGM Nerd Font',
  fontSize: 13,
  cursorStyle: 'bar',
  scrollback: 5000,
  naturalTextEditing: true
}

/**
 * Monotonic write counter. Incremented each time we write settings.
 * fetchSettings() captures this before its async call and skips applying
 * the result if another write happened in the meantime (the write's result
 * is more authoritative than a stale read).
 */
let _writeSeq = 0

/**
 * Helper: sends a partial update to the backend, which deep-merges it
 * with the current settings on disk and returns the canonical result.
 * We apply the returned state to the store, ensuring we stay in sync
 * with what was actually persisted — no extra fetchSettings round-trip.
 */
const DEFAULT_EDITOR: EditorSettingsBackend = {
  tabSize: 2, wordWrap: false, showWhitespace: false, fontSize: 13,
  indentGuides: true, foldGutter: true, autocomplete: true,
  bracketMatching: true, lineNumbers: true, highlightActiveLine: true,
  stickyScroll: false, minimap: false,
  theme: 'follow-app', fontFamily: 'MesloLGM Nerd Font', fontLigatures: false,
  cursorStyle: 'bar', cursorBlink: true,
  scrollPastEnd: false, scrollbarAnnotations: true, diffStyle: 'gutter',
  formatOnSave: false, vimMode: false,
}

/** Merge backend editor result with defaults so old settings files don't leave fields undefined */
function mergeEditorDefaults(result: Partial<EditorSettingsBackend> | undefined): EditorSettingsBackend {
  if (!result) return { ...DEFAULT_EDITOR }
  return { ...DEFAULT_EDITOR, ...result }
}

/** Defaults matching Glass / yellow (the Dusk palette) / auto / base density (same as
 *  style-resolve DEFAULT_SELECTION). Used only as the settings-store
 *  initial value before the style store is consulted. */
const DEFAULT_STYLE: StyleSettingsBackend = {
  id: 'glass', palette: 'yellow', scheme: 'auto', gaps: '',
}

/** Snapshot the live per-client style selection into the settings-store
 *  shape. Prefer this over any daemon `style` echo. */
function styleFromLocalStore(): StyleSettingsBackend {
  const s = useStyleStore.getState()
  return styleSelectionToBackend(s)
}

/** How long the volume slider must rest before the value is written to
 *  the daemon (one write per drag, not one per step). */
export const COMPLETION_SOUND_VOLUME_SAVE_DELAY_MS = 300

let _volumeSaveTimer: ReturnType<typeof setTimeout> | null = null
/** The slider value waiting for its write. A daemon echo that lands in
 *  that window must not snap the slider back to the stored value. */
let _pendingVolume: number | null = null
/** The volume before the drag began: put back when its write fails. */
let _volumeBeforeDrag: number | null = null

/** The completion chime choice from a daemon settings body: unknown or
 *  missing values (older daemons) read as the defaults. */
function completionSoundChoice(result: {
  completionSoundVolume?: number
  completionSound?: string
}): { completionSoundVolume: number; completionSound: CompletionSoundId } {
  return {
    completionSoundVolume: _pendingVolume ?? clampCompletionSoundVolume(result.completionSoundVolume),
    completionSound: normalizeCompletionSound(result.completionSound),
  }
}

/** The Apps (beta) switch from a daemon settings body: `apps` (0.46.3+,
 *  default on), else an older daemon's `appsPreview` (default off). */
export function appsSwitchFrom(result: { apps?: boolean; appsPreview?: boolean }): boolean {
  if (typeof result.apps === 'boolean') return result.apps
  return result.appsPreview === true
}

/** The daemon's `keybindings` as a map of id -> combo: `{}` when it is
 *  missing or not an object (an older or odd server), string combos only. */
export function normalizeKeybindings(raw: unknown): Record<string, string> {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {}
  const out: Record<string, string> = {}
  for (const [id, combo] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof combo === 'string') out[id] = combo
  }
  return out
}

/** Write `updates` to the server and adopt its echo. A refused or failed
 *  write throws: every setter catches it, puts its old value back and
 *  resolves, so a page that checks the store after the save shows its
 *  failure line, never "Saved". */
async function persistAndApply(
  set: (state: Partial<SettingsState>) => void,
  updates: Record<string, any>
): Promise<void> {
  _writeSeq++
  const result = await settingsUpdate(updates)
  set({
    terminal: result.terminal,
    keybindings: keybindingsFrom(normalizeKeybindings(result.keybindings)),
    projectSettings: result.projectSettings ?? {},
    defaultAgent: result.defaultAgent ?? 'claude',
    // Always on — ignore any stale false from disk / remote hosts.
    agenticSystemsEnabled: true,
    activeWindowHours: clampActiveWindowHours(result.activeWindowHours ?? DEFAULT_ACTIVE_WINDOW_HOURS),
    ownerDisplayName: result.ownerDisplayName ?? '',
    allowRemoteInstruct: result.allowRemoteInstruct ?? false,
    dnsManageEnabled: result.dnsManageEnabled ?? false,
    agentsCanCreateConnections: result.agentsCanCreateConnections ?? false,
    connectLoginIngress: normalizeConnectLoginIngress(result.connectLoginIngress),
    bootStatusPublic: normalizeBootStatusPublic(result.bootStatusPublic),
    federationEnabled: result.federationEnabled ?? false,
    computePreview: result.computePreview ?? false,
    controlHostFallback: result.controlHostFallback ?? false,
    voiceRoomsPreview: result.voiceRoomsPreview ?? false,
    boardFilePreview: result.boardFilePreview ?? false,
    orgChart: result.orgChart === true,
    videoRoomsPreview: result.videoRoomsPreview ?? true,
    apps: appsSwitchFrom(result),
    apiEnabled: result.apiEnabled ?? false,
    completionSoundEnabled: result.completionSoundEnabled ?? true,
    ...completionSoundChoice(result),
    // Caret target is per-install localStorage — never adopt the daemon echo.
    workspaceSwitchFocus: readWorkspaceSwitchFocus(),
    newAgentView: readNewAgentView(),
    threadTextWidth: readThreadTextWidth(),
    linkPreviewsSend: readLinkPreviewsSend(),
    editor: mergeEditorDefaults(result.editor),
    // Style is client-local SSOT — never adopt the daemon echo here.
    style: styleFromLocalStore(),
    lastActiveProjectId: result.lastActiveProjectId ?? null,
    lastActiveWorkspaceId: result.lastActiveWorkspaceId ?? null,
    loaded: true
  })
}

function resolveSettingsSection(
  section: SettingsSection | undefined,
  fallback: SettingsSection,
): { section: SettingsSection; generalSubTab?: GeneralSubTab; projectsPage?: ProjectsPage } {
  if (!section) return { section: fallback }
  if (section === 'editors-agents') return { section: 'agents' }
  if (section === 'agent-skills') return { section: 'projects', projectsPage: 'workspace-settings' }
  return { section }
}

export const useSettingsStore = create<SettingsState>((set, get) => ({
  settingsOpen: false,
  activeSection: 'general',
  generalSubTab: null,
  projectsPage: null,
  terminal: { ...DEFAULT_TERMINAL },
  keybindings: effectiveKeybindings(),
  projectSettings: {},
  agenticSystemsEnabled: true,
  activeWindowHours: DEFAULT_ACTIVE_WINDOW_HOURS,
  ownerDisplayName: '',
  allowRemoteInstruct: false,
  dnsManageEnabled: false,
  agentsCanCreateConnections: false,
  connectLoginIngress: 'edge',
  bootStatusPublic: 'compat',
  federationEnabled: false,
  computePreview: false,
  controlHostFallback: false,
  voiceRoomsPreview: false,
  boardFilePreview: false,
  orgChart: false,
  videoRoomsPreview: true,
  apps: true,
  apiEnabled: false,
  completionSoundEnabled: true,
  completionSoundVolume: DEFAULT_COMPLETION_SOUND_VOLUME,
  completionSound: DEFAULT_COMPLETION_SOUND,
  workspaceSwitchFocus: readWorkspaceSwitchFocus(),
  newAgentView: readNewAgentView(),
  threadTextWidth: readThreadTextWidth(),
  linkPreviewsSend: readLinkPreviewsSend(),
  editor: { ...DEFAULT_EDITOR },
  style: { ...DEFAULT_STYLE },
  defaultAgent: 'claude',
  initialProjectId: null,
  initialWorkspaceTab: null,
  initialProjectGroupId: null,
  lastActiveProjectId: null,
  lastActiveWorkspaceId: null,
  loaded: false,
  pendingUpdateCheck: false,

  openSettings: (
    section?: SettingsSection,
    projectId?: string,
    workspaceTab?: string,
  ) => {
    // Settings split (its switch on): a page the profile panel holds opens there.
    if (routeSettingsOpen(section)) return
    // The optional preselect payload routes by section: the legacy
    // 'projects' (Workspaces / Agents) section consumes initialProjectId; the
    // 'project-groups' (Projects) section consumes initialProjectGroupId.
    // 'editors-agents' → Agents; 'agent-skills' → Workspaces / Agents →
    // Workspace settings.
    const { section: resolved, generalSubTab, projectsPage } = resolveSettingsSection(
      section,
      get().activeSection,
    )
    set({
      settingsOpen: true,
      activeSection: resolved,
      ...(generalSubTab ? { generalSubTab } : {}),
      ...(projectsPage ? { projectsPage } : {}),
      initialProjectId: section === 'project-groups' ? null : (projectId ?? null),
      initialProjectGroupId: section === 'project-groups' ? (projectId ?? null) : null,
      initialWorkspaceTab: workspaceTab ?? null,
    })
  },

  closeSettings: () => {
    set({ settingsOpen: false, initialWorkspaceTab: null })
  },

  setSection: (section: SettingsSection) => {
    const { section: resolved, generalSubTab, projectsPage } = resolveSettingsSection(section, section)
    set({
      activeSection: resolved,
      ...(generalSubTab ? { generalSubTab } : {}),
      ...(projectsPage ? { projectsPage } : {}),
    })
  },

  updateTerminalSettings: async (partial: Partial<TerminalSettings>) => {
    const prev = get().terminal
    const newTerminal = { ...prev, ...partial }
    set({ terminal: newTerminal })
    try {
      await persistAndApply(set, { terminal: newTerminal })
    } catch (err) {
      console.error('[settings] Failed to persist terminal settings:', err)
      set({ terminal: prev })
    }
  },

  updateKeybinding: async (id: string, combo: string) => {
    const prev = get().keybindings
    const keybindings = { ...prev, [id]: combo }
    set({ keybindings })
    try {
      await saveKeybindings(keybindings, () => persistAndApply(set, { keybindings }))
    } catch (err) {
      console.error('[settings] Failed to persist keybinding:', err)
      set({ keybindings: prev })
    }
  },

  resetKeybinding: async (id: string) => {
    const prev = get().keybindings
    const keybindings = { ...prev }
    delete keybindings[id]
    set({ keybindings })
    try {
      await saveKeybindings(keybindings, () => persistAndApply(set, { keybindings }))
    } catch (err) {
      console.error('[settings] Failed to persist keybinding reset:', err)
      set({ keybindings: prev })
    }
  },

  resetAllKeybindings: async () => {
    const prev = get().keybindings
    set({ keybindings: {} })
    try {
      await saveKeybindings({}, () => persistAndApply(set, { keybindings: {} }))
    } catch (err) {
      console.error('[settings] Failed to persist keybindings reset:', err)
      set({ keybindings: prev })
    }
  },

  updateProjectSetting: async (projectId: string, key: string, value: string) => {
    const prev = get().projectSettings
    const projectSettings = {
      ...prev,
      [projectId]: { ...prev[projectId], [key]: value }
    }
    set({ projectSettings })
    try {
      await persistAndApply(set, { projectSettings })
    } catch (err) {
      console.error('[settings] Failed to persist project setting:', err)
      set({ projectSettings: prev })
    }
  },

  setActiveWindowHours: async (hours: number) => {
    const prev = get().activeWindowHours
    const next = clampActiveWindowHours(hours)
    set({ activeWindowHours: next })
    try {
      await persistAndApply(set, { activeWindowHours: next })
    } catch (err) {
      console.error('[settings] Failed to persist active window hours:', err)
      set({ activeWindowHours: prev })
    }
  },

  setOwnerDisplayName: async (name: string) => {
    const prev = get().ownerDisplayName
    // Mirror the daemon's sanitize so the optimistic value matches what
    // gets persisted (the daemon re-sanitizes server-side regardless).
    const next = sanitizeOwnerDisplayName(name)
    set({ ownerDisplayName: next })
    try {
      // Empty string clears the override → daemon falls back to "owner".
      await persistAndApply(set, { ownerDisplayName: next })
    } catch (err) {
      console.error('[settings] Failed to persist owner display name:', err)
      set({ ownerDisplayName: prev })
    }
  },

  setAllowRemoteInstruct: async (enabled: boolean) => {
    const prev = get().allowRemoteInstruct
    set({ allowRemoteInstruct: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `allowRemoteInstruct`.
      // The daemon ALSO enforces the gate server-side; this toggle only
      // sets the host's opt-in (and drives the renderer-hide signal).
      await persistAndApply(set, { allowRemoteInstruct: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist allow-remote-instruct:', err)
      set({ allowRemoteInstruct: prev })
    }
  },

  setDnsManageEnabled: async (enabled: boolean) => {
    const prev = get().dnsManageEnabled
    set({ dnsManageEnabled: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `dnsManageEnabled`.
      // Owner/admin gated via REMOTE_ACCESS_KEYS server-side.
      await persistAndApply(set, { dnsManageEnabled: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist dns-manage-enabled:', err)
      set({ dnsManageEnabled: prev })
    }
  },

  setAgentsCanCreateConnections: async (enabled: boolean) => {
    const prev = get().agentsCanCreateConnections
    set({ agentsCanCreateConnections: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `agentsCanCreateConnections`.
      // Owner/admin gated via REMOTE_ACCESS_KEYS server-side.
      await persistAndApply(set, { agentsCanCreateConnections: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist agents-can-create-connections:', err)
      set({ agentsCanCreateConnections: prev })
    }
  },

  setConnectLoginIngress: async (mode: ConnectLoginIngress) => {
    const prev = get().connectLoginIngress
    set({ connectLoginIngress: mode }) // optimistic
    try {
      // Partial update — the daemon deep-merges `connectLoginIngress` and
      // applies it per request on tunnel ingress (no restart). Owner/admin
      // gated via REMOTE_ACCESS_KEYS server-side. persistAndApply is
      // host-aware, so changing it while connected to a remote server writes
      // to THAT server's daemon.
      await persistAndApply(set, { connectLoginIngress: mode })
    } catch (err) {
      console.error('[settings] Failed to persist connect-login-ingress:', err)
      set({ connectLoginIngress: prev })
    }
  },

  setBootStatusPublic: async (mode: BootStatusPublic) => {
    const prev = get().bootStatusPublic
    set({ bootStatusPublic: mode }) // optimistic
    try {
      // Partial update; the daemon applies it on the next /boot-status (no
      // restart). Owner/admin gated server-side; host-aware like its siblings.
      await persistAndApply(set, { bootStatusPublic: mode })
    } catch (err) {
      console.error('[settings] Failed to persist boot-status-public:', err)
      set({ bootStatusPublic: prev })
    }
  },

  setFederationEnabled: async (enabled: boolean) => {
    const prev = get().federationEnabled
    set({ federationEnabled: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `federationEnabled` and syncs
      // it into federation::set_enabled() so the /cli/federation/* gate flips
      // immediately on THIS host. persistAndApply is host-aware, so toggling
      // while connected to a remote server writes to THAT server's daemon.
      await persistAndApply(set, { federationEnabled: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist federation-enabled:', err)
      set({ federationEnabled: prev })
    }
  },

  setComputePreview: async (enabled: boolean) => {
    const prev = get().computePreview
    set({ computePreview: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `computePreview` and syncs it
      // into compute::set_enabled() so /cli/compute/* lights up (or goes dark)
      // immediately on THIS host. Owner-only server-side. persistAndApply is
      // host-aware: toggling while on a remote server writes THAT daemon.
      await persistAndApply(set, { computePreview: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist compute-preview:', err)
      set({ computePreview: prev })
    }
  },

  setApps: async (enabled: boolean) => {
    const prev = get().apps
    set({ apps: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `apps` and syncs it into
      // deploy::set_enabled() so /cli/app/* lights up (or goes dark) at once
      // on THIS host (settingsUpdate is host-aware). Owner-only server-side:
      // unlike the other setters this does not resolve after a 403, it
      // rolls back and throws so the caller can show why.
      const result = await settingsUpdate({ apps: enabled })
      set({ apps: appsSwitchFrom(result) })
    } catch (err) {
      set({ apps: prev })
      throw err
    }
  },

  setApiEnabled: async (enabled: boolean) => {
    const prev = get().apiEnabled
    set({ apiEnabled: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `apiEnabled` and syncs it
      // into its runtime mirror so misc_routes::api_enabled() flips the /v1
      // surface immediately on THIS host (per-request check — no restart,
      // no confirm+reboot dialog). persistAndApply is host-aware, so
      // toggling while connected to a remote server writes to THAT
      // server's daemon. K2_API env force-on still wins server-side.
      await persistAndApply(set, { apiEnabled: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist api-enabled:', err)
      set({ apiEnabled: prev })
    }
  },

  setCompletionSoundVolume: (volume: number) => {
    const next = clampCompletionSoundVolume(volume)
    if (_volumeBeforeDrag === null) _volumeBeforeDrag = get().completionSoundVolume
    _pendingVolume = next
    set({ completionSoundVolume: next }) // optimistic
    if (_volumeSaveTimer) clearTimeout(_volumeSaveTimer)
    _volumeSaveTimer = setTimeout(() => {
      _volumeSaveTimer = null
      const value = _pendingVolume
      const prev = _volumeBeforeDrag
      _pendingVolume = null
      _volumeBeforeDrag = null
      if (value === null) return
      // Partial update — the daemon clamps and deep-merges it. A refused
      // write puts the slider back, unless a newer drag has begun.
      persistAndApply(set, { completionSoundVolume: value }).catch((err) => {
        console.error('[settings] Failed to persist completion-sound volume:', err)
        if (prev !== null && _pendingVolume === null && get().completionSoundVolume === value) {
          set({ completionSoundVolume: prev })
        }
      })
    }, COMPLETION_SOUND_VOLUME_SAVE_DELAY_MS)
  },

  setCompletionSound: async (sound: CompletionSoundId) => {
    const next = normalizeCompletionSound(sound)
    const prev = get().completionSound
    set({ completionSound: next }) // optimistic
    try {
      await persistAndApply(set, { completionSound: next })
    } catch (err) {
      console.error('[settings] Failed to persist completion-sound:', err)
      set({ completionSound: prev })
    }
  },

  setCompletionSoundEnabled: async (enabled: boolean) => {
    const prev = get().completionSoundEnabled
    set({ completionSoundEnabled: enabled }) // optimistic
    try {
      // Partial update — the daemon deep-merges `completionSoundEnabled`.
      await persistAndApply(set, { completionSoundEnabled: enabled })
    } catch (err) {
      console.error('[settings] Failed to persist completion-sound-enabled:', err)
      set({ completionSoundEnabled: prev })
    }
  },

  setWorkspaceSwitchFocus: (value: WorkspaceSwitchFocus) => {
    const next = normalizeWorkspaceSwitchFocus(value)
    writeWorkspaceSwitchFocus(next)
    set({ workspaceSwitchFocus: next })
  },

  setNewAgentView: (pref: NewAgentViewPref) => {
    const next = normalizeNewAgentView(pref)
    writeNewAgentView(next)
    set({ newAgentView: next })
  },

  setThreadTextWidth: (pref: ThreadTextWidthPref) => {
    const next = normalizeThreadTextWidth(pref)
    writeThreadTextWidth(next)
    set({ threadTextWidth: next })
  },
  setLinkPreviewsSend: (on: boolean) => {
    writeLinkPreviewsSend(on)
    set({ linkPreviewsSend: on })
  },

  updateEditorSettings: async (partial: Partial<EditorSettingsBackend>) => {
    const prev = get().editor
    const merged = { ...prev, ...partial }
    set({ editor: merged })
    try {
      await persistAndApply(set, { editor: merged })
    } catch (err) {
      console.error('[settings] Failed to persist editor settings:', err)
      set({ editor: prev })
    }
  },

  updateStyleSettings: async (partial: Partial<StyleSettingsBackend>) => {
    // Per-client view state only — apply via style store / localStorage.
    // Do NOT POST style to the daemon (connect users must not share skins
    // via AppSettings; host switch must not change appearance).
    // Multi-window sync is via `storage` events on k2.style / k2.palette /
    // k2.scheme / k2.gaps (see style.ts) — not daemon sync:settings.
    const merged = { ...get().style, ...partial }
    set({ style: merged })
    useStyleStore.getState().applyStyle({
      styleId: merged.id,
      paletteId: merged.palette,
      schemeMode: parseSchemeMode(merged.scheme),
      gapsPreset: merged.gaps,
    })
    // Explicit user choice commits the one-shot migration so a later
    // daemon echo can never restamp.
    markStyleMigrated()
  },

  setDefaultAgent: async (agent: string) => {
    const prev = get().defaultAgent
    set({ defaultAgent: agent })
    try {
      await persistAndApply(set, { defaultAgent: agent })
    } catch (err) {
      console.error('[settings] Failed to persist default agent:', err)
      set({ defaultAgent: prev })
    }
  },

  resetAllSettings: async () => {
    const result = await settingsReset()
    set({
      terminal: result.terminal,
      keybindings: keybindingsFrom(normalizeKeybindings(result.keybindings)),
      projectSettings: result.projectSettings ?? {},
      ownerDisplayName: result.ownerDisplayName ?? '',
      allowRemoteInstruct: result.allowRemoteInstruct ?? false,
      dnsManageEnabled: result.dnsManageEnabled ?? false,
      agentsCanCreateConnections: result.agentsCanCreateConnections ?? false,
      connectLoginIngress: normalizeConnectLoginIngress(result.connectLoginIngress),
      bootStatusPublic: normalizeBootStatusPublic(result.bootStatusPublic),
      federationEnabled: result.federationEnabled ?? false,
      computePreview: result.computePreview ?? false,
      controlHostFallback: result.controlHostFallback ?? false,
      voiceRoomsPreview: result.voiceRoomsPreview ?? false,
      boardFilePreview: result.boardFilePreview ?? false,
      orgChart: result.orgChart === true,
      videoRoomsPreview: result.videoRoomsPreview ?? true,
      apps: appsSwitchFrom(result),
      apiEnabled: result.apiEnabled ?? false,
      completionSoundEnabled: result.completionSoundEnabled ?? true,
      ...completionSoundChoice(result),
      editor: mergeEditorDefaults(result.editor),
      // Style + workspace-switch focus stay client-local — reset-all
      // does not adopt daemon defaults for those.
      style: styleFromLocalStore(),
    })
  },

  fetchSettings: async () => {
    const seqBefore = _writeSeq
    let result: Awaited<ReturnType<typeof settingsGet>> | undefined
    const delays = [250, 500, 1000, 2000, 2000]
    try {
      result = await settingsGet()
    } catch (first) {
      // 103→105 update: App imported on /boot-status ready, then
      // settings_get 503 migrating once and never retried → black
      // empty shell until the user reloaded.
      if (!isMigratingSettingsError(first)) {
        console.warn('[settings] fetchSettings failed:', first)
        return
      }
      let last = first
      for (const delay of delays) {
        await new Promise((r) => setTimeout(r, delay))
        try {
          result = await settingsGet()
          last = null
          break
        } catch (e) {
          last = e
          if (!isMigratingSettingsError(e)) break
        }
      }
      if (last != null) {
        console.warn('[settings] fetchSettings failed:', last)
        return
      }
    }
    if (!result) return
    // If a write happened while we were fetching, skip — the write's result is fresher
    if (_writeSeq !== seqBefore) return
    // One-shot migration: seed local from daemon style only when this
    // install has no prior local selection. After migration, daemon
    // style is ignored forever (host switch / sync:settings refetch
    // must not restyle).
    migrateStyleFromDaemon(result.style)
    set({
      terminal: result.terminal,
      keybindings: keybindingsFrom(normalizeKeybindings(result.keybindings)),
      projectSettings: result.projectSettings ?? {},
      defaultAgent: result.defaultAgent ?? 'claude',
      // Always on — ignore any stale false from disk / remote hosts.
      agenticSystemsEnabled: true,
      activeWindowHours: clampActiveWindowHours(result.activeWindowHours ?? DEFAULT_ACTIVE_WINDOW_HOURS),
      ownerDisplayName: result.ownerDisplayName ?? '',
      allowRemoteInstruct: result.allowRemoteInstruct ?? false,
      dnsManageEnabled: result.dnsManageEnabled ?? false,
      agentsCanCreateConnections: result.agentsCanCreateConnections ?? false,
      connectLoginIngress: normalizeConnectLoginIngress(result.connectLoginIngress),
      bootStatusPublic: normalizeBootStatusPublic(result.bootStatusPublic),
      federationEnabled: result.federationEnabled ?? false,
      computePreview: result.computePreview ?? false,
      controlHostFallback: result.controlHostFallback ?? false,
      voiceRoomsPreview: result.voiceRoomsPreview ?? false,
      boardFilePreview: result.boardFilePreview ?? false,
      orgChart: result.orgChart === true,
      videoRoomsPreview: result.videoRoomsPreview ?? true,
      apps: appsSwitchFrom(result),
      apiEnabled: result.apiEnabled ?? false,
      completionSoundEnabled: result.completionSoundEnabled ?? true,
      ...completionSoundChoice(result),
      workspaceSwitchFocus: readWorkspaceSwitchFocus(),
      newAgentView: readNewAgentView(),
      threadTextWidth: readThreadTextWidth(),
      linkPreviewsSend: readLinkPreviewsSend(),
      editor: mergeEditorDefaults(result.editor),
      // Always reflect the live local selection — never the daemon echo.
      style: styleFromLocalStore(),
      lastActiveProjectId: result.lastActiveProjectId ?? null,
      lastActiveWorkspaceId: result.lastActiveWorkspaceId ?? null,
      loaded: true
    })
  }
}))

/**
 * Get the effective key combo for a hotkey id,
 * falling back to the default if no override exists.
 */
export function getEffectiveKeybinding(
  keybindings: Record<string, string> | null | undefined,
  id: string,
  isMac: boolean = isMacPlatform()
): string {
  return effectiveKeybinding(keybindings, id, isMac)
}

export function isMigratingSettingsError(e: unknown): boolean {
  const msg = e instanceof Error ? e.message : String(e)
  return msg.includes('503') && msg.includes('migrating')
}

/** The first settings load, and its retry when the daemon (re)connects.
 *  `bootStores()` (boot-stores.ts) calls this once at app start. It does
 *  not run at import: a test that imports this store fires no fetch. */
export function bootSettings(): void {
  useSettingsStore.getState().fetchSettings()

  onDaemonConnected(() => {
    if (useSettingsStore.getState().loaded) return
    void useSettingsStore.getState().fetchSettings()
  })
}

// #625 — on a real active-host CHANGE, re-fetch ALL app settings from the
// NEW host's daemon. `fetchSettings()` does its own host-aware
// `settingsGet()` (reads `activeHost` at call time) and `onActiveHostChange`
// fires AFTER the flip, so this targets the new host. `_writeSeq` is a
// write-safety counter and is intentionally NOT reset.
onActiveHostChange(() => {
  void useSettingsStore.getState().fetchSettings()
})

// The control-host fallback switch, for the Connect calls the app makes
// itself (lib/control-hosts): follows the focused server's setting.
useSettingsStore.subscribe((s) => setControlHostFallback(s.controlHostFallback === true))

// Key bindings kept on this device (local-keybindings.ts): another window's
// edit, or the switch flipping, reaches this window's readers.
followKeybindings(() => useSettingsStore.getState().keybindings, (keybindings) => useSettingsStore.setState({ keybindings }))
