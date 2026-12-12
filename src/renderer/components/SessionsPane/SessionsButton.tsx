// The header's Sessions button (the phone's sessions glyph, Lucide `list`):
// right group, last, while the pane is minimized or has no room. The count,
// and the needs-you triangle when a session waits on the person. It opens the tray.

import { useCallback, useEffect, useRef } from 'react'
import { ListIcon } from 'lucide-react'
import { StatusGlyph } from '@/components/AgentStatus/StatusGlyphs'
import { floatProps } from '@/components/SessionView/threadFloats'
import { useTip } from '@/lib/tip'
import { registerDockAnchor, setTrayOpen, useSessionsDockStore } from '@/stores/sessions-dock'
import './sessions-pane.css'

export function SessionsButtonView({
  floating,
  count,
  needsYou,
  open,
  onToggle,
  buttonRef,
}: {
  floating: boolean
  count: number
  needsYou: number
  open: boolean
  onToggle: () => void
  buttonRef?: (el: HTMLButtonElement | null) => void
}): React.JSX.Element {
  const tip = useTip()
  const label = `Sessions: ${count}${needsYou > 0 ? `, ${needsYou} needs you` : ''}`
  return (
    <button
      ref={buttonRef}
      type="button"
      {...floatProps(floating, 'pill')}
      data-sessions-button=""
      aria-label={label}
      aria-haspopup="dialog"
      aria-expanded={open}
      title={tip("This workspace's agent sessions")}
      onClick={onToggle}
      className="self-center inline-flex items-center h-6 rounded-[var(--radius-field)] text-[11px] hover:bg-[var(--color-bg-hover)] transition-colors no-drag cursor-pointer flex-shrink-0"
    >
      <ListIcon size={15} aria-hidden="true" />
      <span data-sessions-button-count="" data-k2-float-label="">
        {count}
      </span>
      {needsYou > 0 ? (
        <span data-sessions-button-ny="" aria-hidden="true">
          <StatusGlyph status="needs-you" size={12} />
        </span>
      ) : null}
    </button>
  )
}

/** The button for one workspace's dock, drawn only while the dock asks for
 *  the icon. */
export function SessionsButton({ floating, dock }: { floating: boolean; dock: string }): React.JSX.Element | null {
  const entry = useSessionsDockStore((s) => s.byKey[dock] ?? null)
  const off = useRef<(() => void) | null>(null)
  const ref = useCallback(
    (el: HTMLButtonElement | null) => {
      off.current?.()
      off.current = el ? registerDockAnchor(dock, el) : null
    },
    [dock],
  )
  useEffect(() => () => off.current?.(), [])
  if (!entry || entry.mode !== 'icon') return null
  return (
    <SessionsButtonView
      floating={floating}
      count={entry.count}
      needsYou={entry.needsYou}
      open={entry.trayOpen}
      onToggle={() => setTrayOpen(dock, !entry.trayOpen)}
      buttonRef={ref}
    />
  )
}
