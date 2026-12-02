// @vitest-environment jsdom
// The strip behind the Thread's message box blurs in Glass only. Every other
// Style takes the no-blur path reduced transparency already had (no blur
// layers, the opaque-going tint, the field opaque), so a streaming chat never
// re-blurs the strip on every frame there. Glass draws what it drew before.

import { afterEach, describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { cleanup, render } from '@testing-library/react'
import { FOOTER_BLUR_LAYERS, THREAD_FOOTER_FADE_CSS, ThreadFooterFade } from './ThreadZenKit'

const globals = readFileSync(resolve(__dirname, '..', '..', 'globals.css'), 'utf8')
/** Glass's own layers over the strip (globals.css), the tile fallback left out. */
const GLASS_STRIP_CSS = globals
  .split('\n')
  .filter((l) => l.startsWith('html[data-style="glass"] [data-k2-thread-zen] .thread-footer-fade'))
  .join('\n')

/** The body of one of the kit's @-blocks, as plain rules (the condition met). */
const blockBody = (head: string): string => {
  const at = THREAD_FOOTER_FADE_CSS.indexOf(head)
  if (at < 0) throw new Error(`no block ${head}`)
  const open = THREAD_FOOTER_FADE_CSS.indexOf(' {\n', at)
  return THREAD_FOOTER_FADE_CSS.slice(open + 3, THREAD_FOOTER_FADE_CSS.indexOf('\n}', open))
}
/** The kit's sheet with its @-blocks taken out (jsdom's reading of them is not
 *  a browser's), so a test turns reduced transparency on by hand. */
const BASE_CSS = THREAD_FOOTER_FADE_CSS.split('\n@media')[0]
const REDUCED_CSS = blockBody('@media (prefers-reduced-transparency: reduce)')

type Drawn = { blurs: string[]; tint: string; field: string }

function draw(style: 'terminal' | 'glass', opts: { garden?: boolean; reduced?: boolean } = {}): Drawn {
  document.documentElement.setAttribute('data-style', style)
  const sheet = document.createElement('style')
  sheet.textContent = [BASE_CSS, GLASS_STRIP_CSS, opts.reduced ? REDUCED_CSS : ''].join('\n')
  document.head.appendChild(sheet)
  const thread = (
    <div data-k2-thread-zen="">
      <div data-zen-compose="">
        <div data-zen-compose-box="" />
      </div>
      <ThreadFooterFade />
    </div>
  )
  const { container } = render(opts.garden ? <div data-zen-root="">{thread}</div> : thread)
  const cs = (sel: string): CSSStyleDeclaration => getComputedStyle(container.querySelector(sel) as HTMLElement)
  const drawn = {
    blurs: FOOTER_BLUR_LAYERS.map((_, i) => cs(`.thread-footer-blur-${i + 1}`).getPropertyValue('backdrop-filter')),
    tint: cs('.thread-footer-tint').getPropertyValue('background'),
    field: cs('[data-zen-compose-box]').getPropertyValue('--ch-fill'),
  }
  sheet.remove()
  return drawn
}

afterEach(() => {
  cleanup()
  document.documentElement.removeAttribute('data-style')
})

const noFilter = (v: string): boolean => v === '' || v === 'none'

describe('the strip behind the message box', () => {
  it('Terminal: no layer carries a backdrop filter', () => {
    const { blurs } = draw('terminal')
    expect(blurs).toHaveLength(4)
    for (const b of blurs) expect(noFilter(b), b).toBe(true)
  })

  it('Terminal draws what reduced transparency drew: the opaque-going tint and an opaque field', () => {
    const terminal = draw('terminal')
    cleanup()
    const reduced = draw('terminal', { reduced: true })
    expect(terminal.tint).toContain('linear-gradient')
    expect(terminal.tint).toBe(reduced.tint)
    expect(terminal.field).toBe('var(--zen-surface-raised)')
    expect(terminal.field).toBe(reduced.field)
  })

  it("Glass: the phone's layers (2/6/12/24px), as before", () => {
    expect(draw('glass').blurs).toEqual(['blur(2px)', 'blur(6px)', 'blur(12px)', 'blur(24px)'])
  })

  it("Glass inside a Garden: the kit's own layers (1/4/10/20px), as before", () => {
    expect(draw('glass', { garden: true }).blurs).toEqual(FOOTER_BLUR_LAYERS.map(([px]) => `blur(${px}px)`))
  })

  it('reduced transparency is as before: no blur layer is shown, in every Style', () => {
    expect(REDUCED_CSS).toContain('> [class^="thread-footer-blur-"] { display: none; }')
    // The no-blur rules it shares with Terminal stay inside the block too.
    expect(REDUCED_CSS).toContain('> .thread-footer-tint { background: linear-gradient(to bottom, ')
    expect(REDUCED_CSS).toContain('--ch-fill: var(--zen-surface-raised) !important;')
  })
})
