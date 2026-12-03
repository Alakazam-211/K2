// connect-host store — the host-aware connection substrate for K2 Connect
// (PRD: .k2so/prds/k2-connect-client-ux.md, build order step #1).
//
// The desktop client can target ANY daemon: the local bundled daemon
// ("This Mac"), a self-hosted box, or a hosted K2 Connect server. This
// store holds WHICH daemon the renderer is currently talking to and the
// address book of saved hosts.
//
// ## What lives here now (step #1/#2)
//   - `activeHost`: 'local' | ConnectHost  (default 'local')
//   - `hosts`: ConnectHost[]               (the saved address book)
//   - selectHost / addHost / removeHost mutators
//   - localStorage persistence of the host list MINUS the token.
//
// ## Persistence (step #3 — landed)
//   - The NON-SECRET host list persists to `~/.k2so/connect-hosts.json`
//     via the `connect_hosts_{read,write}` Tauri commands (localStorage
//     is kept as a synchronous boot cache / non-Tauri fallback).
//   - REMEMBERED tokens persist to the OS keychain via
//     `k2_secret_{set,get,delete}` (service `K2_CONNECT_KEYCHAIN_SERVICE`,
//     account = host.id). Non-remembered tokens stay in memory only.
//   - `hydrateFromDisk()` runs once at boot: loads the file then resolves
//     each remembered host's token from the keychain. Call it from the
//     app shell.
//
// ## What is deliberately deferred
//   - Remote AcceptancePolicy / soft-reconnect / latency readout
//     (steps #4/#5) — partially landed in the ConnectionGate work.
//
// ## Local is byte-identical
// When `activeHost === 'local'`, daemon-ws.ts resolves the exact same
// Tauri `daemon_ws_url` path it always has. This store is purely
// additive — a fresh install with no saved hosts behaves exactly as
// today.

import { unwrapBound } from '@/lib/k5-k2-import'
import { create } from 'zustand'
import { invoke } from '@tauri-apps/api/core'
import type { RemoteRecoveryState } from '@/lib/remote-recovery'
import { isWebClient } from '@/lib/is-web'
import { devRoomFrameHost } from '@/dev/room-frame-shim'
import { LOGIN_404_K2DEV_MESSAGE, k2DevApexLabel, loginUrlFor } from '@/lib/login-url'
import { CROSS_BRAND_NOT_ENABLED_MESSAGE, resolveCrossBrandLogin } from '@/lib/cross-brand-signin'
import { emitSoftResync, shouldEmitSoftResync } from '@/lib/soft-resync'
import { homeHostKey } from '@/lib/host-key'
import { VOICE_CHAT_ROLE, accessForRole, type HostAccess } from '@/lib/voice-chat-only'
import { fireLoginLanded, fireSavedHostRekey, type LoginLanded } from '@/lib/connect-host-hooks'
import {
  CONNECT_HOSTS_STORAGE_KEY,
  clearConnectHostsStorage,
  readConnectHostsStorage,
  writeConnectHostsStorage,
} from '@/lib/connect-hosts-storage'
import {
  logoutWebSession,
  persistWebSessionToken,
  withDaemonFetch,
} from '@/web/session-token'
import { BRAND_ID, PRODUCT_NAME } from '@/lib/brand'

/**
 * Keychain service name for remembered remote-host tokens. Each token is
 * stored under `(K2_CONNECT_KEYCHAIN_SERVICE, host.id)` via the
 * `k2_secret_*` Tauri commands. Exported so the Settings → Connections UI
 * can store/forget tokens with the SAME key the store reads on boot.
 */
export const K2_CONNECT_KEYCHAIN_SERVICE = 'dev.k2.connect.host-token'
/** Pre-0.40 service name — read fallback only, copied forward on first read. */
const LEGACY_K2_CONNECT_KEYCHAIN_SERVICE = 'com.k2so.connect.host-token'

/**
 * Keychain service name for a remembered remote-host PASSWORD. Distinct
 * from the session-token service above: the password is the long-lived
 * credential the user types once; the token is the short-lived session
 * bearer obtained from `POST /cli/auth/login`. When "remember password"
 * is on we persist the password here (keyed by host id) so connect-time
 * auto-login needs no prompt; the session token still lives under
 * {@link K2_CONNECT_KEYCHAIN_SERVICE}. Neither ever touches
 * connect-hosts.json.
 */
export const K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE = 'dev.k2.connect.host-password'
/** Pre-0.40 service name — read fallback only, copied forward on first read. */
const LEGACY_K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE = 'com.k2so.connect.host-password'

/**
 * A saved K2 server the client can connect to. Mirrors the Phase 3 PRD
 * §E.3 schema (with the §3 correction that the token does NOT live in
 * the persisted JSON — it goes to the keychain in step #3; for now it's
 * memory-only).
 */
export interface ConnectHost {
  /** Stable client-generated id (used as the dropdown key + removeHost arg). */
  id: string
  /** User-facing name shown in the switcher (e.g. "Hetzner box"). */
  label: string
  /** Hostname or IP of the daemon (no scheme, no port). */
  hostname: string
  /**
   * Account username for `POST /cli/auth/login` (connect-users, #617).
   * NON-SECRET — persists to connect-hosts.json alongside hostname/port.
   * Optional for backward-compat with hosts saved before connect-users
   * (those used a raw host token and have no username); a remote added
   * via the connect-users flow always has one. The local host never has
   * a username (it uses the daemon token).
   */
  username?: string
  /** Daemon port. For a secure hosted remote this is typically 443
   *  (and the port is omitted from the built URL). */
  port: number
  /**
   * TLS (K2 Connect step #4). When true, daemon-ws.ts builds
   * `https://`/`wss://` URLs and omits port 443 — for a hosted tunnel
   * like `rosita.k2.dev` where Caddy terminates TLS. Defaults to true
   * for non-local hostnames added via the switcher; false for
   * localhost/LAN direct-IP. Non-secret, so it persists to localStorage.
   */
  secure: boolean
  /**
   * SESSION token (rides as `?token=`). SECRET — never persisted to
   * localStorage or connect-hosts.json. Held in memory for the session.
   *
   * connect-users (#617): for a connect-users host this is the bearer
   * returned by `POST /cli/auth/login {username,password}` → it is NOT
   * the user's password. It's obtained at connect time (see
   * {@link loginToHost}) and cached in the keychain under
   * {@link K2_CONNECT_KEYCHAIN_SERVICE} via {@link rememberToken}.
   * A 401 from any `/cli/*` call means it expired → drop + re-login.
   *
   * Legacy hosts (no username) still carry a raw host token here.
   */
  token: string
  /**
   * "Remember password" toggle. When true the user's PASSWORD persists
   * to the keychain (under {@link K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE})
   * so connect-time auto-login needs no prompt; the session token is
   * also cached. When false, the password is entered each connect via
   * RemoteSignIn and never persisted.
   */
  remember: boolean
  /** Epoch ms of the last successful connect, or null if never. */
  lastConnectedAt: number | null
  /**
   * Voice & Chat only hint (prd-voice-chat-only-members-v1 §8.1, D4):
   * `'voice_chat'` when this login's role on that server was Voice & Chat
   * only at the last whoami. NON-SECRET; persisted with the host list so
   * the switcher hides the server before the first check (vs-live V18).
   * Only a hint: every whoami overwrites it, and the gate screen holds.
   */
  access?: HostAccess
}

/** The non-secret shape we persist to localStorage (everything except
 *  `token`). */
type PersistedHost = Omit<ConnectHost, 'token'>

/** A loopback / LAN-localhost hostname speaks plain HTTP — never TLS.
 *  Used to pick the `secure` default when adding a host: non-local
 *  hostnames (e.g. `rosita.k2.dev`) default to secure (TLS via the
 *  tunnel), localhost/127.0.0.1/::1 default to plain. */
export function isLocalHostname(hostname: string): boolean {
  const h = hostname.trim().toLowerCase()
  return (
    h === 'localhost' ||
    h === '127.0.0.1' ||
    h === '::1' ||
    h === '[::1]' ||
    h === '0.0.0.0'
  )
}

/** A session token belongs to the login and the address that made it.
 *  An edit that changes either (without a fresh sign-in) drops the token. */
export function sameLoginAt(
  a: Pick<ConnectHost, 'username' | 'hostname' | 'port' | 'secure'>,
  b: Pick<ConnectHost, 'username' | 'hostname' | 'port' | 'secure'>,
): boolean {
  return (
    (a.username ?? '').trim() === (b.username ?? '').trim() &&
    a.hostname.trim().toLowerCase() === b.hostname.trim().toLowerCase() &&
    a.port === b.port &&
    a.secure === b.secure
  )
}

