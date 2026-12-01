// Scroll one container so an element inside it sits in the middle, moving
// nothing else. Element.scrollIntoView scrolls EVERY scrollable ancestor,
// `overflow: hidden` boxes and the page included, so a jump inside a list
// could drag the whole window shell up and leave a gap under it. Use this
// for in-list jumps instead.

/** Centre `el` in `container`'s visible part by writing `container.scrollTop`
 *  only. The browser clamps the value to the container's scroll range. */
export function scrollWithin(container: HTMLElement, el: Element): void {
  const er = el.getBoundingClientRect()
  const lr = container.getBoundingClientRect()
  // The scrollport starts under the container's top border.
  const top = lr.top + (container.clientTop || 0)
  container.scrollTop += er.top - top - (container.clientHeight - er.height) / 2
}
