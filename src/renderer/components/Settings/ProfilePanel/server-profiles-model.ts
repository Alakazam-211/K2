// Home Server and Server Profiles: who you are on each server you're
// signed in to, compared with your home server, and copied from it.
//
// - **Every call goes to one server with that server's own login.** The
//   window's server uses the window's scope pinned when the list is built
//   (`pinWindowScope`: it never follows the window to another server); another
//   saved server its pinned `scopeForHost` scope (the switcher's saved login
//   for it), like App Approvals across servers. Nothing is relayed through
//   another server.
// - **A sync stays on the server it started on.** It notes the scope's
//   connection before it asks who you are, and sends no further write once
//   that has changed (the window switched servers mid-sync).
// - **Writes are your own record only, as a person.** A sync first asks the
//   server who this login is (`auth/whoami`). An agent's passport can't read
//   whoami at all, so it is never used.
// - **The owner key, only on this computer.** This computer's own server
//   (`scopeForHost('local')`) is reached with its owner key, and that key
//   may write the owner's own name, picture and colour (no `person` or
//   `user` in a body). Another server's saved owner key or agent credential
//   is never used: a server saved with only its key is skipped with a plain
//   reason before anything is sent to it, and one that answers whoami as its
//   owner key is read no further and never written (nor offered as home).
// - **The window's own server, as before.** A key-only server other than the
//   window's own gets zero requests. The window's own server is read and
//   edited in place with the window's login, whatever it is, as the profile
//   page there always was; a sync never writes to it with an owner key.
// - **Only three things cross:** first and last name, picture and colour,
//   through the routes the profile page uses (`people/name`, `people/color`,
//   `people/picture`, `people/picture/clear`), with no `person` or `user`
//   in a body, so each server writes the caller's own record. Username,
//   email, password, sign-ins, roles and owner keys never cross.
// - Everything read here lives in the page's memory only.

import { scopeForHost, LOCAL_SCOPE_LABEL, type ServerScope } from '@/kessel/server-scope'
import type { ActiveHost, ConnectHost } from '@/stores/connect-host'
import { homeHostKey, LOCAL_HOME_HOST } from '@/lib/host-key'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { errorMessage, httpCodeOf, httpStatusOf } from '@/lib/daemon-http-error'
import { PERSON_NAME_MAX } from '@/lib/person-name'
import { fetchPersonName } from '@/components/Presence/person-name-api'
import { fetchPersonColor } from '@/components/Presence/person-color-api'
import { PICTURE_CLEAR_ROUTE, PICTURE_MAX_BYTES, PICTURE_ROUTE, parsePictureList } from '@/lib/person-pictures'
import { httpComplianceClientOn } from '../sections/compliance/compliance-api'
import { profileServerRows } from './profile-servers'
import { isHostSwitched, pinWindowScope } from './window-pin'

export interface ProfileServer {
  /** `local`, or the saved host's id (the row's `data-profile-server`). */
  key: string
  /** The server's host key: what the home choice stores. */
  hostKey: string
  name: string
  scope: ServerScope
  /** The window's own server. */
  isWindow: boolean
  /** The saved entry (null for this computer's own server). */
  host: ConnectHost | null
  /** This computer's own server, on `scopeForHost('local')` (the desktop
   *  only): the one server whose owner key may write your profile. */
  local: boolean
}

/** Every server the pages list: this computer's (on the desktop), then the
 *  saved servers in the picker's order. On the hosted web client the
 *  window's server heads the list. */
export function profileServers(
  hosts: readonly ConnectHost[],
  activeHost: ActiveHost,
  web: boolean,
  windowScope: ServerScope,
  windowName: string,
  forHost: (ref: 'local' | ConnectHost) => ServerScope = scopeForHost,
): ProfileServer[] {
  const rows = profileServerRows(hosts, activeHost, web)
  const out: ProfileServer[] = []
  // The window's server as it is now: a switch never moves this list's rows.
  const ownScope = pinWindowScope(windowScope)
  // The web client's own server when it isn't a saved one.
  if (web && activeHost === 'local') {
    out.push({ key: 'local', hostKey: LOCAL_HOME_HOST, name: windowName, scope: ownScope, isWindow: true, host: null, local: false })
  }
  for (const r of rows) {
    if (r.key === 'local') {
      // This computer's own server: always its own pinned scope.
      out.push({ key: 'local', hostKey: LOCAL_HOME_HOST, name: LOCAL_SCOPE_LABEL, scope: forHost('local'), isWindow: r.own, host: null, local: true })
      continue
    }
    const host = hosts.find((h) => h.id === r.key)
    if (!host) continue
    out.push({
      key: r.key,
      hostKey: homeHostKey(host),
      name: r.name,
      scope: r.own ? ownScope : forHost(host),
      isWindow: r.own,
      host,
      local: false,
    })
  }
  return out
}

