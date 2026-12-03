// homes-sync-v1 (0.46.1) — the pure merge engine for a device's Homes.
//
// Local-first (ticket 4f537560): the device's own `k2.homes.v1` is
// the working copy and the only thing the UI reads. The home server is the
// sync peer. This module holds no timers and does no I/O: the runner
// (`runner.ts`) feeds it the local Homes and the server's answers and
// persists what it returns.
//
// Wire items (the contract K2 Companion speaks too):
//   Home: {kind:'home', id, name, order, updatedAt, deleted?, mergedInto?}
//   Row:  {kind:'row', homeId, address:'handle::<serverId>', label,
//          workspaceId, order, updatedAt, deleted?}   identity (kind, homeId, address)
//   Person / channel rows (migration 0306, prd-home-people-channels-v1 §5):
//          the row's fields with kind 'person' (`<external id>::<serverId>`)
//          or 'channel' (`<Sew channel id>::<serverId>`).
//   Project (migration 0349, prd-home-cross-server-projects-tickets-v1 H2):
//          {kind:'project', address:'<group id>::<serverId>', label, order,
//          updatedAt, deleted?}: a project the person added to Home from
//          another server. One list per person (no homeId). Addresses and
//          labels only. An older home server refuses it (`invalid_kind`):
//          kept on this device (`localOnly`) until it lists `project`.
// A kind this build doesn't know is dropped on read (`parseWireItem`): it is
// never drawn and never tombstoned, so an older device leaves a newer one's
// rows alone. An older home server refuses people and channels one item at a
// time (`invalid_kind`): those rows stay on this device (`localOnly`) and go
// again once a pull lists their kind in `kinds`.
// Last writer wins per item on (updatedAt, deviceId as a string); on a full
// tie a tombstone wins. `order` is a fractional-index key
// (`lib/fractional-index.ts`).
//
// State (`SyncState`, persisted beside the Homes):
//   known   — the last version of every item this device knows (server items
//             plus its own unsent edits), tombstones included.
//   outbox  — unsent edits by item key (latest wins). Offline edits queue
//             here and replay on reconnect, with their original stamps.
//   cursor  — the server cursor this device has caught up to.
//   redirects — merged-away Home id → the Home it went into.
//
// What syncs: Home names, icons, "Most recent at the top" and order; rows,
// row order, pins and the person's last send to each. What stays local:
// the selected Home, expanded state, and label / workspaceId repairs
// (`repairRows`), which would otherwise flip-flop between devices. A row's
// label travels when the row is created; an address change (a handle
// rename) is a delete plus an add.

import type { Home, HomeRow } from '@/stores/homes'
import type { AddedProject } from '@/stores/home-projects'
import { parseAddedProjectAddress } from '@/lib/added-project-address'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { GROUP_ICON_NAME_RE } from '@/lib/group-icon-name'
import { assignOrders, compareOrder, isValidOrder, orderBetween } from '@/lib/fractional-index'

export interface WireHome {
  kind: 'home'
  id: string
  name: string | null
  order: string
  updatedAt: number
  deviceId?: string
  deleted?: boolean
  mergedInto?: string
  /** Home groups (0305): a Lucide icon name, null = none. Absent = this
   *  item doesn't say (an older server or device): the known icon stays. */
  icon?: string | null
  /** "Most recent at the top" (0305). Absent: the known value stays. */
  recentFirst?: boolean
}

/** The wire kinds of a Home row: an agent (`row`), a person, a channel. */
export type WireRowKind = 'row' | 'person' | 'channel'

export interface WireRow {
  kind: WireRowKind
  homeId: string
  address: string
  label: string
  workspaceId: string | null
  order: string
  updatedAt: number
  deviceId?: string
  deleted?: boolean
  /** Its key among the group's pins (0305), null = not pinned. Absent:
   *  the known value stays. */
  pinOrder?: string | null
  /** The person's last send to it (epoch ms; the server keeps the newest).
   *  Absent: the known value stays. */
  lastMessagedAt?: number | null
}

/** A project added to Home from another server (0349). */
export interface WireProject {
  kind: 'project'
  /** `<group id>::<serverId>` on the wire. */
  address: string
  /** The project's name when it was added (an offline fallback). */
  label: string
  order: string
  updatedAt: number
  deviceId?: string
  deleted?: boolean
}

