// Where focus goes when the Thread's pop-up viewer closes (Esc, the ×, a
// press outside; Rosson 2026-12-01: "after closing the image modal, the
// Thread's message box isn't focused").
//
//   - The Thread's own message box (the compose box to the agent), with
//     its caret where it was: a textarea keeps its selection while it is
//     blurred, so focusing it puts the caret back (nothing is moved, and
//     nothing scrolls).
//   - No message box in that pane (a ticket, a read-only Thread): the card
//     or link that opened the viewer.
//   - Never when the person already put focus somewhere else to close it
//     (a field, another control): that stays.
//
// "That pane" is found by walking up from the opener: the nearest ancestor
// that holds a Thread message box, stopping at the Thread's own box (the
// desktop Thread pane, a Thread chat), so another pane's box is never
// taken.

import { isEffectivelyHidden } from '@/lib/workspace-switch-focus'

/** A Thread's message box: the desktop Thread's compose slot, or a Thread
 *  chat's composer (Zen, Home, project chat, tickets). */
const THREAD_COMPOSE = '[data-thread-compose-slot] textarea, [data-thread-chat-compose] textarea'

/** A Thread's own box: the walk stops after it. */
const THREAD_PANE = '[data-testid="agent-session-thread"], [data-thread-chat]'

function usable(t: Element): t is HTMLTextAreaElement {
  return t instanceof HTMLTextAreaElement && t.isConnected && !t.disabled && !t.readOnly && !isEffectivelyHidden(t)
}

/** The message box of the Thread `from` sits in, or null. */
export function threadComposeFor(from: Element | null): HTMLTextAreaElement | null {
  let node: Element | null = from?.parentElement ?? null
  while (node && node !== document.body && node !== document.documentElement) {
    for (const t of node.querySelectorAll(THREAD_COMPOSE)) if (usable(t)) return t
    if (node.matches(THREAD_PANE)) return null
    node = node.parentElement
  }
  return null
}

/** Has the person put focus somewhere of their own? (The viewer itself is
 *  gone by now; a focus left on the page body is nobody's.) */
function focusTaken(): boolean {
  const active = document.activeElement
  return !!active && active !== document.body && active !== document.documentElement && active.isConnected
}

/** After the viewer closed: focus the Thread's message box (caret kept),
 *  else the opener; never over a focus the person chose. Returns where it
 *  went. */
export function focusAfterThreadViewer(from: HTMLElement | null): 'compose' | 'opener' | 'kept' | 'none' {
  if (typeof document === 'undefined') return 'none'
  if (focusTaken()) return 'kept'
  const box = threadComposeFor(from)
  if (box) {
    box.focus({ preventScroll: true })
    return 'compose'
  }
  if (from?.isConnected) {
    from.focus({ preventScroll: true })
    return 'opener'
  }
  return 'none'
}
