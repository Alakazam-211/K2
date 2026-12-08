// FileViewerPane's types, its selection helper and its editor error boundary (moved out of
// FileViewerPane.tsx, which imports them back and re-exports the names other files use).

import React from 'react'

// ── Types ────────────────────────────────────────────────────────────────

/**
 * Imperative handle exposed by FileViewerPane via the optional
 * `commandRef` prop. Lets a parent (e.g. AIFileEditor) wire its own
 * Save/Discard buttons to the editor's dirty buffer without having to
 * mirror all of the pane's internal state.
 */
export interface FileViewerHandle {
  save: () => Promise<void>
  discard: () => void
}

export interface FileViewerPaneProps {
  filePath: string
  mode?: 'edit' | 'diff'
  paneId: string
  paneGroupId?: string
  tabId: string
  initialScrollTop?: number
  initialCursorPos?: number
  onClose?: () => void
  /** Imperative handle for parent-controlled Save/Discard. The
   *  FileViewerPane writes into this ref on mount; parents can call
   *  `commandRef.current?.save()` / `.discard()` from their own UI. */
  commandRef?: React.RefObject<FileViewerHandle | null>
  /** Notifies the parent on every dirty-state transition. Lets the
   *  parent enable/disable a Save button or show an unsaved-changes
   *  indicator without coupling to the internal state. */
  onDirtyChange?: (isDirty: boolean) => void
}

/** True if the current document selection overlaps `container` and
 *  has non-empty text. Used to suppress the markdown-preview
 *  auto-refresh while the user is dragging or copying — ReactMarkdown
 *  re-renders rebuild the DOM and the selection collapses, which
 *  silently breaks Cmd+C from the preview. Exported for the Projects
 *  dashboard's htmlDoc panes (P5), which reuse the same poll-with-
 *  selection-guard machinery. */
export function hasSelectionWithin(container: HTMLElement | null): boolean {
  if (!container) return false
  const sel = window.getSelection()
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return false
  if (sel.toString().length === 0) return false
  for (let i = 0; i < sel.rangeCount; i++) {
    const range = sel.getRangeAt(i)
    if (
      container.contains(range.startContainer) ||
      container.contains(range.endContainer)
    ) {
      return true
    }
  }
  return false
}

export function getFileName(filePath: string): string {
  return filePath.split('/').pop() || filePath
}

// ── Error Boundary ───────────────────────────────────────────────────────

export class EditorErrorBoundary extends React.Component<
  { filePath: string; children: React.ReactNode },
  { hasError: boolean; error: string | null }
> {
  constructor(props: { filePath: string; children: React.ReactNode }) {
    super(props)
    this.state = { hasError: false, error: null }
  }
  static getDerivedStateFromError(error: Error) {
    return { hasError: true, error: error.message }
  }
  render() {
    if (this.state.hasError) {
      return (
        <div className="h-full flex items-center justify-center text-[var(--color-text-muted)]">
          <div className="text-center space-y-2">
            <p className="text-sm">Failed to load editor</p>
            <p className="text-xs font-mono opacity-60">{this.state.error}</p>
            <p className="text-xs opacity-40">{this.props.filePath}</p>
          </div>
        </div>
      )
    }
    return this.props.children
  }
}
