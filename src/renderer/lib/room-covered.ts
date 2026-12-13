// Is the window's room covered by a chat in the main area?
//
// AgentsShell shows a Grok Bot chat, else a Home chat (a person or a
// channel), over the room on either room page; the room stays mounted and
// the window's active workspace stays selected behind it. A nav row that
// paints "selected" from the active workspace alone then lit beside the
// chat's own row: two rows selected at once (0.47.5). The Agents nav reads
// this; Home's rows read the same order in `homeRowOnScreen`.

import { useGrokBotsStore } from '@/stores/grokbots'
import { useHomeChatStore } from '@/stores/home-chat'

/** True while a Grok Bot chat or a Home chat takes the main area. */
export function useRoomCovered(): boolean {
  const grok = useGrokBotsStore((s) => s.open !== null)
  const chat = useHomeChatStore((s) => s.open !== null)
  return grok || chat
}