export type WireItem = WireHome | WireRow | WireProject

/** A Home row item (agent, person, channel), not a Home or a project. */
function isRowItem(i: WireItem | undefined): i is WireRow {
  return !!i && i.kind !== 'home' && i.kind !== 'project'
}

export interface SyncState {
  version: 1
  deviceId: string
  /** The control epoch (`k2.homes.syncControl.v1`) this state last acted
   *  on. "Sync again" bumps it: the runner re-registers and re-merges. */
  epoch: number
  /** The first-sync union ran against `serverId`. */
  merged: boolean
  /** The home server's id when the union ran. */
  serverId: string | null
  cursor: number | null
  known: Record<string, WireItem>
  outbox: Record<string, WireItem>
  redirects: Record<string, string>
  /** The server removed this device (410): no sync until "Sync again". */
  removed: boolean
  lastSyncAt: number | null
  /** Person and channel rows an older home server refused (`invalid_kind`):
   *  kept on this device only, sent again once its pull lists their kind. */
  localOnly: Record<string, true>
}

/** A pull answer (`GET /cli/me/homes`). */
export interface PullAnswer {
  /** The item kinds the server keeps (`kinds`); absent from an older
   *  server: `home` and `row` only. */
  kinds?: readonly string[]
  cursor: number
  full: boolean
  changes: WireItem[]
  redirects: Record<string, string>
  serverId: string | null
  servers?: Record<string, string>
  device?: { deviceId: string; syncing: boolean }
}

/** Address conversion at the sync edge (`server-ids.ts`). */
export interface AddressMap {
  /** Local `handle::hostKey` → wire `handle::<serverId>` (or the host key
   *  when the server's id isn't known yet). */
  toWire(address: string): string
  /** Wire → local. An unknown server id stays as is. */
  fromWire(address: string): string
}

export interface EngineCtx extends AddressMap {
  now: number
  deviceId: string
}

/** Tombstones this device keeps in `known` (the server keeps them ≥ 30 d). */
export const LOCAL_TOMBSTONE_KEEP_MS = 90 * 24 * 60 * 60 * 1000

export function emptySyncState(deviceId: string): SyncState {
  return {
    version: 1,
    deviceId,
    epoch: 0,
    merged: false,
    serverId: null,
    cursor: null,
    known: {},
    outbox: {},
    redirects: {},
    removed: false,
    lastSyncAt: null,
    localOnly: {},
  }
}

const ROW_KEY_PREFIX: Record<WireRowKind, string> = { row: 'r', person: 'p', channel: 'c' }

/** A row's item key: its kind, Home and address (an agent and a channel may
 *  share an address: two items). */
export function rowItemKey(kind: WireRowKind, homeId: string, address: string): string {
  return `${ROW_KEY_PREFIX[kind]}|${homeId}|${address}`
}

/** An added project's item key. */
export function projectItemKey(address: string): string {
  return `j|${address}`
}

export function itemKey(i: WireItem): string {
  if (i.kind === 'home') return `h|${i.id}`
  if (i.kind === 'project') return projectItemKey(i.address)
  return rowItemKey(i.kind, i.homeId, i.address)
}

/** Is `kind` one of a Home row's wire kinds? */
export function isWireRowKind(kind: unknown): kind is WireRowKind {
  return kind === 'row' || kind === 'person' || kind === 'channel'
}

/** A local row's wire kind (`kind` absent = an agent). */
export function wireKindOf(row: Pick<HomeRow, 'kind'>): WireRowKind {
  return row.kind === 'person' || row.kind === 'channel' ? row.kind : 'row'
}

/** The pull lists a kind as kept (an older server lists none). */
function serverKeeps(pull: Pick<PullAnswer, 'kinds'>, kind: string): boolean {
  return (pull.kinds ?? ['home', 'row']).includes(kind)
}

/** Last writer wins: `updatedAt`, then `deviceId` (string compare), then a
 *  tombstone beats a live item on a full tie. */
export function beats(a: WireItem, b: WireItem): boolean {
  if (a.updatedAt !== b.updatedAt) return a.updatedAt > b.updatedAt
  const da = a.deviceId ?? ''
  const db = b.deviceId ?? ''
  if (da !== db) return da > db
  return !!a.deleted && !b.deleted
}

