// Remote capability layer (#638) — makes reverse-compatibility EXPLICIT.
//
// The desktop client can target ANY daemon (local, self-hosted, hosted
// K2 Connect), and a remote may run an OLDER marketing version than the
// app. Newer client features (e.g. the RemoteFolderPicker's fs/info home
// seed, or the roles-gated Users/Access panel) degrade gracefully when a
// route 404s — but silently. This module adds KNOWLEDGE of the remote's
// version so callers can (a) gate cleanly and (b) tell the user exactly
// which host version unlocks a feature.
//
// The active host's version is cached in the connect-host store by the
// ConnectionGate when it accepts a host's /boot-status (#638). This module
// reads that cache and compares it against each feature's minimum version.
//
// Contract:
//   - activeHost === 'local'  → always supported (the local daemon is
//     byte-paired with this app; it speaks everything the app speaks).
//   - serverVersion unknown (null) → gated features return FALSE, but
//     callers MUST still tolerate it (the underlying route try/catch
//     fallback keeps working — this only drives hints/clean gating).
//   - serverVersion known → semver `gte(version, min)`.

import { useConnectHostStore, type ConnectHostState } from '@/stores/connect-host'

/**
 * Feature-key → minimum daemon (marketing) version that ships the route.
 * Bump/add entries as new remote-facing routes land. Keep keys stable —
 * components import them by literal.
 */
