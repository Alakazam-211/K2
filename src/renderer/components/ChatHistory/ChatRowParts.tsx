// The Chats drawer's rows: their type (the Files drawer's 13px names, an
// 11px second line), the date buckets, and the date at a row's end.

import { IconAutonomous } from '@/components/icons/IconAutonomous'
import { useTip } from '@/lib/tip'
import { DRAWER_SECTION_HOVER } from '@/components/WorkspacePanel/drawer-section'

/** A row's box: the Files rows' padding, one or two lines tall. */
export const CHAT_ROW =
  'no-drag w-full flex items-center gap-2 px-3 py-[3px] min-h-[22px] text-left transition-colors group'
/** A row's hover and press fills: the drawers' wash tokens, so they show on
 *  light palettes too (a dark wash there, a white one on dark). */
export const CHAT_ROW_HOVER = `${DRAWER_SECTION_HOVER} active:bg-[var(--color-wash-2)]`
/** The keyboard's current row while searching (↑ / ↓ in the search field). */
export const CHAT_ROW_SELECTED = 'bg-[var(--color-wash-2)] text-[var(--color-text-primary)]'
/** A row's name: the Files rows' 13px. */
export const CHAT_ROW_NAME = 'text-[13px] leading-tight text-[var(--color-text-secondary)] truncate'
/** A row's second line. */
export const CHAT_ROW_META = 'text-[11px] leading-tight text-[var(--color-text-muted)] truncate'
/** A section's note when it has no rows ("No pinned chats"). */
export const CHAT_SECTION_NOTE = 'px-3 py-1 text-[11px] text-[var(--color-text-muted)]'

/** Up / Down (Home / End) move focus through the list's rows and section
 *  headers, always, not only while searching. On the list's scroller. */
export function moveRowFocus(e: React.KeyboardEvent<HTMLElement>): void {
  if (e.altKey || e.metaKey || e.ctrlKey || e.shiftKey) return
  const target = e.target as HTMLElement
  const STOPS = '[data-chat-row]:not(:disabled), [data-chat-section-header]'
  if (!target.matches(STOPS)) return
  // In page order (some DOM engines list a selector group one selector at a time).
  const stops = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(STOPS)).sort((a, b) =>
    a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1,
  )
  const at = stops.indexOf(target)
  const last = stops.length - 1
  const to =
    e.key === 'ArrowDown' ? Math.min(at + 1, last)
      : e.key === 'ArrowUp' ? Math.max(at - 1, 0)
        : e.key === 'Home' ? 0
          : e.key === 'End' ? last
            : -1
  if (to < 0 || at < 0) return
  e.preventDefault()
  stops[to].focus()
  stops[to].scrollIntoView?.({ block: 'nearest' })
}

/** Date buckets inside the General section. */
export type DateGroup = 'Today' | 'Yesterday' | 'This Week' | 'This Month' | 'Older'

export const DATE_GROUP_ORDER: DateGroup[] = ['Today', 'Yesterday', 'This Week', 'This Month', 'Older']

export function classifyDate(timestamp: number): DateGroup {
  const now = new Date()
  const date = new Date(timestamp)

  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate())
  const startOfYesterday = new Date(startOfToday.getTime() - 86400000)
  const startOfWeek = new Date(startOfToday)
  startOfWeek.setDate(startOfToday.getDate() - startOfToday.getDay())
  const startOfMonth = new Date(now.getFullYear(), now.getMonth(), 1)

  if (date >= startOfToday) return 'Today'
  if (date >= startOfYesterday) return 'Yesterday'
  if (date >= startOfWeek) return 'This Week'
  if (date >= startOfMonth) return 'This Month'
  return 'Older'
}

function formatTime(timestamp: number): string {
  const date = new Date(timestamp)
  const group = classifyDate(timestamp)

  if (group === 'Today' || group === 'Yesterday') {
    return date.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  }

  return date.toLocaleDateString([], { month: 'short', day: 'numeric' })
}

const AGE_ORANGE_MS = 20 * 86400000

export function DateWithHeartbeat({
  timestamp,
  heartbeat,
}: {
  timestamp: number
  heartbeat: boolean
}): React.JSX.Element {
  const tip = useTip()
  const old = Date.now() - timestamp >= AGE_ORANGE_MS
  return (
    <span className="flex items-center gap-1 flex-shrink-0">
      {heartbeat && (
        <span
          className="flex-shrink-0 text-[var(--color-text-muted)] opacity-80"
          title={tip('A heartbeat delivers into this chat')}
        >
          <IconAutonomous className="w-3.5 h-3.5" />
        </span>
      )}
      <span
        className="text-[11px] tabular-nums"
        style={{
          // A 20+ day old chat asks you to tidy it: needs-you orange.
          color: old ? 'var(--color-status-warn-text)' : 'var(--color-text-muted)',
        }}
        title={tip(old ? 'Session is 20+ days old' : undefined)}
      >
        {formatTime(timestamp)}
      </span>
    </span>
  )
}