function isLive(i: WireItem | undefined): i is WireItem {
  return !!i && !i.deleted
}

/** A stamp newer than what this device last saw for the item (a local edit
 *  always beats the version it was made on, whatever the clocks say). */
function stamp(ctx: EngineCtx, prev: WireItem | undefined): number {
  return Math.max(ctx.now, (prev?.updatedAt ?? 0) + 1)
}

/** The first-run Home's names, old and new (`nameKey` form). */
const SEED_NAMES: ReadonlySet<string> = new Set(['home', 'group 1'])

function nameKey(name: string | null): string {
  return (name ?? '').trim().replace(/\s+/g, ' ').toLocaleLowerCase()
}

/** Follow redirects (A → B → C), stopping on a loop. */
export function resolveRedirect(redirects: Readonly<Record<string, string>>, id: string): string {
  let at = id
  const seen = new Set<string>([at])
  while (redirects[at] !== undefined) {
    at = redirects[at]
    if (seen.has(at)) break
    seen.add(at)
  }
  return at
}

interface View {
  items: Map<string, WireItem>
}

/** The wire view of the local Homes: one item per Home and row, keyed,
 *  with order keys that keep every known key still in order. */
function localView(homes: readonly Home[], st: SyncState, ctx: AddressMap, projects?: readonly AddedProject[]): View {
  const items = new Map<string, WireItem>()
  if (projects) {
    const list: Array<{ p: AddedProject; address: string; key: string }> = []
    const seenP = new Set<string>()
    for (const p of projects) {
      const address = ctx.toWire(p.address)
      // This computer's project before its server id is known: its wire
      // form would say `local`, which means each device's own. Held back.
      if (heldOffWire(address)) continue
      const key = projectItemKey(address)
      if (seenP.has(key)) continue
      seenP.add(key)
      list.push({ p, address, key })
    }
    const orders = assignOrders(list.length, (i) => {
      const k = st.known[list[i].key]
      return isLive(k) ? k.order : null
    })
    list.forEach(({ p, address, key }, i) => {
      items.set(key, { kind: 'project', address, label: p.label, order: orders[i], updatedAt: 0 })
    })
  }
  const homeOrders = assignOrders(homes.length, (i) => {
    const k = st.known[`h|${homes[i].id}`]
    return isLive(k) ? k.order : null
  })
  homes.forEach((h, hi) => {
    const homeItem: WireHome = { kind: 'home', id: h.id, name: h.name, order: homeOrders[hi], updatedAt: 0 }
    // A group field rides along when it is set here, or as its "off" value
    // when the known copy had it set (a clear must be said: a left-out
    // field keeps the server's).
    const icon = h.icon ?? null
    const known = st.known[`h|${h.id}`]
    const knownHome = known?.kind === 'home' ? known : undefined
    if (icon !== null || (knownHome?.icon ?? null) !== null) homeItem.icon = icon
    if (h.recentFirst || knownHome?.recentFirst) homeItem.recentFirst = !!h.recentFirst
    items.set(`h|${h.id}`, homeItem)
    const seen = new Set<string>()
    const rows: Array<{ row: HomeRow; address: string; key: string }> = []
    for (const r of h.rows) {
      const address = ctx.toWire(r.address)
      const key = rowItemKey(wireKindOf(r), h.id, address)
      if (seen.has(key)) continue
      seen.add(key)
      rows.push({ row: r, address, key })
    }
    const rowOrders = assignOrders(rows.length, (i) => {
      const k = st.known[rows[i].key]
      return isLive(k) ? k.order : null
    })
    rows.forEach(({ row, address, key }, ri) => {
      const item: WireRow = {
        kind: wireKindOf(row),
        homeId: h.id,
        address,
        label: row.label,
        workspaceId: row.workspaceId,
        order: rowOrders[ri],
        updatedAt: 0,
      }
      const k = st.known[key]
      const knownRow = isRowItem(k) ? k : undefined
      const pin = row.pinOrder ?? null
      if (pin !== null || (knownRow?.pinOrder ?? null) !== null) item.pinOrder = pin
      const sent = row.lastMessagedAt ?? null
      if (sent !== null || (knownRow?.lastMessagedAt ?? null) !== null) item.lastMessagedAt = sent
      items.set(key, item)
    })
  })
  return { items }
}

