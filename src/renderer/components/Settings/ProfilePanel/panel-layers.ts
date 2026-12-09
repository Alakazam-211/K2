// The profile panel and the app's other dialogs.
//
// - The panel sits one step under the app's dialog layer (DialogScrim
//   99998, DialogFrame 99999), so the app's confirm, the vault's dialogs and
//   every other DialogFrame open over it, wherever in the page they render.
// - A dialog drawn lower than that (one with its own z-index) steps the
//   panel down under it while it is open, so no confirm is ever hidden
//   behind the panel. ("Confirm it's you" sits above the whole dialog
//   layer since 0.47.3: PRESENCE_CONFIRM_Z in lib/overlay-layers.)
// - While a dialog is over it, the panel stands back: it doesn't answer Esc
//   or a press outside, and Tab moves through that dialog. When the dialog
//   goes, focus comes back to where it was in the panel.
// - Opening the server's Settings (the cog) from anywhere closes the panel,
//   so the cog is what shows.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useSettingsStore } from '@/stores/settings'

/** The panel's own z-index: under DialogFrame (99999) and DialogScrim (99998). */
export const PANEL_Z = 99997
/** Marks the panel's own scrim and box, so they aren't counted as dialogs over it. */
const PANEL_LAYER_ATTR = 'data-profile-panel-layer'

/** What counts as a dialog: DialogScrim, DialogFrame, a modal dialog. */
const DIALOG_LAYER = '[data-scrim], [data-dialog-placement], [role="dialog"][aria-modal="true"], [role="alertdialog"]'
const OWN = `[${PANEL_LAYER_ATTR}]`

export const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

/** The keyboard stops inside `box`, in order. */
export function focusablesIn(box: HTMLElement): HTMLElement[] {
  return Array.from(box.querySelectorAll<HTMLElement>(FOCUSABLE)).filter((el) => !el.closest('[inert]'))
}

/** The nearest numeric z-index at or above `el` (null: none). */
function zOf(el: Element): number | null {
  for (let at: Element | null = el; at && at !== document.body; at = at.parentElement) {
    const raw = getComputedStyle(at).zIndex.trim()
    if (/^-?\d+$/.test(raw)) return Number(raw)
  }
  return null
}

const NONE: ReadonlySet<Element> = new Set()

function isOwn(el: Element): boolean {
  return el.matches(OWN)
}

/** Every dialog open over the panel (outermost only), wherever it renders:
 *  the app root, <body>, or inside the panel itself. `under`: dialogs that
 *  were already open when the panel opened (they stay under it). */
export function dialogsOver(panel: HTMLElement, under: ReadonlySet<Element> = NONE): HTMLElement[] {
  const out: HTMLElement[] = []
  for (const el of Array.from(document.querySelectorAll<HTMLElement>(DIALOG_LAYER))) {
    if (isOwn(el) || under.has(el) || el.closest('[hidden], [inert]')) continue
    // Inside another dialog we already count (a sheet's own dialog box).
    const outer = el.parentElement?.closest(DIALOG_LAYER)
    if (outer && !isOwn(outer)) continue
    // The panel's own box is a modal dialog; only what is inside it counts.
    if (!panel.contains(el) && el.contains(panel)) continue
    out.push(el)
  }
  return out
}

/** The dialog Tab and focus belong to while dialogs are over the panel:
 *  one outside the panel beats one inside it; then the highest z-index,
 *  then the last in the page. Only one with something to focus. */
export function topDialog(panel: HTMLElement, under: ReadonlySet<Element> = NONE): HTMLElement | null {
  let best: { el: HTMLElement; rank: number } | null = null
  for (const el of dialogsOver(panel, under)) {
    if (focusablesIn(el).length === 0) continue
    const rank = panel.contains(el) ? -Infinity : (zOf(el) ?? 0)
    if (!best || rank >= best.rank) best = { el, rank }
  }
  return best?.el ?? null
}

/** The panel's z-index with `layers` open: PANEL_Z, or one under the lowest
 *  dialog outside the panel that is drawn at or under it. */
