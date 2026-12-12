// The sign-in page's card, fields and buttons (RemoteSignIn and its
// password-change step).
//
// Both looks draw them as dialogs are drawn: the card is the shared Surface
// with the dialog's material (Glass's tile, Terminal's cut card), and the
// fields and buttons are the shared Input and Button (their 3:1 edge,
// readable hint and focus ring; the primary takes the accent fill, deep
// enough for its label, and in Terminal everything has the cut corners).

import { forwardRef } from 'react'
import { Button, Input, Surface, cx, floatMaterial } from '@/components/ui'

/** The card: 360 px wide, padded, on the dialog's material. */
export function SignInCard({ className, ...rest }: React.HTMLAttributes<HTMLDivElement>): React.JSX.Element {
  return (
    <Surface
      data-sign-in-card=""
      chamfer
      {...floatMaterial('dialog')}
      className={cx('w-[360px] max-w-[calc(var(--k2-vw)*0.9)] p-7', className)}
      {...rest}
    />
  )
}

/** A full-width text field: the shared Input. */
export const SignInField = forwardRef<HTMLInputElement, React.InputHTMLAttributes<HTMLInputElement>>(
  function SignInField({ className, ...rest }, ref) {
    return <Input ref={ref} className={cx('w-full', className)} {...rest} />
  },
)

/** Connect (`primary`, fills the row) or Cancel: the shared Button at the
 *  dialog actions' size. A long label grows the button; it never wraps. */
export function SignInButton({
  primary = false,
  type = 'button',
  className,
  ...rest
}: React.ButtonHTMLAttributes<HTMLButtonElement> & { primary?: boolean }): React.JSX.Element {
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
