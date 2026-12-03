// The Chats drawer's search row, where the Files drawer keeps its filter:
// the search field (a magnifier in front, × to clear) and Refresh beside it.
// While there is text, a second row hands the search to an agent (⌘↵).

import type { Ref } from 'react'
import { KeyCombo } from '@/components/KeySymbol'
import { useTip } from '@/lib/tip'

export function ChatFilterBar({
  query,
  onQueryChange,
  onKeyDown,
  inputRef,
  onRefresh,
  onAgentSearch,
}: {
  query: string
  onQueryChange: (q: string) => void
  onKeyDown: (e: React.KeyboardEvent<HTMLInputElement>) => void
  inputRef: Ref<HTMLInputElement>
  onRefresh: () => void
  onAgentSearch: () => void
}): React.JSX.Element {
  const tip = useTip()
  return (
    <div className="px-3 pt-2 pb-2 flex flex-col gap-1.5 flex-shrink-0" data-chat-filter-bar="">
      <div className="flex items-center gap-1.5">
        <div className="relative flex-1 min-w-0">
          <svg
            aria-hidden="true"
            className="absolute left-2 top-1/2 -translate-y-1/2 w-3 h-3 text-[var(--color-text-muted)] pointer-events-none"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth={2}
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <circle cx="11" cy="11" r="8" />
            <line x1="21" y1="21" x2="16.65" y2="16.65" />
          </svg>
          <input
            ref={inputRef}
            type="text"
            aria-label="Search chats"
            data-k2-chamfer="control"
            className="k2-focus no-drag w-full pl-7 pr-7 py-1.5 text-xs bg-[var(--color-wash-1)] border border-[var(--color-border)] rounded-[var(--radius-field)] text-[var(--color-text-primary)] placeholder:text-[var(--color-text-muted)] outline-none focus:border-[var(--color-accent)] transition-colors"
            placeholder="Search chats..."
            value={query}
            onChange={(e) => onQueryChange(e.target.value)}
            onKeyDown={onKeyDown}
          />
          {query && (
            <button
              type="button"
              aria-label="Clear search"
              title={tip('Clear search')}
              data-k2-focus=""
              className="no-drag absolute right-1.5 top-1/2 -translate-y-1/2 w-4 h-4 flex items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)]"
              onClick={() => onQueryChange('')}
            >
              <svg aria-hidden="true" className="w-3 h-3" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2}>
                <line x1="18" y1="6" x2="6" y2="18" />
                <line x1="6" y1="6" x2="18" y2="18" />
              </svg>
            </button>
          )}
        </div>
        <button
          type="button"
          aria-label="Refresh chats"
          title={tip('Refresh')}
          data-k2-focus=""
          className="no-drag flex items-center justify-center w-7 h-7 flex-shrink-0 border border-[var(--color-border)] rounded-[var(--radius-field)] bg-[var(--color-wash-1)] text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-wash-2)] transition-colors"
          onClick={onRefresh}
        >
          <svg
            aria-hidden="true"
            className="w-3.5 h-3.5"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth={2}
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M21 2v6h-6" />
            <path d="M3 12a9 9 0 0 1 15-6.7L21 8" />
            <path d="M3 22v-6h6" />
            <path d="M21 12a9 9 0 0 1-15 6.7L3 16" />
          </svg>
        </button>
      </div>
      {query.trim() && (
        <button
          type="button"
          className="no-drag flex items-center justify-between w-full px-2 py-1 rounded-[var(--radius-field)] text-xs text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)] hover:bg-[var(--color-wash-1)] transition-colors"
          onClick={onAgentSearch}
          data-k2-focus=""
          title={tip('Opens your default agent in a new tab to search your chat files (⌘↵)')}
        >
          <span>Search with an agent</span>
          <KeyCombo combo="⌘↵" className="text-[10px] opacity-60" />
        </button>
      )}
    </div>
  )
}
