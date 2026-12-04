// State 1: "K5 is ready" in the top bar's right side, just left of the
// utilities cluster (K2 Design §A: the server chip's shape, an accent wash
// and an accent dot). Shown while this app's feed offers K5 here, also
// after Remind me later; a press opens the sheet.
import { useUpdateStore } from '@/stores/update'
import { useK5BridgeStore } from '@/stores/k5-bridge'
import { W } from '@/lib/k5-bridge/words'
import { useTip } from '@/lib/tip'

export default function K5ReadyPill(): React.JSX.Element | null {
  const tip = useTip()
  const offered = useUpdateStore((s) => s.successor !== null)
  const openSheet = useK5BridgeStore((s) => s.openSheet)
  if (!offered) return null
  return (
    <button
      type="button"
      onClick={openSheet}
      title={tip(W.pillTitle)}
      data-testid="k5-ready-pill"
      className="no-drag mr-1 flex h-6 items-center gap-1.5 rounded-[var(--radius-field)] border border-[color-mix(in_oklab,var(--color-accent)_35%,transparent)] bg-[color-mix(in_oklab,var(--color-accent)_12%,transparent)] px-2 text-[11px] text-[var(--color-text-primary)] transition-colors hover:bg-[color-mix(in_oklab,var(--color-accent)_20%,transparent)]"
    >
      <span className="h-1.5 w-1.5 rounded-[var(--radius-pill)] bg-[var(--color-accent)]" aria-hidden="true" />
      {W.pill}
    </button>
  )
}
