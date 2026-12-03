// A Chats drawer section header (Pinned, General, Archived, Imported
// Threads, ...): the Files drawer's header (35px, small caps, the shared
// hover) with its chevron, which turns to point down while the section is
// open, and the section's count at the end. Screen readers hear whether
// it is open (aria-expanded).

import { FILES_SECTION_HEADER } from '@/components/WorkspacePanel/drawer-section'

export function ChatSectionHeader({
  label,
  open,
  onToggle,
  count,
  labelClassName,
}: {
  label: string
  open: boolean
  onToggle: () => void
  count: number
  /** The label's own colour, where a section has one. */
  labelClassName?: string
}): React.JSX.Element {
  return (
    <button
      type="button"
      aria-expanded={open}
      data-chat-section-header=""
      data-k2-focus=""
      className={`no-drag ${FILES_SECTION_HEADER}`}
      onClick={onToggle}
    >
      <svg
        aria-hidden="true"
        className={`w-2.5 h-2.5 flex-shrink-0 transition-transform motion-reduce:transition-none ${open ? 'rotate-90' : ''}`}
        fill="none"
        viewBox="0 0 24 24"
        stroke="currentColor"
        strokeWidth={2.5}
      >
        <path strokeLinecap="round" strokeLinejoin="round" d="M9 5l7 7-7 7" />
      </svg>
      <span className={`flex-1 min-w-0 truncate ${labelClassName ?? ''}`}>{label}</span>
      <span className="text-[10px] font-mono tabular-nums normal-case tracking-normal">{count}</span>
    </button>
  )
}
