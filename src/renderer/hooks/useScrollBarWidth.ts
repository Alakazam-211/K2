// How much room a scroll bar takes: 0 where the system hides its bars, about
// 15px where it always shows them (a Mac with a mouse, Windows). What is pinned
// over a scroller's corner moves in by it. The system can change it while the
// app runs, so it is read again when the window comes back.

import { useLayoutEffect, useState } from 'react'

function measure(): number {
  const box = document.createElement('div')
  box.style.cssText = 'position:absolute;visibility:hidden;width:60px;height:60px;overflow:scroll'
  document.body.append(box)
  const width = box.offsetWidth - box.clientWidth
  box.remove()
  return width
}

export function useScrollBarWidth(): number {
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const read = (): void => setWidth(measure())
    read()
    window.addEventListener('focus', read)
    return () => window.removeEventListener('focus', read)
  }, [])
  return width
}
