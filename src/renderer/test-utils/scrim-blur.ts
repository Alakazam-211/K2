// A dialog scrim dims and never blurs, in every Style (globals.css's
// [data-scrim] rule). For the dialogs' tests: the scrim's backdrop filter as
// a Style draws it, inline value and the stylesheet rule together.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const SCRIM_RULE_HEAD = '[data-scrim]:not([data-zen-root] *) {'

/** Every globals.css rule for a dialog scrim (by its `[data-scrim]` head). */
function scrimRules(): string {
  const css = readFileSync(resolve(__dirname, '..', 'globals.css'), 'utf8')
  const out: string[] = []
  for (let at = css.indexOf(SCRIM_RULE_HEAD); at >= 0; at = css.indexOf(SCRIM_RULE_HEAD, at + 1)) {
    const start = css.lastIndexOf('\n', at) + 1
    out.push(css.slice(start, css.indexOf('}', at) + 1))
  }
  if (out.length === 0) throw new Error('globals.css has no [data-scrim] rule')
  return out.join('\n')
}

/** The scrim under `style`: its inline backdrop filter and the one drawn. */
export function scrimBlurIn(style: 'terminal' | 'glass', scrim: HTMLElement): { inline: string; drawn: string } {
  document.documentElement.setAttribute('data-style', style)
  const sheet = document.createElement('style')
  sheet.textContent = scrimRules()
  document.head.appendChild(sheet)
  try {
    return {
      inline: scrim.style.getPropertyValue('backdrop-filter'),
      drawn: getComputedStyle(scrim).getPropertyValue('backdrop-filter'),
    }
  } finally {
    sheet.remove()
    document.documentElement.removeAttribute('data-style')
  }
}

/** A drawn backdrop filter that draws nothing. */
export const isNoBlur = (v: string): boolean => v === '' || v === 'none'
