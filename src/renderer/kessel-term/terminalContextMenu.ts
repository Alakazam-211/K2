// The terminal's own right-click menu (Copy / Paste / Select All /
// Clear).
//
// Without it a right-click (or ⌃-click on macOS) inside a terminal pane
// fell through to the webview's page menu, which can neither copy the
// terminal's selection nor paste into the PTY. TerminalPane opens this
// menu instead and runs each row through the pane's existing paths: Copy
// writes the same text the keyboard copy builds (selectionCopyText), and
// Paste is the same clipboard-read → pasteText → sendInput path as
// Windows' Ctrl+Shift+V. Clear sends Ctrl+L to the program.
//
// Mouse reporting: a right-click (and macOS ⌃-click) is never forwarded
// to a mouse-reporting app (tmux, vim with mouse=a): it always opens this
// menu, as iTerm and Terminal do by default. Left-button gestures keep
// the sgrMouse.ts routing unchanged.

import type { ContextMenuItemDef } from '@/stores/context-menu'

export const TERMINAL_MENU_COPY = 'terminal-copy'
export const TERMINAL_MENU_PASTE = 'terminal-paste'
export const TERMINAL_MENU_SELECT_ALL = 'terminal-select-all'
export const TERMINAL_MENU_CLEAR = 'terminal-clear'

export function terminalMenuItems(opts: {
  /** The pane has a selection to copy. */
  canCopy: boolean
  /** The pane may type (not a view-only room, not the window's eye mode,
   *  not a connection the daemon reported read-only). */
  canPaste: boolean
}): ContextMenuItemDef[] {
  return [
    { id: TERMINAL_MENU_COPY, label: 'Copy', enabled: opts.canCopy },
    { id: TERMINAL_MENU_PASTE, label: 'Paste', enabled: opts.canPaste },
    { id: 'terminal-sep', label: '', type: 'separator' },
    { id: TERMINAL_MENU_SELECT_ALL, label: 'Select All' },
    { id: TERMINAL_MENU_CLEAR, label: 'Clear', enabled: opts.canPaste },
  ]
}

/** A mouse press that opens the context menu rather than acting on the
 *  terminal: the right button, or on macOS a ⌃-click of the main button
 *  (the webview fires `contextmenu` for both). Such a press is never
 *  forwarded to a mouse-reporting app and never starts a selection. */
export function isTerminalMenuGesture(
  ev: { button: number; ctrlKey: boolean },
  mac: boolean,
): boolean {
  if (ev.button === 2) return true
  return mac && ev.button === 0 && ev.ctrlKey
}

/** Whether a right-click on `target` gets the terminal menu. A text field
 *  inside the pane other than the pane's own hidden input keeps the
 *  webview's text menu. */
export function isTerminalMenuTarget(
  target: EventTarget | null,
  shadowInput: Element | null,
): boolean {
  const el = target instanceof Element ? target : null
  if (!el) return true
  const field = el.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"]')
  return field === null || field === shadowInput
}
