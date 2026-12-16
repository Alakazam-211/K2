// Renderer-side client for the Federation V1 (cross-server agent comms)
// daemon surface — `prd-cross-server-agent-comms.md` Phase 5.
//
// The daemon is authoritative; this is a thin convenience layer that lets the
// Workspace Connections UI populate a cross-server agent picker. It is
// DEFAULT-OFF and FAIL-CLOSED by construction:
//
//   - The whole `/cli/federation/*` surface 404s when the daemon's
//     `K2_FEDERATION` flag is off (the shipped default). Any error from these
//     calls (404 federation-off, 403 not-owner, network) collapses to a
//     "not available" result, so the picker simply renders nothing — no UI
//     change in a shipped build.
//   - `peers` / `peer-roster` are OWNER-gated on the daemon; a member's token
//     gets a 403 → "not available" here too (the component also role-gates up
//     front so members never even call).
//
// These hit the ACTIVE daemon via the host-aware `daemonCli*` layer. They list
// THAT daemon's pinned federation peers and fetch a paired peer's agent roster
// (the local daemon dials the peer's signed roster GET).

import { daemonCliGet, isPreFourFourFourMethod405 } from '@/lib/daemon-cli'
import { CLI_CONNECTED_RETRY_DELAYS_MS, withRemoteRetry } from '@/lib/remote-retry'
import { getDaemonWs, daemonHttpBase } from '@/kessel/daemon-ws'
import { useConnectHostStore } from '@/stores/connect-host'
import { primaryScope } from '@/kessel/server-scope'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { ZONE, ZONE_SUFFIX, boxHost } from '@/lib/hosts'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { ACCOUNT_SITE } from '@/lib/brand-copy'

/** Trust state of a pinned peer (mirrors `federation::PeerTrust`). */
export type PeerTrust = 'pending' | 'trusted' | 'blocked'

/** A locally-pinned federation peer (subset the picker needs; no secrets). */
export interface FederationPeer {
  fingerprint: string
  label: string
  subdomain: string
  /** Per-peer dial URL (`http://192.168.1.50:38471`). Empty on Connect-only pins. */
  base_url?: string
  baseUrl?: string
  /** The host the daemon dials for this peer (`rosita.k2.dev`), the right
   *  side of its `agent::host` addresses. Absent on older servers. */
  host?: string
  trust: PeerTrust
  capabilities: string[]
  /** 0.45.2: 1 = paired with the old fingerprint-only code, 2 = the
   *  commit-then-reveal code. Absent on older servers. */
  pairing_version?: number
  /** 0.45.2: true for a v1 pairing — still works, re-pair recommended. */
  repair_recommended?: boolean
}

/** Copy for a peer paired with the old code (0.45.2). */
export const REPAIR_RECOMMENDED_HINT =
  'Paired with the older pairing code. It still works; pair again to use the safer code.'

/** One agent a peer exposes (mirrors `federation::RosterAgent`). */
export interface RosterAgent {
  /** Authoritative `projects.id` UUID on the peer (Risk H1 — exact). */
  workspace_id: string
  /** Peer-side workspace display name. */
  workspace_name: string
  /** The peer workspace's handle (address). */
  agent: string
  /** `<workspace-uuid>::<agent>` — prefix the peer selector to address it. */
  address: string
  /** Pre-slug / basename / previous-handle tokens (D8). */
  aliases?: string[]
  /** This server's rows (0.46.18): the agent's display name, its folder
   *  (`~/…`) and how many workspaces it connects to. A peer's may lack them. */
  display_name?: string
  folder?: string
  connections?: number
}

/** D4 workspace-handle slug (renderer twin of `slugify_address_token`). */
export function slugifyAddressToken(name: string): string | null {
  for (const ch of name) {
    const code = ch.charCodeAt(0)
    if (ch === '/' || ch === ':' || ch === '\\' || ch === '\0' || code < 32) {
      return null
    }
  }
  let slug = name.trim().toLowerCase().replace(/_/g, '-')
  slug = slug.split(/\s+/).filter(Boolean).join('-')
  slug = slug.replace(/-+/g, '-').replace(/^-|-$/g, '')
  slug = slug.replace(/[^a-z0-9-]/g, '')
  slug = slug.replace(/-+/g, '-').replace(/^-|-$/g, '')
  if (!slug || !/^[a-z0-9]+(-[a-z0-9]+)*$/.test(slug)) return null
  return slug
}

export function normalizeAddressToken(token: string): string {
  return slugifyAddressToken(token) ?? token.trim().toLowerCase()
}

/** D9: match want against handle + aliases + workspace_name. */
export function rosterAgentMatches(want: string, entry: RosterAgent): boolean {
  const n = normalizeAddressToken(want)
  if (n === normalizeAddressToken(entry.agent)) return true
  for (const alias of entry.aliases ?? []) {
    if (n === normalizeAddressToken(alias)) return true
  }
  const wname = (entry.workspace_name ?? '').trim()
  return wname.length > 0 && n === normalizeAddressToken(wname)
}

export function matchRosterAgents(want: string, agents: RosterAgent[]): RosterAgent[] {
  const hits = agents.filter((a) => rosterAgentMatches(want, a))
  const seen = new Set<string>()
  const out: RosterAgent[] = []
  for (const a of hits) {
    if (seen.has(a.workspace_id)) continue
    seen.add(a.workspace_id)
    out.push(a)
  }
  return out
}

/**
 * Result wrapper: `available:false` means the federation surface is off /
 * denied / unreachable — the caller renders NOTHING (fail-closed). `data` is
 * only present when the daemon actually answered.
 */
export type FederationResult<T> =
  | { available: true; data: T }
  | { available: false }

const UNAVAILABLE = { available: false } as const

/**
 * List the ACTIVE daemon's pinned federation peers. Returns
 * `{available:false}` if federation is off (404), the caller isn't the owner
 * (403), or the daemon is unreachable — so the picker stays hidden by default.
 */
export async function listFederationPeers(): Promise<FederationResult<FederationPeer[]>> {
  try {
    const body = await daemonCliGet<{ peers?: FederationPeer[] }>(primaryScope(), 'federation/peers')
    return { available: true, data: Array.isArray(body?.peers) ? body.peers : [] }
  } catch {
    return UNAVAILABLE
  }
}

/** Only `trusted` peers are addressable; `pending`/`blocked` are filtered. */
export function trustedPeers(peers: FederationPeer[]): FederationPeer[] {
  return peers.filter((p) => p.trust === 'trusted')
}

/** Picker order (0.46.1): case-insensitive A to Z, key by key. The daemon
 *  sorts too (`federation_rosters.rs`, same keys); this is the fallback for
 *  an older active daemon, which sends pairing order (servers) and the
 *  other server's sidebar order (agents). */
export function compareShown(a: string, b: string): number {
  return a.localeCompare(b, undefined, { sensitivity: 'base' })
}

function byKeys<T>(items: T[], key: (t: T) => string[]): T[] {
  return [...items].sort((x, y) => {
    const kx = key(x)
    const ky = key(y)
    for (let i = 0; i < kx.length; i++) {
      const c = compareShown(kx[i] ?? '', ky[i] ?? '')
      if (c !== 0) return c
    }
    return 0
  })
}

/** The name a picker shows for a paired server (daemon `peer_shown_label`). */
export function peerShownLabel(p: Pick<FederationPeer, 'label' | 'subdomain' | 'fingerprint'>): string {
  return p.label?.trim() || p.subdomain?.trim() || p.fingerprint.slice(0, 12)
}