export type ActiveHost = 'local' | ConnectHost

/** `setHostToken` options (0.46.8). */
export interface SetHostTokenOpts {
  /** The token is a RESTRICTED session (mustChangePassword). Absent = a
   *  full session. */
  restricted?: boolean
  /** A person's own sign-in (not the silent revival): when it replaces
   *  the ACTIVE host's full token, host-scoped stores reload. */
  signIn?: boolean
}

/**
 * A stable string identity for the active host — `'local'` for This Mac,
 * or `${id}:${hostname}:${port}` for a remote. Changes IFF the user
 * switches daemons. ConnectionGate keys the `<App>` remount on this, and
 * per-machine UI session stores (tabs.ts workspace sessions, ActiveBar
 * memory maps, active-agents pane state) subscribe to detect a host
 * CHANGE and reset their local-ID-keyed state so a remote host never
 * shows the local machine's workspaces (#625).
 *
 * Lives here (not ConnectionGate) so the session stores can reuse it
 * WITHOUT importing a React component — keeping the reset wiring free of
 * an import cycle (connect-host imports nothing app-side).
 */
export function activeHostKey(active: ActiveHost): string {
  return active === 'local' ? 'local' : `${active.id}:${active.hostname}:${active.port}`
}

// ── Home M2 hooks (MS28, MS61, MS62) ─────────────────────────────────────
// connect-host imports nothing app-side, so the connection pool, the Home
// store and the host-scoped storage re-key subscribe through these
// registries instead of being imported here.

/** MS61: the saved entry (other than `exceptId`) that already uses this
 *  host key, or null. Two saved entries for one server are refused. */
export function duplicateSavedHost(
  hosts: ConnectHost[],
  candidate: Pick<ConnectHost, 'hostname' | 'port' | 'secure'>,
  exceptId: string | null,
): ConnectHost | null {
  const key = homeHostKey(candidate)
  return hosts.find((h) => h.id !== exceptId && homeHostKey(h) === key) ?? null
}

/** The refusal copy for a duplicate saved server. */
export function duplicateSavedHostMessage(dup: Pick<ConnectHost, 'label' | 'hostname'>): string {
  return `Already saved as ${dup.label || dup.hostname}.`
}

/** Whether the active host carries a usable session: 'local' always does
 *  (per-boot daemon token, resolved by daemon-ws); a remote does IFF it
 *  holds a non-empty session token that is a FULL session. A RESTRICTED
 *  session (a temporary password: every route but whoami / change-password
 *  / logout answers 403 password_change_required) is not usable yet, so
 *  the fetch burst waits for the full token the rotation step mints.
 *  `expireSession` flips an active remote to tokenless; a sign-in mint
 *  flips it back. */
function activeHostAuthed(state: Pick<ConnectHostState, 'activeHost' | 'restrictedHosts'>): boolean {
  const active = state.activeHost
  return active === 'local' || (active.token.length > 0 && !state.restrictedHosts.includes(active.id))
}

/**
 * Subscribe to ACTIVE-HOST CHANGES (not every store mutation). `onChange`
 * fires when {@link activeHostKey} differs from the prior value — never on
 * the initial subscribe for the boot 'local' host, and never for unrelated
 * mutations (token refresh, host-list edits) that leave the active host
 * identity unchanged. Returns the zustand unsubscribe fn.
 *
 * It ALSO fires, with `nextKey === prevKey`, when the ACTIVE host's session
 * is MINTED — its token transitions empty → non-empty (RemoteSignIn /
 * loginToHost after `expireSession` dropped it). The host-switch fetch
 * burst every subscriber runs fires at `selectHost` time, when the new
 * host's session may be dead (a remote restart wiped it); those fetches
 * fail terminally with 'signin-required' and NOTHING else replays them —
 * the later sign-in re-activates the SAME host, so a key-only rule never
 * re-fires and every host-scoped store keeps the PREVIOUS host's data
 * while the top bar says the new host is connected (the switch-while-in-
 * Settings dashboard desync). A mint is the recovery point: replay the
 * burst. A token REFRESH (non-empty → non-empty, the revival path) does
 * NOT fire — daemon-cli's revive-and-replay already completes those
 * requests, and a mid-session full reset would churn live surfaces.
 *
 * 0.46.8 (temporary passwords on every login someone else makes): a
 * RESTRICTED session is not "authed", so signing in with a temporary
 * password does not fire (its burst would only collect 403s and leave
 * every list empty), and the FULL token the rotation step mints right
 * after IS the mint that fires. A person's own sign-in that replaces the
 * active host's token (loginToHost without `revival`, `sessionEpoch`)
 * also fires: they signed in again because something looked wrong, and
 * replaying the burst is the fix. Only the silent revival stays quiet.
 *
 * This is the single seam the per-machine session stores hook to clear
 * their local-ID-keyed state on a host switch (#625). It runs AFTER
 * `activeHost` has already flipped, so any reload the callback triggers
 * (e.g. `loadWorkspaceSessionsFromDb`) targets the NEW host via the
 * host-aware daemon-cli layer.
 */
export function onActiveHostChange(
  onChange: (nextKey: string, prevKey: string) => void,
): () => void {
  let lastKey = activeHostKey(useConnectHostStore.getState().activeHost)
  let lastAuthed = activeHostAuthed(useConnectHostStore.getState())
  let lastEpoch = useConnectHostStore.getState().sessionEpoch
  return useConnectHostStore.subscribe((state) => {
    const nextKey = activeHostKey(state.activeHost)
    const nextAuthed = activeHostAuthed(state)
    const keyChanged = nextKey !== lastKey
    // Same host, session minted (tokenless or restricted → full token):
    // the switch-time fetch burst died against the dead (or restricted)
    // session — replay it now that it can succeed. The authed → UNAUTHED
    // transition (expireSession, a restricted login) only records state:
    // firing there would launch a burst guaranteed to fail.
    const sessionMinted = !keyChanged && !lastAuthed && nextAuthed
    // Same host, the person signed in again (full → new full token).
    const reSignedIn = !keyChanged && nextAuthed && state.sessionEpoch !== lastEpoch
    lastAuthed = nextAuthed
    lastEpoch = state.sessionEpoch
    if (!keyChanged && !sessionMinted && !reSignedIn) return
    const prevKey = lastKey
    lastKey = nextKey
    onChange(nextKey, prevKey)
  })
}

/**
 * Live connection state for the ACTIVE host, driven by ConnectionGate's
 * boot-status poll. The switcher renders a status dot from this.
 *   - 'connecting' → gate is polling / app not yet mounted (or switching)
 *   - 'connected'  → gate accepted; app mounted against this host
 *   - 'offline'    → reserved seam (step #5 latency layer flips this on
 *     repeated poll failure; for now the gate only sets connecting/connected)
 */
export type ConnectionStatus = 'connecting' | 'connected' | 'offline'