/** The three things a profile sync carries. `pictureHash`: the server's
 *  hash of its stored picture (null: none). */
export interface ProfileValues {
  firstName: string | null
  lastName: string | null
  /** The chosen colour (`#rrggbb`), or null for Automatic. */
  color: string | null
  pictureHash: string | null
}

/** How this computer is signed in to a server: as a person (a login of
 *  theirs), or with the server's owner key. */
export type Credential = 'person' | 'owner'

export type ServerState =
  | { kind: 'loading' }
  | {
      kind: 'ok'
      credential: Credential
      /** The login (null for the owner key). */
      username: string | null
      role: string | null
      /** The login whose picture this is (`owner` for the owner key). */
      pictureLogin: string
      values: ProfileValues
      /** The server says its compliance is on. */
      soc2: boolean
    }
  | { kind: 'signed-out' }
  | { kind: 'offline' }
  | { kind: 'old' }
  | { kind: 'error'; message: string }
  /** Never asked: this computer holds no login of yours there, only that
   *  server's key (an old saved server). */
  | { kind: 'skipped'; reason: string }

const OWNER = 'owner'

/** Another server saved with its key, not a login (no username): its
 *  saved credential is never used from these pages. The window's own server
 *  is not one: it is read and edited in place with the window's login, as
 *  the profile page there always was. */
export function remoteKeyOnly(server: ProfileServer): boolean {
  return !server.local && !server.isWindow && server.host !== null && !server.host.username
}

function cleanName(v: string | null | undefined): string | null {
  const t = typeof v === 'string' ? v.trim() : ''
  return t === '' ? null : t
}

function cleanColor(v: string | null | undefined): string | null {
  return typeof v === 'string' && v.trim() !== '' ? v.trim().toLowerCase() : null
}

/** Who this login is on `scope`'s server. Throws what the read threw. */
export async function readWho(scope: ServerScope): Promise<{ credential: Credential | null; username: string | null; role: string | null }> {
  const who = await daemonCliGet<{ owner?: unknown; username?: unknown; role?: unknown }>(scope, 'auth/whoami')
  const username = typeof who?.username === 'string' && who.username.trim() !== '' ? who.username.trim() : null
  const role = typeof who?.role === 'string' ? who.role : null
  if (who?.owner === true) return { credential: 'owner', username: null, role: role ?? 'owner' }
  return { credential: username ? 'person' : null, username, role }
}

/** A 403 that refuses this login something (it is still signed in). */
const REFUSALS: ReadonlySet<string> = new Set(['role_required', 'person_only', 'reserved_login'])

/** What a failed read of a server means for its row. */
export function stateForError(e: unknown): ServerState {
  const status = httpStatusOf(e)
  // A refusal for this login's role is a live login, not a signed-out one.
  if (status === 403 && REFUSALS.has(httpCodeOf(e) ?? '')) return { kind: 'error', message: errorMessage(e) }
  if (status === 401 || status === 403) return { kind: 'signed-out' }
  if (status === 404 && errorMessage(e).includes('route not found')) return { kind: 'old' }
  if (status === null) {
    if (e instanceof Error && e.name === 'ServerRemovedError') return { kind: 'error', message: 'This server was removed from this computer.' }
    if (isHostSwitched(e)) return { kind: 'error', message: 'The window switched servers.' }
    return { kind: 'offline' }
  }
  return { kind: 'error', message: errorMessage(e) }
}

/** Is compliance on? Only `enabled` is kept from the card; a refusal,
 *  an older server or anything else is "not known" (false). */
export async function readSoc2(scope: ServerScope): Promise<boolean> {
  try {
    const r = await httpComplianceClientOn(scope).getCard()
    return r.kind === 'ok' && r.value.enabled === true
  } catch {
    return false
  }
}

/** One server's row: who you are there, and your name, colour and
 *  picture hash. Never throws. */
