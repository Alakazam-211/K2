// @vitest-environment jsdom
//
// Where corners are continuous, a small mark with no text stays a true circle
// (corners-squircle.css, "Dots"). Dots are written in many ways: a class, an
// inline style, a stylesheet kept in code. This reads every one of them from
// the source and checks that the rule finds it.
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { readNativeRules } from '@/test-utils/squircle-pick'

const repo = join(__dirname, '..', '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')
const css = readNativeRules(read('src/renderer/corners-squircle.css')).replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/\s+/g, ' ')

describe('dots are circles', () => {
  it('guard: every empty round mark of 12px or less in the app is one of the circles, however it is written', () => {
    const dots = /html\[data-style="glass"\] (:where\([^{]*?\):where\(:empty:not\(button\)\)):where\([^{]*\{\s*corner-shape: round;/.exec(css)![1]
    const walk = (dir: string): string[] =>
      readdirSync(join(repo, dir), { withFileTypes: true }).flatMap((e) =>
        e.isDirectory() ? (/^(node_modules|zen-lib|public)$/.test(e.name) ? [] : walk(`${dir}/${e.name}`)) : /\.tsx?$/.test(e.name) && !/\.(test|wktest)\./.test(e.name) ? [`${dir}/${e.name}`] : [],
      )
    const found: string[] = []
    const missed: string[] = []
    const look = (where: string, attrs: Record<string, string>): void => {
      const el = document.createElement('span')
      for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v)
      found.push(where)
      if (!el.matches(dots)) missed.push(`${where} ${JSON.stringify(attrs)}`)
    }
    for (const f of walk('src/renderer/components')) {
      const text = read(f)
      // Markup: an element with nothing in it, by its classes and its inline style.
      for (const m of text.matchAll(/<(?:span|div|i|b)\b((?:[^<>]|=>)*?)\/>/g)) {
        const a = m[1]
        const round = /rounded-full|radius-(?:pill|badge|status)/.test(a) || /borderRadius: (?:9{3,}|'(?:50%|9{3,}px))/.test(a)
        const w = a.match(/\bwidth: '?(\d+)(?:px)?'?,/)?.[1]
        const h = a.match(/\bheight: '?(\d+)(?:px)?'?[, }]/)?.[1]
        const cls = a.match(/\bw-(1\.5|2|2\.5|3)(?=[\s"'`])/)?.[1]
        if (!round || !(w === h && Number(w) <= 12) && !(cls && a.includes(`h-${cls}`))) continue
        const radius = a.match(/borderRadius: '?([^',}]+)/)?.[1].trim()
        look(`${f}:${text.slice(0, m.index).split('\n').length}`, {
          ...Object.fromEntries(Array.from(a.matchAll(/(?:^|\s)(data-[\w-]+)/g), (x) => [x[1], ''])),
          class: (a.match(/className=(?:"([^"]*)"|\{\s*(?:cx\(\s*)?[`']([^`']*))/)?.slice(1).find(Boolean) ?? '').replace(/\s+/g, ' '),
          ...(w || radius ? { style: `${w ? `width: ${w}px; height: ${h}px;` : ''}${radius ? ` border-radius: ${/^\d+$/.test(radius) ? `${radius}px` : radius};` : ''}` } : {}),
        })
      }
      // Stylesheets kept in code: a class of its own with a full circle.
      if (/Css\.ts$/.test(f))
        for (const m of text.matchAll(/([^{}\n]+)\{([^{}]*border-radius: 50%[^{}]*)\}/g)) {
          const px12 = [m[2].match(/(?:^|[ ;])width: (\d+)px/)?.[1], m[2].match(/(?:^|[ ;])height: (\d+)px/)?.[1]]
          const name = m[1].trim().match(/\.([\w-]+)$/)?.[1]
          // The editor's own bullets sit in CodeMirror, which the shapes never enter.
          if (name && !name.startsWith('cm-') && px12[0] === px12[1] && Number(px12[0]) <= 12) look(`${f} .${name}`, { class: name })
        }
    }
    expect(found.length).toBeGreaterThan(40)
    expect(missed).toEqual([])
  })
  it('guard: a rounded rule kept in code or in a component\'s stylesheet names something the shapes reach', () => {
    // The controls and containers are found by a class or an inline style that says radius. A rule here
    // says it in a stylesheet, so its subject has to be in the list by name, or be a button.
    const walk = (dir: string): string[] =>
      readdirSync(join(repo, dir), { withFileTypes: true }).flatMap((e) =>
        e.isDirectory() ? (/^(node_modules|zen-lib|public|Zen)$/.test(e.name) ? [] : walk(`${dir}/${e.name}`)) : /\.(tsx?|css)$/.test(e.name) && !/\.(test|wktest)\./.test(e.name) ? [`${dir}/${e.name}`] : [],
      )
    const files = walk('src/renderer/components').map((f) => [f, read(f).replace(/\/\*[\s\S]*?\*\//g, ' ')] as const)
    const markup = files.filter(([f]) => f.endsWith('.tsx')).map(([, text]) => text).join('\n')
    const missed: string[] = []
    let checked = 0
    for (const [f, source] of files) {
      const named = new Map(Array.from(source.matchAll(/const (\w+) = (?:'([^']*)'|`([^`]*)`)/g), (m) => [m[1], m[2] ?? m[3] ?? '']))
      let text = source
      for (let i = 0; i < 3; i++) text = text.replace(/\$\{(\w+)\}/g, (all, name: string) => named.get(name) ?? all)
      text = text.replace(/\$\{[^{}]*\}/g, 'x')
      for (const m of text.matchAll(/([^{}\n;`]+)\{([^{}]*\bborder-radius:\s*([^;}]+)[^{}]*)\}/g)) {
        const [, selector, body, radius] = m
        // Nothing to shape: no corner, a corner of a few pixels, a dot (above), Terminal, or inside CodeMirror.
        if (/^(0|inherit)\b/.test(radius.trim()) || /(^|, )[1-4]px\)?$/.test(radius.trim()) || Number(body.match(/(?:^|[ ;])width: (\d+)px/)?.[1] ?? 99) <= 12) continue
        if (/data-style="terminal"|CHAMFER_SCOPE|\.cm-/.test(selector) || /::-webkit-|::(before|after)/.test(selector)) continue
        for (const one of selector.split(/,(?![^(]*\))/)) {
          const subject = one.trim().split(/[ >+~]+(?![^([]*[)\]])/).pop() ?? ''
          const names = [...Array.from(subject.matchAll(/\[(data-[\w-]+)/g), (x) => x[1]), ...Array.from(subject.matchAll(/\.([a-z][\w-]*)/g), (x) => `.${x[1]}`)]
          checked++
          const reached =
            /^(button|input|select|textarea|code|kbd|summary)\b/.test(subject) ||
            // The ring round the timeline's radios: only Terminal shows it.
            one.includes('.lv-tl-ring') ||
            names.some((n) => css.includes(n.startsWith('.') ? `${n}` : `[${n}`) || /^\.(lv|ed|pdf|mpc)-/.test(n) || new RegExp(`<(?:button|\\w+[^<>]*role="option")[^<]*?${n.replace('.', '')}`).test(markup))
          if (!reached) missed.push(`${f}: ${one.trim()}`)
        }
      }
    }
    expect(checked).toBeGreaterThan(90)
    expect(missed).toEqual([])
  })
})
