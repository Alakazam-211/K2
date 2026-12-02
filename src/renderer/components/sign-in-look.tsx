// The sign-in page's card, fields and buttons (RemoteSignIn and its
// password-change step).
//
// Glass draws them as its dialogs are drawn: the card is the shared Surface
// with the dialog's material (the tile, its rounded corners and drop shadow),
// and the fields and buttons are the shared Input and Button. Terminal keeps
// the page's own square controls exactly as they were: the card's Surface
// reads Terminal's square, ring-less slots there, and the fields and buttons
// stay the page's own (the shared ones would cut their corners and resize).

import { forwardRef, useSyncExternalStore } from 'react'
import { Button, Input, Surface, cx, floatMaterial } from '@/components/ui'

/** Terminal's sign-in field, as the page has always drawn it. */
export const SIGN_IN_FIELD_CLASS =
  'w-full px-2.5 py-1.5 text-[13px] bg-[var(--color-bg)] border border-[var(--color-border)] text-[var(--color-text-primary)] outline-none focus:border-[var(--color-accent)]'
/** Terminal's primary (Connect) and secondary (Cancel) buttons. */
export const SIGN_IN_PRIMARY_CLASS =
  'flex-1 px-4 py-1.5 text-[13px] text-[var(--color-on-accent)] bg-[var(--color-accent)] hover:opacity-90 cursor-pointer disabled:opacity-60 disabled:cursor-progress'
export const SIGN_IN_SECONDARY_CLASS =
  'px-4 py-1.5 text-[13px] border border-[var(--color-border)] text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] cursor-pointer disabled:opacity-60'

function subscribeLook(onChange: () => void): () => void {
  if (typeof MutationObserver === 'undefined') return () => {}
  const mo = new MutationObserver(onChange)
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ['data-style'] })
  return () => mo.disconnect()
}

const glassNow = (): boolean => document.documentElement.getAttribute('data-style') === 'glass'

/** True while the window shows Glass (the look stamped on <html>). */
export function useGlassLook(): boolean {
  return useSyncExternalStore(subscribeLook, glassNow, () => false)
}

/** The card: 360 px wide, padded, on the dialog's material. */
export function SignInCard({ className, ...rest }: React.HTMLAttributes<HTMLDivElement>): React.JSX.Element {
  return (
    <Surface
      data-sign-in-card=""
      {...floatMaterial('dialog')}
      className={cx('w-[360px] max-w-[calc(var(--k2-vw)*0.9)] p-7', className)}
      {...rest}
    />
  )
}

/** A full-width text field: the shared Input in Glass. */
export const SignInField = forwardRef<HTMLInputElement, React.InputHTMLAttributes<HTMLInputElement>>(
  function SignInField({ className, ...rest }, ref) {
    const glass = useGlassLook()
    if (glass) return <Input ref={ref} className={cx('w-full', className)} {...rest} />
    return <input ref={ref} className={cx(SIGN_IN_FIELD_CLASS, className)} {...rest} />
  },
)

/** Connect (`primary`, fills the row) or Cancel: the shared Button in Glass,
 *  at the dialog actions' size. */
export function SignInButton({
  primary = false,
  type = 'button',
  className,
  ...rest
}: React.ButtonHTMLAttributes<HTMLButtonElement> & { primary?: boolean }): React.JSX.Element {
  const glass = useGlassLook()
  if (glass) {
    return (
      <Button
        type={type}
        variant={primary ? 'accent' : 'ghost'}
        size="md"
        className={cx(primary && 'flex-1', className)}
        {...rest}
      />
    )
  }
  return <button type={type} className={cx(primary ? SIGN_IN_PRIMARY_CLASS : SIGN_IN_SECONDARY_CLASS, className)} {...rest} />
}
