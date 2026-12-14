// The room a scroll bar takes (lib/scroll-bar-width.ts). What is pinned over a
// scroller's corner moves in by it.

import { useLayoutEffect, useState } from 'react'
import { scrollBarWidth } from '@/lib/scroll-bar-width'

export function useScrollBarWidth(): number {
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const read = (): void => setWidth(scrollBarWidth())
    read()
    window.addEventListener('focus', read)
    return () => window.removeEventListener('focus', read)
  }, [])
  return width
}