export interface ConnectHostState {
  activeHost: ActiveHost
  hosts: ConnectHost[]
  /** Live status of the active host's connection (set by the gate). */
  connectionStatus: ConnectionStatus
  /**
   * The ACTIVE remote host's recovery state machine (owner contract — see
   * lib/remote-recovery.ts): 'connected' baseline, or exactly one of
   * 'reconnecting' (host down / still booting — never a login prompt) /
   * 'reauthenticating' (silent re-login underway) / 'signin-required' (the
   * one state that needs the user). Driven by ConnectionGate's health poll
   * + lib/remote-session's revival; rendered by the gate's banner, the
   * top-bar host indicator, and the Connections panel. Meaningless while
   * `activeHost === 'local'` (stays 'connected').
   */
  recovery: RemoteRecoveryState
  /**
   * Remote-capability cache (#638): the ACTIVE host's marketing version +
   * wire protocol, learned from its `/boot-status` when the ConnectionGate
   * accepts it. `lib/server-capabilities.ts` reads `serverVersion` to gate
   * newer client features (and to build "update the host to vX" hints).
   *
   * null until a boot-status lands, and reset to null on every host switch
   * / disconnect so a stale version never leaks across hosts. For the
   * LOCAL host this is left null and treated as "supports everything" by
   * serverSupports() (local is always paired with this app).
   */
  serverVersion: string | null
  serverProtocol: number | null
  /**
   * A host the user picked that needs the full-screen sign-in before it
   * can become active — i.e. it has no remembered/in-memory token, or a
   * previously-remembered one was rejected/expired. Null = no sign-in
   * pending. The sign-in overlay (mounted by ConnectionGate) reads this;
   * a remembered host with a resolved token bypasses it (silent auto
   * sign-in via `selectHost`). */
  pendingSignIn: ConnectHost | null
  /** When the sign-in overlay succeeds, should it SWITCH the active daemon to
   *  the signed-in host (true — switcher / auto-sign-in), or just cache the
   *  session token and close, staying on the current view (false — tile
   *  "Sign in" for management)? `requestSignIn` sets true; `signInForManagement`
   *  sets false. */
  signInActivate: boolean
  /**
   * PRD connect-login-edge-only W1/W2/W4: when true, the sign-in overlay
   * opens DIRECTLY on the "Set a new password" step for `pendingSignIn`
   * (the host carries its restricted session token). Set by
   * `requestPasswordRotation`; every other sign-in entry resets it so a
   * normal password prompt never inherits the rotation step.
   */
  signInRotate: boolean
  /** 0.46.8: ids of hosts whose in-memory token is a RESTRICTED session
   *  (signed in with a temporary password; only whoami / change-password
   *  / logout work until the rotation step mints a full one). Set by
   *  `setHostToken(id, token, { restricted })`; any other token write for
   *  the host clears it. Not persisted. */
  restrictedHosts: string[]
  /** 0.46.8: bumped when a person's own sign-in replaces the ACTIVE
   *  host's full token with another (see `onActiveHostChange`). */
  sessionEpoch: number
  /** Switch the active daemon. Pass 'local' for This Mac, or a saved
   *  ConnectHost. Sets `connectionStatus:'connecting'` then flips
   *  `activeHost` synchronously. The renderer routes daemon-data through
   *  host-aware `daemonCli*` calls that read `activeHost` from this store
   *  at call time, so there is no Rust-side override to await. */
  selectHost: (hostOrLocal: ActiveHost) => void
  /** Add (or replace by id) a host in the address book. Returns false and
   *  changes nothing when another saved entry already uses the same host
   *  key (MS61). An edit that changes the host key re-keys Home rows,
   *  host-prefixed keys and pool entries; an edit of the active entry
   *  refreshes `activeHost`. */
  addHost: (host: ConnectHost) => boolean
  /** Voice & Chat only (§8.1): write the whoami role's hint onto a saved
   *  host (and the active one), persisting only when it changed. A role of
   *  anything but `voice_chat` clears it. Unknown id: no-op. */
  setHostAccess: (id: string, role: string | null) => void
  /** MS62: another window rewrote the saved list (`storage` event). Merge
   *  it in, keeping this window's in-memory tokens. Never writes back. */
  applyExternalHosts: (raw: string | null) => void
  /** Remove a host by id. If it's the active host, fall back to 'local'.
   *  Also forgets any keychain token for that host. */
  removeHost: (id: string) => void
  /** Gate-driven: update the live connection status of the active host. */
  setConnectionStatus: (status: ConnectionStatus) => void
  /** Commit the active remote's recovery state (gate poll / revival). */
  setRecovery: (recovery: RemoteRecoveryState) => void
  /**
   * Gate-driven (#638): cache the ACTIVE host's version + protocol from its
   * accepted `/boot-status`. Pass `{version:null, protocol:null}` to clear
   * (the gate calls this on a host switch before re-polling). Called from
   * ConnectionGate's accept path.
   */
  setServerInfo: (info: { version: string | null; protocol: number | null }) => void
  /** Set a host's in-memory token (e.g. after a successful sign-in) so
   *  daemon-ws.ts can use it for the active connection. Does NOT touch
   *  the keychain — call `rememberToken`/`forgetToken` for that. When the
   *  updated host is the active remote, the `activeHost` object is swapped
   *  synchronously so host-aware `daemonCli*` calls pick up the new
   *  token on their next read. */
  setHostToken: (id: string, token: string, opts?: SetHostTokenOpts) => void
  /** Boot-time hydration: load the durable host list from
   *  ~/.k2so/connect-hosts.json, then resolve each REMEMBERED host's
   *  token from the keychain into memory. Idempotent; call once from the
   *  app shell. No-op (resolves) outside Tauri. */
  hydrateFromDisk: () => Promise<void>
  /** Open the full-screen sign-in for `host` (no/expired token). */
  requestSignIn: (host: ConnectHost) => void
  /** Open the sign-in overlay to cache a host's session token for tile-based
   *  management WITHOUT switching the active daemon (stays on the current
   *  view). On success the overlay just closes. */
  signInForManagement: (host: ConnectHost) => void
  /**
   * Open the sign-in overlay on the forced-rotation step for `host`
   * (W1/W2/W4). `host.token` must be the RESTRICTED session the daemon
   * minted (`mustChangePassword: true`) — the step reads the policy and
   * posts change-password with it, then re-logs-in with the new password
   * and only THEN activates the host. Idempotent for the same host.
   */
  requestPasswordRotation: (host: ConnectHost, opts?: { activate?: boolean }) => void
  /**
   * connect-users (#617) session expiry: a `/cli/*` call to a remote host
   * returned 401, so its cached session token is stale. Drop the
   * in-memory + keychain session token (NOT the remembered password) and
   * re-trigger the full-screen sign-in for that host. No-op for 'local'
   * or a host id that isn't the active remote (a stale 401 from a prior
   * host must not interrupt the current one). */
  expireSession: (hostId: string) => void
  /** Clear a SPECIFIC host's cached session token (in-memory + keychain),
   *  regardless of whether it's the active host. Unlike `expireSession` (which
   *  only fires for the active remote and raises the full-screen overlay), this
   *  is for the Connections TILES: when a per-host op is rejected as
   *  unauthorized, the tile clears the dead token so it flips to signed-out and
   *  shows its inline Sign-in button. Keeps the remembered password. No-op if
   *  the host already has no token. */
  clearHostToken: (hostId: string) => void
  /** Home M1 / MS59: drop a host's session token from MEMORY only. The
   *  keychain token, the `k2` CLI token mirror and the remembered password
   *  are all kept. Background failures (revive of a host that is not the
   *  window's active host) use this, so one window can never delete a login
   *  another window just refreshed. No-op if the host has no token. */
  dropSessionInMemory: (hostId: string) => void
  /** Dismiss the full-screen sign-in without switching. */
  cancelSignIn: () => void
  /**
   * Pick a host the user selected: if it already has a usable in-memory
   * token, switch to it directly (silent). Otherwise open the full-screen
   * sign-in. 'local' always switches directly (never needs auth). This is
   * the single entry point the switcher + auto-sign-in both call. */
  pickHost: (hostOrLocal: ActiveHost) => void
}

/** Best-effort access to localStorage. Returns null in non-browser
 *  (vitest node) contexts so the store still works headless. */
function getStorage(): Storage | null {
  try {
    if (typeof localStorage !== 'undefined') return localStorage
  } catch {
    /* SecurityError in some sandboxes — treat as unavailable */
  }
  return null
}

/** Load the persisted (token-less) host list. Tokens are NOT persisted,
 *  so loaded hosts start with an empty token + remember preserved.
 *  Dual-reads `k2.connect-hosts.v1` first, falls back to legacy
 *  `k2so.connect-hosts.v1`. */
function loadHosts(): ConnectHost[] {
  const storage = getStorage()
  if (!storage) return []
  const raw = readConnectHostsStorage(storage)
  return parsePersistedHosts(raw) ?? []
}

/** Parse the token-less host list JSON. Null when it is not a list. */
function parsePersistedHosts(raw: string | null): ConnectHost[] | null {
  if (!raw) return null
  let parsed: unknown
  try {
    parsed = JSON.parse(raw) as unknown
  } catch {
    return null
  }
  if (!Array.isArray(parsed)) return null
  return parsed
    .filter((h): h is PersistedHost => isPersistedHost(h))
    // `secure` may be absent in entries persisted before step #4 —
    // default to false (plain http/ws) so old saved hosts keep their
    // prior behaviour. Token is never persisted; starts empty.
    .map((h) => withKnownAccess({ ...h, secure: h.secure ?? false, token: '' }))
}

