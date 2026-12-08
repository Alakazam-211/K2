/**
 * Folder trust (prd-security-sweep-0464-v1 SS11, review round 2 Low): a
 * spawn the daemon refuses with 409 `folder_trust_pending` /
 * `folder_trust_denied` shows the refusal's own sentence in the pane, not
 * the raw JSON body. `null` for any other body.
 */
import { PRODUCT_NAME } from '@/lib/brand'

export function folderTrustMessage(status: number, body: string): string | null {
  if (status !== 409) return null
  let v: unknown
  try {
    v = JSON.parse(body)
  } catch {
    return null
  }
  if (!v || typeof v !== 'object') return null
  const r = v as { error?: unknown; message?: unknown; decide?: unknown }
  if (r.error !== 'folder_trust_pending' && r.error !== 'folder_trust_denied') return null
  const message = typeof r.message === 'string' && r.message.trim() ? r.message.trim() : null
  if (message) return message
  const decide = typeof r.decide === 'string' ? r.decide : ''
  return r.error === 'folder_trust_denied'
    ? `${PRODUCT_NAME} won't start programs in this folder: the owner chose "Don't trust".${decide ? ` ${decide}` : ''}`
    : `Waiting for the owner to trust this folder.${decide ? ` Decide: ${decide}` : ''}`
}

/**
 * One conversation, one writer: a spawn the daemon refuses with 409
 * `conversation_is_canonical` (a tab resuming the agent's own Chat, or a
 * conversation another live tab already runs) shows the daemon's sentence
 * in the pane, never a blank pane or the raw JSON. `null` for any other
 * body.
 */
export function duplicateConversationMessage(status: number, body: string): string | null {
  if (status !== 409) return null
  let v: unknown
  try {
    v = JSON.parse(body)
  } catch {
    return null
  }
  if (!v || typeof v !== 'object') return null
  const r = v as { error?: unknown; message?: unknown }
  if (r.error !== 'conversation_is_canonical') return null
  const message = typeof r.message === 'string' && r.message.trim() ? r.message.trim() : null
  return message ?? "This is the agent's own conversation, so open it from the agent's Chat tab instead of a new tab."
}

/**
 * 0.46.20: a new shell tab (or typing into a session the login didn't open)
 * needs an Admin or Owner login. `shell_tab_needs_admin` shows the daemon's
 * sentence in the pane, never the raw JSON. `null` for any other body.
 */
export function shellTabNeedsAdminMessage(status: number, body: string): string | null {
  if (status !== 403) return null
  let v: unknown
  try {
    v = JSON.parse(body)
  } catch {
    return null
  }
  if (!v || typeof v !== 'object') return null
  const r = v as { error?: unknown; code?: unknown }
  if (r.code !== 'shell_tab_needs_admin') return null
  const message = typeof r.error === 'string' && r.error.trim() ? r.error.trim() : null
  return message ?? 'Opening a shell tab needs an Admin or Owner login on this server.'
}

/**
 * 0.47.1: a `k2 terminal spawn` tab whose command already ran (it runs
 * once, ever). The daemon refuses the reopened or restored tab with 409
 * `spawn_already_ran`; the pane shows that closed state in words and never
 * starts anything. `null` for any other body.
 */
export function spawnAlreadyRanMessage(status: number, body: string): string | null {
  if (status !== 409) return null
  let v: unknown
  try {
    v = JSON.parse(body)
  } catch {
    return null
  }
  if (!v || typeof v !== 'object') return null
  const r = v as { error?: unknown; message?: unknown }
  if (r.error !== 'spawn_already_ran') return null
  const message = typeof r.message === 'string' && r.message.trim() ? r.message.trim() : null
  return message ?? "This command already ran, and it won't run again."
}
