/**
 * The handover's calls from the renderer (handover v2, states 4a–5′).
 *
 * - The download and its checks run in Rust (`k5_download_start`); the
 *   renderer names no URL.
 * - Arm is `POST /cli/k5-handover/arm` on THIS computer's daemon (the local
 *   one, whatever server the window shows): the daemon asks the person
 *   (Touch ID or the login password; Windows Hello) before anything is
 *   read.
 * - The app's own items go from Rust to the daemon over the handover socket
 *   (`k5_handover_send_app_set`). The WebView sees counts only: what comes
 *   back is narrowed to `{items, counts}` with numbers in it, whatever the
 *   command returns (PRD 6.6, T8c).
 */
import { invoke } from '@tauri-apps/api/core'
import { localDaemonCliGet, localDaemonCliPost } from '@/lib/daemon-cli'

/** `k5_download_start`'s answer. */
export interface K5Ready {
  k5App: string
  alreadyInstalled: boolean
  version: string
}

/** Why the download or a check stopped (`K5Fail` in Rust). */
export interface K5Fail {
  code: string
  detail: string
  downloaded?: number | null
  total?: number | null
  needBytes?: number | null
}

export function isK5Fail(e: unknown): e is K5Fail {
  return typeof e === 'object' && e !== null && typeof (e as { code?: unknown }).code === 'string'
}

/** Anything thrown, as a K5Fail. */
export function asK5Fail(e: unknown): K5Fail {
  if (isK5Fail(e)) return e
  return { code: 'install-failed', detail: e instanceof Error ? e.message : String(e) }
}

/** `k5-download-progress`. */
export interface K5Progress {
  downloaded: number
  total: number
}
export const PROGRESS_EVENT = 'k5-download-progress'

export function downloadK5(): Promise<K5Ready> {
  return invoke<K5Ready>('k5_download_start')
}

export function cancelK5Download(): Promise<void> {
  return invoke<void>('k5_download_cancel')
}

/** One saved server the app holds sign-ins for (non-secret). */
export interface HandoverHost {
  hostId: string
  host: string
  port: number
  secure: boolean
}

/** What the WebView may see of the app-set send: counts, never a value. */
export interface AppSetCounts {
  items: number
  counts: Record<string, number>
}

/** Narrow the command's reply to counts (T8c): only `items` and the
 *  numeric entries of `counts` survive; any other field, or a string where
 *  a count belongs, never reaches the page. */
export function countsOnly(reply: unknown): AppSetCounts {
  const r = (typeof reply === 'object' && reply !== null ? reply : {}) as Record<string, unknown>
  const items = typeof r.items === 'number' && Number.isFinite(r.items) ? r.items : 0
  const counts: Record<string, number> = {}
  if (typeof r.counts === 'object' && r.counts !== null && !Array.isArray(r.counts)) {
    for (const [k, v] of Object.entries(r.counts as Record<string, unknown>)) {
      if (typeof v === 'number' && Number.isFinite(v)) counts[k] = v
    }
  }
  return { items, counts }
}

/** Hand the app's items to the armed daemon (Rust reads them; this page
 *  never does). */
export async function sendAppSet(hosts: HandoverHost[]): Promise<AppSetCounts> {
  return countsOnly(await invoke<unknown>('k5_handover_send_app_set', { hosts }))
}

/** `POST /cli/k5-handover/arm`: 200 `{armed, expiresAt}`; a refusal throws
 *  the daemon's error (`code`: `local-auth-cancelled`,
 *  `local-auth-unavailable`, …). */
export interface ArmReply {
  armed: boolean
  expiresAt: number
}
export function armHandover(k5App: string): Promise<ArmReply> {
  return localDaemonCliPost<ArmReply>('k5-handover/arm', { k5App })
}

/** `GET /cli/k5-handover/status`, polled each second during 4b. */
export interface HandoverStatus {
  armed: boolean
  expiresAt: number | null
  served: boolean
  ack: 'stored' | 'refused' | 'rolled-back' | 'none' | null
}
export function handoverStatus(): Promise<HandoverStatus> {
  return localDaemonCliGet<HandoverStatus>('k5-handover/status')
}

/** `k5_bridge_status`: what the moved and interrupted screens show. */
export interface BridgeStatus {
  mode: 'normal' | 'moved' | 'pending'
  pending?: {
    offer: 'k5-finishing' | 'interrupted'
    k5Installed: boolean
    restore: boolean
    /** K5 stopped while still bringing things over (the words only). */
    midSwitch?: boolean
    /** [Move back to K2] is offered. */
    moveBack?: boolean
  } | null
  moved?: { byVersion?: string | null } | null
  cleanup?: { itemsLeft: boolean } | null
}
export function bridgeStatus(): Promise<BridgeStatus> {
  return invoke<BridgeStatus>('k5_bridge_status')
}

export function openK5(): Promise<void> {
  return invoke<void>('k5_bridge_open_k5')
}

/** Windows and Linux: run the downloaded, checked K5. */
export function launchDownloadedK5(): Promise<void> {
  return invoke<void>('k5_download_launch')
}

/** Restore K2 (5′), the first call: the person's check. macOS and Windows
 *  ask the person natively (Touch ID or the password; Windows Hello):
 *  `password` null. Linux: the login password the screen's field holds,
 *  handed to Rust once and never kept in the page afterwards. `done`, or
 *  `second-confirm` when K5 stopped while still bringing things over (the
 *  app then holds daemon.lock for up to 120 s for the answer). */
export type RestoreResult = 'done' | 'second-confirm'
export function restoreK2(password: string | null): Promise<RestoreResult> {
  return invoke<RestoreResult>('k5_bridge_restore', { password })
}

/** The second confirm's [Restore K2]: no password, no second person check. */
export function restoreK2Confirmed(): Promise<RestoreResult> {
  return invoke<RestoreResult>('k5_bridge_restore', { secondConfirm: true })
}

/** The second confirm's [Cancel]: the held lock goes, nothing changes. */
export function restoreK2Cancel(): Promise<void> {
  return invoke<void>('k5_bridge_restore_cancel')
}

/** Move back to K2 (5′ after a move K5 began). Linux passes the login
 *  password as Restore does; macOS and Windows pass null. */
export type MoveBackResult = 'moved-back' | 'resumed' | 'cleaned'
export function moveBackToK2(password: string | null): Promise<MoveBackResult> {
  return invoke<MoveBackResult>('k5_bridge_move_back', { password })
}

/** What the cleanup did: each mode's one JSON line, and `plain`, what
 *  stayed and why in plain words (null: K2's copies are gone). */
export interface CleanupDone {
  appItems: string
  vaultKeys: string
  plain: string | null
}

/** The state-5 cleanup (Rosson 12-05): no person step; K5's arrival
 *  checks decide, and a check that fails removes nothing. */
export function cleanupK2Items(): Promise<CleanupDone> {
  return invoke<CleanupDone>('k5_bridge_cleanup')
}

export function hasTouchId(): Promise<boolean> {
  return invoke<boolean>('k5_bridge_has_touch_id')
}

export function k2InTrash(): Promise<boolean> {
  return invoke<boolean>('k5_bridge_k2_in_trash')
}

export function packageCommand(): Promise<string | null> {
  return invoke<string | null>('k5_package_command')
}