export function panelZ(panel: HTMLElement, layers: HTMLElement[]): number {
  let z = PANEL_Z
  for (const el of layers) {
    if (panel.contains(el)) continue
    const at = zOf(el)
    if (at !== null && at <= z) z = at - 1
  }
  // Its scrim goes one under it; both stay above the page.
  return Math.max(2, z)
}

function touchesDialog(nodes: NodeList): boolean {
  for (const n of Array.from(nodes)) {
    if (!(n instanceof Element)) continue
    if (n.matches(DIALOG_LAYER) || n.querySelector(DIALOG_LAYER)) return true
  }
  return false
}

/** Attributes that show or hide a dialog kept in the page. */
const SHOWN_ATTRS = ['hidden', 'inert']

/** A change that may open or close a dialog over the panel: one added or
 *  removed, or one (or what holds it) shown or hidden by an attribute. */
function changesDialogs(r: MutationRecord): boolean {
  if (r.type === 'attributes') {
    const el = r.target
    return el instanceof Element && (el.matches(DIALOG_LAYER) || el.querySelector(DIALOG_LAYER) !== null)
  }
  return touchesDialog(r.addedNodes) || touchesDialog(r.removedNodes)
}

export interface DialogsOver {
  /** A dialog is open over the panel. */
  over: boolean
  /** The panel's z-index now (its scrim is one under). */
  z: number
  /** The dialog Tab moves through now, or null (the panel's own trap). */
  top(): HTMLElement | null
}

/** Watches for dialogs opening over the panel (`panelRef`). When one opens,
 *  focus moves into it (unless it already took it); when the last one goes
 *  and focus was left outside the panel, it comes back to where it was. */
export function useDialogsOver(panelRef: React.RefObject<HTMLElement | null>, home: () => HTMLElement | null): DialogsOver {
  const [state, setState] = useState({ over: false, z: PANEL_Z })
  const homeRef = useRef(home)
  homeRef.current = home
  const returnTo = useRef<HTMLElement | null>(null)
  const under = useRef<ReadonlySet<Element>>(NONE)

  useLayoutEffect(() => {
    let wasOver = false
    const panel0 = panelRef.current
    under.current = panel0 ? new Set(dialogsOver(panel0)) : NONE
    const read = (): void => {
      const panel = panelRef.current
      if (!panel) return
      const layers = dialogsOver(panel, under.current)
      const over = layers.length > 0
      const z = panelZ(panel, layers)
      const active = document.activeElement instanceof HTMLElement ? document.activeElement : null
      if (over && !wasOver) {
        returnTo.current = active && panel.contains(active) ? active : null
        const top = topDialog(panel, under.current)
        if (top && !(active && top.contains(active))) focusablesIn(top)[0]?.focus()
      } else if (!over && wasOver) {
        const back = returnTo.current
        returnTo.current = null
        if (!(active && panel.contains(active))) {
          ;(back && back.isConnected && panel.contains(back) ? back : homeRef.current())?.focus()
        }
      }
      wasOver = over
      setState((prev) => (prev.over === over && prev.z === z ? prev : { over, z }))
    }
    const watch = new MutationObserver((records) => {
      if (records.some(changesDialogs)) read()
    })
    watch.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: SHOWN_ATTRS })
    return () => watch.disconnect()
  }, [panelRef])

  const top = useCallback(() => (panelRef.current ? topDialog(panelRef.current, under.current) : null), [panelRef])
  return { ...state, top }
}

/** Calls `close` when the server's Settings (the cog) opens while the panel
 *  is open: a page's own link to it ("Sign in…", "Open Workspaces /
 *  Agents"), or the panel's foot. */
export function useCloseWhenSettingsOpens(close: () => void): void {
  const latest = useRef(close)
  latest.current = close
  useEffect(
    () =>
      useSettingsStore.subscribe((s, prev) => {
        if (s.settingsOpen && !prev.settingsOpen) latest.current()
      }),
    [],
  )
}