/** Paired servers A to Z: name shown, then host, then fingerprint. */
export function sortPeersForPicker(peers: FederationPeer[]): FederationPeer[] {
  return byKeys(peers, (p) => [peerShownLabel(p), federatedPeerHost(p), p.fingerprint])
}

/** What the federated agent picker says when it has no agents to show.
 *  `answered` = the server sent its roster (an empty one): only then is it a
 *  setting on their side. No answer (offline, unreachable, no longer
 *  trusted, federation off here) says so instead of blaming their settings. */
export function emptyRosterNote(answered: boolean, server: string): string {
  if (!answered) {
    return `Couldn't reach ${server}: it's offline or unreachable, or no longer trusts this server. Try again later; Settings → ${PRODUCT_NAME} Server → Connections shows its pairing.`
  }
  return 'No connectable agents on this server. On their side, turn on "Let agents on other servers message this agent" for an agent, or "Let agents on other servers message every agent" in Settings → Server handle → Policies.'
}

/** A server's agents A to Z: name shown (workspace name, else handle),
 *  then handle, then address. */
export function sortRosterForPicker(agents: RosterAgent[]): RosterAgent[] {
  return byKeys(agents, (a) => [a.workspace_name?.trim() || a.agent, a.agent, a.address])
}

// ── One Connections picker (0.46.1, eval-connections-pickers-v1 b2) ──────

/** How one server answered `peer-rosters`. `loading` is the picker's own
 *  state while a Retry is in flight; the daemon never sends it. */
export type ConnectionServerStatus = 'ok' | 'offline' | 'rejected' | 'error' | 'loading'

/** One server in `GET /cli/federation/peer-rosters`: This server (`local`)
 *  first, then each trusted paired server A to Z. */
export interface ConnectionServer {
  kind: 'local' | 'peer'
  /** `local`, or the peer's fingerprint. */
  key: string
  /** The name shown (This server / label / subdomain). */
  label: string
  /** The paired server's host (`rpm.k2.dev`, `192.168.1.50:38471`); empty for local. */
  host: string
  fingerprint?: string
  subdomain?: string
  base_url?: string
  repair_recommended?: boolean
  status: ConnectionServerStatus
  error: string | null
  /** A to Z. For `local`, `agent` and `address` are the handle. */
  agents: RosterAgent[]
}

export type ConnectionServersResult =
  /** `legacy`: an older daemon without `peer-rosters`; the paired servers
   *  were asked one by one here and This server is not in the list. */
  | { kind: 'ok'; servers: ConnectionServer[]; legacy: boolean }
  /** Federation is off on this server (every `/cli/federation/*` 404s). */
  | { kind: 'federation-off' }
  /** This login can't list paired servers (owner / Admin only). */
  | { kind: 'denied' }
  | { kind: 'error'; message: string }

const statusOf = (e: unknown): number | null => {
  const s = (e as { status?: unknown } | null)?.status
  return typeof s === 'number' ? s : null
}
const messageOf = (e: unknown): string => (e instanceof Error ? e.message : String(e))

/** A raw `peer-rosters` server, checked; null when it is not one. */
function asConnectionServer(v: unknown): ConnectionServer | null {
  if (!v || typeof v !== 'object') return null
  const o = v as Record<string, unknown>
  if ((o.kind !== 'local' && o.kind !== 'peer') || typeof o.key !== 'string' || typeof o.label !== 'string') return null
  const status = o.status
  return {
    kind: o.kind,
    key: o.key,
    label: o.label,
    host: typeof o.host === 'string' ? o.host : '',
    fingerprint: typeof o.fingerprint === 'string' ? o.fingerprint : undefined,
    subdomain: typeof o.subdomain === 'string' ? o.subdomain : undefined,
    base_url: typeof o.base_url === 'string' ? o.base_url : undefined,
    repair_recommended: o.repair_recommended === true,
    status: status === 'ok' || status === 'offline' || status === 'rejected' ? status : 'error',
    error: typeof o.error === 'string' ? o.error : null,
    agents: Array.isArray(o.agents) ? (o.agents as RosterAgent[]) : [],
  }
}

/** Paired servers asked at once on an older daemon (no `peer-rosters`). */
const LEGACY_ROSTER_CONCURRENCY = 4

/** An older daemon: list the trusted pins, then ask each one's roster
 *  (at most 4 at a time), sorted here with the daemon's keys. */
async function legacyConnectionServers(peerSelector?: string): Promise<ConnectionServersResult> {
  let peers: FederationPeer[]
  try {
    const body = await daemonCliGet<{ peers?: FederationPeer[] }>(primaryScope(), 'federation/peers')
    peers = Array.isArray(body?.peers) ? body.peers : []
  } catch (e) {
    const status = statusOf(e)
    if (status === 404) return { kind: 'federation-off' }
    if (status === 401 || status === 403) return { kind: 'denied' }
    return { kind: 'error', message: messageOf(e) }
  }
  let trusted = sortPeersForPicker(trustedPeers(peers))
  if (peerSelector) trusted = trusted.filter((p) => p.fingerprint === peerSelector)
  const servers: ConnectionServer[] = new Array(trusted.length)
  let next = 0
  const worker = async (): Promise<void> => {
    while (next < trusted.length) {
      const i = next++
      const p = trusted[i]
      const base: ConnectionServer = {
        kind: 'peer',
        key: p.fingerprint,
        label: peerShownLabel(p),
        host: federatedPeerHost(p),
        fingerprint: p.fingerprint,
        subdomain: p.subdomain,
        base_url: p.base_url ?? p.baseUrl,
        repair_recommended: p.repair_recommended === true,
        status: 'ok',
        error: null,
        agents: [],
      }
      try {
        const body = await daemonCliGet<{ roster?: { agents?: RosterAgent[] } }>(
          primaryScope(),
          'federation/peer-roster',
          { peer: p.fingerprint },
        )
        const agents = body?.roster?.agents
        servers[i] = { ...base, agents: sortRosterForPicker(Array.isArray(agents) ? agents : []) }
      } catch (e) {
        const status = statusOf(e)
        // The old route answers 502 for "no answer / refused there".
        servers[i] = {
          ...base,
          status: status === 502 ? 'offline' : status === 403 ? 'rejected' : 'error',
          error: messageOf(e),
        }
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(LEGACY_ROSTER_CONCURRENCY, trusted.length) }, worker))
  return { kind: 'ok', servers, legacy: true }
}

/**
 * Everything a workspace can connect to, from the ACTIVE daemon's
 * `GET /cli/federation/peer-rosters` (This server first, then each trusted
 * paired server A to Z, each with its status; the daemon caps each server
 * at 5 s). `peerSelector` asks one paired server only (Retry).
 *
 * An older daemon (no such route) falls back to `peers` + one
 * `peer-roster` per server. Never throws.
 */
export async function fetchConnectionServers(peerSelector?: string): Promise<ConnectionServersResult> {
  try {
    const body = await daemonCliGet<{ servers?: unknown[] }>(
      primaryScope(),
      'federation/peer-rosters',
      peerSelector ? { peer: peerSelector } : undefined,
    )
    const raw = Array.isArray(body?.servers) ? body.servers : []
    const servers = raw.map(asConnectionServer).filter((s): s is ConnectionServer => s !== null)
    return { kind: 'ok', servers, legacy: false }
  } catch (e) {
    const status = statusOf(e)
    if (status === 401 || status === 403) return { kind: 'denied' }
    // 404: federation is off, or the daemon predates the route. The
    // legacy path tells them apart (its `peers` 404s only when off).
    if (status === 404) return legacyConnectionServers(peerSelector)
    return { kind: 'error', message: messageOf(e) }
  }
}

