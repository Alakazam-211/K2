// prd-zen-gardens-v1 G5 — the way into Zen: one square toggle at the end of
// the top bar's right cluster, right of the drawer toggles on Agents and
// Home (after Help on pages without them). Zen is a mode of the
// window, so it turns THIS window's Zen on; the page underneath stays put.
// Shift-click starts it in safe mode (Z29). In Settings' bar it closes
// Settings and enters Zen. It renders nothing where Zen doesn't exist: the
// web client, Focus and ticket windows.
//
// This draws K2's regular (Styles) chrome, not Zen: it may use the Styles
// tokens. Nothing under it renders inside the Zen root. The way out of Zen
// is the Garden page's own Zen toggle, the app menu, or ⌃⌘Z.

//
// Its icon is the ensō (`ZenIcon`, off state; the choice is
// `lib/zen/zen-icon.ts`, Rosson 2026-10-04), at the top bar's one A3 icon
// size (`K2Icons`). Pointing at it (or tabbing to it) draws the stroke in
// once more (`ZenHoverIcon`); reduced motion keeps it still.

import { enterZen } from '@/lib/zen/zen-view'
import { currentDesktopOs, zenAvailable } from '@/lib/zen/zen-platform'
import { ZEN_CHORD_LABEL } from '@/lib/zen/zen-shortcut'
import { ZEN_ICON_CHOICE } from '@/lib/zen/zen-icon'
import { ZenHoverIcon } from '@/components/Zen/ZenHoverIcon'
import { K2_ICON_PX } from '@/components/icons/K2Icons'
import { useTip } from '@/lib/tip'

export function zenTopBarToggleTitle(): string {
  const chord = currentDesktopOs() === 'mac' ? ZEN_CHORD_LABEL.mac : ZEN_CHORD_LABEL.other
  return `Zen Mode (${chord}). Hold Shift for safe mode.`
}

function ZenEnterButton({ title }: { title: string }): React.JSX.Element {
  const tip = useTip()
  return (
    <button
      type="button"
      aria-pressed={false}
      aria-label="Zen Mode"
      title={tip(title)}
      data-zen-enter=""
      onClick={(e) => enterZen({ safe: e.shiftKey })}
      className="no-drag flex h-6 w-6 items-center justify-center text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer"
      style={{
        // @ts-expect-error -- Electron-specific CSS property
        WebkitAppRegion: 'no-drag',
      }}
    >
      <ZenHoverIcon variant={ZEN_ICON_CHOICE} on={false} size={K2_ICON_PX} />
    </button>
  )
}

export default function ZenTopBarToggle(): React.JSX.Element | null {
  if (!zenAvailable()) return null
  return <ZenEnterButton title={zenTopBarToggleTitle()} />
}