/** Does a view item differ from the known one in what syncs? (Names, icons,
 *  "Most recent at the top", pins, last sends and order; never labels or
 *  workspace ids.) */
function syncedFieldsDiffer(view: WireItem, known: WireItem): boolean {
  if (view.order !== known.order) return true
  if (view.kind === 'home' && known.kind === 'home') {
    return (
      view.name !== known.name ||
      (view.icon ?? null) !== (known.icon ?? null) ||
      !!view.recentFirst !== !!known.recentFirst
    )
  }
  if (view.kind === 'project' || known.kind === 'project') return false
  if (view.kind !== 'home' && known.kind !== 'home') {
    return (
      (view.pinOrder ?? null) !== (known.pinOrder ?? null) ||
      (view.lastMessagedAt ?? null) !== (known.lastMessagedAt ?? null)
    )
  }
  return false
}

function queue(st: SyncState, item: WireItem): void {
  const k = itemKey(item)
  st.known[k] = item
  st.outbox[k] = item
}

function clone(st: SyncState): SyncState {
  return {
    ...st,
    known: { ...st.known },
    outbox: { ...st.outbox },
    redirects: { ...st.redirects },
    localOnly: { ...(st.localOnly ?? {}) },
  }
}

/**
 * Turn the local Homes into queued changes: new or reordered or renamed
 * items are upserted, items that left the local copy become tombstones.
 * Returns the new state and the changes it queued (empty when nothing that
 * syncs changed — label repairs never queue).
 */
export function diffLocal(
  homes: readonly Home[],
  prev: SyncState,
  ctx: EngineCtx,
  /** The added projects (0349). Left out: project items are left alone. */
  projects?: readonly AddedProject[],
): { state: SyncState; changes: WireItem[] } {
  const st = clone(prev)
  const view = localView(homes, st, ctx, projects)
  const changes: WireItem[] = []
  for (const [k, v] of view.items) {
    const known = st.known[k]
    if (isLive(known) && !syncedFieldsDiffer(v, known)) continue
    const item: WireItem = { ...v, updatedAt: stamp(ctx, known), deviceId: ctx.deviceId }
    queue(st, item)
    changes.push(item)
  }
  for (const [k, known] of Object.entries(st.known)) {
    if (!isLive(known) || view.items.has(k)) continue
    if (known.kind === 'project' && !projects) continue
    const tomb: WireItem = { ...known, updatedAt: stamp(ctx, known), deviceId: ctx.deviceId, deleted: true }
    if (tomb.kind === 'home') delete tomb.mergedInto
    queue(st, tomb)
    changes.push(tomb)
  }
  return { state: st, changes }
}

/** A newer server item that leaves out a field added later (an older
 *  server) keeps the known value, as the daemon does for an older client. */
function keepOmitted(c: WireItem, known: WireItem | undefined): WireItem {
  if (c.kind === 'home' && known?.kind === 'home') {
    const out: WireHome = { ...c }
    if (c.icon === undefined && known.icon !== undefined) out.icon = known.icon
    if (c.recentFirst === undefined && known.recentFirst !== undefined) out.recentFirst = known.recentFirst
    return out
  }
  if (isRowItem(c) && isRowItem(known)) {
    const out: WireRow = { ...c }
    if (c.pinOrder === undefined && known.pinOrder !== undefined) out.pinOrder = known.pinOrder
    if (c.lastMessagedAt === undefined && known.lastMessagedAt !== undefined) out.lastMessagedAt = known.lastMessagedAt
    return out
  }
  return c
}

/**
 * Apply a pull. A server item replaces the known one when it is newer (and
 * drops an unsent local edit it beats); an older one is ignored (the local
 * edit is newer and still queued). A full answer also forgets known live
 * items the server no longer has, unless they are queued here.
 */