export async function readServerProfile(server: ProfileServer): Promise<ServerState> {
  const scope = server.scope
  if (remoteKeyOnly(server)) return { kind: 'skipped', reason: SKIP_OWNER }
  try {
    const who = await readWho(scope)
    if (!who.credential) return { kind: 'error', message: 'This server didn’t say who you are.' }
    // Another server's owner key: nothing more is read (its owner's name,
    // colour and picture aren't yours to show, compare or copy).
    if (!mayWriteAs(server, who.credential) && !server.isWindow) return { kind: 'skipped', reason: SKIP_OWNER }
    const pictureLogin = who.credential === 'owner' ? OWNER : (who.username as string).toLowerCase()
    // Your own session reads the compliance flag; the owner key only on the
    // window's own server (where Settings already reads it).
    const soc2Read = who.credential === 'person' || server.isWindow ? readSoc2(scope) : Promise.resolve(false)
    const [name, color, pictures, soc2] = await Promise.all([
      fetchPersonName(scope),
      fetchPersonColor(scope),
      daemonCliGet<unknown>(scope, PICTURE_ROUTE).then(parsePictureList),
      soc2Read,
    ])
    if (!name || !color) return { kind: 'old' }
    return {
      kind: 'ok',
      credential: who.credential,
      username: who.username,
      role: who.role,
      pictureLogin,
      values: {
        firstName: cleanName(name.firstName),
        lastName: cleanName(name.lastName),
        color: cleanColor(color.chosen),
        pictureHash: pictures[pictureLogin] ?? null,
      },
      soc2,
    }
  } catch (e) {
    return stateForError(e)
  }
}

/** `login`'s picture on `scope`'s server, as the JPEG data URL the server
 *  serves, or null. */
export async function readPictureBytes(scope: ServerScope, login: string): Promise<string | null> {
  const v = await daemonCliGet<{ imageUrl?: unknown }>(scope, PICTURE_ROUTE, { person: login })
  return typeof v?.imageUrl === 'string' && v.imageUrl.startsWith('data:image/jpeg;base64,') ? v.imageUrl : null
}

export type ProfileField = 'name' | 'picture' | 'colour'

/** Which of the three differ. `samePicture`: whether the pictures were
 *  found to look alike (null: not known yet; the hashes decide). */
export function profileDiffs(home: ProfileValues, other: ProfileValues, samePicture: boolean | null = null): ProfileField[] {
  const out: ProfileField[] = []
  if (cleanName(home.firstName) !== cleanName(other.firstName) || cleanName(home.lastName) !== cleanName(other.lastName)) {
    out.push('name')
  }
  const picture =
    home.pictureHash === other.pictureHash
      ? false
      : home.pictureHash === null || other.pictureHash === null
        ? true
        : samePicture === null
          ? true
          : !samePicture
  if (picture) out.push('picture')
  if (cleanColor(home.color) !== cleanColor(other.color)) out.push('colour')
  return out
}

/** "name, picture and colour" */
export function fieldList(fields: readonly ProfileField[]): string {
  if (fields.length <= 1) return fields.join('')
  return `${fields.slice(0, -1).join(', ')} and ${fields[fields.length - 1]}`
}

/** What the home server gives a sync: its values and its picture's bytes
 *  (null: no picture, so a sync removes the other server's). */
export interface HomeProfile {
  values: ProfileValues
  picture: string | null
}

const PICTURE_DATA_URL = /^data:image\/(jpeg|png|webp);base64,[A-Za-z0-9+/]+=*$/
const COLOR = /^#[0-9a-f]{6}$/

/** Why a value can't be sent, or null. The checks the fields make. */
export function homeValueProblem(home: HomeProfile, fields: readonly ProfileField[]): string | null {
  if (fields.includes('name')) {
    for (const n of [home.values.firstName, home.values.lastName]) {
      if (n !== null && n.length > PERSON_NAME_MAX) return 'the name on your home server is too long'
    }
  }
  if (fields.includes('colour') && home.values.color !== null && !COLOR.test(home.values.color)) {
    return 'the colour on your home server isn’t one this server takes'
  }
  if (fields.includes('picture') && home.picture !== null) {
    if (!PICTURE_DATA_URL.test(home.picture)) return 'the picture on your home server isn’t a picture file'
    const b64 = home.picture.slice(home.picture.indexOf(',') + 1)
    if (Math.floor((b64.length * 3) / 4) > PICTURE_MAX_BYTES) return 'the picture on your home server is over 2 MB'
  }
  return null
}

/** Why a server is skipped, in words for its row and the report. */
export const SKIP_OWNER = 'Signed in as the owner here; open this server to change your profile.'

export type SyncOutcome =
  | { kind: 'written'; server: ProfileServer; fields: ProfileField[] }
  | { kind: 'skipped'; server: ProfileServer; reason: string }
  /** `written`: what landed before the failure; `unsent`: what didn't. */
  | { kind: 'failed'; server: ProfileServer; reason: string; written?: ProfileField[]; unsent?: ProfileField[] }

/** Why a sync stopped when the window switched servers part way. */
export const WINDOW_MOVED = 'the window switched servers during the sync, so nothing more was sent'

