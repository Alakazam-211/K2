// homes-sync-v1: a plain note at the top of the Home list, shown only when
// Home sync has a real problem (it stopped, this computer was removed, or
// changes are waiting), with one link to Settings → Home Sync. Nothing
// while sync is fine, working, off or not offered.

import React from 'react'
import { useHomesSyncStatus, type HomesSyncStatus } from '@/lib/homes-sync/runner'
import { PRODUCT_NAME } from '@/lib/brand'
import { useSettingsStore } from '@/stores/settings'

export interface HomesSyncNoteView {
  tone: 'warn' | 'quiet'
  text: string
  /** A second line with the reason, when the runner gave one. */
  detail: string | null
}

const plural = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`

/** What the note says for a status; null shows nothing. */
export function homesSyncNoteView(s: HomesSyncStatus): HomesSyncNoteView | null {
  if (s.phase === 'off' || s.phase === 'unsupported') return null
  if (s.phase === 'error') return { tone: 'warn', text: 'Home isn’t syncing.', detail: s.error?.trim() || null }
  if (s.phase === 'removed') {
    return { tone: 'warn', text: 'Home isn’t syncing: this computer was removed from Home sync.', detail: null }
  }
  if (s.phase === 'offline' && s.pending > 0) {
    return { tone: 'quiet', text: `${plural(s.pending, 'change', 'changes')} waiting to sync.`, detail: null }
  }
  if ((s.localOnly ?? 0) > 0) {
    return {
      tone: 'quiet',
      text: `${plural(s.localOnly, 'person or channel', 'people and channels')} not synced yet.`,
      detail: `Your home server needs ${PRODUCT_NAME} 0.46.13 or later.`,
    }
  }
  return null
}

export function HomesSyncNote(): React.JSX.Element | null {
  const status = useHomesSyncStatus()
  const view = homesSyncNoteView(status)
  if (!view) return null
  return (
    <div
      role="status"
      data-homes-sync-note={view.tone}
      className={`no-drag flex flex-shrink-0 items-start gap-2 py-1.5 pl-[14px] pr-2 type-hint ${
        view.tone === 'warn' ? 'text-[var(--color-status-warn-text)]' : 'text-[var(--color-text-secondary)]'
      }`}
    >
      <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
        {view.text}
        {view.detail && (
          <span className="block text-[var(--color-text-muted)]" data-homes-sync-note-detail="">
            {view.detail}
          </span>
        )}
      </span>
      <button
        type="button"
        data-homes-sync-note-open=""
        data-k2-focus=""
        className="no-drag flex h-6 flex-shrink-0 cursor-pointer items-center px-2 text-[var(--color-text-secondary)] hover:bg-[var(--color-row-hover)] hover:text-[var(--color-text-primary)] focus:outline-none [[data-style=glass]_&]:rounded-[var(--radius-pill)]"
        onClick={() => useSettingsStore.getState().openSettings('homes-sync')}
      >
        Open sync settings
      </button>
    </div>
  )
}
