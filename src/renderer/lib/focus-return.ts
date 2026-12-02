// Put focus back where the person was when an overlay opened (the profile
// panel), with the caret and selection as they were: usually the Thread or
// chat message box they were typing in.
//
// The same rule as the Thread's pop-up viewer (thread-viewer-focus.ts): a
// focusable that is still there and not hidden gets focus back without
// scrolling; otherwise the caller falls back (the avatar). That helper looks
// for the Thread's box beside the viewer's opener; here the opener is the
// avatar, far from any Thread, so the element itself is remembered.
//
//   - A text field (textarea, text input): its selection is recorded and put
//     back, clamped to its text, in case something moved it meanwhile.
//   - Anything contenteditable (an editor): the selection's Range, while it
//     is still in the page.

import { isEffectivelyHidden } from '@/lib/workspace-switch-focus'

export interface FocusReturn {
  /** The element that had focus. */
  readonly element: HTMLElement
  /** Focus it again, selection and all. False: it's gone, hidden or
   *  disabled (the caller falls back). */
  restore(): boolean
}

type TextField = HTMLInputElement | HTMLTextAreaElement

function textField(el: Element): TextField | null {
  if (el instanceof HTMLTextAreaElement) return el
  if (!(el instanceof HTMLInputElement)) return null
  try {
    // Inputs without a caret (checkbox, number…) have no selection.
    return el.selectionStart === null ? null : el
  } catch {
    return null
  }
}

function usable(el: HTMLElement): boolean {
  if (!el.isConnected || isEffectivelyHidden(el)) return false
  return !(el as HTMLElement & { disabled?: boolean }).disabled
}

/** What has focus now (null: nothing, or the page itself). */
export function rememberFocus(): FocusReturn | null {
  if (typeof document === 'undefined') return null
  const el = document.activeElement
  if (!(el instanceof HTMLElement) || el === document.body || el === document.documentElement) return null
  const field = textField(el)
  const start = field?.selectionStart ?? null
  const end = field?.selectionEnd ?? null
  const direction = field?.selectionDirection ?? undefined
  let range: Range | null = null
  if (!field && el.isContentEditable) {
    const sel = window.getSelection()
    if (sel && sel.rangeCount > 0 && el.contains(sel.anchorNode)) range = sel.getRangeAt(0).cloneRange()
  }
  return {
    element: el,
    restore: () => {
      if (!usable(el)) return false
      el.focus({ preventScroll: true })
      if (document.activeElement !== el) return false
      if (field && start !== null) {
        const len = field.value.length
        try {
          field.setSelectionRange(Math.min(start, len), Math.min(end ?? start, len), direction)
        } catch {
          /* a field type without a selection now */
        }
      } else if (range && range.startContainer.isConnected) {
        const sel = window.getSelection()
        sel?.removeAllRanges()
        sel?.addRange(range)
      }
      return true
    },
  }
}
