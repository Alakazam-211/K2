import { useEffect } from 'react'

const FOCUSABLE = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

/**
 * Keyboard focus while a portalled sheet is open: it starts inside the sheet
 * (unless something in it already took it), Tab and Shift+Tab wrap around
 * inside it rather than walking out to the page behind the scrim, and on
 * close it goes back to whatever opened the sheet. `testId` names the sheet's
 * surface; its parent (the dialog frame, which also holds the ×) is the box.
 */
export function useSheetFocus(testId: string): void {
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const box = (): HTMLElement | null => document.querySelector<HTMLElement>(`[data-testid="${testId}"]`)?.parentElement ?? null
    const stops = (el: HTMLElement): HTMLElement[] => Array.from(el.querySelectorAll<HTMLElement>(FOCUSABLE)).filter((e) => !e.closest('[hidden], [inert]'))

    const start = box()
    if (start && !start.contains(document.activeElement)) stops(start)[0]?.focus({ preventScroll: true })

    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Tab') return
      const el = box()
      if (!el) return
      const list = stops(el)
      if (list.length === 0) return
      const first = list[0]
      const last = list[list.length - 1]
      const at = document.activeElement
      if (!el.contains(at)) {
        e.preventDefault()
        ;(e.shiftKey ? last : first).focus({ preventScroll: true })
      } else if (e.shiftKey && at === first) {
        e.preventDefault()
        last.focus({ preventScroll: true })
      } else if (!e.shiftKey && at === last) {
        e.preventDefault()
        first.focus({ preventScroll: true })
      }
    }
    document.addEventListener('keydown', onKey, true)
    return () => {
      document.removeEventListener('keydown', onKey, true)
      if (opener?.isConnected) opener.focus({ preventScroll: true })
    }
  }, [testId])
}