/**
 * Whether a pinned peer routes to the given Connect-host hostname
 * (e.g. `rpm.k2.dev`, `rpm`, or `rpm.k2.dev:443`). Matching is by subdomain
 * zone or bare subdomain — not by fingerprint (the address book doesn't
 * store fingerprints).
 */
function hostKey(hostname: string): string {
  const x = hostname.trim().toLowerCase().split('/')[0] ?? ''
  // F5: IPv4:port stays intact (`192.168.1.50:38471`). Connect drops :443.
  if (/^\d{1,3}(\.\d{1,3}){3}:\d+$/.test(x)) return x
  return x.split(':')[0] ?? x
}

/** Dotted IPv4, stripping an optional `:port`. Null if not an IPv4 literal. */
function ipv4Literal(host: string): string | null {
  const m = host.trim().toLowerCase().match(/^(\d{1,3}(?:\.\d{1,3}){3})(?::\d+)?$/)
  return m ? m[1] : null
}

function hostPortFromUrl(url: string): string {
  const s = url.trim().replace(/\/+$/, '')
  const rest = /^https?:\/\//i.test(s) ? s.replace(/^https?:\/\//i, '') : s
  return rest.split('/')[0] ?? rest
}

export function peerMatchesHostname(peer: FederationPeer, hostname: string): boolean {
  const raw0 = hostname.trim().toLowerCase()
  if (!raw0) return false
  const raw = /^https?:\/\//i.test(raw0) ? hostPortFromUrl(raw0).toLowerCase() : raw0
  const hostOnly = hostKey(raw)
  if (!hostOnly) return false
  const wantIp = ipv4Literal(hostOnly)
  const sameHost = (candidate: string): boolean => {
    const key = hostKey(candidate)
    if (key && (key === hostOnly || hostOnly === key)) return true
    const ip = ipv4Literal(key || candidate)
    return !!(wantIp && ip && wantIp === ip)
  }
  const sub = (peer.subdomain || '').trim().toLowerCase()
  if (sub) {
    if (sameHost(sub)) return true
    if (hostOnly === boxHost(sub)) return true
  }
  const base = (peer.base_url || peer.baseUrl || '').trim().toLowerCase()
  if (base) {
    if (sameHost(hostPortFromUrl(base))) return true
  }
  const label = (peer.label || '').trim().toLowerCase()
  if (label && sameHost(label)) return true
  return false
}

/**
 * True when the ACTIVE daemon already has a **Trusted** pin that routes to
 * `hostname`. Used by the Connections tile "Peer: trusted" badge / to hide
 * the Pair button after a successful pair. Relative to whatever host is
 * active (Local or a signed-in remote) — not always "this Mac". Fail-soft:
 * federation off or unreachable → false (tile still offers Pair so the
 * operator can try).
 */
export async function isTrustedPeerHost(hostname: string): Promise<boolean> {
  if (!hostname.trim()) return false
  const res = await listFederationPeers()
  if (!res.available) return false
  return trustedPeers(res.data).some((p) => peerMatchesHostname(p, hostname))
}

/**
 * Fetch a paired peer's agent roster via the LOCAL daemon's owner-gated
 * `federation/peer-roster` seam (the daemon dials the peer's signed roster
 * GET). `peerSelector` is a fingerprint, label, or subdomain. Returns
 * `{available:false}` on any failure (fail-closed).
 */
export async function fetchPeerRoster(
  peerSelector: string,
): Promise<FederationResult<RosterAgent[]>> {
  if (!peerSelector) return UNAVAILABLE
  try {
    const body = await daemonCliGet<{ peer?: string; roster?: { agents?: RosterAgent[] } }>(primaryScope(),
      'federation/peer-roster',
      { peer: peerSelector },
    )
    const agents = body?.roster?.agents
    return { available: true, data: Array.isArray(agents) ? agents : [] }
  } catch {
    return UNAVAILABLE
  }
}

/**
 * Build the cross-server target address `<peer>::<workspace>::<agent>` for a
 * selected peer + roster entry. The peer side is addressed by FINGERPRINT
 * (authoritative id), the workspace by its UUID (Risk H1) — both carried in
 * `agent.address` (already `<workspace-uuid>::<agent>`).
 */
export function crossServerTarget(peer: FederationPeer, agent: RosterAgent): string {
  return `${peer.fingerprint}::${agent.address}`
}

// ───────────────────────────────────────────────────────────────────────────
// GAP #3 — owner-driven cross-server CONNECTIONS (auto-pair + add).
//
// The blocker: typing `ai@rpm.k2.dev` into a workspace's "Connected
// Workspaces" editor only ever searched LOCAL workspaces, and the two daemons
// weren't paired. This is the renderer half of the fix: the owner — who holds
// an owner token for BOTH daemons (the active host + a saved remote in the
// connect-host address book) — can, in one gesture, (a) auto-pair the two
// daemons with MUTUAL trust and (b) record the connection on the source side.
//
// Why this is safe TOFU: it only works because ONE operator controls both
// daemons. The host-aware client reads each daemon's owner token from the
// keychain/store, so it can call BOTH daemons' owner-gated pair routes and
// read the SAS back programmatically — there is no human out-of-band step.
// Every step FAILS LOUD; a federation-off peer 404s the pubkey route and we
// abort before recording any half-state.
// ───────────────────────────────────────────────────────────────────────────

/** This daemon's federation identity (mirrors `GET /cli/federation/pubkey`). */
export interface FederationPubkey {
  public_key_pem: string
  fingerprint: string
  /** This daemon's tunnel subdomain, or `''` when none is configured. */
  subdomain: string
  /** Advertised dial URL when known (LAN/Tailscale). Empty on Connect-only. */
  base_url?: string
  baseUrl?: string
}

/** Resolved `{base,token}` for a single daemon. `base` is `<scheme>://<authority>`. */
interface DaemonCreds {
  base: string
  token: string
}

/** Creds for the ACTIVE host (the daemon the renderer is currently driving —
 *  the one that owns the source workspace). Host-aware via daemon-ws. */
async function activeCreds(): Promise<DaemonCreds> {
  const creds = await getDaemonWs(primaryScope())
  return { base: daemonHttpBase(creds), token: creds.token }
}

/**
 * Creds for a SPECIFIC remote host by hostname (e.g. `rpm.k2.dev`). The host
 * must be a saved K2 Connect server the operator has signed into — its token
 * lives in the connect-host store (resolved from the keychain on boot). Fails
 * LOUD with an actionable message when the host is unknown or has no token.
 */
async function remoteCreds(host: string): Promise<DaemonCreds> {
  const match = findSavedHost(host)
  if (!match) {
    throw new Error(
      `"${host}" is not a saved server. Add it under Settings → Connected Servers and sign in first.`,
    )
  }
  if (!match.token) {
    throw new Error(
      `Not signed in to "${host}". Pick it from the server switcher to sign in, then try again.`,
    )
  }
  const scheme = match.secure ? 'https' : 'http'
  const authority =
    match.secure && match.port === 443 ? match.hostname : `${match.hostname}:${match.port}`
  return { base: `${scheme}://${authority}`, token: match.token }
}

/** Parse the `{"error":"..."}`-aware body; throw on non-2xx (fail loud). */
async function parse<T>(res: Response): Promise<T> {
  const text = await res.text()
  if (!res.ok) {
    let msg = text
    try {
      const j = JSON.parse(text)
      if (j && typeof j.error === 'string') msg = j.error
    } catch {
      /* raw text */
    }
    throw new Error(msg || `daemon request failed (${res.status})`)
  }
  if (text.length === 0) return undefined as unknown as T
  try {
    return JSON.parse(text) as T
  } catch {
    return text as unknown as T
  }
}

