// How many anchored menus (useAnchoredMenu) are open right now.
//
// An anchored menu closes on Esc from a document listener, in the bubble
// phase. A page, panel or drawer that closes on Esc from a capture-phase
// listener runs before it, so it asks here first and leaves that Esc to the
// open menu: one Esc closes only the top-most thing.

let openCount = 0

/** Counts a menu as open; call the returned function when it closes. */
export function noteAnchoredMenuOpen(): () => void {
  openCount += 1
  let done = false
  return () => {
    if (done) return
    done = true
    openCount -= 1
  }
}

/** True while any anchored menu is open. */
export function anchoredMenuOpen(): boolean {
  return openCount > 0
}