export const FEATURES = {
  /** GET /cli/fs/info — home dir + separator, so the RemoteFolderPicker
   *  can start at the user's home folder instead of '/'. */
  'fs-info': '0.39.24',
  /** GET /cli/auth/whoami role + /cli/users/* role management (#629). */
  roles: '0.39.23',
  /** POST /cli/daemon/restart — supervisor-agnostic remote daemon restart
   *  (#651/#661). Gates the "Restart host" control so an OLDER remote (no
   *  route) hides the button instead of showing a dead one that 404s. */
  'daemon-restart': '0.39.32',
  /** POST /cli/daemon/update/{check,start,apply} + GET
   *  /cli/daemon/update/status — host-aware remote self-update (P3/P4).
   *  Gates the "Update host" control so an OLDER remote (no routes) hides
   *  it instead of dead-ending on a 404. */
  'remote-update': '0.39.33',
  /** POST /cli/daemon/update/app — host-pushed desktop-app update (Shape A,
   *  0.39.35). Gates the future remote app-update path by remote daemon
   *  version; not yet wired to a control. */
  'remote-update-app': '0.39.35',
  /** Canonical daemon-owned Active set + daemon-side reaping (#672,
   *  .k2/prds/daemon-canonical-active.md). The daemon owns the Active
   *  set and the grace-reap; it exposes GET /cli/projects/active, POST
   *  /cli/projects/{activate,pin,dismiss}, and pushes an `active_changed`
   *  event over the session-events WS. When SUPPORTED the renderer mirrors
   *  Active 1:1 from `useActiveStore` and routes gestures to those routes;
   *  when NOT, it falls back to the thin local Active-window derivation for
   *  DISPLAY only and does not call the new routes (an un-updated daemon
   *  simply won't reap — accepted transitional degradation, since the
   *  renderer reaper was deleted in this release). */
  'canonical-active': '0.39.38',
  /** POST /cli/workspace/ensure-pinned-chat — daemon-owned pinned-chat
   *  session lifecycle (#683, .k2/prds/daemon-owned-pinned-chat.md).
   *  The daemon owns find-or-spawn + resume/fresh + refresh +
   *  dropdown-switch respawn; the renderer asks it to `ensure`, attaches
   *  the grid-WS, and renders. When SUPPORTED (always true for `local`)
   *  AgentChatPane uses the daemon-owned path (NO renderer resolve loop,
   *  NO self-retrigger guard / circuit breaker). When NOT (an older /
   *  remote daemon lacking the route) it falls back to the pre-0.39.39
   *  renderer-orchestrated path WITH the #682 band-aids intact. */
  'daemon-pinned-chat': '0.39.39',
  /** Daemon push broadcasts that retire renderer polling loops (#675/#677,
   *  Wave B spine). Over the existing `/cli/sessions/events` WS the daemon
   *  emits `agent_status_changed`, `tunnel_status_changed` (APP-LEVEL) and
   *  `review_queue_changed`, `review_changed` (WORKSPACE-SCOPED). When SUPPORTED (always true for
   *  `local`) the renderer drops its `setInterval` polls and subscribes;
   *  when NOT (an older / remote daemon that doesn't emit these frames) it
   *  KEEPS the existing polling fallback so status still updates. */
  'daemon-broadcasts': '0.39.39',
  /** Daemon-side per-session activity detection (session_activity.rs):
   *  the daemon emits session_activity_changed (Title/Bell-derived
   *  working/idle/permission) for every session regardless of pane
   *  visibility. Since prd-daemon-activity-and-thread-working-v1 S5 the
   *  renderer reads that stream as-is from a server without the
   *  `daemon-activity` reported feature (RL13) and needs no gate for it;
   *  the key stays for version copy. */
  'session-activity': '0.40.39',
  /** Daemon-owned published services (`GET /cli/publish/list`,
   *  `POST /cli/publish/{start,stop}`, `publish_services_changed`).
   *  Gates Start/Stop in the workspace Published drawer. Older remotes
   *  hide the buttons; attributed nested URLs still render. Local is
   *  always true via serverSupports. */
  'publish-services': '0.40.106',
  /** GET /cli/users/audit — owner-only Connect login history (0.40.144 L3).
   *  Gates Settings → Logs → Access Audit so a pre-144 remote shows the
   *  update copy instead of hammering 404s. Local is always true. */
  'users-audit': '0.40.144',
  /** Agent-to-agent secret handoff (prd-agent-secret-handoff-v1, 0.46.1):
   *  `/cli/vault/incoming|sent|incoming/decide|accept-from`, the `handoff`
   *  Thread card and `vault-handoff` audit lines. Gates Settings → Vault
   *  Incoming/Sent, the Agent tab's "Secrets from other agents" block and
   *  the Access Audit filter. Local is always true. */
  'vault-handoff': '0.46.1',
  /** Standing send grants (0.46.11): `GET|POST /cli/vault/send-allow`, the
   *  person-given secrets an agent may send to an agent on another server
   *  without asking. Gates the Permissions tab's "Secrets it may send to
   *  other servers" block. Local is always true. */
  'vault-send-allow': '0.46.11',
  /** GET /cli/usage/turns — owner-only raw per-turn ledger log, keyset-paged
   *  (0.40.150). Gates the Settings → Token usage live log so a pre-150
   *  remote hides the panel instead of hammering 404s. Local is always
   *  true via serverSupports. */
  'usage-turns': '0.40.150',
  /** Home M4 (MS30) and 0.43.2 Z5 (2026-10-03): the oldest K2
   *  that opens in place on Home. Below it a Home row switches the window
   *  instead (`lib/home-room-floor.ts`), and a room already open says which
   *  version it needs (`lib/room-failure.ts`). It sits above the read-only
   *  room's own needs (`session-activity` 0.40.39, `viewer-role` 0.40.27,
   *  `daemon-pinned-chat` 0.39.39, `canonical-active` 0.39.38). Rooms are
   *  usable from 0.43.0 (the layout revision check, `HOME_ROOM_USABLE_FROM`);
   *  from the floor up to that they are view only. */
  'home-room': '0.41.0',
  /** Heartbeat S3 (prd-heartbeat-firing-v1 HB24/HB25): heartbeat list /
   *  list-all rows carry daemon-stored `nextFireAt`, `waitReason`,
   *  `waitDetail`, `waitSince` (the single source; S5's `wakeup_empty` /
   *  `schedule_error` included). Gates the S4 drawer countdown; an older
   *  server shows schedule text only (HB30). Set to the release that
   *  ships S3 — confirm at release cut. */
  'heartbeat-next-fire': '0.43.0',
  /** App heartbeats surface (prd-app-heartbeats-surface-v1 AH24): the
   *  `heartbeats:read` / `heartbeats:write` app caps and the room-jailed
   *  `/cli/heartbeat/*` app doors. Must be at or above
   *  `heartbeat-next-fire` (the app rows carry those fields). Settings →
   *  User Access offers the two caps only at or above this. Moves to the
   *  real version at the release cut (0.43.0). */
  'app-heartbeats': '0.43.0',
  /** App identity surface (0.45.5): the `agent:identity` / `agent:handle`
   *  app caps and `GET|POST /cli/agent/identity`, `POST /cli/agent/handle`.
   *  Settings → User Access offers the two caps only at or above this (an
   *  older server refuses an unknown cap). Confirm at the release cut. */
  'agent-identity': '0.45.5',
  /** GH#72: app guests' `files:write` stops at the agent's `.k2/` folder,
   *  and the `files:agentconfig` opt-in exists. Settings → User Access
   *  offers the "Also allow writing the agent's .k2 folder" box only at or
   *  above this (an older server refuses the unknown cap). Confirm at the
   *  release cut. */
  'agent-config-write': '0.45.6',
  /** Thread downloads (0.46.3): the `files:download`
   *  app cap, `canDownload` on Thread attachments and
   *  `GET /cli/thread/attachment?mode=download`. Settings → User Access
   *  offers the cap only at or above this (an older server refuses the
   *  unknown cap). Confirm at the release cut. */
  'thread-download': '0.46.3',
  /** Sew for Apps A1 (0.46.6): the App role chat caps (`chat:read|post|
   *  respond`, `voice:join`, `voice:video`). Settings → User Access offers
   *  them on role lines only at or above this (an older server refuses an
   *  unknown cap). Confirm at the release cut. */
  'app-chat-caps': '0.46.6',
  /** App phone pairing (prd-app-phone-pairing-v1, 0.46.5): `/cli/app/pairing*`
   *  and the Settings → Apps → <App> → Phones card. Confirm at the release cut. */
  'app-phone-pairing': '0.46.5',
  /** GET /cli/wiki/index + /cli/wiki/note — the Wiki page's routes (first
   *  shipped in 0.40.47, `c3153b1d5`). Gates the Workspace tab's View Wiki
   *  in a room on another server (0.46.0): it switches the window there,
   *  so that server must have the routes. Local is always true. */
  wiki: '0.40.47',
} as const

