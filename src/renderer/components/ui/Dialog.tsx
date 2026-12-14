import { useLayoutEffect, useRef } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { dimOpened } from '@/lib/dialog-keys'
import { DIALOG_FRAME_Z, DIALOG_SCRIM_Z } from '@/lib/overlay-layers'
import { cx } from './cx'
import { DialogCloseButton, useDialogCancel, type DialogCancelOptions } from './dialog-cancel'
import { Surface } from './Surface'

export interface DialogScrimProps extends React.HTMLAttributes<HTMLDivElement> {
  zIndex?: number
}

/** Modal backdrop — paints the palette's scrim slot. Presentational only:
 *  a press on it is a press outside the frame, so `DialogFrame onCancel`
 *  (or `useDialogCancel`) cancels on it; give it no close handler.
 *  Claims the whole window in the Browser overlay arbiter while mounted, so
 *  a native Browser page freezes under the scrim instead of painting over
 *  the dialog. */
export function DialogScrim({ zIndex = DIALOG_SCRIM_Z, className, style, ...rest }: DialogScrimProps): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: true, ref, fullscreen: true, kind: 'modal' })
  useLayoutEffect(() => (ref.current ? dimOpened(ref.current) : undefined), [])
  return (
    <div
      ref={ref}
      data-scrim=""
      className={cx('fixed inset-0 bg-[var(--color-scrim)]', className)}
      style={{ zIndex, ...style }}
      {...rest}
    />
  )
}

export interface DialogFrameProps extends React.HTMLAttributes<HTMLDivElement> {
  zIndex?: number
  /** `center` (default): the middle of the window. `top`: centred across,
   *  with its top edge at `DIALOG_TOP`, so a set of dialogs of different
   *  heights all open in the same place and a growing one grows downward. */
  placement?: 'center' | 'top'
  /** The dialog's no-op answer (Cancel, Not now): given, the frame shows a ×
   *  ("Close (Esc)") 8px in from its top-right corner (outside the surface,
   *  so it stays put when the surface's content scrolls; give the title
   *  `pr-6` so it never runs under it), and Esc or a press outside it
   *  (its scrim, or anywhere else) calls this once, for the top dialog only.
   *  Cancel must change nothing. See `dialog-cancel.tsx`. */
  onCancel?: () => void
  /** A change in flight: Esc, presses outside and the × do nothing (the ×
   *  shows disabled) until it is released. */
  cancelHeld?: boolean
  /** Why closing is held: the held ×'s tooltip (a generic line without it). */
  cancelHeldReason?: string
  /** False: a press outside does nothing (Esc and the × still cancel), for
   *  a dialog whose work goes on in another window. Default true. */
  cancelOnPressOutside?: boolean
  /** See `DialogCancelOptions.asked`. */
  asked?: DialogCancelOptions['asked']
  /** See `DialogCancelOptions.dim`. */
  dim?: false
  /** `inline`: the caller puts `<DialogCloseButton>` in its own header, so
   *  the frame draws no corner ×. Esc and a press outside still cancel. */
  closeButton?: 'corner' | 'inline'
}

/** Where a `placement="top"` dialog's top edge sits; the frame's children
 *  read it as `--dialog-top` to cap their height
 *  (`max-h-[calc(var(--k2-vh)-var(--dialog-top)-1rem)]`). */
const DIALOG_TOP = 'clamp(1.25rem, calc(var(--k2-vh)*0.06), 4rem)'

/** Centered modal frame: surface + border + radius.box + dialog elevation
 *  (ring + shadow.5), exactly the historical ConfirmDialog treatment.
 *  Claims its own box over the Browser page (a frame without a scrim). */
export function DialogFrame({
  zIndex = DIALOG_FRAME_Z,
  placement = 'center',
  className,
  style,
  onCancel,
  cancelHeld = false,
  cancelHeldReason,
  cancelOnPressOutside = true,
  asked,
  dim,
  closeButton = 'corner',
  ...rest
}: DialogFrameProps): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: true, ref, kind: 'modal' })
  const cancel = useDialogCancel(onCancel, cancelHeld, { pressOutside: cancelOnPressOutside, asked, dim })
  return (
    <div
      ref={ref}
      data-k2-chamfer-float=""
      data-dialog-placement={placement}
      className={
        placement === 'top'
          ? 'no-drag fixed left-1/2 -translate-x-1/2'
          : 'no-drag fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2'
      }
      style={placement === 'top' ? ({ zIndex, top: DIALOG_TOP, '--dialog-top': DIALOG_TOP } as React.CSSProperties) : { zIndex }}
      {...cancel}
    >
      <Surface elevation={5} chamfer className={className} style={style} {...floatMaterial('dialog')} {...rest} />
      {onCancel && closeButton === 'corner' && (
        <DialogCloseButton
          placement="corner"
          onClick={onCancel}
          disabled={cancelHeld}
          heldReason={cancelHeldReason}
          data-testid="dialog-close"
        />
      )}
    </div>
  )
}
