import type { JSX } from 'react'
import { middleEllipsis } from './middleEllipsis'
import { useTip, useTipsShown } from '@/lib/tip'

/**
 * Files-drawer name. Display only — callers must keep using the real
 * name and path for rename, copy, and open.
 * No `truncate`: that class paints a second ellipsis at the end.
 */
export function MiddleEllipsisName({
  name,
  maxWidthPx,
  measure,
  directory = false,
  title,
  className,
}: {
  name: string
  maxWidthPx: number
  measure: (text: string) => number
  directory?: boolean
  /** Full basename tooltip. Omit so a parent path tooltip stays visible. */
  title?: string
  className?: string
}): JSX.Element {
  const tip = useTip()
  const tipsShown = useTipsShown()
  const shown = middleEllipsis(name, maxWidthPx, measure, { directory })
  // Cut down here, the text holds only part of the name: the full name
  // shows on hover whatever the setting. With no title a parent's tip
  // shows instead, while tips are on. Not cut down: an ordinary tip.
  const fullName = shown === name ? tip(title) : (title ?? (tipsShown ? undefined : name))
  return (
    <span
      className={['min-w-0 flex-1 overflow-hidden whitespace-nowrap', className].filter(Boolean).join(' ')}
      title={fullName}
    >
      {shown}
    </span>
  )
}
