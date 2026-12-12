// A box a tour rings around rows that have none of their own. While tours
// are off (`lib/tours/switch`) there is no box: the rows sit in the page as
// they do without tours.

import type { ReactNode } from 'react'
import { useToursOn } from '@/lib/tours/switch'

export function TourBox({
  children,
  className,
  'data-tour': anchor,
  'data-pair-needs': needs,
}: {
  children: ReactNode
  className?: string
  'data-tour'?: string
  /** The pairing panel's (lib/tours/guide-phone). */
  'data-pair-needs'?: string
}): React.JSX.Element {
  if (!useToursOn()) return <>{children}</>
  return (
    <div className={className} data-tour={anchor} data-pair-needs={needs}>
      {children}
    </div>
  )
}
