// Hover tips go through here: `<button title={tip('Open')}>`. With
// "Show hover tips" on (the default) `tip` gives the text back unchanged;
// off, it gives undefined, so React leaves the `title` attribute out and no
// hover tip appears. Flipping the setting re-renders every component that
// called useTip(), so no reload is needed.
//
// Use it only for `title` on a host element (a lowercase tag). A `title`
// prop on a component is often a heading: the component wraps its own host
// element's title instead. A title can be an element's only name: give
// that element an aria-label too, so a screen reader keeps it when tips
// are off. The guard test (tip-guard.test.ts) checks every host `title=`.

import { useHoverTipsStore } from '@/stores/hover-tips'

export type Tip = <T>(text: T) => NonNullable<T> | undefined

const showTip: Tip = (text) => text ?? undefined
const hideTip: Tip = () => undefined

/** A component's tip function. Subscribes the component to the setting. */
export function useTip(): Tip {
  return useHoverTipsStore((s) => s.shown) ? showTip : hideTip
}

/** Whether tips show, for a tip that isn't a `title` attribute (an SVG
 *  `<title>` in markup, a markdown link title). Subscribes like useTip. */
export function useTipsShown(): boolean {
  return useHoverTipsStore((s) => s.shown)
}

/** Set an element's hover tip by hand: the title when tips are on, none
 *  when they are off. */
export function setTitleTip(el: HTMLElement, text: string): void {
  const tip = tipNow(text)
  if (tip === undefined) el.removeAttribute('title')
  else el.title = tip
}

/** For code outside React (DOM built by hand, editor widgets): the setting
 *  right now. A change applies the next time the title is set. */
export function tipNow<T>(text: T): NonNullable<T> | undefined {
  return useHoverTipsStore.getState().shown ? (text ?? undefined) : undefined
}
