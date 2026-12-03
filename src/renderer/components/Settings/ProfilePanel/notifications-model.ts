// Your Settings → Notifications: your own notifications on each server
// you're signed in to, read and written with your own login there.
//
// - **The same servers and logins as Server Profiles** (profileServers,
//   readWho). Each call goes to one server with that server's own scope;
//   nothing from one server is sent to another.
// - **Your own record only.** Every write goes through the Member routes
//   the cog's Notifications page uses (`notify/prefs`, `notify/email/mute`),
//   whose bodies name only the server bell, a workspace, or a mute: never a
//   person or a user. Each server writes the caller's own row.
// - **The owner key, only on this computer's own server.** Another server
//   saved with only its key (other than the window's own) is skipped before
//   anything is sent to it; the window's own is asked whoami, as its own
//   Settings page is. A server that answers as its owner key (anywhere but
//   this computer's own) is read no further and never written.
// - **Older servers.** A server without `notify/prefs` ("route not found")
//   is too old to manage from here. The features cache isn't asked: it reads
//   false for a server that isn't the window's until it's been seen.
// - Everything read here lives in the page's memory only.

import { PRODUCT_NAME } from '@/lib/brand'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { fetchNotifyPrefs, type NotifyPrefs } from '../sections/notify-api'
import { fetchMyEmailNotices, type MyEmailNotices } from '../sections/email-notice-api'
import { mayWriteAs, readWho, remoteKeyOnly, stateForError, type Credential, type ProfileServer } from './server-profiles-model'

export type NotifyServerState =
  | { kind: 'loading' }
  | {
      kind: 'ok'
      credential: Credential
      prefs: NotifyPrefs
      /** Your email notices there; null when the server has none (an older
       *  server, or its email notices are off) or couldn't say. */
      email: MyEmailNotices | null
    }
  | { kind: 'signed-out' }
  | { kind: 'offline' }
  | { kind: 'old' }
  | { kind: 'error'; message: string }
  /** Never asked, or asked no further: only that server's key is here. */
  | { kind: 'skipped'; reason: string }

/** Why a server is skipped, in its card. */
export const SKIP_NOTIFY_OWNER = 'Signed in as the owner here; open this server to change your notifications.'

/** A server without the notifications routes. */
export const NOTIFY_TOO_OLD = `Too old: update ${PRODUCT_NAME} on this server to manage its notifications here.`

/** The one line about sounds (they're per server, shared, for now). */
export const SOUNDS_LINE = 'Sounds are set per server for now, in that server’s Settings.'

/** Your email notices there, or null when the server has none or the read
 *  failed (the page then shows no Email column; nothing is assumed). */
async function readEmail(server: ProfileServer): Promise<MyEmailNotices | null> {
  try {
    return await fetchMyEmailNotices(server.scope)
  } catch (e) {
    if (!(e instanceof DaemonHttpError)) console.warn('[notifications] email notices read failed:', e)
    return null
  }
}

/** What a failed read means for a card: Server Profiles' reading of it
 *  (signed out, offline, too old, refused). */
export function notifyStateForError(e: unknown): NotifyServerState {
  const s = stateForError(e)
  return s.kind === 'ok' || s.kind === 'loading' ? { kind: 'error', message: String(e) } : s
}

/** One server's card: who you are there, and your notifications. Never
 *  throws. */
export async function readServerNotifications(server: ProfileServer): Promise<NotifyServerState> {
  // Another server's key: nothing is sent, not even whoami.
  if (remoteKeyOnly(server)) return { kind: 'skipped', reason: SKIP_NOTIFY_OWNER }
  try {
    const who = await readWho(server.scope)
    if (!who.credential) return { kind: 'error', message: 'This server didn’t say who you are.' }
    if (!mayWriteAs(server, who.credential)) return { kind: 'skipped', reason: SKIP_NOTIFY_OWNER }
    const [prefs, email] = await Promise.all([fetchNotifyPrefs(server.scope), readEmail(server)])
    return { kind: 'ok', credential: who.credential, prefs, email }
  } catch (e) {
    return notifyStateForError(e)
  }
}

/** May a write go to `server` now? Only a card that was read as yours (a
 *  person's login, or this computer's own key on this computer's own
 *  server). */
export function mayWriteNotify(server: ProfileServer, state: NotifyServerState): state is Extract<NotifyServerState, { kind: 'ok' }> {
  return state.kind === 'ok' && !remoteKeyOnly(server) && mayWriteAs(server, state.credential)
}

/** Your confirmed notice address there, or null: the Email column shows
 *  only with one. */
export function confirmedEmail(state: NotifyServerState): string | null {
  if (state.kind !== 'ok' || !state.email?.address) return null
  return state.email.address.state === 'verified' ? state.email.address.address : null
}

/** A card's state in a few words (not `ok`). */
export function notifyStateWords(server: ProfileServer, state: NotifyServerState): string {
  switch (state.kind) {
    case 'loading':
      return 'Checking…'
    case 'signed-out':
      return 'Signed out'
    case 'offline':
      return `Can’t reach ${server.name} right now`
    case 'old':
      return NOTIFY_TOO_OLD
    case 'error':
      return state.message
    case 'skipped':
      return state.reason
    case 'ok':
      return ''
  }
}
