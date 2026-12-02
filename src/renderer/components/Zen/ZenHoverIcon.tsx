// The Zen icon that draws itself in again each time its button is pointed
// at, or reached by keyboard (focus-visible): once per visit, never looping.
// The ensō's draw is ZenIcon's own (a pathLength mask, 0.75s), the same one
// that plays when Zen turns on. At rest it is plain `ZenIcon`.
//
// It listens on the button it sits in, so the button's owner (the Home |
// Server bar's Gardens tab, the old bar's Zen toggle) doesn't re-render on
// hover; only the icon does. A disabled button (the pending bar's copy)
// stays still, and ZenIcon keeps reduced motion still.

import { useEffect, useRef, useState } from 'react'
import { ZenIcon, type ZenIconProps } from './ZenIcon'

/** The control a hover or focus visit counts on. */
const HOST = 'button, a[href], [role="button"], [role="tab"]'

function focusVisible(el: Element): boolean {
  try {
    return el.matches(':focus-visible')
  } catch {
    // An engine without `:focus-visible`: treat focus as a keyboard visit.
    return true
  }
}

export function ZenHoverIcon(props: Omit<ZenIconProps, 'replay' | 'ref'>): React.JSX.Element {
  const svg = useRef<SVGSVGElement>(null)
  const [visits, setVisits] = useState(0)

  useEffect(() => {
    const host = svg.current?.closest<HTMLElement>(HOST)
    if (!host) return
    const play = (): void => {
      if ((host as HTMLButtonElement).disabled) return
      setVisits((n) => n + 1)
    }
    const onFocus = (): void => {
      if (focusVisible(host)) play()
    }
    host.addEventListener('mouseenter', play)
    host.addEventListener('focus', onFocus)
    return () => {
      host.removeEventListener('mouseenter', play)
      host.removeEventListener('focus', onFocus)
    }
  }, [])

  return <ZenIcon {...props} ref={svg} replay={visits} />
}

export default ZenHoverIcon
