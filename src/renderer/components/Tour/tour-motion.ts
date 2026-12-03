// The tour's motion (K2 Design's look spec, guided-tours-look):
//  - the dim fades in once over the Style's medium motion, and out on Stop
//    or Done; between steps only the hole moves;
//  - the ring pulses once on arrival (opacity .4 → 1, scale 1.04 → 1, about
//    600 ms), glides between targets on screen together, and comes up in
//    place on a new page;
//  - the callout fades and slides a few px from the ring's side.
// Reduced motion: no pulse, glide or slide; the dim and the callout keep a
// short opacity fade (at most REDUCED_FADE_MS).

import { mediumMotionTiming } from '@/lib/motion-timing'

export const RING_PULSE_MS = 600
export const REDUCED_FADE_MS = 120
/** How far the callout slides in from the ring's side. */
export const CALLOUT_SLIDE_PX = 4

/** WAAPI when the engine has it (jsdom has none): null otherwise. */
export function play(
  el: Element | null,
  frames: Keyframe[],
  opts: KeyframeAnimationOptions,
): Animation | null {
  if (!el || typeof (el as Element & { animate?: unknown }).animate !== 'function') return null
  return el.animate(frames, opts)
}

export function fadeTiming(reduced: boolean): { duration: number; easing: string } {
  if (reduced) return { duration: REDUCED_FADE_MS, easing: 'linear' }
  return mediumMotionTiming()
}

export function fadeIn(el: Element | null, reduced: boolean): Animation | null {
  return play(el, [{ opacity: 0 }, { opacity: 1 }], { ...fadeTiming(reduced), fill: 'backwards' })
}

export function fadeOut(el: Element | null, reduced: boolean): Animation | null {
  return play(el, [{ opacity: 1 }, { opacity: 0 }], { ...fadeTiming(reduced), fill: 'forwards' })
}

/** The ring's one pulse on arrival; nothing under reduced motion. */
export function pulseRing(el: Element | null, reduced: boolean): Animation | null {
  if (reduced) return null
  return play(
    el,
    [
      { opacity: 0.4, transform: 'scale(1.04)' },
      { opacity: 1, transform: 'scale(1)' },
    ],
    { duration: RING_PULSE_MS, easing: mediumMotionTiming().easing },
  )
}

/** The callout's arrival: a fade, plus a short slide unless reduced. */
export function calloutArrival(el: Element | null, side: string, reduced: boolean): Animation | null {
  if (reduced) return fadeIn(el, true)
  const d = CALLOUT_SLIDE_PX
  const from =
    side === 'up' ? `translateY(${d}px)` : side === 'right' ? `translateX(-${d}px)` : side === 'left' ? `translateX(${d}px)` : side === 'dock' ? `translateY(${d}px)` : `translateY(-${d}px)`
  return play(
    el,
    [
      { opacity: 0, transform: from },
      { opacity: 1, transform: 'none' },
    ],
    { ...mediumMotionTiming(), fill: 'backwards' },
  )
}