function isPersistedHost(h: unknown): h is PersistedHost {
  if (typeof h !== 'object' || h === null) return false
  const o = h as Record<string, unknown>
  return (
    typeof o.id === 'string' &&
    typeof o.label === 'string' &&
    typeof o.hostname === 'string' &&
    typeof o.port === 'number' &&
    // `username` optional (connect-users #617; absent on legacy raw-token
    // hosts). Reject only an explicitly wrong type.
    (o.username === undefined || typeof o.username === 'string') &&
    typeof o.remember === 'boolean' &&
    // `secure` optional for backward-compat (loadHosts defaults it to
    // false); reject only an explicitly wrong type.
    (o.secure === undefined || typeof o.secure === 'boolean') &&
    (o.lastConnectedAt === null || typeof o.lastConnectedAt === 'number')
  )
}

/** Keep `access` only when it is the one hint this client knows. */
function withKnownAccess<T extends { access?: unknown }>(h: T): T {
  if (h.access === undefined || h.access === VOICE_CHAT_ROLE) return h
  const { access: _drop, ...rest } = h
  return rest as T
}

/** Persist the host list MINUS the token. This is the security
 *  invariant: secrets never touch localStorage OR connect-hosts.json.
 *
 *  Two backends:
 *    1. localStorage — synchronous, so the next boot has the list
 *       immediately (the switcher renders before async hydration lands).
 *    2. `~/.k2so/connect-hosts.json` via the `connect_hosts_write` Tauri
 *       command — the durable, daemon/CLI-visible source of truth. Fire-
 *       and-forget; a failure leaves localStorage as the fallback. */
function persistHosts(hosts: ConnectHost[]): void {
  const sansToken: PersistedHost[] = hosts.map(({ token: _token, ...rest }) => rest)
  const json = JSON.stringify(sansToken)

  const storage = getStorage()
  if (storage) {
    try {
      // Canonical `k2.*` write + drop legacy `k2so.*` (migrate-on-write).
      writeConnectHostsStorage(storage, json)
    } catch {
      /* quota / disabled storage — non-fatal, hosts stay in memory + file */
    }
  }

  // Durable file write (Tauri only). Never blocks the caller.
  void invoke('connect_hosts_write', { json }).catch(() => {
    /* non-Tauri (vitest/web) or IO failure — localStorage covers boot */
  })
}

// ── Keychain helpers (remembered-token persistence) ─────────────────────
// Tokens for "Remember password" hosts live in the OS keychain, NEVER in
// localStorage or connect-hosts.json. Keyed by host id. All three are
// best-effort + Tauri-only; they no-op (resolve) in the vitest/web env.

/**
 * Mirror a Connect session token into `~/.k2/connect-tokens.json` so the
 * bash CLI (`k2 msg agent::host --inbox-silent …`) can upload tray files
 * without hand-editing that file (GH #60). Best-effort; never throws.
 */
async function mirrorCliConnectToken(
  hostname: string | undefined,
  token: string | null,
): Promise<void> {
  const host = (hostname || '').trim()
  if (!host) return
  try {
    if (token && token.length > 0) {
      await invoke('connect_cli_token_upsert', { hostname: host, token })
    } else {
      await invoke('connect_cli_token_delete', { hostname: host })
    }
  } catch {
    /* non-Tauri / write failure — CLI may still read keychain */
  }
}

/** Look up hostname for a host id from the current store (runtime only). */
function hostnameForHostId(hostId: string): string | undefined {
  try {
    return useConnectHostStore.getState().hosts.find((h) => h.id === hostId)?.hostname
  } catch {
    return undefined
  }
}

/**
 * Store a host's token in the keychain under its id (+ CLI mirror).
 * Pass `hostname` when known (login path) so the CLI mirror does not
 * depend on store lookup order.
 */
export async function rememberToken(
  hostId: string,
  token: string,
  hostname?: string,
): Promise<void> {
  try {
    await invoke('k2_secret_set', {
      service: K2_CONNECT_KEYCHAIN_SERVICE,
      account: hostId,
      secret: token,
    })
  } catch {
    /* keychain unavailable — caller keeps the token in memory */
  }
  // CLI tray file send reads connect-tokens.json / keychain by hostname.
  await mirrorCliConnectToken(hostname ?? hostnameForHostId(hostId), token)
}

/** The saved entry with this id (for a bound sign-in's origin check). */
function savedHostForId(hostId: string): ConnectHost | undefined {
  return useConnectHostStore.getState().hosts.find((h) => h.id === hostId)
}

/** Resolve a host's remembered token from the keychain, or null. */
export async function resolveToken(hostId: string): Promise<string | null> {
  try {
    const secret = await invoke<string | null>('k2_secret_get', {
      service: K2_CONNECT_KEYCHAIN_SERVICE,
      account: hostId,
    })
    // A sign-in K5 received from K2 is used only at the origin it was
    // handed over for (bound inside the item; k5-k2-import.ts).
    if (secret) return unwrapBound(secret, savedHostForId(hostId))
    // 0.40.0 rebrand: migrate a pre-rename entry forward on first read.
    const legacy = await invoke<string | null>('k2_secret_get', {
      service: LEGACY_K2_CONNECT_KEYCHAIN_SERVICE,
      account: hostId,
    })
    if (legacy) await rememberToken(hostId, legacy)
    return legacy ?? null
  } catch {
    return null
  }
}

/** Forget a host's remembered token (toggle-off / host removal). */
export async function forgetToken(hostId: string): Promise<void> {
  const hostname = hostnameForHostId(hostId)
  for (const service of [K2_CONNECT_KEYCHAIN_SERVICE, LEGACY_K2_CONNECT_KEYCHAIN_SERVICE]) {
    try {
      await invoke('k2_secret_delete', { service, account: hostId })
    } catch {
      /* idempotent — a missing entry is fine */
    }
  }
  await mirrorCliConnectToken(hostname, null)
}

// ── Keychain helpers (remembered-PASSWORD persistence) ──────────────────
// connect-users (#617): when "remember password" is on we cache the
// user's login password (NOT the session token) so connect-time
// auto-login needs no prompt. Same Tauri-only / best-effort contract as
// the token helpers, under a DISTINCT service so a host can have a
// remembered password and a separate cached session token.

/** Store a host's login password in the keychain under its id.
 *  Throws the keychain error (GH #42: a swallowed failure left hosts saved
 *  as "remembered" with nothing in the keychain). Sign-in paths should use
 *  {@link saveRememberedPassword}, which also un-marks the host. */
export async function rememberPassword(hostId: string, password: string): Promise<void> {
  // Hosted web: a password is never kept; the person signs in again.
  if (isWebClient()) return
  await invoke('k2_secret_set', {
    service: K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
    account: hostId,
    secret: password,
  })
}

function keychainErrorText(err: unknown): string {
  if (typeof err === 'string') return err
  if (err instanceof Error) return err.message
  return String(err)
}

/** User-facing copy when "Remember password" could not be honoured. */
export function rememberPasswordFailedMessage(err: unknown): string {
  return (
    "Signed in, but your password couldn't be saved to the keychain " +
    `(${keychainErrorText(err)}). You'll need to enter it next time.`
  )
}

/**
 * "Remember password" on a successful sign-in (GH #42). Writes the password
 * to the keychain; on failure, un-marks the saved host (`remember: false`,
 * persisted) so nothing claims a password that isn't there, and returns the
 * message to show. Returns null when the password was stored.
 */
export async function saveRememberedPassword(
  hostId: string,
  password: string,
): Promise<string | null> {
  if (isWebClient()) {
    // Hosted web never remembers a password: make sure the host doesn't
    // claim one. Nothing failed, so nothing to show.
    const store = useConnectHostStore.getState()
    const saved = store.hosts.find((h) => h.id === hostId)
    if (saved && saved.remember) store.addHost({ ...saved, remember: false })
    return null
  }
  try {
    await rememberPassword(hostId, password)
    return null
  } catch (err) {
    const store = useConnectHostStore.getState()
    const saved = store.hosts.find((h) => h.id === hostId)
    if (saved && saved.remember) store.addHost({ ...saved, remember: false })
    return rememberPasswordFailedMessage(err)
  }
}

/** Resolve a host's remembered login password from the keychain, or null. */
export async function resolvePassword(hostId: string): Promise<string | null> {
  if (isWebClient()) return null
  try {
    const secret = await invoke<string | null>('k2_secret_get', {
      service: K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
      account: hostId,
    })
    if (secret) return unwrapBound(secret, savedHostForId(hostId))
    // 0.40.0 rebrand: migrate a pre-rename entry forward on first read.
    const legacy = await invoke<string | null>('k2_secret_get', {
      service: LEGACY_K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
      account: hostId,
    })
    if (legacy) {
      // Best-effort forward copy: the legacy entry still answers next time.
      try {
        await rememberPassword(hostId, legacy)
      } catch {
        /* keep reading the legacy entry */
      }
    }
    return legacy ?? null
  } catch {
    return null
  }
}

