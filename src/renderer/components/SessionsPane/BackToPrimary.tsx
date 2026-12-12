// "← Back to Primary": in a sidecar's header only while the Chat tab shows
// it in place of Primary (the swap context). A view choice: it never
// changes which session is the workspace's primary.

import { ArrowLeftIcon } from 'lucide-react'
import { floatProps } from '@/components/SessionView/threadFloats'
import { useSessionsSwap } from './sessionsSwap'
import { useTip } from '@/lib/tip'

export function BackToPrimary({ floating }: { floating: boolean }): React.JSX.Element | null {
  const swap = useSessionsSwap()
  const tip = useTip()
  if (!swap) return null
  return (
    <button
      type="button"
      {...floatProps(floating, 'pill')}
      onClick={swap.back}
      title={tip("Show this workspace's Primary session in the Chat tab")}
      aria-label="Back to Primary"
      data-sessions-back=""
      className="self-center inline-flex items-center gap-1 px-2 py-0.5 rounded-[var(--radius-field)] text-[11px] font-medium text-[var(--color-accent)] hover:bg-[var(--color-bg-hover)] transition-colors no-drag cursor-pointer flex-shrink-0"
    >
      <ArrowLeftIcon size={12} strokeWidth={2} aria-hidden="true" />
      <span data-k2-float-label="">Back to Primary</span>
    </button>
  )
}
