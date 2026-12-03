// The Chats drawer's right-click menu on a chat row: which items a row
// offers, and the copy helpers two of them use. The menu itself is the
// app's shared one (`showContextMenu`), as in the Files drawer; ChatHistory
// runs the picked item.
//
// An archived chat: Copy path, Copy resume command, Restore.
// A live chat: Pin (or Unpin), Rename, Copy path, Copy resume command,
// Continue in a new chat…, then Archive (Claude only: physical archive is
// Claude's), then Free up old names (a renamed chat keeps its old names
// until this lets other chats take them).

import type { ContextMenuItemDef } from '@/stores/context-menu'
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { PROVIDER_CONFIG } from './ContinueNewChatDialog'

export type ChatMenuAction =
  | 'pin'
  | 'rename'
  | 'copy-path'
  | 'copy-resume'
  | 'continue'
  | 'archive'
  | 'release-names'
  | 'restore'

export interface ChatMenuRow {
  provider: string
  sessionId: string
  project: string
  archived?: boolean
}

/** The row's menu, in order. */
export function chatRowMenuItems(
  session: ChatMenuRow,
  isPinned: boolean,
): Array<ContextMenuItemDef & { id: ChatMenuAction }> {
  if (session.archived) {
    return [
      { id: 'copy-path', label: 'Copy path' },
      { id: 'copy-resume', label: 'Copy resume command' },
      { id: 'restore', label: 'Restore' },
    ]
  }
  return [
    { id: 'pin', label: isPinned ? 'Unpin' : 'Pin' },
    { id: 'rename', label: 'Rename' },
    { id: 'copy-path', label: 'Copy path' },
    { id: 'copy-resume', label: 'Copy resume command' },
    { id: 'continue', label: 'Continue in a new chat…' },
    ...(session.provider === 'claude' ? [{ id: 'archive' as const, label: 'Archive' }] : []),
    { id: 'release-names', label: 'Free up old names' },
  ]
}

/** The shell line that resumes this chat in its own tool. */
export function chatResumeCommand(provider: string, sessionId: string): string {
  const config = PROVIDER_CONFIG[provider]
  if (!config) return `# unknown provider: ${provider}`
  return config.resumeSubcommand
    ? `${config.command} ${config.resumeSubcommand} ${sessionId}`
    : `${config.command} ${config.resumeFlag} ${sessionId}`
}

/** Copy text; falls back to a hidden textarea where the clipboard API is refused. */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text)
  } catch {
    const ta = document.createElement('textarea')
    ta.value = text
    document.body.appendChild(ta)
    ta.select()
    document.execCommand('copy')
    document.body.removeChild(ta)
  }
}

/** Copy the chat's file path. The daemon resolves the live path or Claude's
 *  user-archive path on the host; failing that, the project path. */
export async function copyChatSessionPath(
  scope: ServerScope,
  session: ChatMenuRow,
  projectPath: string | undefined,
): Promise<void> {
  const projectForResolve = session.project || projectPath || ''
  try {
    const res = await daemonCliGet<{ path: string | null; project: string | null }>(scope,
      'chat/session-path',
      {
        provider: session.provider,
        session_id: session.sessionId,
        project_path: projectForResolve,
      },
    )
    const path = (res.path && res.path.trim()) || projectForResolve
    if (path) await copyText(path)
  } catch (err) {
    console.warn('[chat-history] session-path failed, copying project path:', err)
    if (projectForResolve) await copyText(projectForResolve)
  }
}