/** Forget a host's remembered login password (toggle-off / host removal). */
export async function forgetPassword(hostId: string): Promise<void> {
  for (const service of [K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE, LEGACY_K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE]) {
    try {
      await invoke('k2_secret_delete', { service, account: hostId })
    } catch {
      /* idempotent — a missing entry is fine */
    }
  }
}

// ── Login (connect-users #617) ───────────────────────────────────────────

/** Build `<scheme>://<host>[:<port>]` for a host, matching daemon-ws.ts:
 *  secure+443 omits the port; everything else carries it. Exported for the
 *  session-authed helpers that must stay on the host's OWN origin (policy
 *  read, change-password — lib/password-rotation.ts). */
/** `GET /cli/auth/whoami` on one saved host with `token` (the fresh login
 *  the add-server flow holds): its `role`, or null when it didn't answer
 *  one (prd-voice-chat-only-members-v1 §8.4). */
export async function fetchHostWhoamiRole(host: ConnectHost, token: string): Promise<string | null> {
  try {
    const res = await fetch(`${hostBaseUrl(host)}/cli/auth/whoami?token=${encodeURIComponent(token)}`, {
      method: 'GET',
      signal: AbortSignal.timeout(8_000),
    })
    if (!res.ok) return null
    const body = (await res.json()) as { role?: unknown }
    return typeof body?.role === 'string' && body.role.length > 0 ? body.role : null
  } catch (err) {
    console.warn('[add-server] whoami after sign-in failed:', err)
    return null
  }
}

export function hostBaseUrl(host: Pick<ConnectHost, 'hostname' | 'port' | 'secure'>): string {
  const scheme = host.secure ? 'https' : 'http'
  const authority = host.secure && host.port === 443 ? host.hostname : `${host.hostname}:${host.port}`
  return `${scheme}://${authority}`
}

/** Result of {@link loginToHost}. On success the session token is also
 *  committed into the store (setHostToken) so daemon-ws.ts uses it.
 *
 *  `mustChangePassword` (PRD connect-login-edge-only W1/W4): the daemon
 *  minted a RESTRICTED session for a site-created user who still holds the
 *  temporary password. The token works only for whoami / users-policy /
 *  change-password / logout; every other route 403s
 *  `password_change_required`. Callers MUST NOT treat the host as signed in
 *  until the rotation step (components/PasswordRotationStep) completes and
 *  re-logs-in with the new password.
 *
 *  Failure `kind` lets programmatic callers (runtime session revival,
 *  lib/remote-session.ts) branch without matching user-facing copy:
 *    - 'auth'        → the daemon REJECTED the credentials (401) — retrying
 *                      with the same password can never succeed.
 *    - 'not-found'   → the login endpoint answered 404. On a hosted
 *                      `.k2.dev` host this is the edge-only gate (D3): the
 *                      request did not reach the daemon through a signing
 *                      edge. Terminal for this attempt — never a transient.
 *    - 'unreachable' → connection-level failure after every retry — the
 *                      credentials were never evaluated.
 *    - 'server'      → the endpoint answered but isn't a usable login
 *                      (other non-2xx, malformed body, missing username). */
export type LoginResult =
  | { ok: true; token: string; mustChangePassword: boolean }
  | {
      ok: false
      kind: 'auth' | 'not-found' | 'unreachable' | 'server' | 'throttled'
      reason: string
      /** 'throttled' only: the server's `Retry-After`, in seconds, when sent. */
      retryAfterSec?: number | null
    }

/** MS31: the copy for a 429 from a login (the daemon's 5-per-IP limit or
 *  the `*.app.k2.dev` edge's). */
export function throttledLoginMessage(retryAfterSec: number | null): string {
  if (retryAfterSec === null) return 'Too many sign-ins from this network. Try again in a few minutes.'
  const min = Math.max(1, Math.ceil(retryAfterSec / 60))
  return `Too many sign-ins from this network. Try again in ${min} min.`
}

/**
 * 0.46.20: the daemon locked this login for this device after too many
 * wrong passwords (`423 Locked`, `code: "signin_locked"`,
 * `retryAfterSecs` + `Retry-After`). The same words the daemon sends.
 */
export function lockedLoginMessage(retryAfterSec: number | null): string {
  if (retryAfterSec === null) return 'Too many tries. Try again in a few minutes.'
  const min = Math.max(1, Math.ceil(retryAfterSec / 60))
  return `Too many tries. Try again in ${min} ${min === 1 ? 'minute' : 'minutes'}.`
}

/** `Retry-After` as seconds (delta-seconds or an HTTP date), or null. */
export function parseRetryAfter(value: string | null, nowMs: number = Date.now()): number | null {
  if (value === null) return null
  const t = value.trim()
  if (/^\d+$/.test(t)) return Number(t)
  const at = Date.parse(t)
  if (Number.isNaN(at)) return null
  return Math.max(0, Math.ceil((at - nowMs) / 1000))
}

/** Daemon `POST /cli/auth/login` success body. */
interface LoginResponse {
  token: string
  username: string
  // ISO-8601 string from the daemon (e.g. "2026-07-20T20:38:56+00:00"),
  // NOT an epoch number — parse with Date.parse() if you ever do date math.
  expiresAt: string
  // Always-present boolean on current daemons; optional here so an older
  // daemon's body (no field) reads as "no rotation required".
  mustChangePassword?: boolean
}

/**
 * Exchange `{username, password}` for a session token via
 * `POST <host>/cli/auth/login` (connect-users #617). On 200 the returned
 * session token is committed to the host (setHostToken) and the host's
 * lastConnectedAt is stamped, then cached to the keychain via
 * rememberToken so daemon-ws.ts / a fresh boot can reuse it. A 401 (or
 * any non-2xx) surfaces a friendly reason WITHOUT mutating state.
 *
 * Hosted web (`VITE_WEB`): also sends `web: true` + `X-K2-Client: web` +
 * `credentials: 'include'` so the daemon sets the HttpOnly `k2_session`
 * cookie (PRD §2.3). The JSON `token` is still stored in memory for
 * pragmatic WebSocket query auth.
 *
 * The PASSWORD is NOT persisted here — the caller (Add-server /
 * RemoteSignIn) decides whether to rememberPassword based on the
 * "remember" toggle. This helper only deals in the session token.
 */
