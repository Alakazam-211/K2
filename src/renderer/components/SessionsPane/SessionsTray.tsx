// The Sessions tray: the phone's Sessions drawer as a drop from the header's
// Sessions button, 12px under it, right edges aligned. A shared float (the
// popover's live float tokens, Frost on Glass). A dialog holding a listbox:
// ↑/↓ and Enter pick, Esc or a press outside closes it, and focus goes back
// to the button.

import { useEffect, useRef } from 'react'
import { createPortal } from 'react-dom'
import { Maximize2Icon, PlusIcon } from 'lucide-react'
import { floatMaterial } from '@/components/ui/float-material'
import type { SessionItem, SessionsModel } from '@/lib/sessions-model'
import { SessionsTrayList } from './SessionsPane'
import { PANE_GAP } from '@/lib/sessions-dock-layout'

/** The tray's width (sessions-pane.css). */
export const TRAY_W = 240
import { useTip } from '@/lib/tip'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import './sessions-pane.css'

export function SessionsTrayView({
  model,
  shownAgent,
  workspaceName,
  anchor,
  onPick,
  onMenu,
  onNew,
  onClose,
  onRestorePane,
}: {
  model: SessionsModel
  shownAgent: string | null
  workspaceName: string
  /** The button's right and bottom edges (viewport px). */
  anchor: { right: number; bottom: number }
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
  onNew: () => void
  onClose: () => void
  /** Minimized with room for the pane: bring it back. */
  onRestorePane?: () => void
}): React.JSX.Element {
  const tip = useTip()
  const ref = useRef<HTMLDivElement>(null)
  // Over a split column's Browser page, the tray takes its box.
  useBrowserOverlay({ active: true, ref })
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>('[role="listbox"]')?.focus()
  }, [])
  useEffect(() => {
    const down = (e: MouseEvent): void => {
      const t = e.target as Element | null
      if (!t || ref.current?.contains(t)) return
      // The button toggles the tray itself; a menu opened from a row is the
      // tray's own.
      if (t.closest?.('[data-sessions-button], [data-k2-menu], [data-context-menu]')) return
      onClose()
    }
    document.addEventListener('mousedown', down, true)
    return () => document.removeEventListener('mousedown', down, true)
  }, [onClose])
  return createPortal(
    <div
      ref={ref}
      role="dialog"
      aria-label="Sessions"
      data-sessions-tray=""
      data-k2-chamfer="surface"
      {...floatMaterial('popover', 'frost')}
      style={{ top: `${Math.round(anchor.bottom + PANE_GAP)}px`, left: `${Math.round(anchor.right - TRAY_W)}px` }}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation()
          onClose()
        }
      }}
    >
      <div data-sessions-head="">
        <span data-sessions-title="">Sessions</span>
        <span data-sessions-spacer="" />
        {onRestorePane ? (
          <button
            type="button"
            data-sessions-icon-button=""
            data-k2-chamfer="chip"
            title={tip('Keep Sessions open beside the chat')}
            aria-label="Keep Sessions open"
            onClick={onRestorePane}
          >
            <Maximize2Icon size={15} aria-hidden="true" />
          </button>
        ) : null}
        <button type="button" data-sessions-icon-button="" data-k2-chamfer="chip" title={tip('New session')} aria-label="New session" onClick={onNew}>
          <PlusIcon size={15} aria-hidden="true" />
        </button>
      </div>
      <SessionsTrayList
        model={model}
        shownAgent={shownAgent}
        workspaceName={workspaceName}
        onPick={onPick}
        onMenu={onMenu}
        onEscape={onClose}
      />
    </div>,
    document.body,
  )
}