function plainReason(e: unknown, server: ProfileServer): string {
  if (isHostSwitched(e)) return WINDOW_MOVED
  const s = stateForError(e)
  if (s.kind === 'signed-out') return 'you’re signed out there'
  if (s.kind === 'offline') return `can’t reach ${server.name} right now`
  if (s.kind === 'old') return `it needs a newer server`
  return errorMessage(e)
}

/** One write a sync sends: a route and its body. */
export interface SyncWrite {
  field: ProfileField
  route: 'people/name' | 'people/color' | 'people/picture' | 'people/picture/clear'
  body: { firstName: string | null; lastName: string | null } | { color: string | null } | { image: string } | Record<string, never>
}

/** The writes for `fields`, one per field. Each body is built here, key by
 *  key, from home's three values only: there is no way to name a person or
 *  a user, so each server writes the caller's own record. */
export function syncWrites(home: HomeProfile, fields: readonly ProfileField[]): SyncWrite[] {
  const out: SyncWrite[] = []
  for (const field of fields) {
    if (field === 'name') {
      out.push({ field, route: 'people/name', body: { firstName: home.values.firstName, lastName: home.values.lastName } })
    } else if (field === 'colour') {
      out.push({ field, route: 'people/color', body: { color: home.values.color } })
    } else if (home.picture) {
      out.push({ field, route: PICTURE_ROUTE, body: { image: home.picture } })
    } else {
      out.push({ field, route: PICTURE_CLEAR_ROUTE, body: {} })
    }
  }
  return out
}

/** May this login write your profile on `server`? A person's login, yes;
 *  the owner key only on this computer's own server. */
export function mayWriteAs(server: ProfileServer, credential: Credential | null): boolean {
  if (credential === 'person') return true
  return credential === 'owner' && server.local
}

/** Copy `fields` from home to `server`: one write per field, each to that
 *  server with its own login. `known`: the row's last read. Another
 *  server's key is skipped before anything is sent to it; otherwise the
 *  login is checked again first (`auth/whoami`). Never throws. */
export async function syncToServer(
  server: ProfileServer,
  home: HomeProfile,
  fields: readonly ProfileField[],
  known?: ServerState,
): Promise<SyncOutcome> {
  if (fields.length === 0) return { kind: 'written', server, fields: [] }
  // Another server's key: nothing is sent, not even whoami.
  if (remoteKeyOnly(server) || (!server.local && known?.kind === 'ok' && known.credential === 'owner')) {
    return { kind: 'skipped', server, reason: SKIP_OWNER }
  }
  const problem = homeValueProblem(home, fields)
  if (problem) return { kind: 'failed', server, reason: problem }
  const scope = server.scope
  // The connection this sync is for: noted before whoami, checked before
  // every write, so a switch part way sends nothing more anywhere.
  const startedOn = scope.connectionKey
  let who: Awaited<ReturnType<typeof readWho>>
  try {
    who = await readWho(scope)
  } catch (e) {
    return { kind: 'failed', server, reason: plainReason(e, server) }
  }
  if (!mayWriteAs(server, who.credential)) {
    return { kind: 'skipped', server, reason: who.credential === 'owner' ? SKIP_OWNER : 'This server didn’t say who you are.' }
  }
  const written: ProfileField[] = []
  const failures: string[] = []
  for (const w of syncWrites(home, fields)) {
    if (scope.connectionKey !== startedOn) {
      failures.push(WINDOW_MOVED)
      break
    }
    try {
      await daemonCliPost<unknown>(scope, w.route, w.body)
      written.push(w.field)
    } catch (e) {
      failures.push(plainReason(e, server))
    }
  }
  if (failures.length > 0) {
    const unsent = fields.filter((f) => !written.includes(f))
    return { kind: 'failed', server, reason: failures[0], written, unsent }
  }
  return { kind: 'written', server, fields: written }
}

/** One line of the report. A partial sync names what landed and what
 *  didn't: "Name and colour synced to beta; picture couldn’t be sent: …". */
export function outcomeLine(o: SyncOutcome): string {
  if (o.kind === 'written') return `Synced ${o.server.name}.`
  if (o.kind === 'skipped') return `Skipped ${o.server.name}: ${o.reason}`
  if (o.written && o.written.length > 0 && o.unsent && o.unsent.length > 0) {
    const landed = fieldList(o.written)
    return `${landed.charAt(0).toUpperCase()}${landed.slice(1)} synced to ${o.server.name}; ${fieldList(o.unsent)} couldn’t be sent: ${o.reason}`
  }
  return `Couldn’t sync to ${o.server.name}: ${o.reason}`
}