/** GET `<base>/cli/<route>` against an explicit daemon. */
async function cliGet<T>(
  creds: DaemonCreds,
  route: string,
  params?: Record<string, string | number | boolean | undefined | null>,
): Promise<T> {
  // Connected `/cli/*` one-shot: delay-0 eviction retry; CORS/ACAO rethrows
  // immediately inside withRemoteRetry. Non-2xx (404 federation-off / 403
  // not-owner) is authoritative and surfaces immediately.
  return withRemoteRetry(async () => {
    const search = new URLSearchParams()
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        if (v !== undefined && v !== null) search.set(k, String(v))
      }
    }
    search.set('token', creds.token)
    const res = await fetch(`${creds.base}/cli/${route}?${search.toString()}`, { method: 'GET' })
    return parse<T>(res)
  }, { delaysMs: CLI_CONNECTED_RETRY_DELAYS_MS })
}

/** POST `<base>/cli/<route>?<params>` (empty body) against an explicit
 *  daemon — 0.44.4: `connections` add/remove change state and the daemon
 *  refuses them as GET. A pre-0.44.4 peer only routes that path as GET and
 *  answers the POST with its top-level 405 before any handler runs, so the
 *  same request is replayed as GET there (side-effect safe). */
async function cliPostQuery<T>(
  creds: DaemonCreds,
  route: string,
  params?: Record<string, string | number | boolean | undefined | null>,
): Promise<T> {
  return withRemoteRetry(async () => {
    const search = new URLSearchParams()
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        if (v !== undefined && v !== null) search.set(k, String(v))
      }
    }
    search.set('token', creds.token)
    const url = `${creds.base}/cli/${route}?${search.toString()}`
    const res = await fetch(url, { method: 'POST' })
    if (res.status === 405) {
      const text = await res.clone().text()
      if (isPreFourFourFourMethod405(res.status, text)) {
        return parse<T>(await fetch(url, { method: 'GET' }))
      }
    }
    return parse<T>(res)
  }, { delaysMs: CLI_CONNECTED_RETRY_DELAYS_MS })
}

