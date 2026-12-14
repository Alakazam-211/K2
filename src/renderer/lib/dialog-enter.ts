// Whose Enter is it in a dialog? A dialog that runs its primary answer on
// Enter may do so only when focus is on that answer's button, in a
// single-line field (where Enter means submit), or on nothing in the dialog
// (the body or the frame). With focus in anything outside the dialog, Enter is
// that thing's: it never answers the dialog. Enter on any other
// button, link or control in the dialog is that control's own job: the
// browser presses the focused button, so a focused Cancel cancels and never
// also confirms.

/** An Enter that can answer: not the one that ends a composition (Chinese,
 *  Japanese, an accent), nor the one still held down from opening the dialog. */
export const answerKey = (e: KeyboardEvent): boolean => e.key === 'Enter' && !e.isComposing && e.keyCode !== 229 && !e.repeat

/** Fields where Enter means "submit". */
const SINGLE_LINE = new Set(['', 'text', 'search', 'email', 'url', 'tel', 'password', 'number'])

/** Controls that do their own thing on Enter. */
const OWN_ENTER =
  'button, a[href], select, textarea, input, summary, [contenteditable=""], [contenteditable="true"], [role="button"], [role="link"], [role="menuitem"], [role="menuitemradio"], [role="menuitemcheckbox"], [role="option"], [role="tab"], [role="checkbox"], [role="radio"], [role="switch"], [role="combobox"]'

/**
 * True when Enter (this keydown's target) may run the dialog's primary
 * answer. `dialog`: the dialog's own element (focus outside it, on anything
 * but the page itself, keeps its Enter); include its × in it. `primary`: the primary
 * answer's button, when the dialog has one on screen.
 */
export function enterRunsPrimary(target: EventTarget | null, dialog: Element | null, primary?: Element | null): boolean {
  if (!(target instanceof Element)) return true
  if (dialog && !dialog.contains(target)) return target === document.body || target === document.documentElement
  if (primary && primary.contains(target)) return true
  if (target instanceof HTMLInputElement) return SINGLE_LINE.has(target.type.toLowerCase())
  const own = target.closest(OWN_ENTER)
  return own === null || (dialog !== null && !dialog.contains(own))
}
