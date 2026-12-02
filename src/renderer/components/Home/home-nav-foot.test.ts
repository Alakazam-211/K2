// The Home nav's bottom fade height is each Style's own live token: both
// defaults are in the Style sources and in the built stylesheet, and the
// roster reads the token with the icon row as its fallback.

import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { HOME_ICON_ROW_PX, HOME_NAV_FOOT_FADE, HOME_NAV_FOOT_FADE_VAR } from './home-nav-foot'

const ROOT = resolve(__dirname, '..', '..', '..', '..')
const styleCss = (id: string): string => readFileSync(resolve(ROOT, 'styles', id, 'overrides.css'), 'utf8')
const generated = readFileSync(resolve(ROOT, 'src', 'renderer', 'styles.generated.css'), 'utf8')

/** The `[data-style="<id>"] { … }` block that sets the token, or a loud error. */
const blockWith = (css: string, id: string): string => {
  const at = css.indexOf(`${HOME_NAV_FOOT_FADE_VAR}:`)
  if (at < 0) throw new Error(`no ${HOME_NAV_FOOT_FADE_VAR} in ${id}`)
  const open = css.lastIndexOf('{', at)
  const sel = css.slice(css.lastIndexOf('\n', open) + 1, open).trim()
  expect(sel).toBe(`[data-style="${id}"]`)
  return css.slice(open, css.indexOf('}', at))
}

describe('the Home nav bottom fade token', () => {
  it('the roster reads the token, the icon row (26px) when no Style sets it', () => {
    expect(HOME_NAV_FOOT_FADE_VAR).toBe('--home-nav-foot-fade')
    expect(HOME_NAV_FOOT_FADE).toBe(`var(--home-nav-foot-fade, ${HOME_ICON_ROW_PX}px)`)
    expect(HOME_ICON_ROW_PX).toBe(26)
  })

  it('Glass: the icon row, behind the icons', () => {
    expect(blockWith(styleCss('glass'), 'glass')).toContain(`--home-nav-foot-fade: ${HOME_ICON_ROW_PX}px;`)
  })

  it('Terminal: just the icons (its scrim is near solid), never taller than the icon row', () => {
    expect(blockWith(styleCss('terminal'), 'terminal')).toContain('--home-nav-foot-fade: 22px;')
    expect(22).toBeLessThanOrEqual(HOME_ICON_ROW_PX)
  })

  it('the built stylesheet carries both defaults, one each', () => {
    expect(generated.match(/--home-nav-foot-fade: \d+px;/g)).toEqual([`--home-nav-foot-fade: ${HOME_ICON_ROW_PX}px;`, '--home-nav-foot-fade: 22px;'])
  })
})
