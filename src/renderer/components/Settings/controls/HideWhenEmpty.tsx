// A card group that hides itself while none of its rows draws anything. Rows
// that hide by role, platform or the server's answer do so on their own and
// often late (after a read), so the group watches its card instead of
// asking each row: no text in the card, no group on the page.

import React, { useLayoutEffect, useRef, useState } from 'react'

export function HideWhenEmpty({ children, testId }: { children: React.ReactNode; testId?: string }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  const [empty, setEmpty] = useState(false)
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const check = (): void => {
      const card = el.querySelector('[data-settings-card]')
      setEmpty(!!card && (card.textContent ?? '').trim() === '')
    }
    check()
    const mo = new MutationObserver(check)
    mo.observe(el, { childList: true, subtree: true, characterData: true })
    return () => mo.disconnect()
  }, [])
  return (
    <div ref={ref} hidden={empty} data-testid={testId}>
      {children}
    </div>
  )
}