export function applyPull(prev: SyncState, pull: PullAnswer, now: number): SyncState {
  const st = clone(prev)
  // Rows an older server refused go again once it keeps their kind.
  for (const k of Object.keys(st.localOnly)) {
    const item = st.known[k]
    if (!item || item.deleted) {
      delete st.localOnly[k]
      continue
    }
    if (serverKeeps(pull, item.kind)) {
      delete st.localOnly[k]
      st.outbox[k] = item
    }
  }
  if (pull.full) {
    const present = new Set(pull.changes.map(itemKey))
    for (const [k, known] of Object.entries(st.known)) {
      if (present.has(k) || st.outbox[k] || st.localOnly[k]) continue
      if (isLive(known)) delete st.known[k]
    }
  }
  for (const c of pull.changes) {
    const k = itemKey(c)
    const known = st.known[k]
    if (known && !beats(c, known)) continue
    st.known[k] = keepOmitted(c, known)
    if (st.outbox[k]) delete st.outbox[k]
  }
  st.redirects = { ...st.redirects, ...pull.redirects }
  st.cursor = pull.cursor
  st.lastSyncAt = now
  // Forget old tombstones here too (not redirects: those are in `redirects`).
  for (const [k, known] of Object.entries(st.known)) {
    if (known.deleted && !st.outbox[k] && now - known.updatedAt > LOCAL_TOMBSTONE_KEEP_MS) delete st.known[k]
  }
  return st
}

/** A push answered: drop the sent items that are still the queued version. */
export function ackPush(
  prev: SyncState,
  sent: readonly WireItem[],
  rejected: ReadonlyArray<{ item: unknown; reason?: unknown }>,
): {
  state: SyncState
  needsFullPull: boolean
} {
  const st = clone(prev)
  for (const s of sent) {
    const k = itemKey(s)
    const q = st.outbox[k]
    if (q && q.updatedAt === s.updatedAt && q.deviceId === s.deviceId) delete st.outbox[k]
  }
  // A refused item (the last Home, a bad name) is forgotten locally; a full
  // pull then brings the server's truth back.
  let needsFullPull = false
  for (const r of rejected) {
    const item = r.item as Partial<WireItem> | null
    if (!item || (item.kind !== 'home' && item.kind !== 'project' && !isWireRowKind(item.kind))) continue
    const k =
      item.kind === 'home'
        ? `h|${(item as WireHome).id}`
        : item.kind === 'project'
          ? projectItemKey(String((item as WireProject).address))
          : rowItemKey(item.kind as WireRowKind, (item as WireRow).homeId, (item as WireRow).address)
    if (item.kind !== 'home' && item.kind !== 'row' && r.reason === 'invalid_kind') {
      // An older home server: the row stays here, unsynced (a refused
      // tombstone just goes: there is nothing on the server to delete).
      delete st.outbox[k]
      if (st.known[k] && !st.known[k].deleted) st.localOnly[k] = true
      else {
        delete st.known[k]
        delete st.localOnly[k]
      }
      continue
    }
    needsFullPull = true
    delete st.known[k]
    delete st.outbox[k]
    delete st.localOnly[k]
  }
  return { state: st, needsFullPull }
}

/**
 * The local Homes the known items describe: live Homes by order, their live
 * rows by order, addresses converted back to local host keys. The previous
 * local copy's labels and workspace ids win for rows it already had (they
 * are local repair hints). Null when there is no live Home (keep the local
 * copy as it is).
 */