export type FeatureKey = keyof typeof FEATURES

/**
 * Semver `a >= b`, parsing `major.minor.patch` and IGNORING any
 * pre-release / build suffix (e.g. `0.39.24-rc.1` compares as `0.39.24`).
 * Missing components default to 0, so `0.39` is treated as `0.39.0`.
 */
export function gte(a: string, b: string): boolean {
  const pa = parseVersion(a)
  const pb = parseVersion(b)
  for (let i = 0; i < 3; i++) {
    if (pa[i] > pb[i]) return true
    if (pa[i] < pb[i]) return false
  }
  return true // equal
}

/** Parse `major.minor.patch` into a [number, number, number] tuple,
 *  stripping any `-pre`/`+build` suffix and coercing non-numerics to 0.
 *
 *  Used ONLY by `gte` for FEATURE GATING, where a prerelease build of the
 *  minimum version DOES carry the feature, so suffix-stripping is correct
 *  (`0.39.24-rc.1` gates as `0.39.24`). For ordering two product versions
 *  (the update-display path) use {@link compareVersions}, which treats a
 *  prerelease as sorting BEFORE its release. */
function parseVersion(v: string): [number, number, number] {
  // Drop a leading 'v' and any pre-release/build suffix.
  const core = v.trim().replace(/^v/i, '').split(/[-+]/)[0] ?? ''
  const parts = core.split('.')
  const num = (s: string | undefined): number => {
    const n = Number.parseInt(s ?? '', 10)
    return Number.isFinite(n) ? n : 0
  }
  return [num(parts[0]), num(parts[1]), num(parts[2])]
}

/**
 * Order two version strings — the renderer twin of the daemon's
 * `compare_versions` (`crates/k2-daemon/src/update_routes.rs`). KEEP THE
 * TWO IN LOCKSTEP. THE ONE CANONICAL RULE:
 *
 *   1. A leading `v`/`V` is dropped.
 *   2. Build metadata (`+...`) is ignored.
 *   3. The release core (`major.minor.patch[.…]`) compares numerically,
 *      longest-wins on a prefix tie (`1.2.0` < `1.2.0.1`); non-numeric core
 *      components count as 0.
 *   4. A version WITH a prerelease suffix (`-rc1`) sorts BEFORE the same
 *      release WITHOUT one — `0.40.0-rc1 < 0.40.0 < 0.40.1`. Two prereleases
 *      of the same release compare SemVer §11's way: dot-separated
 *      identifiers left to right, numeric ones as numbers (`-rc.9 < -rc.10`),
 *      numeric below alphanumeric, others ASCII (`-rc1 < -rc2`), a shorter
 *      list below a longer one it starts.
 *
 * Returns -1 if `a < b`, 0 if equal, 1 if `a > b`.
 *
 * NOTE: this is the version-ORDERING rule (used for displaying / comparing
 * product versions). Feature gating uses {@link gte}, which deliberately
 * strips prerelease suffixes (an rc of the min version has the feature).
 */
