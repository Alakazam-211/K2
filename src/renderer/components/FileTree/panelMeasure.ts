// Files drawer: canvas text measures, one set per panel (never per row).

function computedCanvasFont(el: HTMLElement): string {
  // Longhands only. The `font` shorthand can include a line-height, which
  // canvas measureText rejects and then silently measures the default font.
  const cs = getComputedStyle(el)
  const size = cs.fontSize
  const family = cs.fontFamily
  if (!size || !family) return ''
  return `${cs.fontStyle || 'normal'} ${cs.fontWeight || '400'} ${size} ${family}`
}

/** One glyph from the sample's computed font. Meslo is monospace. */
export function glyphWidthFromSample(
  el: HTMLElement | null,
  ctx: CanvasRenderingContext2D | null,
): number {
  if (!el || !ctx) return 0
  const font = computedCanvasFont(el)
  if (!font) return 0
  ctx.font = font
  const w = ctx.measureText('0').width
  return Number.isFinite(w) && w > 0 ? w : 0
}

/** Badge string ("missing") from its computed font, including tracking. */
export function textWidthFromSample(
  el: HTMLElement | null,
  ctx: CanvasRenderingContext2D | null,
): number {
  if (!el || !ctx) return 0
  const cs = getComputedStyle(el)
  const font = computedCanvasFont(el)
  if (!font) return 0
  ctx.font = font
  let text = el.textContent ?? ''
  if (cs.textTransform === 'uppercase') text = text.toUpperCase()
  else if (cs.textTransform === 'lowercase') text = text.toLowerCase()
  let width = ctx.measureText(text).width
  if (cs.letterSpacing && cs.letterSpacing !== 'normal') {
    const extra = Number.parseFloat(cs.letterSpacing)
    if (Number.isFinite(extra) && text.length > 1) width += extra * (text.length - 1)
  }
  return Number.isFinite(width) && width > 0 ? width : 0
}
