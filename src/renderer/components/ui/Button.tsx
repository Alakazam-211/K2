import { forwardRef, useCallback, useImperativeHandle, useRef } from 'react'
import { cx } from './cx'
import { useTip } from '@/lib/tip'
import { usePressSpring } from './usePressSpring'

/** Variants bound to Terminal's dominant button idioms — converting a call
 *  site to a variant must be rendering-identical under Charcoal. */
const VARIANTS: Record<string, string> = {
  /** Settings-style default: elevated chip, brightens on hover. The hover
   *  fill is its own slot (--color-control-hover): in Terminal a clear step
   *  (1.25:1 or more from the chip), in Glass the border step it always had. */
  default:
    'bg-[var(--color-bg-elevated)] border border-[var(--color-control-edge)] text-[var(--color-text-secondary)] hover:bg-[var(--color-control-hover)] hover:text-[var(--color-text-primary)]',
  /** Bordered but transparent (dialog Cancel). */
  ghost:
    'bg-transparent border border-[var(--color-control-edge)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]',
  /** Transparent base that fills on hover (the Settings/Connections idiom).
   *  The fill (--color-control-hover-quiet) shows on the page, a card or an
   *  elevated chip alike in Terminal; Glass fills its tile buttons by the
   *  Glass rules in globals and keeps bg-elevated as the fallback. */
  quiet:
    'bg-transparent border border-[var(--color-control-edge)] text-[var(--color-text-secondary)] hover:bg-[var(--color-control-hover-quiet)] hover:text-[var(--color-text-primary)]',
  /** Primary action. The fill is the accent deep enough for its label to
   *  read (--color-accent-fill). Hover is a visible step away from it
   *  (--color-accent-fill-hover, 1.3:1 or more, away from the label so it
   *  reads better), and press goes a little further. The edge is the fill,
   *  unless a custom accent's fill is too close to the page (under 3:1):
   *  then --color-accent-edge (lib/style-accent) draws it in the accent text
   *  colour, at rest, on hover and on press. The quiet text tiers take the
   *  fill's own ink, so a second line inside (a hint) reads: the page's greys
   *  are made for the page. That line is quiet by its size and weight; a
   *  softened ink would drop under 4.5:1, the label has no room to spare. */
  accent:
    'bg-[var(--color-accent-fill)] border border-[var(--color-accent-edge,var(--color-accent-fill))] text-[var(--color-on-accent)] hover:bg-[var(--color-accent-fill-hover)] hover:border-[var(--color-accent-edge,var(--color-accent-fill-hover))] active:bg-[color-mix(in_srgb,var(--color-accent-fill-hover)_90%,black)] active:border-[var(--color-accent-edge,color-mix(in_srgb,var(--color-accent-fill-hover)_90%,black))] [--k2-ch-focus-inner:var(--color-on-accent)] [--color-text-secondary:var(--color-on-accent)] [--color-text-muted:var(--color-on-accent)]',
  /** Destructive action (red-600/700 idiom). */
  danger:
    'bg-[var(--color-danger)] border border-[var(--color-danger)] text-[var(--color-on-danger)] hover:bg-[var(--color-danger-active)] hover:border-[var(--color-danger-active)] [--k2-ch-focus-inner:var(--color-on-danger)]',
  /** A destructive action on a resting page (Reset…): present but quiet. The
   *  quiet button's outline with the label in the error colour (4.5:1 on a
   *  card); it fills red only under the pointer and on press, where its label
   *  (--color-on-danger) clears 4.5:1 too. Its confirm dialog keeps the filled red. */
  'danger-quiet':
    'bg-transparent border border-[var(--color-control-edge)] text-[var(--color-status-error-text)] hover:bg-[var(--color-danger-muted)] hover:border-[var(--color-danger-muted)] hover:text-[var(--color-on-danger)] active:bg-[var(--color-danger-active)] active:border-[var(--color-danger-active)] active:text-[var(--color-on-danger)]',
  /** Muted destructive (ConfirmDialog confirm / kick). */
  'danger-muted':
    'bg-[var(--color-danger-muted)] border border-[var(--color-danger-muted)] text-[var(--color-on-danger)] [--k2-ch-focus-inner:var(--color-on-danger)]',
}

const SIZES: Record<string, string> = {
  /** Settings rows: 11px, tight. */
  sm: 'text-[11px] px-3 py-1',
  /** Dialog actions: 12px. */
  md: 'text-xs px-3.5 py-1.5',
}

export interface ButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: keyof typeof VARIANTS
  size?: keyof typeof SIZES
  /** The icon's height (px) on a button that holds only an icon. It has no
   *  line of text, so it is shorter than a labelled one and its matched
   *  squircle corner goes by the icon instead (corners-squircle-match.css).
   *  Not needed with a height class. */
  iconPx?: number
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = 'default', size = 'sm', iconPx, className, type = 'button', title, style, ...rest },
  ref
) {
  const tip = useTip()
  const press = usePressSpring<HTMLButtonElement>()
  const node = useRef<HTMLButtonElement | null>(null)
  useImperativeHandle(ref, () => node.current as HTMLButtonElement, [])
  const attach = useCallback(
    (el: HTMLButtonElement | null) => {
      node.current = el
      press(el)
    },
    [press]
  )
  return (
    <button
      ref={attach}
      type={type}
      data-k2-chamfer="control"
      // Its padding step: the matched squircle corner is worked out from it and
      // the line height (corners-squircle-match.css). Keep the two in step.
      data-k2-button={size}
      data-k2-icon-only={iconPx === undefined ? undefined : ''}
      style={iconPx === undefined ? style : ({ '--k2-icon': `${iconPx}px`, ...style } as React.CSSProperties)}
      className={cx(
        // A label never wraps: a squeezed row overflows rather than breaking
        // "Try again" over two lines. Give the button flex-shrink-0 in a row.
        'k2-focus no-drag cursor-pointer transition-colors whitespace-nowrap rounded-[var(--radius-field)] [box-shadow:var(--ring-field)]',
        'disabled:opacity-50 disabled:cursor-not-allowed',
        VARIANTS[variant],
        SIZES[size],
        className
      )}
      title={tip(title)}
      {...rest}
    />
  )
})