export async function loginToHost(
  host: ConnectHost,
  password: string,
  timeoutMs = 8000,
  opts: { revival?: boolean } = {},
): Promise<LoginResult> {
  const username = host.username?.trim() ?? ''
  if (!username) {
    return { ok: false, kind: 'server', reason: 'This server has no username configured.' }
  }
  // D1/D2/D4: the ONE place the login URL is built. A hosted apex
  // `https://<label>.<zone>` host under either of our zones (k2.dev,
  // k5.dev; in either of our brands) signs in through that zone's
  // first-party edge (`https://<label>.app.<zone>`), which attests the request for the
  // daemon's edge-only gate; every other host (LAN, self-host, custom
  // domain, nested label, plain http) keeps its own origin. Nothing else —
  // token use, WS, whoami, revive probes, policy/change-password — moves.
  const base = hostBaseUrl(host)
  let url = loginUrlFor(base)
  let viaEdge = k2DevApexLabel(base) !== null
  // 0.46.20: a server of another brand in this app's built-in zone list
  // signs in through ITS OWN edge, only when its `/boot-status` names that
  // edge and the edge checks out (lib/cross-brand-signin); else nothing is
  // sent. Every other host keeps the rule above.
  if (!viaEdge) {
    const plan = await resolveCrossBrandLogin(base, { timeoutMs })
    if (plan.kind === 'unreachable') {
      return { ok: false, kind: 'unreachable', reason: `Couldn't reach ${host.hostname} to read how it signs in. Try again.` }
    }
    if (plan.kind === 'refused') return { ok: false, kind: 'not-found', reason: plan.reason }
    if (plan.kind === 'edge') {
      url = plan.url
      viaEdge = true
    }
  }
  // The password POST is sent ONCE, never retried here (no withRemoteRetry):
  // every try counts toward the server's lockout, and a throw does not prove
  // the server never saw it (the answer can be lost after the password was
  // checked). The dead-pooled-socket case (issue #5) still evicts the socket
  // on the throw, so the person's next click opens a fresh one.
  const web = isWebClient()
  // Daemon sets Set-Cookie: k2_session=… when web:true OR X-K2-Client: web.
  // `app`: which brand's app signs in (0.46.20); the server decides with it
  // only for a login through its edge from another brand's app.
  const loginBody: Record<string, unknown> = web
    ? { username, password, web: true, app: BRAND_ID }
    : { username, password, app: BRAND_ID }
  let resp: Response | undefined
  try {
    resp = await fetch(
      url,
      withDaemonFetch({
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(loginBody),
        signal: AbortSignal.timeout(timeoutMs),
        // 0.46.20 (Steward S1): a 307/308 would send the password on to
        // wherever it points; never follow one.
        redirect: 'error',
      }),
    )
  } catch {
    /* a connection-level error or the timeout — handled below */
  }
  if (!resp) {
    return {
      ok: false,
      kind: 'unreachable',
      reason: `Couldn't establish a connection to ${host.hostname}. The server may be reachable — try again, and if it keeps failing, quit and relaunch ${PRODUCT_NAME}.`,
    }
  }
  if (resp.status === 401) {
    return { ok: false, kind: 'auth', reason: 'Invalid username or password.' }
  }
  if (resp.status === 429) {
    const retryAfterSec = parseRetryAfter(resp.headers.get('Retry-After'))
    return { ok: false, kind: 'throttled', reason: throttledLoginMessage(retryAfterSec), retryAfterSec }
  }
  if (resp.status === 423) {
    // 0.46.20: this login is locked for this device (too many wrong
    // passwords). Like a throttle: no automatic retry until it ends.
    let fromBody: number | null = null
    try {
      const b = (await resp.json()) as { retryAfterSecs?: unknown }
      if (typeof b.retryAfterSecs === 'number' && b.retryAfterSecs > 0) fromBody = b.retryAfterSecs
    } catch {
      /* no JSON body: the header alone says how long */
    }
    const retryAfterSec = parseRetryAfter(resp.headers.get('Retry-After')) ?? fromBody
    return { ok: false, kind: 'throttled', reason: lockedLoginMessage(retryAfterSec), retryAfterSec }
  }
  if (resp.status === 404) {
    // D3: on a hosted `.k2.dev` host a 404 is the daemon's edge-only gate
    // (or an edge that is not signing yet) — never a transient. Elsewhere
    // it just isn't a K2 login endpoint. Either way: terminal for this
    // attempt (remote-session must not backoff-loop on it).
    return {
      ok: false,
      kind: 'not-found',
      reason: viaEdge
        ? LOGIN_404_K2DEV_MESSAGE
        : `Server returned 404. It may not be a ${PRODUCT_NAME} server.`,
    }
  }
  // 0.46.20: the server turned off sign-in from other brands' apps.
  if (resp.status === 403 && (await resp.text().catch(() => '')).includes('other_apps_off')) {
    return { ok: false, kind: 'not-found', reason: CROSS_BRAND_NOT_ENABLED_MESSAGE }
  }
  if (!resp.ok) {
    return { ok: false, kind: 'server', reason: `Server returned ${resp.status}. It may not be a ${PRODUCT_NAME} server.` }
  }
  // Note: when the desktop client logs in through the edge Worker the
  // response may carry a `Set-Cookie: k2_session=…` for the edge origin.
  // The desktop never reads it — the JSON `token` below is the credential
  // it uses — and nothing here inspects response headers, so that cookie is
  // inert on desktop and exactly what the hosted web build wants.
  let body: LoginResponse
  try {
    body = (await resp.json()) as LoginResponse
  } catch {
    return { ok: false, kind: 'server', reason: 'Server response was not a valid login.' }
  }
  if (typeof body.token !== 'string' || body.token.length === 0) {
    return { ok: false, kind: 'server', reason: 'Server did not return a session token.' }
  }
  const mustChangePassword = body.mustChangePassword === true
  // Commit the session token into the store + stamp lastConnectedAt so
  // daemon-ws.ts (which reads activeHost.token) picks it up, and cache it
  // to the keychain for a silent next connect.
  const store = useConnectHostStore.getState()
  // 0.46.8: a restricted session is kept (the rotation step and the
  // revival read it) but marked, so it is not "signed in" for the stores
  // that reload on a mint; the full token after rotation is the mint.
  store.setHostToken(host.id, body.token, { restricted: mustChangePassword, signIn: !opts.revival })
  const existing = store.hosts.find((h) => h.id === host.id)
  if (existing) {
    store.addHost({ ...existing, token: body.token, lastConnectedAt: Date.now() })
  }
  await rememberToken(host.id, body.token, host.hostname)
  const landed: LoginLanded = {
    host: useConnectHostStore.getState().hosts.find((h) => h.id === host.id) ?? { ...host, token: body.token },
    token: body.token,
    mustChangePassword,
  }
  fireLoginLanded(landed)
  return { ok: true, token: body.token, mustChangePassword }
}

// Resolves once `hydrateFromDisk` has put the remembered tokens in memory
// (at once on the web client, which has no keychain). Until then the host
// list holds no tokens, which is not the same as "not signed in".
let markConnectHostsLoaded: () => void = () => {}
const connectHostsLoadedPromise = new Promise<void>((resolve) => {
  markConnectHostsLoaded = resolve
})

/** Resolves once the saved hosts' remembered tokens are in memory. */
export function connectHostsLoaded(): Promise<void> {
  return connectHostsLoadedPromise
}