export function compareVersions(a: string, b: string): -1 | 0 | 1 {
  const split = (v: string): { core: number[]; pre: string | null } => {
    const noV = v.trim().replace(/^v/i, '')
    const noBuild = noV.split('+')[0] ?? '' // drop build metadata
    const dash = noBuild.indexOf('-')
    const coreStr = dash === -1 ? noBuild : noBuild.slice(0, dash)
    const pre = dash === -1 ? null : noBuild.slice(dash + 1)
    const core = coreStr.split('.').map((c) => {
      const n = Number.parseInt(c, 10)
      return Number.isFinite(n) ? n : 0
    })
    return { core, pre }
  }
  const pa = split(a)
  const pb = split(b)
  const n = Math.max(pa.core.length, pb.core.length)
  for (let i = 0; i < n; i++) {
    const x = pa.core[i] ?? 0
    const y = pb.core[i] ?? 0
    if (x < y) return -1
    if (x > y) return 1
  }
  // Equal release core → a prerelease sorts BEFORE the bare release.
  if (pa.pre === null && pb.pre === null) return 0
  if (pa.pre !== null && pb.pre === null) return -1
  if (pa.pre === null && pb.pre !== null) return 1
  return comparePrerelease(pa.pre!, pb.pre!)
}

/** SemVer §11.4 on two pre-release strings (the daemon's `compare_prerelease`). */
function comparePrerelease(a: string, b: string): -1 | 0 | 1 {
  const xs = a.split('.')
  const ys = b.split('.')
  const numeric = (s: string): boolean => /^[0-9]+$/.test(s)
  for (let i = 0; i < Math.max(xs.length, ys.length); i++) {
    const x = xs[i]
    const y = ys[i]
    if (x === undefined) return -1
    if (y === undefined) return 1
    if (numeric(x) && numeric(y)) {
      // As numbers without overflow: by length without leading zeros, then text.
      const nx = x.replace(/^0+/, '')
      const ny = y.replace(/^0+/, '')
      if (nx.length !== ny.length) return nx.length < ny.length ? -1 : 1
      if (nx !== ny) return nx < ny ? -1 : 1
      continue
    }
    if (numeric(x)) return -1
    if (numeric(y)) return 1
    if (x !== y) return x < y ? -1 : 1
  }
  return 0
}

/** The minimum daemon version that supports `feature` — for hint copy. */
export function featureMinVersion(feature: FeatureKey): string {
  return FEATURES[feature]
}

/**
 * Does the ACTIVE host support `feature`?
 *   - local → always true.
 *   - remote with unknown version → false (caller must still tolerate it).
 *   - remote with a known version → semver gte against the feature min.
 *
 * Reads the connect-host store at call time (non-reactive). Components that
 * need to re-render on a host/version change use {@link useServerSupports}.
 */
export function serverSupports(feature: FeatureKey): boolean {
  const state = useConnectHostStore.getState()
  return supportsFor(state, feature)
}

/** Pure predicate over a store snapshot — shared by the function + hook so
 *  both apply identical rules (and so it's trivially unit-testable). */
function supportsFor(
  state: Pick<ConnectHostState, 'activeHost' | 'serverVersion'>,
  feature: FeatureKey,
): boolean {
  if (state.activeHost === 'local') return true
  const version = state.serverVersion
  if (!version) return false
  return gte(version, FEATURES[feature])
}

/**
 * React hook form of {@link serverSupports} — subscribes to the active host
 * + its cached version, so a component re-renders when either changes.
 */
export function useServerSupports(feature: FeatureKey): boolean {
  return useConnectHostStore((s) => supportsFor(s, feature))
}
