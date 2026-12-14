// K2's own overlay in Zen (New Garden, and any K2 dialog over a Garden):
// portalled into the Zen root so it keeps the Garden's `--zen-*` tokens,
// registered as a K2 overlay (FC18) so the required-controls check reads a
// control under it as covered by K2, closed by the ×, Esc or a press outside
// (components/ui/dialog-cancel.tsx; an open K2 menu inside takes Esc first).

import { useCallback, useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { registerZenK2Overlay } from '@/lib/zen/zen-controls'
import { ZEN_TILE_RAISED_PROPS } from '@/lib/zen/zen-materials'
import { DialogCloseButton, useDialogCancel } from '@/components/ui/dialog-cancel'

/** Portal target: the Zen root (keeps Zen's tokens), else the body. */
function useZenLayer(anchor: React.RefObject<HTMLElement | null>): HTMLElement | null {
  const [layer, setLayer] = useState<HTMLElement | null>(null)
  useEffect(() => {
    const root = anchor.current?.closest<HTMLElement>('[data-zen-root]') ?? document.querySelector<HTMLElement>('[data-zen-root]')
    setLayer(root ?? document.body)
  }, [anchor])
  return layer
}

export function ZenOverlay({
  label,
  onClose,
  children,
  testId,
  vars,
  width = 480,
  closeButton = true,
}: {
  label: string
  onClose(): void
  children: React.ReactNode
  testId: string
  /** Extra CSS variables on the overlay (Settings maps `--zen-*` here). */
  vars?: React.CSSProperties
  width?: number
  /** false: the content puts its own `<DialogCloseButton tone="zen">` in
   *  its header (no corner ×). Esc and a press outside still close. */
  closeButton?: boolean
}): React.JSX.Element {
  const anchor = useRef<HTMLSpanElement | null>(null)
  const layer = useZenLayer(anchor)
  const boxRef = useRef<HTMLDivElement | null>(null)
  // A K2 overlay (FC18): while it is open, the required-controls check
  // reads a control under it as covered by K2, not by the page.
  const offOverlay = useRef<(() => void) | null>(null)
  useEffect(() => () => offOverlay.current?.(), [])
  const backdropRef = useCallback((el: HTMLDivElement | null) => {
    offOverlay.current?.()
    offOverlay.current = el ? registerZenK2Overlay(el) : null
  }, [])
  const cancel = useDialogCancel(onClose, false, { keys: 'own' })
  useEffect(() => {
    // A field inside that took focus as it mounted (New Garden's name) keeps it.
    if (boxRef.current && !boxRef.current.contains(document.activeElement)) boxRef.current.focus({ preventScroll: true })
  }, [layer])
  return (
    <>
      <span ref={anchor} hidden />
      {layer &&
        createPortal(
          <div
            ref={backdropRef}
            className="no-drag flex items-center justify-center"
            data-zen-overlay=""
            style={{ ...vars, position: 'fixed', inset: 0, zIndex: 50, background: 'rgba(0, 0, 0, 0.32)' }}
          >
            <div
              ref={boxRef}
              {...cancel}
              role="dialog"
              aria-modal="true"
              aria-label={label}
              tabIndex={-1}
              data-testid={testId}
              {...ZEN_TILE_RAISED_PROPS}
              className="flex flex-col"
              style={{
                position: 'relative',
                width: `min(${width}px, calc(var(--k2-vw) - 32px))`,
                maxHeight: 'calc(var(--k2-vh) - 48px)',
                overflow: 'hidden',
                color: 'var(--zen-text)',
                background: 'var(--zen-surface-raised)',
                border: '1px solid var(--zen-border)',
                borderRadius: 'var(--zen-radius)',
                boxShadow: '0 18px 50px rgba(0, 0, 0, 0.25)',
                outline: 'none',
              }}
            >
              {/* Pinned: the × sits on the box, outside the part that scrolls. */}
              {closeButton && <DialogCloseButton tone="zen" placement="corner" onClick={onClose} />}
              <div data-zen-overlay-body="" className="flex flex-col" style={{ minHeight: 0, overflowY: 'auto', gap: 14, padding: 20 }}>
                {children}
              </div>
            </div>
          </div>,
          layer,
        )}
    </>
  )
}

export const zenButtonStyle = (primary: boolean): React.CSSProperties => ({
  padding: '5px 14px',
  borderRadius: 'calc(var(--zen-radius) - 4px)',
  border: `1px solid ${primary ? 'var(--zen-accent)' : 'var(--zen-border)'}`,
  background: primary ? 'var(--zen-accent)' : 'transparent',
  color: primary ? 'var(--zen-accent-text, #fff)' : 'var(--zen-text)',
  fontWeight: primary ? 600 : 400,
})