export const useConnectHostStore = create<ConnectHostState>((set, get) => ({
  // Dev-only Home P1.5 spike: a `#room=<hostId>` frame boots on that host.
  activeHost: devRoomFrameHost<ConnectHost>() ?? 'local',
  hosts: loadHosts(),
  connectionStatus: 'connecting',
  recovery: { kind: 'connected' },
  pendingSignIn: null,
  signInActivate: true,
  signInRotate: false,
  serverVersion: null,
  serverProtocol: null,
  restrictedHosts: [],
  sessionEpoch: 0,

  selectHost: (hostOrLocal) => {
    // Hosted web client: never activate the Tauri local-daemon path
    // (`daemon_ws_url`). Boot seeds a same-origin ConnectHost; ignore
    // any attempt to switch to 'local'.
    if (isWebClient() && hostOrLocal === 'local') {
      return
    }
    // Enter 'connecting' + clear any pending sign-in, then flip
    // `activeHost`. The gate flips to 'connected' once the new host
    // accepts. Daemon-data flows through host-aware `daemonCli*` calls
    // that read `activeHost` from this store at call time, so the flip is
    // synchronous — there is no Rust-side proxy override to await.
    //
    // #638: a host switch invalidates the cached remote version/protocol —
    // null them so server-capabilities never reports the OLD host's
    // capabilities for the NEW one. The gate re-caches on the next accept.
    set({
      connectionStatus: 'connecting',
      pendingSignIn: null,
      signInRotate: false,
      activeHost: hostOrLocal,
      serverVersion: null,
      serverProtocol: null,
      // A host switch starts from the healthy baseline — the previous
      // host's recovery state must never bleed onto the new one.
      recovery: { kind: 'connected' },
    })
    // Soft-resync / R1: drop any in-flight WS-drop debounce so the new
    // host does not inherit the previous host's episode. Dynamic import
    // avoids a connect-host ↔ remote-ws-drop cycle (drop module reads this
    // store).
    void import('@/lib/remote-ws-drop').then((m) => m.resetRemoteEventsDropState())
  },

  requestSignIn: (host) => {
    // Switcher / auto-sign-in path: on success, SWITCH the active daemon to
    // this host (the default).
    set({ pendingSignIn: host, signInActivate: true, signInRotate: false })
  },

  signInForManagement: (host) => {
    // Tile "Sign in" path: authenticate to cache this host's session token so
    // its owner-gated tile controls (Restart / Check-for-updates / federation
    // toggle) work — but DON'T switch the active daemon. The overlay closes on
    // success (no switch), so the user stays on the local K2 Connect view.
    set({ pendingSignIn: host, signInActivate: false, signInRotate: false })
  },

  requestPasswordRotation: (host, opts) => {
    const { pendingSignIn, signInRotate } = get()
    // Idempotent: a burst of `password_change_required` 403s from many
    // panes must not re-render the overlay per response.
    if (signInRotate && pendingSignIn && pendingSignIn.id === host.id) return
    // `activate` mirrors requestSignIn vs signInForManagement: a switch /
    // active-host rotation switches on completion; a background tile's
    // revival just caches the fresh session and closes.
    set({ pendingSignIn: host, signInActivate: opts?.activate ?? true, signInRotate: true })
  },

  expireSession: (hostId) => {
    const { activeHost, hosts } = get()
    // Only act when the EXPIRED host is the active remote — a late 401
    // from a host we already switched away from must not hijack the UI.
    if (activeHost === 'local' || activeHost.id !== hostId) return
    // Drop the dead session token in memory + keychain (keep the
    // remembered password so RemoteSignIn can offer auto-login).
    const cleared = hosts.map((h) => (h.id === hostId ? { ...h, token: '' } : h))
    const clearedActive: ActiveHost = { ...activeHost, token: '' }
    void forgetToken(hostId)
    // Web: revoke server-side session + clear k2_session cookie, and drop
    // the tab-session bearer so reload re-prompts login.
    if (isWebClient()) {
      void logoutWebSession(hostBaseUrl(activeHost))
    } else {
      persistWebSessionToken('')
    }
    // Reflect the dropped token in the host list, raise the sign-in
    // overlay, and flip `activeHost` to the tokenless host — all
    // synchronously. Host-aware `daemonCli*` calls read `activeHost.token`
    // at call time, so a tokenless active host simply can't fire authed
    // remote requests until the user re-signs-in.
    set({
      hosts: cleared,
      pendingSignIn: clearedActive,
      signInRotate: false,
      connectionStatus: 'connecting',
      activeHost: clearedActive,
      // #638: session expired → drop the cached capability info until the
      // re-authed host re-accepts and the gate re-caches it.
      serverVersion: null,
      serverProtocol: null,
      // Recovery contract: expiry means automatic re-auth is off the table
      // (no/rejected stored credentials) — the ONE state that needs the user.
      recovery: { kind: 'signin-required' },
    })
  },

  clearHostToken: (hostId) => {
    const { hosts } = get()
    // No-op if it's already tokenless — avoids a needless re-render/keychain hit.
    if (!hosts.some((h) => h.id === hostId && h.token)) return
    const cleared = hosts.map((h) => (h.id === hostId ? { ...h, token: '' } : h))
    void forgetToken(hostId)
    set({ hosts: cleared })
  },

  dropSessionInMemory: (hostId) => {
    const { hosts } = get()
    if (!hosts.some((h) => h.id === hostId && h.token)) return
    set({ hosts: hosts.map((h) => (h.id === hostId ? { ...h, token: '' } : h)) })
  },

  cancelSignIn: () => {
    set({ pendingSignIn: null, signInRotate: false })
  },

  pickHost: (hostOrLocal) => {
    if (hostOrLocal === 'local') {
      // Web never has a local daemon — selectHost no-ops; keep current.
      if (isWebClient()) return
      get().selectHost('local')
      return
    }
    // A usable in-memory session token (resolved from the keychain on
    // boot, or set during a prior login this session) → switch silently.
    if (hostOrLocal.token && hostOrLocal.token.length > 0) {
      get().selectHost(hostOrLocal)
      return
    }
    // connect-users (#617): no live session token, but if the user
    // remembered their PASSWORD we can auto-login without prompting.
    // Only applies to connect-users hosts (those have a username).
    if (hostOrLocal.username && hostOrLocal.username.length > 0) {
      // Through the one automatic sign-in gate (one try per server; after
      // one fails the saved password is not even read). Imported late: it
      // imports this store.
      void import('@/lib/auto-sign-in').then(async ({ autoSignIn, savedPasswordFor }) => {
        const pw = await savedPasswordFor(hostOrLocal)
        if (pw) {
          const result = await autoSignIn(hostOrLocal, pw)
          if (result.ok) {
            // loginToHost committed the session token; re-read the host so
            // selectHost carries it.
            const refreshed = get().hosts.find((h) => h.id === hostOrLocal.id)
            const withToken = refreshed ?? { ...hostOrLocal, token: result.token }
            if (result.mustChangePassword) {
              // W4: the remembered password is a TEMPORARY one — the session
              // is restricted. Not signed in yet: open the rotation step
              // (the person types the temporary password) instead of
              // switching.
              get().requestPasswordRotation(withToken)
              return
            }
            get().selectHost(withToken)
            return
          }
        }
        // No remembered password, or it was rejected/expired, or the gate
        // made no try → prompt (RemoteSignIn shows the gate's reason).
        get().requestSignIn(hostOrLocal)
      })
      return
    }
    // Legacy raw-token host with no token → full-screen sign-in.
    get().requestSignIn(hostOrLocal)
  },

  setConnectionStatus: (status) => {
    set({ connectionStatus: status })
  },

  setRecovery: (recovery) => {
    // No-op on an identical state: the gate re-commits on every health tick
    // (~4s), and a fresh-but-equal object would re-render every subscriber.
    const prev = get().recovery
    if (
      prev.kind === recovery.kind &&
      (prev.kind !== 'reconnecting' ||
        recovery.kind !== 'reconnecting' ||
        prev.bootPhase === recovery.bootPhase)
    ) {
      return
    }
    const isRemote = get().activeHost !== 'local'
    // Always-on prod breadcrumb for remote hosts only (after dedupe).
    if (isRemote) {
      // eslint-disable-next-line no-console
      console.warn('[recovery]', prev.kind, '→', recovery.kind)
    }
    set({ recovery })
    // Soft-resync (D4a): remote recovery edge into `connected` → force
    // held panes to grid-only re-attach. soft-resync is store-free so this
    // cannot cycle. connected→connected is already filtered above.
    if (shouldEmitSoftResync(prev, recovery, { isRemote })) {
      emitSoftResync('recovery-connected')
    }
  },

  setServerInfo: ({ version, protocol }) => {
    set({ serverVersion: version, serverProtocol: protocol })
  },

  addHost: (host) => {
    const { hosts: existing, activeHost } = get()
    const prev = existing.find((h) => h.id === host.id)
    const newKey = homeHostKey(host)
    const prevKey = prev ? homeHostKey(prev) : null
    // MS61: never introduce a second saved entry for one server. An entry
    // that already shared its key with another one (saved before this
    // rule) keeps saving: existing duplicates are kept.
    const dup = duplicateSavedHost(existing, host, host.id)
    if (dup && prevKey !== newKey) {
      console.warn(`[connect-host] refused a duplicate saved server: ${newKey} is ${dup.label || dup.hostname}`)
      return false
    }
    // Replace-by-id so re-adding/editing an existing entry updates in
    // place rather than duplicating.
    const without = existing.filter((h) => h.id !== host.id)
    const next = [...without, host]
    persistHosts(next)
    // MS61: an edit of the ACTIVE entry refreshes `activeHost`, so the
    // request layer and the App key see the new address. A missing token
    // on the edited copy keeps the live session only for the same login at
    // the same address; otherwise the window signs in again.
    const editsActive = activeHost !== 'local' && activeHost.id === host.id
    if (editsActive) {
      const token = host.token.length > 0 ? host.token : sameLoginAt(activeHost, host) ? activeHost.token : ''
      set({ hosts: next, activeHost: { ...host, token } })
    } else {
      set({ hosts: next })
    }
    if (prevKey !== null && prevKey !== newKey) fireSavedHostRekey(prevKey, newKey, host)
    return true
  },

  setHostAccess: (id, role) => {
    const { hosts, activeHost } = get()
    const access = accessForRole(role)
    const patch = (h: ConnectHost): ConnectHost => {
      if (access) return { ...h, access }
      const { access: _drop, ...rest } = h
      return rest
    }
    const prev = hosts.find((h) => h.id === id)
    if (!prev) {
      // The hosted web client's one same-origin host may be active without
      // a saved entry: the hint still rides the active host.
      if (activeHost !== 'local' && activeHost.id === id && activeHost.access !== access) {
        set({ activeHost: patch(activeHost) })
      }
      return
    }
    if (prev.access === access) return
    const next = hosts.map((h) => (h.id === id ? patch(h) : h))
    persistHosts(next)
    if (activeHost !== 'local' && activeHost.id === id) {
      set({ hosts: next, activeHost: patch(activeHost) })
    } else {
      set({ hosts: next })
    }
  },

  applyExternalHosts: (raw) => {
    // Hosted web seeds its one same-origin host; nothing to sync.
    if (isWebClient()) return
    const persisted = parsePersistedHosts(raw)
    if (persisted === null) return
    const { hosts: mine, activeHost } = get()
    const byId = new Map(mine.map((h) => [h.id, h]))
    // The token held here stays only while the entry is the same login at
    // the same address (an edit in another window may have changed either).
    const next: ConnectHost[] = persisted.map((p) => {
      const old = byId.get(p.id)
      return { ...p, token: old && sameLoginAt(old, p) ? old.token : '' }
    })
    const rekeys: Array<{ oldKey: string; newKey: string; host: ConnectHost }> = []
    for (const h of next) {
      const old = byId.get(h.id)
      if (old && homeHostKey(old) !== homeHostKey(h)) {
        rekeys.push({ oldKey: homeHostKey(old), newKey: homeHostKey(h), host: h })
      }
    }
    // Keep this window on its server. An edit of the active entry in
    // another window refreshes it here too (MS61); a removal elsewhere
    // never yanks this window off it.
    let nextActive: ActiveHost = activeHost
    if (activeHost !== 'local') {
      const edited = next.find((h) => h.id === activeHost.id)
      if (edited) nextActive = { ...edited, token: sameLoginAt(activeHost, edited) ? activeHost.token : '' }
    }
    set({ hosts: next, activeHost: nextActive })
    for (const r of rekeys) fireSavedHostRekey(r.oldKey, r.newKey, r.host)
    // A server saved in another window: pick up its remembered token.
    for (const h of next) {
      if (byId.has(h.id) || !h.remember) continue
      void resolveToken(h.id).then((token) => {
        if (!token) return
        const still = get().hosts.find((x) => x.id === h.id)
        if (still && still.token.length === 0) get().setHostToken(h.id, token)
      })
    }
  },

  removeHost: (id) => {
    const { hosts, activeHost } = get()
    const next = hosts.filter((h) => h.id !== id)
    persistHosts(next)
    // Drop any remembered session token AND password from the keychain
    // too (best-effort).
    void forgetToken(id)
    void forgetPassword(id)
    // If we removed the currently-active host, fall back to local.
    // Web: never fall back to 'local' (no Tauri daemon_ws_url). Keep the
    // current active host object even if it was removed from the book —
    // boot-host re-seeds same-origin on next load.
    const removedActive = activeHost !== 'local' && activeHost.id === id
    const nextActive: ActiveHost =
      removedActive && !isWebClient() ? 'local' : activeHost
    // #638: if the removed host was active, we fell back to 'local' — drop
    // the removed host's cached capability info.
    set(
      removedActive && !isWebClient()
        ? { hosts: next, activeHost: nextActive, serverVersion: null, serverProtocol: null }
        : { hosts: next, activeHost: nextActive },
    )
  },

  setHostToken: (id, token, opts) => {
    const { hosts, activeHost, restrictedHosts, sessionEpoch } = get()
    const hosts2 = hosts.map((h) => (h.id === id ? { ...h, token } : h))
    const restricted = opts?.restricted === true && token.length > 0
    const wasRestricted = restrictedHosts.includes(id)
    const restrictedHosts2 =
      restricted === wasRestricted
        ? restrictedHosts
        : restricted
          ? [...restrictedHosts, id]
          : restrictedHosts.filter((h) => h !== id)
    // A person signed in again on the active host, full → new full token.
    const isActive = activeHost !== 'local' && activeHost.id === id
    const reSignIn =
      opts?.signIn === true &&
      isActive &&
      !restricted &&
      !wasRestricted &&
      activeHost.token.length > 0 &&
      activeHost.token !== token
    // Keep the active host object in sync if it's the one being updated,
    // so daemon-ws.ts + host-aware `daemonCli*` calls (which read
    // activeHost.token) see the new token. All synchronous — there is no
    // Rust-side proxy override to refresh.
    const active2: ActiveHost =
      activeHost !== 'local' && activeHost.id === id
        ? { ...activeHost, token }
        : activeHost
    set({
      hosts: hosts2,
      activeHost: active2,
      restrictedHosts: restrictedHosts2,
      sessionEpoch: reSignIn ? sessionEpoch + 1 : sessionEpoch,
    })
    // Web: mirror the bearer into sessionStorage so a reload can still
    // open WebSockets with ?token= (pragmatic; HTTP uses the k2_session
    // cookie). Cookie is set by login's Set-Cookie — not writable from JS.
    if (
      isWebClient() &&
      activeHost !== 'local' &&
      activeHost.id === id
    ) {
      persistWebSessionToken(token)
    }
  },

  hydrateFromDisk: async () => {
    // Hosted web: address book + active host are seeded by boot-host.ts
    // from window.location + session/local storage. The Tauri
    // connect_hosts_read shim returns `[]`, which would wipe that seed —
    // so skip disk/keychain hydration entirely on web.
    if (isWebClient()) {
      markConnectHostsLoaded()
      return
    }
    try {
      await hydrateHostsFromDisk(set, get)
    } finally {
      markConnectHostsLoaded()
    }
  },
}))

