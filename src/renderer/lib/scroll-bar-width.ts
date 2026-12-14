// How much room a scroll bar takes: 0 where the system hides its bars, about
// 15px where it always shows them (a Mac with a mouse, Windows). The system can
// change it while the app runs, so it is read again when the window comes back.

/** The system's own bar, whatever the app's styles say about bars. */
export function scrollBarWidth(): number {
  const box = document.createElement('div')
  box.style.cssText = 'position:absolute;visibility:hidden;width:60px;height:60px;overflow:scroll;scrollbar-color:auto'
  document.body.append(box)
  const width = box.offsetWidth - box.clientWidth
  box.remove()
  return width
}

/** `<html data-bars-take-room>` while bars take room: globals.css colours them
 *  only then, and leaves one that hides to the system. Set before the first
 *  paint, and kept in step. */
export function stampScrollBars(): () => void {
  const stamp = (): void => {
    const root = document.documentElement, on = scrollBarWidth() > 0
    if (root.hasAttribute('data-bars-take-room') !== on) root.toggleAttribute('data-bars-take-room', on)
  }
  stamp()
  window.addEventListener('focus', stamp)
  return () => window.removeEventListener('focus', stamp)
}