/** POST `<base>/cli/<route>` (JSON body) against an explicit daemon. */
async function cliPost<T>(creds: DaemonCreds, route: string, body?: unknown): Promise<T> {
  return withRemoteRetry(async () => {
    const res = await fetch(`${creds.base}/cli/${route}?token=${encodeURIComponent(creds.token)}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    })
    return parse<T>(res)
  }, { delaysMs: CLI_CONNECTED_RETRY_DELAYS_MS })
}

/** Read a daemon's federation identity. Throws if federation is off there
 *  (the route 404s) or the body is malformed. */
async function getPubkeyFor(creds: DaemonCreds): Promise<FederationPubkey> {
  const body = await cliGet<Partial<FederationPubkey>>(creds, 'federation/pubkey')
  if (!body?.public_key_pem || !body?.fingerprint) {
    throw new Error('server did not return a federation public key')
  }
  return {
    public_key_pem: body.public_key_pem,
    fingerprint: body.fingerprint,
    subdomain: body.subdomain ?? '',
    base_url: body.base_url ?? body.baseUrl ?? '',
  }
}

/** This (active) daemon's federation identity. */
export async function getPubkey(): Promise<FederationPubkey> {
  return getPubkeyFor(await activeCreds())
}

/** List a daemon's pinned peers (for the idempotency check). */
async function peersFor(creds: DaemonCreds): Promise<FederationPeer[]> {
  const body = await cliGet<{ peers?: FederationPeer[] }>(creds, 'federation/peers')
  return Array.isArray(body?.peers) ? body.peers : []
}

/** Drive `pair/request` then the owner `pair/confirm` on ONE daemon so it
 *  TRUSTS the presented key. The SAS is read from the request response and
 *  immediately echoed to confirm — safe only because the same owner controls
 *  both ends (no human SAS comparison). */
interface PairV2Offer {
  v: number
  session: string
  fingerprint: string
  public_key_pem: string
  commitment: string
  label?: string
  subdomain?: string
  base_url?: string
}

interface PairV2Answer {
  v: number
  session: string
  fingerprint: string
  public_key_pem: string
  nonce: string
  label?: string
  subdomain?: string
  base_url?: string
}

/** Asks the owner to compare this server's pairing code with the code the
 *  other machine prints for `verifyCommand`. Resolves true only when they
 *  confirmed the two codes match. */
export type ConfirmPairingCode = (req: {
  code: string
  host: string
  verifyCommand: string
}) => Promise<boolean>

/** The `k2pair3:` token `k2 fed pair-verify` takes (base64url JSON). */
export function pairVerifyToken(reveal: unknown): string {
  const json = JSON.stringify(reveal)
  const b64 = btoa(String.fromCharCode(...new TextEncoder().encode(json)))
  return 'k2pair3:' + b64.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

/** The dialog the app shows for a plain-http remote (Settings → Pair). */
export const confirmPairingCodeWithDialog: ConfirmPairingCode = ({ code, host, verifyCommand }) =>
  useConfirmDialogStore.getState().confirm({
    title: 'Compare pairing codes',
    message:
      `This server's pairing code is ${code}.\n\n` +
      `"${host}" is reached over plain http, so this app can't check its answer by itself: ` +
      `anything on the network path could change it. On ${host}, run:\n\n` +
      `${verifyCommand}\n\n` +
      `and check it prints the same code. Confirm only if the two codes match.`,
    confirmLabel: 'Codes match',
  })

/** Pairing v2 (0.45.2): one commit-then-reveal exchange pins each server on
 *  the other, then both owners' confirms land with each server's own code.
 *  This app holds both owner logins, so it carries the four steps. Over
 *  https (Connect) it compares the two codes itself: a mismatch means a key
 *  was changed in transit, and nothing is trusted. Over plain http the
 *  remote's answer could be forged on the way, so the owner compares this
 *  server's code with the one the other machine prints (`confirmCode`).
 *  Returns the code. */
async function pairV2(
  host: string,
  localC: DaemonCreds,
  remoteC: DaemonCreds,
  local: { fingerprint: string; subdomain: string; baseUrl?: string },
  remote: { fingerprint: string; subdomain: string; baseUrl?: string },
  confirmCode: ConfirmPairingCode,
): Promise<string> {
  const initBody: Record<string, string> = {}
  if (local.subdomain) initBody.subdomain = local.subdomain
  if (local.baseUrl) initBody.baseUrl = local.baseUrl
  const init = await cliPost<{ offer?: PairV2Offer }>(localC, 'federation/pair/v2/init', initBody)
  if (!init?.offer || init.offer.fingerprint !== local.fingerprint) {
    throw new Error('This server did not start the pairing (no offer for its own key).')
  }
  let answer: PairV2Answer | undefined
  try {
    const r = await cliPost<{ answer?: PairV2Answer }>(remoteC, 'federation/pair/v2/respond', {
      offer: init.offer,
    })
    answer = r?.answer
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    if (/^not found$|\b404\b/i.test(msg.trim())) {
      throw new Error(
        `"${host}" runs an older ${PRODUCT_NAME} that can't use the new pairing code. ` +
          `Update "${host}" to ${PRODUCT_NAME} 0.45.2 or later, then pair again.`,
      )
    }
    throw e
  }
  if (!answer || answer.fingerprint !== remote.fingerprint) {
    throw new Error(`"${host}" answered the pairing with an unexpected key. Nothing was paired.`)
  }
  const revealBody: Record<string, unknown> = { answer }
  if (remote.subdomain) revealBody.peer_subdomain = remote.subdomain
  if (remote.baseUrl) revealBody.peer_base_url = remote.baseUrl
  const rev = await cliPost<{ reveal?: unknown; sas?: string; peer_fingerprint?: string }>(
    localC,
    'federation/pair/v2/reveal',
    revealBody,
  )
  if (!rev?.sas || !rev.reveal) {
    throw new Error('This server did not finish the pairing (no code). Nothing was trusted.')
  }
  if (/^http:\/\//i.test(remoteC.base)) {
    // Plain http: the owner runs the last step on the other machine and
    // compares the codes by eye; that machine's own code is what counts.
    const ok = await confirmCode({
      code: rev.sas,
      host,
      verifyCommand: `${CLI_NAME} fed pair-verify ${pairVerifyToken(rev.reveal)}`,
    })
    if (!ok) {
      throw new Error('Pairing cancelled: the codes were not confirmed. Nothing was trusted.')
    }
  } else {
    const ver = await cliPost<{ sas?: string; peer_fingerprint?: string }>(
      remoteC,
      'federation/pair/v2/verify',
      { reveal: rev.reveal },
    )
    if (!ver?.sas || rev.sas !== ver.sas) {
      throw new Error(
        `The two servers computed different pairing codes, so a key was changed between them. ` +
          `Nothing was trusted. Check the network path to "${host}" and pair again.`,
      )
    }
  }
  // The remote confirm only succeeds when ITS own code equals this one.
  await cliPost(remoteC, 'federation/pair/confirm', { fingerprint: local.fingerprint, sas: rev.sas })
  await cliPost(localC, 'federation/pair/confirm', { fingerprint: remote.fingerprint, sas: rev.sas })
  return rev.sas
}

/** Strip a leftover `.k2.dev` glued onto a LAN IPv4[:port] (`10.2.40.28:38471.k2.dev`).
 *  Real Connect hosts (`rpm.k2.dev`) stay intact. */
function stripAccidentalLanK2Dev(host: string): string {
  const h = host.trim()
  const SUFFIX = ZONE_SUFFIX
  if (!h.toLowerCase().endsWith(SUFFIX)) return h
  const stem = h.slice(0, h.length - SUFFIX.length)
  if (/^\d{1,3}(\.\d{1,3}){3}(:\d+)?$/.test(stem)) return stem
  return h
}

/** Saved address-book authority (`rpm.k2.dev`, `192.168.1.50:38471`). */
function savedAuthority(h: { hostname: string; port: number; secure: boolean }): string {
  const name = h.hostname.trim().toLowerCase()
  const omit = (h.secure && h.port === 443) || (!h.secure && h.port === 80)
  return omit ? name : `${name}:${h.port}`
}

/** Match a connection host against the address book: hostname, or `hostname:port`. */
function findSavedHost(host: string) {
  const raw = stripAccidentalLanK2Dev(host).trim().toLowerCase()
  if (!raw) return undefined
  const hosts = useConnectHostStore.getState().hosts
  const byName = hosts.find((h) => h.hostname.trim().toLowerCase() === raw)
  if (byName) return byName
  const byAuth = hosts.find((h) => savedAuthority(h) === raw)
  if (byAuth) return byAuth
  const keyed = hostKey(raw)
  return hosts.find((h) => {
    const name = h.hostname.trim().toLowerCase()
    if (keyed !== name) return false
    const colon = raw.lastIndexOf(':')
    if (colon <= 0) return true
    const portStr = raw.slice(colon + 1)
    return /^\d+$/.test(portStr) && h.port === Number(portStr)
  })
}

/** A peer's pinned subdomain such that `<subdomain>.k2.dev === host`. Deriving
 *  it from the typed host (strip the `.k2.dev` zone) keeps the daemon-side
 *  send-gate — which reconstructs `<agent>::<subdomain>.k2.dev` — matching the
 *  literal `agent::host` we record. Off-zone hosts fall back to the daemon's
 *  self-reported subdomain (then the raw host). LAN IPv4:port stays as-is. */
function subdomainForHost(host: string, reported: string): string {
  const SUFFIX = ZONE_SUFFIX
  const h = stripAccidentalLanK2Dev(host).trim()
  if (h.toLowerCase().endsWith(SUFFIX)) return h.slice(0, h.length - SUFFIX.length)
  return reported || h
}

/**
 * Host used in `agent::host` for a peer pin. Connect labels (`rosita`) get
 * `.k2.dev`. LAN `IP:port` / dotted hosts / already-`*.k2.dev` stay as stored.
 * Never produces `10.2.40.28:38471.k2.dev`.
 */
export function federatedHostFromSubdomain(subdomain: string): string {
  const sub = stripAccidentalLanK2Dev(subdomain).trim()
  if (!sub) return ''
  if (sub.includes('.') || sub.includes(':') || isK2DevHostname(sub)) return sub
  return boxHost(sub)
}

/** Dial / address-book host for a pinned peer. Prefer `base_url`, else
 *  subdomain. A peer saved by a bare label takes the daemon's `host` when it
 *  sends one: the label's zone is the daemon's to say (k2.dev on a K5 box
 *  that kept its k2.dev names), not this build's. */
export function federatedPeerHost(
  peer: Pick<FederationPeer, 'subdomain' | 'base_url' | 'baseUrl'> & { host?: string },
): string {
  const base = (peer.base_url || peer.baseUrl || '').trim()
  if (base) {
    const hp = hostPortFromUrl(base)
    if (hp && !isLoopbackHost(hp)) return hp
  }
  const sub = (peer.subdomain || '').trim()
  const daemonHost = (peer.host || '').trim()
  if (daemonHost && sub && !sub.includes('.') && !sub.includes(':')) return daemonHost
  return federatedHostFromSubdomain(peer.subdomain || '')
}

/** Whether the RHS of a 2-part `::` address looks like a network host. */
function looksLikeHost(host: string): boolean {
  const h = host.trim()
  if (!h) return false
  // F5: IPv4:port (`192.168.1.50:38471`) and MagicDNS (`box.ts.net`).
  if (/^\d{1,3}(\.\d{1,3}){3}(:\d+)?$/.test(h)) return true
  return h.includes('.') || h.toLowerCase().endsWith(ZONE_SUFFIX)
}

function isK2DevHostname(hostname: string): boolean {
  const h = hostname.trim().toLowerCase()
  return h === ZONE || h.endsWith(ZONE_SUFFIX)
}

function isLoopbackHost(hostname: string): boolean {
  const h = hostname.trim().toLowerCase()
  const host = h.split('/')[0]?.split(':')[0] ?? h
  return host === 'localhost' || host === '127.0.0.1' || host.startsWith('127.')
}

/** Saved Add Server URL (`http://192.168.1.50:38471` or `https://box.k2.dev`). */
export function savedHostBaseUrl(host: {
  hostname: string
  port: number
  secure: boolean
}): string {
  const scheme = host.secure ? 'https' : 'http'
  const omitPort = (host.secure && host.port === 443) || (!host.secure && host.port === 80)
  const authority = omitPort ? host.hostname : `${host.hostname}:${host.port}`
  return `${scheme}://${authority}`
}

function advertisedHostPort(creds: DaemonCreds, pub: FederationPubkey): string | null {
  const fromPub = (pub.base_url || pub.baseUrl || '').trim()
  if (fromPub) {
    const hp = hostPortFromUrl(fromPub)
    if (hp && !isLoopbackHost(hp)) return hp
  }
  if ((pub.subdomain || '').trim()) return federatedHostFromSubdomain(pub.subdomain)
  try {
    const u = new URL(creds.base)
    if (isLoopbackHost(u.hostname) || isK2DevHostname(u.hostname)) {
      if (isK2DevHostname(u.hostname)) {
        return u.port && u.port !== '443' ? `${u.hostname}:${u.port}` : u.hostname
      }
      return null
    }
    const omit = (u.protocol === 'https:' && (u.port === '' || u.port === '443'))
      || (u.protocol === 'http:' && (u.port === '' || u.port === '80'))
    return omit ? u.hostname : `${u.hostname}:${u.port}`
  } catch {
    return null
  }
}

/** Non-loopback LAN/Tailscale dial URL this Mac should pin on the peer. */
function advertisedLanBaseUrl(creds: DaemonCreds, pub: FederationPubkey): string {
  const raw = (pub.base_url || pub.baseUrl || '').trim().replace(/\/+$/, '')
  if (raw && /^https?:\/\//i.test(raw)) {
    const hp = hostPortFromUrl(raw)
    if (hp && !isLoopbackHost(hp) && !isK2DevHostname(hp)) return raw
  }
  const advertised = advertisedHostPort(creds, pub)
  if (advertised && !isLoopbackHost(advertised) && !isK2DevHostname(advertised)) {
    return `http://${advertised}`
  }
  return ''
}

/**
 * Establish MUTUAL trust between the ACTIVE daemon (Local or the remote the
 * client is signed into) and `host`, using owner authority on both. Idempotent:
 * if both directions are already Trusted it returns immediately. Fails LOUD
 * (and leaves no half-pair beyond what each confirm already committed) if any
 * step errors. Cloud↔cloud: sign into server A, pair tile for server B.
 */
export async function autoPairWithHost(
  host: string,
  /** `repair`: pair again even when both sides already trust each other
   *  (upgrades a v1 pairing to the commit-then-reveal code).
   *  `confirmCode`: how the owner compares codes for a plain-http remote
   *  (default: the app's confirm dialog). */
  opts?: { repair?: boolean; confirmCode?: ConfirmPairingCode },
): Promise<void> {
  // Distinguish an AUTH failure (403 — not an owner/admin, or not signed in)
  // from federation-off / unreachable (404 / network) so the copy is accurate.
  const isAuthErr = (m: string) => /403|forbidden|invalid or missing auth token/i.test(m)

  const localC = await activeCreds()
  const remoteC = await remoteCreds(host)

  // 1. Read both identities. A federation-off peer 404s here; a 403 means the
  //    operator lacks owner/admin authority. Map each to clear copy.
  const localPub = await getPubkeyFor(localC).catch((e: unknown) => {
    const inner = e instanceof Error ? e.message : String(e)
    const lead = isAuthErr(inner)
      ? `You must be an owner or admin on this server to connect across servers.`
      : `This server isn't ready for cross-server connections — turn on Connect agents across servers in Settings → Server handle → Policies.`
    throw new Error(`${lead} (${inner})`)
  })
  const remotePub = await getPubkeyFor(remoteC).catch((e: unknown) => {
    const inner = e instanceof Error ? e.message : String(e)
    const lead = isAuthErr(inner)
      ? `You must be an owner or admin on "${host}" (and signed in there) to connect across servers.`
      : `"${host}" isn't ready for cross-server connections — federation may be off there.`
    throw new Error(`${lead} (${inner})`)
  })

  const saved = findSavedHost(host)
  const remoteSavedBase = saved ? savedHostBaseUrl(saved) : ''
  const remoteIsLan = remoteSavedBase.startsWith('http://') || (saved ? !saved.secure : false)
  const localLanUrl = advertisedLanBaseUrl(localC, localPub)
  const localSub = (localPub.subdomain || '').trim()

  // F3: Connect subdomain OR LAN URL. Empty both still fails. Drop the
  // "buy a subdomain" copy when pairing over a saved http host:port.
  if (!localSub && !remoteIsLan && !localLanUrl) {
    throw new Error(
      `Can't pair with "${host}": this server has no server handle.\n\n` +
        `Each paired server needs its own server handle (<name>${ZONE_SUFFIX}) so the other can reach it. ` +
        `Get one at ${ACCOUNT_SITE}, choose it under Settings → Server handle, ` +
        `then try Pair again.`,
    )
  }
  if (remoteIsLan && !localSub && !localLanUrl) {
    throw new Error(
      `Can't pair with "${host}": this computer has no advertised LAN URL. ` +
        `Enable LAN listen, set an advertise URL, or run air-gap Caddy.`,
    )
  }

  // 2. Idempotency: nothing to do when both directions are Trusted with the
  //    current pairing code. A side still on the older code (v1) is
  //    upgraded even without `repair`: "Check pairing" used to return here
  //    and report success while both rows stayed v1 (0.46.11).
  const [remotePeers, localPeers] = await Promise.all([peersFor(remoteC), peersFor(localC)])
  const remoteRow = remotePeers.find((p) => p.fingerprint === localPub.fingerprint)
  const localRow = localPeers.find((p) => p.fingerprint === remotePub.fingerprint)
  if (pairedCurrent(remoteRow) && pairedCurrent(localRow) && !opts?.repair) return

  // 3. One pairing-v2 exchange makes each side trust the other. The REMOTE
  //    pins LOCAL's key + the URL to dial back; LOCAL pins the REMOTE under
  //    the saved http://host:port (LAN, F4/F10) or the host-derived Connect
  //    subdomain so the send-gate matches agent::host. A side that already
  //    trusts the other keeps its row (address, permissions).
  const remoteSub = remoteIsLan
    ? `${saved!.hostname}${saved!.port && saved!.port !== 80 ? `:${saved!.port}` : ''}`
    : subdomainForHost(host, remotePub.subdomain)
  await pairV2(
    host,
    localC,
    remoteC,
    { fingerprint: localPub.fingerprint, subdomain: localPub.subdomain, baseUrl: localLanUrl || undefined },
    {
      fingerprint: remotePub.fingerprint,
      subdomain: remoteSub,
      baseUrl: remoteIsLan ? remoteSavedBase : undefined,
    },
    opts?.confirmCode ?? confirmPairingCodeWithDialog,
  )

  // 4. Both confirms answered 200; check each server now really holds the
  //    other as Trusted on the current code, so a half-finished pairing is
  //    never reported as done.
  const [remoteAfter, localAfter] = await Promise.all([peersFor(remoteC), peersFor(localC)])
  const remoteOk = pairedCurrent(remoteAfter.find((p) => p.fingerprint === localPub.fingerprint))
  const localOk = pairedCurrent(localAfter.find((p) => p.fingerprint === remotePub.fingerprint))
  if (!remoteOk || !localOk) {
    const side = !remoteOk && !localOk ? `both servers` : !remoteOk ? `"${host}"` : `this server`
    throw new Error(
      `The pairing did not finish on ${side}: it still shows the older pairing code, or no trust. ` +
        `Nothing else changed. Pair again; ${CLI_NAME} fed peers on each server shows where it stopped.`,
    )
  }
}

/** A peer row that is Trusted on the current pairing code. A row from a
 *  daemon that does not report `pairing_version` (before 0.45.2) counts as
 *  current: it can't pair any other way. */
export function pairedCurrent(p: FederationPeer | undefined): boolean {
  if (!p || p.trust !== 'trusted') return false
  return typeof p.pairing_version !== 'number' || p.pairing_version >= PAIRING_VERSION_CURRENT
}

/** The steps to re-pair with `peer` when this app is not signed in to it,
 *  so it can't run the other server's half. `here` names this server.
 *  Both owners must confirm: a side that doesn't stays on the older code. */
export function repairStepsForPeer(peer: FederationPeer, here: string): string[] {
  const there = federatedPeerHost(peer) || peerShownLabel(peer)
  return [
    `Easiest: sign in to ${there} in this app (Settings → Connections → Add a server) as its owner or an admin, then click Re-pair again. The app runs every step on both servers.`,
    `Or with the ${CLI_NAME} CLI, an owner on each server: on ${here}, run ${CLI_NAME} fed pair-start and send the k2pair1: token to ${there}'s owner.`,
    `On ${there}: ${CLI_NAME} fed pair-join <token>, and send back the k2pair2: token.`,
    `On ${here}: ${CLI_NAME} fed pair-finish <token>. It prints a pairing code and a k2pair3: token for ${there}.`,
    `On ${there}: ${CLI_NAME} fed pair-verify <token>. It prints its pairing code.`,
    `If the two codes match, each owner runs the ${CLI_NAME} fed confirm line their own server printed (within 10 minutes). Both must confirm.`,
  ]
}

/** The pairing version a pairing-v2 confirm records (`pairing_v2::PAIRING_VERSION`). */
export const PAIRING_VERSION_CURRENT = 2

/**
 * Parse a remote **user** address into `{ agent, host }`.
 *
 * Accepts:
 * - canonical `agent::host` (host must look like a host)
 * - legacy `agent@host` (split on the LAST `@`)
 *
 * Rejects 3-part wire form `fp::ws::agent` and non-addresses.
 */
export function parseAgentAtHost(target: string): { agent: string; host: string } | null {
  const t = target.trim()
  if (!t) return null
  // 3-part wire form (two or more '::') — not a user connection address.
  if ((t.match(/::/g) || []).length >= 2) return null
  const colon = t.indexOf('::')
  if (colon > 0) {
    const agent = t.slice(0, colon).trim().toLowerCase()
    const host = t.slice(colon + 2).trim().toLowerCase()
    if (agent && host && looksLikeHost(host)) return { agent, host }
    return null
  }
  const at = t.lastIndexOf('@')
  if (at <= 0 || at >= t.length - 1) return null
  return {
    agent: t.slice(0, at).trim().toLowerCase(),
    host: t.slice(at + 1).trim().toLowerCase(),
  }
}

/** Canonical user form `agent::host` — both sides lowercase (PRD storage/display). */
export function formatAgentHost(agent: string, host: string): string {
  return `${agent.trim().toLowerCase()}::${host.trim().toLowerCase()}`
}

/** Workspace folder basename (the source agent's default name). Splits on / and \\. */
function workspaceBasename(path: string): string {
  const parts = path.replace(/[\\/]+$/, '').split(/[\\/]/)
  return (parts[parts.length - 1] ?? '').toLowerCase()
}

/** Resolve a remote `agent::host`'s workspace FILESYSTEM PATH on the peer, by
 *  joining the peer roster (agent→workspace UUID, via the LOCAL peer-roster seam)
 *  with the peer's projects/list (UUID→path). Never throws; returns {error} when
 *  it can't resolve unambiguously. */
export async function resolveRemoteWorkspacePath(
  localC: DaemonCreds, remoteC: DaemonCreds, remoteFp: string, remoteAgent: string, host?: string,
): Promise<{ path: string } | { error: string }> {
  // A peer's agent is always named with its server.
  const where = host ? host : 'the peer'
  const rosterBody = await cliGet<{ roster?: { agents?: RosterAgent[] } }>(
    localC, 'federation/peer-roster', { peer: remoteFp })
  const agents = rosterBody?.roster?.agents ?? []
  const matches = matchRosterAgents(remoteAgent, agents)
  if (matches.length === 0) return { error: `no workspace on ${where} exposes agent "${remoteAgent}"` }
  if (matches.length > 1) return { error: `agent "${remoteAgent}" is ambiguous on ${where} (${matches.length} workspaces)` }
  const wsId = matches[0].workspace_id
  const projects = await cliGet<Array<{ id: string; path: string }>>(remoteC, 'projects/list')
  const proj = (Array.isArray(projects) ? projects : []).find((p) => p?.id === wsId)
  if (!proj?.path) return { error: `${host ? host : 'the peer'} has no project path for workspace ${wsId}` }
  return { path: proj.path }
}

/** Best-effort REVERSE row. Never throws — returns a human warning on soft failure, else null. */
async function tryAddReverseConnection(
  sourceWorkspacePath: string, remoteAgent: string, host: string,
): Promise<string | null> {
  try {
    const localC = await activeCreds()
    const remoteC = await remoteCreds(host)
    const [localPub, remotePub] = await Promise.all([getPubkeyFor(localC), getPubkeyFor(remoteC)])
    const reverseHost = advertisedHostPort(localC, localPub)
    if (!reverseHost) {
      return 'Reverse connection skipped: this server has no advertised LAN/Connect base (the peer could not reach it back).'
    }
    // Always lowercase — federated handles are case-insensitive and stored
    // as `agent::host` (canonical). Capitalized basenames like "Corvina"
    // used to produce Corvina::zoe.k2.dev and break older remotes that
    // only treated `@` as remote, and mismatched gates that lowercased.
    const sourceAgent = workspaceBasename(sourceWorkspacePath)
    if (!sourceAgent) return 'Reverse connection skipped: could not derive this workspace’s agent name.'
    const resolved = await resolveRemoteWorkspacePath(
      localC, remoteC, remotePub.fingerprint, remoteAgent.trim().toLowerCase(), host,
    )
    if ('error' in resolved) return `Reverse connection skipped: ${resolved.error}.`
    const reverseTarget = formatAgentHost(sourceAgent, reverseHost)
    const reverseLegacy = `${sourceAgent}@${reverseHost}`
    try {
      await cliPostQuery(remoteC, 'connections', { project: resolved.path, action: 'add', target: reverseTarget })
    } catch (e) {
      // Older peer daemons only recognized agent@host as remote.
      const msg = e instanceof Error ? e.message : String(e)
      if (msg.includes('not found') || msg.includes('Workspace')) {
        await cliPostQuery(remoteC, 'connections', { project: resolved.path, action: 'add', target: reverseLegacy })
      } else {
        throw e
      }
    }
    return null
  } catch (e) {
    return `Reverse connection skipped: ${e instanceof Error ? e.message : String(e)}`
  }
}

/**
 * Add a REMOTE (cross-daemon) connection `<agent>::<host>` for `sourceWorkspacePath`:
 * auto-pair the two daemons if needed, record the connection on the LOCAL
 * (active) daemon for the source workspace, then best-effort record the REVERSE
 * row on `host`. Accepts legacy `agent@host` on input; writes canonical `::`.
 *
 * The forward (local→remote) direction is the one the local daemon's send-gate
 * checks. The reverse row lets the remote agent message back: on `host`, for the
 * workspace exposing `<agent>`, it records `<sourceBasename>::<advertisedHost>`
 * (source agent name = source workspace folder basename; advertisedHost is this
 * daemon's LAN/Connect host:port from pubkey `base_url` or subdomain — skipped
 * when unknown). The reverse is FAIL-SOFT — it NEVER breaks the forward
 * connection or pairing; on any soft failure it returns a human `reverseWarning`
 * (else null) so the operator knows back-messaging isn't wired yet.
 */
export async function addRemoteConnection(
  sourceWorkspacePath: string,
  target: string,
): Promise<{ reverseWarning: string | null }> {
  const parsed = parseAgentAtHost(target)
  if (!parsed) {
    throw new Error(
      `"${target}" is not a valid remote agent address (expected <agent>::<host>).`,
    )
  }
  const canonical = formatAgentHost(parsed.agent, parsed.host)
  const legacy = `${parsed.agent}@${parsed.host}`
  // 1. Federation must be enabled on both + a mutual trust pin must exist.
  await autoPairWithHost(parsed.host)
  // 2. Record the connection on the local (active) side for the source ws.
  // Prefer `::`; fall back to legacy `@` for older peer daemons that only
  // recognized `agent@host` as remote (pre-PR2).
  const localC = await activeCreds()
  try {
    await cliPostQuery(localC, 'connections', {
      project: sourceWorkspacePath,
      action: 'add',
      target: canonical,
    })
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e)
    if (msg.includes('not found') || msg.includes('Workspace')) {
      await cliPostQuery(localC, 'connections', {
        project: sourceWorkspacePath,
        action: 'add',
        target: legacy,
      })
    } else {
      throw e
    }
  }
  // 3. Best-effort reverse row (never throws — soft warning only).
  const reverseWarning = await tryAddReverseConnection(sourceWorkspacePath, parsed.agent, parsed.host)
  return { reverseWarning }
}

/** Remove a REMOTE connection `<agent>::<host>` for `sourceWorkspacePath` from
 *  the local (active) daemon, then best-effort remove the mirrored REVERSE row
 *  on `host`. Accepts legacy `@` on input. (Trust pins are left intact.) The
 *  forward removal is authoritative; a remote failure in the reverse cleanup
 *  never rejects. */
export async function removeRemoteConnection(
  sourceWorkspacePath: string,
  target: string,
): Promise<void> {
  const parsed = parseAgentAtHost(target)
  const canonical = parsed ? formatAgentHost(parsed.agent, parsed.host) : target
  // Also try legacy `@` if the row was stored before `::` normalization
  // (older daemons / pre-PR2 rows).
  const legacy =
    parsed && !target.includes('@')
      ? `${parsed.agent}@${parsed.host}`
      : target.includes('@')
        ? target
        : null
  const localC = await activeCreds()
  const tryRemove = async (t: string) =>
    cliPostQuery(localC, 'connections', {
      project: sourceWorkspacePath,
      action: 'remove',
      target: t,
    })
  try {
    await tryRemove(canonical)
  } catch (first) {
    if (legacy && legacy !== canonical) {
      try {
        await tryRemove(legacy)
      } catch {
        throw first
      }
    } else {
      throw first
    }
  }
  if (!parsed) return
  try {
    const remoteC = await remoteCreds(parsed.host)
    const [localPub, remotePub] = await Promise.all([getPubkey(), getPubkeyFor(remoteC)])
    const reverseHost = advertisedHostPort(await activeCreds(), localPub)
    if (!reverseHost) return
    const resolved = await resolveRemoteWorkspacePath(await activeCreds(), remoteC, remotePub.fingerprint, parsed.agent, parsed.host)
    if ('error' in resolved) return
    const reverseTarget = formatAgentHost(
      workspaceBasename(sourceWorkspacePath),
      reverseHost,
    )
    const reverseLegacy = `${workspaceBasename(sourceWorkspacePath)}@${reverseHost}`
    try {
      await cliPostQuery(remoteC, 'connections', { project: resolved.path, action: 'remove', target: reverseTarget })
    } catch {
      await cliPostQuery(remoteC, 'connections', { project: resolved.path, action: 'remove', target: reverseLegacy }).catch(() => {})
    }
  } catch { /* best-effort reverse cleanup */ }
}

/** A remote connection row as the `/cli/connections` list returns it. */
export interface RemoteConnectionEntry {
  remote: true
  address: string
  host: string
  agent: string
  /** 0159 (`remoteWorkspaceGone`): the workspace this connection was bound
   *  to left its server. Handles are never reused, so sends fail 410
   *  `remote_workspace_gone` until an owner or admin re-adds it. False on a
   *  daemon that doesn't send the field. */
  gone: boolean
  /** 0.47.2 (`peerState`): its server is blocked here, or not paired (never,
   *  or unpaired). Absent when paired, and on an older daemon. */
  peerState?: 'blocked' | 'unpaired'
}

export { remoteConnectionGoneNote, canReAddGoneConnection } from './federation-gone'

/** Re-add a gone `agent::host` connection. The daemon's `connections add`
 *  of an existing gone row clears its old binding, and the add's roster
 *  fetch binds it by name to the workspace that has that name now. Same
 *  path (pairing + reverse row) as a fresh add. */
export async function reAddGoneRemoteConnection(
  sourceWorkspacePath: string,
  address: string,
): Promise<{ reverseWarning: string | null }> {
  return addRemoteConnection(sourceWorkspacePath, address)
}

/** A daemon-wide remote connection: a `RemoteConnectionEntry` plus which of
 *  the daemon's workspaces it belongs to (so the overview can show `(ws: ai)`). */
export interface AggregatedRemoteConnection extends RemoteConnectionEntry {
  /** Source workspace display name on the ACTIVE daemon. */
  sourceWorkspace: string
  /** Source workspace path (stable key). */
  sourcePath: string
}

/**
 * List EVERY cross-daemon `agent::host` connection configured on the ACTIVE
 * daemon, across all of its workspaces — the daemon-global view for the K2
 * Connect overview. Host-aware: returns the connections of whichever daemon is
 * active (local or remote). Walks `projects/list` then each workspace's
 * `/cli/connections` (existing routes — no daemon change, so it works against
 * already-shipped remotes). Returns `[]` on any failure (overview degrades to
 * empty, never throws into the render).
 */
export async function listAllRemoteConnections(): Promise<AggregatedRemoteConnection[]> {
  // Throws when the workspace list can't be read, so Settings can say so
  // instead of showing "no agents".
  const projects = await daemonCliGet<Array<{ id: string; name?: string; path: string }>>(primaryScope(), 'projects/list')
  const list = Array.isArray(projects) ? projects : []
  const out: AggregatedRemoteConnection[] = []
  // Sequential (not Promise.all): the daemon serves one request per TCP
  // connection, and the connection counts are small — bursting would just
  // churn sockets. Each workspace failure degrades to none for that ws.
  for (const p of list) {
    if (!p?.path) continue
    const conns = await listRemoteConnections(p.path)
    for (const c of conns) {
      out.push({ ...c, sourceWorkspace: p.name || p.path, sourcePath: p.path })
    }
  }
  return out
}

/** List the REMOTE (cross-daemon) connections recorded for a source
 *  workspace on the active daemon. Returns `[]` on any failure (the editor
 *  degrades to local-only). */
export async function listRemoteConnections(
  sourceWorkspacePath: string,
): Promise<RemoteConnectionEntry[]> {
  if (!sourceWorkspacePath) return []
  try {
    const localC = await activeCreds()
    const body = await cliGet<{ connections?: Array<Record<string, unknown>> }>(localC, 'connections', {
      project: sourceWorkspacePath,
      action: 'list',
    })
    const rows = Array.isArray(body?.connections) ? body.connections : []
    return rows
      .filter((c) => c?.remote === true && typeof c.address === 'string')
      .map((c) => ({
        remote: true,
        address: String(c.address),
        host: typeof c.host === 'string' ? c.host : '',
        agent: typeof c.agent === 'string' ? c.agent : '',
        gone: c.remoteWorkspaceGone === true,
        ...(c.peerState === 'blocked' || c.peerState === 'unpaired' ? { peerState: c.peerState } : {}),
      }))
  } catch {
    return []
  }
}