export function buildLocal(st: SyncState, previous: readonly Home[], ctx: AddressMap): Home[] | null {
  const homes = Object.values(st.known).filter((i): i is WireHome => i.kind === 'home' && !i.deleted)
  if (homes.length === 0) return null
  homes.sort((a, b) => compareOrder(a.order, b.order) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
  const hints = new Map<string, HomeRow>()
  for (const h of previous) {
    for (const r of h.rows) {
      const hk = `${wireKindOf(r)}|${r.address}`
      if (!hints.has(hk)) hints.set(hk, r)
    }
  }
  const rowsByHome = new Map<string, WireRow[]>()
  for (const i of Object.values(st.known)) {
    if (!isRowItem(i) || i.deleted) continue
    const list = rowsByHome.get(i.homeId) ?? []
    list.push(i)
    rowsByHome.set(i.homeId, list)
  }
  return homes.map((h) => {
    const wire = (rowsByHome.get(h.id) ?? []).sort(
      (a, b) => compareOrder(a.order, b.order) || (a.address < b.address ? -1 : a.address > b.address ? 1 : 0),
    )
    const seen = new Set<string>()
    const rows: HomeRow[] = []
    for (const w of wire) {
      const address = ctx.fromWire(w.address)
      const hk = `${w.kind}|${address}`
      if (seen.has(hk)) continue
      seen.add(hk)
      const hint = hints.get(hk)
      const row: HomeRow = {
        address,
        workspaceId: hint ? hint.workspaceId : w.workspaceId,
        label: hint ? hint.label : w.label,
      }
      if (w.kind !== 'row') row.kind = w.kind
      if (w.pinOrder) row.pinOrder = w.pinOrder
      if (typeof w.lastMessagedAt === 'number') row.lastMessagedAt = w.lastMessagedAt
      rows.push(row)
    }
    const home: Home = { id: h.id, name: h.name ?? 'Home', rows }
    if (h.icon) home.icon = h.icon
    if (h.recentFirst) home.recentFirst = true
    return home
  })
}

/**
 * The added projects the known items describe, by order, addresses back in
 * local form. The previous local copy's label wins for a project it already
 * had (the server's name is read live; the label is only a fallback).
 */
export function buildLocalProjects(st: SyncState, previous: readonly AddedProject[], ctx: AddressMap): AddedProject[] {
  const items = Object.values(st.known).filter((i): i is WireProject => i.kind === 'project' && !i.deleted)
  items.sort((a, b) => compareOrder(a.order, b.order) || (a.address < b.address ? -1 : a.address > b.address ? 1 : 0))
  const hints = new Map(previous.map((p) => [p.address, p]))
  const out: AddedProject[] = []
  const seen = new Set<string>()
  for (const w of items) {
    const address = ctx.fromWire(w.address)
    // A server half this app can't parse (a URL, a login) is dropped here,
    // never handed on to throw later on every round.
    if (seen.has(address) || parseAddedProjectAddress(address) === null) continue
    seen.add(address)
    out.push({ address, label: hints.get(address)?.label ?? w.label })
  }
  // This computer's projects still held off the wire (its server id not
  // known yet) stay on this device; they go up once it is.
  for (const p of previous) {
    if (seen.has(p.address) || !heldOffWire(ctx.toWire(p.address))) continue
    seen.add(p.address)
    out.push(p)
  }
  return out
}

/**
 * The first sync with a server (or a re-sync after "Stop syncing" or a
 * removal): combine both lists, delete nothing. Homes match by name
 * (trimmed, case-insensitive); the server's Home id survives and the local
 * one becomes a tombstone `mergedInto` it (a redirect). Rows union by
 * address within a Home. Local-only Homes and rows are added after the
 * server's.
 */
export function firstSync(
  local: readonly Home[],
  pull: PullAnswer,
  prev: SyncState,
  ctx: EngineCtx,
  /** The added projects (0349): the union keeps both lists. */
  localProjects: readonly AddedProject[] = [],
): {
  state: SyncState
  changes: WireItem[]
} {
  const st: SyncState = {
    ...prev,
    known: {},
    outbox: {},
    redirects: { ...prev.redirects, ...pull.redirects },
    cursor: pull.cursor,
    merged: true,
    serverId: pull.serverId,
    removed: false,
    lastSyncAt: ctx.now,
    localOnly: {},
  }
  for (const c of pull.changes) if (!c.deleted) st.known[itemKey(c)] = c
  const changes: WireItem[] = []
  const add = (item: WireItem): void => {
    queue(st, item)
    changes.push(item)
  }
  const serverHomes = Object.values(st.known)
    .filter((i): i is WireHome => i.kind === 'home')
    .sort((a, b) => compareOrder(a.order, b.order))
  const byName = new Map<string, string>()
  for (const h of serverHomes) if (!byName.has(nameKey(h.name))) byName.set(nameKey(h.name), h.id)
  let lastHomeOrder: string | null = serverHomes.length ? serverHomes[serverHomes.length - 1].order : null
  const lastRowOrder = (homeId: string): string | null => {
    let last: string | null = null
    for (const i of Object.values(st.known)) {
      if (isRowItem(i) && i.homeId === homeId && !i.deleted && (last === null || i.order > last)) last = i.order
    }
    return last
  }
  // An untouched first-run Home is the same Home whichever seed name its
  // device used ("Home" before 0.46.13, "Group 1" after): with no exact
  // name match, an empty local seed merges into an empty server seed.
  const claimedSeeds = new Set<string>()
  const pristineServerSeed = (): string | null => {
    for (const s of serverHomes) {
      if (!SEED_NAMES.has(nameKey(s.name)) || (s.icon ?? null) !== null || lastRowOrder(s.id) !== null) continue
      if (claimedSeeds.has(s.id)) continue
      return s.id
    }
    return null
  }
  for (const h of local) {
    let target: string
    let freshHome = false
    const seedMatch =
      !byName.has(nameKey(h.name)) && h.rows.length === 0 && !h.icon && SEED_NAMES.has(nameKey(h.name))
        ? pristineServerSeed()
        : null
    if (isLive(st.known[`h|${h.id}`])) {
      target = h.id
    } else if (byName.has(nameKey(h.name)) || seedMatch !== null) {
      target = seedMatch ?? (byName.get(nameKey(h.name)) as string)
      if (seedMatch !== null) claimedSeeds.add(seedMatch)
      st.redirects[h.id] = target
      add({ kind: 'home', id: h.id, name: h.name, order: '', updatedAt: ctx.now, deviceId: ctx.deviceId, deleted: true, mergedInto: target })
      // The local icon carries over onto a server Home that has none.
      const server = st.known[`h|${target}`]
      if (h.icon && server?.kind === 'home' && !server.icon) {
        add({ ...server, icon: h.icon, updatedAt: stamp(ctx, server), deviceId: ctx.deviceId })
      }
    } else {
      lastHomeOrder = orderBetween(lastHomeOrder, null)
      target = h.id
      const item: WireHome = { kind: 'home', id: h.id, name: h.name, order: lastHomeOrder, updatedAt: ctx.now, deviceId: ctx.deviceId }
      if (h.icon) item.icon = h.icon
      if (h.recentFirst) item.recentFirst = true
      add(item)
      byName.set(nameKey(h.name), h.id)
      freshHome = true
    }
    for (const r of h.rows) {
      const address = ctx.toWire(r.address)
      if (isLive(st.known[rowItemKey(wireKindOf(r), target, address)])) continue
      const row: WireRow = {
        kind: wireKindOf(r),
        homeId: target,
        address,
        label: r.label,
        workspaceId: r.workspaceId,
        order: orderBetween(lastRowOrder(target), null),
        updatedAt: ctx.now,
        deviceId: ctx.deviceId,
      }
      // Pins come along only with a group that is new to the server (a
      // merged group keeps the server's pins and their limit of nine).
      if (freshHome && r.pinOrder) row.pinOrder = r.pinOrder
      if (typeof r.lastMessagedAt === 'number') row.lastMessagedAt = r.lastMessagedAt
      add(row)
    }
  }
  // Added projects: the server's, then this device's that it lacks.
  let lastProjectOrder: string | null = null
  for (const i of Object.values(st.known)) {
    if (i.kind === 'project' && !i.deleted && (lastProjectOrder === null || i.order > lastProjectOrder)) lastProjectOrder = i.order
  }
  for (const p of localProjects) {
    const address = ctx.toWire(p.address)
    if (heldOffWire(address) || isLive(st.known[projectItemKey(address)])) continue
    lastProjectOrder = orderBetween(lastProjectOrder, null)
    add({ kind: 'project', address, label: p.label, order: lastProjectOrder, updatedAt: ctx.now, deviceId: ctx.deviceId })
  }
  return { state: st, changes }
}

/** A project address still naming this computer as `local` on the wire
 *  (its server id isn't known yet): never sent, as `local` would mean each
 *  reading device's own computer. */
function heldOffWire(wireAddress: string): boolean {
  return parseAddedProjectAddress(wireAddress)?.hostKey === LOCAL_HOME_HOST
}

/** Parse a stored `k2.homes.sync.v1`; null when missing or not ours. */
export function parseSyncState(raw: string | null): SyncState | null {
  if (!raw) return null
  try {
    const v = JSON.parse(raw) as Partial<SyncState>
    if (v?.version !== 1 || typeof v.deviceId !== 'string' || !v.deviceId) return null
    return {
      version: 1,
      deviceId: v.deviceId,
      epoch: typeof v.epoch === 'number' ? v.epoch : 0,
      merged: v.merged === true,
      serverId: typeof v.serverId === 'string' ? v.serverId : null,
      cursor: typeof v.cursor === 'number' ? v.cursor : null,
      known: v.known && typeof v.known === 'object' ? v.known : {},
      outbox: v.outbox && typeof v.outbox === 'object' ? v.outbox : {},
      redirects: v.redirects && typeof v.redirects === 'object' ? v.redirects : {},
      removed: v.removed === true,
      lastSyncAt: typeof v.lastSyncAt === 'number' ? v.lastSyncAt : null,
      localOnly: v.localOnly && typeof v.localOnly === 'object' ? { ...v.localOnly } : {},
    }
  } catch {
    return null
  }
}

/** Validate one item from a server answer (drops anything malformed). */
export function parseWireItem(v: unknown): WireItem | null {
  if (!v || typeof v !== 'object') return null
  const o = v as Record<string, unknown>
  if (typeof o.updatedAt !== 'number' || typeof o.order !== 'string') return null
  const deviceId = typeof o.deviceId === 'string' ? o.deviceId : undefined
  const deleted = o.deleted === true ? true : undefined
  if (o.kind === 'home' && typeof o.id === 'string' && o.id) {
    const item: WireHome = {
      kind: 'home',
      id: o.id,
      name: typeof o.name === 'string' ? o.name : null,
      order: o.order,
      updatedAt: o.updatedAt,
      deviceId,
    }
    if (deleted) item.deleted = true
    if (typeof o.mergedInto === 'string') item.mergedInto = o.mergedInto
    if (o.icon === null || (typeof o.icon === 'string' && GROUP_ICON_NAME_RE.test(o.icon))) item.icon = o.icon
    if (typeof o.recentFirst === 'boolean') item.recentFirst = o.recentFirst
    return item
  }
  if (o.kind === 'project' && typeof o.address === 'string' && o.address.includes('::')) {
    const item: WireProject = {
      kind: 'project',
      address: o.address,
      label: typeof o.label === 'string' ? o.label : '',
      order: o.order,
      updatedAt: o.updatedAt,
      deviceId,
    }
    if (deleted) item.deleted = true
    return item
  }
  if (isWireRowKind(o.kind) && typeof o.homeId === 'string' && typeof o.address === 'string' && o.address.includes('::')) {
    const item: WireRow = {
      kind: o.kind,
      homeId: o.homeId,
      address: o.address,
      label: typeof o.label === 'string' ? o.label : '',
      workspaceId: typeof o.workspaceId === 'string' ? o.workspaceId : null,
      order: o.order,
      updatedAt: o.updatedAt,
      deviceId,
    }
    if (deleted) item.deleted = true
    if (o.pinOrder === null || (typeof o.pinOrder === 'string' && isValidOrder(o.pinOrder))) item.pinOrder = o.pinOrder
    if (o.lastMessagedAt === null || (typeof o.lastMessagedAt === 'number' && o.lastMessagedAt > 0)) {
      item.lastMessagedAt = o.lastMessagedAt
    }
    return item
  }
  return null
}

/** Parse a `GET /cli/me/homes` answer. Throws on a body that isn't one. */
export function parsePullAnswer(v: unknown): PullAnswer {
  if (!v || typeof v !== 'object') throw new Error('homes sync: the pull answer is not an object')
  const o = v as Record<string, unknown>
  if (typeof o.cursor !== 'number' || !Array.isArray(o.changes)) throw new Error('homes sync: the pull answer has no cursor or changes')
  const redirects: Record<string, string> = {}
  if (o.redirects && typeof o.redirects === 'object') {
    for (const [k, val] of Object.entries(o.redirects as Record<string, unknown>)) if (typeof val === 'string') redirects[k] = val
  }
  const servers: Record<string, string> = {}
  if (o.servers && typeof o.servers === 'object') {
    for (const [k, val] of Object.entries(o.servers as Record<string, unknown>)) if (typeof val === 'string') servers[k] = val
  }
  const device = o.device as { deviceId?: unknown; syncing?: unknown } | undefined
  return {
    kinds: Array.isArray(o.kinds) ? o.kinds.filter((k): k is string => typeof k === 'string') : ['home', 'row'],
    cursor: o.cursor,
    full: o.full === true,
    changes: o.changes.map(parseWireItem).filter((i): i is WireItem => i !== null),
    redirects,
    serverId: typeof o.serverId === 'string' ? o.serverId : null,
    servers,
    device:
      device && typeof device.deviceId === 'string' ? { deviceId: device.deviceId, syncing: device.syncing === true } : undefined,
  }
}