async function hydrateHostsFromDisk(
  set: (partial: Partial<ConnectHostState>) => void,
  get: () => ConnectHostState,
): Promise<void> {
  // 1. Load the durable host list. Falls back to whatever the
  //    constructor already loaded from localStorage on failure.
  let fileHosts: ConnectHost[] | null = null
  try {
    const raw = await invoke<string>('connect_hosts_read')
    const parsed = JSON.parse(raw) as unknown
    if (Array.isArray(parsed)) {
      fileHosts = parsed
        .filter((h): h is PersistedHost => isPersistedHost(h))
        .map((h) => ({ ...h, secure: h.secure ?? false, token: '' }))
    }
  } catch {
    /* non-Tauri / read failure — keep the localStorage-seeded list */
  }

  const base = fileHosts ?? get().hosts

  // 2. Resolve remembered tokens from the keychain into memory.
  const resolved = await Promise.all(
    base.map(async (h) => {
      if (!h.remember) return h
      const token = await resolveToken(h.id)
      return token ? { ...h, token } : h
    }),
  )

  // 3. Mirror any resolved tokens into connect-tokens.json so CLI tray
  //    file send works after upgrade without forcing re-sign-in (GH #60).
  //    Hosts must be in the store first for forget/remember id→hostname.
  //    A login that landed while the keychain answered (a click, another
  //    window's broadcast) is newer than the keychain copy: keep it.
  const merged = resolved.map((h) => {
    const live = get().hosts.find((x) => x.id === h.id)
    return live && live.token.length > 0 ? { ...h, token: live.token } : h
  })
  persistHosts(merged)
  set({ hosts: merged })
  markConnectHostsLoaded()
  await Promise.all(
    merged.map(async (h) => {
      if (h.token && h.hostname) {
        await mirrorCliConnectToken(h.hostname, h.token)
      }
    }),
  )
}

/** Test-only: reset the store to defaults and clear persisted hosts.
 *  Mirrors the `__reset*ForTests` hooks other stores expose. */
export function __resetConnectHostStoreForTests(): void {
  const storage = getStorage()
  if (storage) clearConnectHostsStorage(storage)
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], connectionStatus: 'connecting', recovery: { kind: 'connected' }, pendingSignIn: null, signInActivate: true, signInRotate: false, serverVersion: null, serverProtocol: null, restrictedHosts: [], sessionEpoch: 0 })
}

/** The localStorage key, re-exported for tests / callers. */
export { CONNECT_HOSTS_STORAGE_KEY }

/** MS62: keep the saved-server list in step with other windows (the same
 *  `storage` idiom as `stores/homes.ts`). Tokens never ride it; each window
 *  keeps its own in memory and re-reads the keychain on `k2:host-session`.
 *  Returns the unsubscribe. */
export function attachConnectHostsStorageSync(
  target: Pick<EventTarget, 'addEventListener' | 'removeEventListener'>,
  storage: Pick<Storage, 'getItem'> | null,
): () => void {
  const onStorage = (e: Event): void => {
    const se = e as Event & { key?: string | null; newValue?: string | null }
    if (se.key === CONNECT_HOSTS_STORAGE_KEY) {
      useConnectHostStore.getState().applyExternalHosts(se.newValue ?? null)
    } else if (se.key === null && storage) {
      // storage.clear() in another window — re-read what is there now.
      useConnectHostStore.getState().applyExternalHosts(readConnectHostsStorage(storage))
    }
  }
  target.addEventListener('storage', onStorage)
  return () => target.removeEventListener('storage', onStorage)
}

if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
  attachConnectHostsStorageSync(window, getStorage())
}
