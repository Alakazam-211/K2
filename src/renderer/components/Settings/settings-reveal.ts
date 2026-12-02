import { useSettingsStore } from '@/stores/settings'

/** The content pane's attribute naming the section it shows. The nav moves
 *  at once and the content follows in a transition, so for a moment the two
 *  can differ. */
export const SHOWN_SECTION_ATTR = 'data-settings-shown'

/** Has the content pane caught up with the picked section? With no pane on
 *  the page (a test, a window without Settings) there is nothing to wait for. */
export function contentCaughtUp(): boolean {
  const pane = document.querySelector(`[${SHOWN_SECTION_ATTR}]`)
  if (!pane) return true
  return pane.getAttribute(SHOWN_SECTION_ATTR) === useSettingsStore.getState().activeSection
}

/** Bring a search result's `data-settings-id` row into view and pulse it.
 *  Waits for the new section to replace the old one first (the swap runs in
 *  a transition), then keeps looking for a moment: opening a workspace tab
 *  takes a render or two. */
export function revealSetting(id: string, maxFrames = 30): void {
  let tries = 0
  const reveal = (): void => {
    const el = contentCaughtUp()
      ? document.querySelector<HTMLElement>(`[data-settings-id="${cssEscape(id)}"]`)
      : null
    if (!el) {
      if (++tries < maxFrames) requestAnimationFrame(reveal)
      return
    }
    el.scrollIntoView({ behavior: 'smooth', block: 'center' })
    el.classList.add('settings-search-pulse')
    window.setTimeout(() => {
      el.classList.remove('settings-search-pulse')
    }, 1500)
  }
  // Two frames so the section mounts and lays out before the first look.
  requestAnimationFrame(() => requestAnimationFrame(reveal))
}

/** Minimal CSS.escape shim so attribute selectors work even on IDs with dots. */
function cssEscape(s: string): string {
  if (typeof CSS !== 'undefined' && typeof CSS.escape === 'function') return CSS.escape(s)
  return s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`)
}
