// The light on a button filled with the accent or with red (Glass). One rule in styles/glass/overrides.css
// draws it from three tokens. Filled and you press it: lit. It
// only tells you something: flat. These pin the rule, its tokens, where it
// stops (other styles, Gardens), and that every accent-filled button in the
// source is one or the other.
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import postcss, { type AtRule, type Rule } from 'postcss'
import { describe, expect, it } from 'vitest'
import { readNativeRules } from '../test-utils/squircle-pick'

const repo = join(__dirname, '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')
const glass = postcss.parse(read('styles/glass/overrides.css'))
const tokens = (style: string): Record<string, { $value: string }> => JSON.parse(read(`styles/${style}/tokens.json`)).accent

/** What the light is on. Each is a plain selector of its own in the rule. */
const LIT = [
  String.raw`button.bg-\[var\(--color-accent-fill\)\]:not([data-accent-picked])`,
  String.raw`button.bg-\[var\(--color-accent\)\]:not([data-accent-picked])`,
  '[data-zen-send]:enabled',
  '.lv-mon-btn[data-primary]',
  '[data-card-primary]',
  String.raw`button.bg-\[var\(--color-danger\)\]`,
  String.raw`button.bg-\[var\(--color-status-error\)\]`,
  String.raw`button.bg-\[var\(--color-danger-muted\)\]`,
  '[data-card-danger]',
  '[data-dialog-action="main"]',
]

const rules: Rule[] = []
glass.walkRules((r) => {
  if (/k2-accent-light|accent-light-width|#accent-light/.test(r.toString())) rules.push(r)
})
const decls = (r: Rule): Record<string, string> => Object.fromEntries(r.nodes.flatMap((n) => (n.type === 'decl' ? [[n.prop, n.value.replace(/\s+/g, ' ')]] : [])))
const band = rules.filter((r) => r.selector.includes('::after') && r.parent?.type === 'root')
const hosts = rules.filter((r) => decls(r)['--ring-field'] !== undefined)

describe('the light on an accent button', () => {
  it('guard: Glass has the values the phone has, under the same names, and every other style turns it off', () => {
    expect(Object.fromEntries(Object.entries(tokens('glass')).map(([k, v]) => [k, v.$value]))).toEqual({ 'light-width': '1.5px', 'light-top': 'rgba(255, 255, 255, 0.34)', 'light-end': '55%' })
    for (const s of readdirSync(join(repo, 'styles'), { withFileTypes: true }).filter((e) => e.isDirectory() && e.name !== 'glass'))
      expect([s.name, tokens(s.name)['light-width'].$value, tokens(s.name)['light-top'].$value]).toEqual([s.name, '0px', 'transparent'])
    const css = read('src/renderer/styles.generated.css')
    for (const line of ['--accent-light-width: 1.5px;', '--accent-light-top: rgba(255, 255, 255, 0.34);', '--accent-light-end: 55%;']) expect([line, css.includes(line)]).toEqual([line, true])
  })

  it('guard: one rule draws it, from the tokens alone', () => {
    expect(band.length).toBe(1)
    const d = decls(band[0])
    expect(d['box-shadow']).toBe('var(--k2-accent-light-band)')
    const bands = rules.flatMap((r) => decls(r)['--k2-accent-light-band'] ?? [])
    expect(bands[0]).toBe('inset 0 0 0 var(--accent-light-width) var(--accent-light-top)')
    // At normal resolution, whole dots: the same width and colour, shared by two rings.
    expect([bands.length, bands[1].match(/var\(--accent-light-(width|top)\)/g)?.length]).toEqual([2, 4])
    for (const mask of ['mask-image', '-webkit-mask-image']) expect(d[mask]).toBe('linear-gradient(to bottom, #000, transparent var(--accent-light-end))')
    // It can't move or cover anything: out of the flow, and it takes no clicks.
    expect([d.position, d['pointer-events'], d['border-radius']]).toEqual(['absolute', 'none', 'inherit'])
    // It is the layer the true curve's edge patch uses, so it undoes the patch.
    expect([d.border, d['clip-path'], d.inset]).toEqual(['0', 'none', 'calc(-1 * var(--k2-accent-light-out))'])
    expect(band[0].selectors.every((s) => s.includes(':not(#accent-light #over-the-edge-patch)'))).toBe(true)
    // No value of the light's own anywhere else in the sheet.
    expect(read('styles/glass/overrides.css').replace(/\/\*[\s\S]*?\*\//g, '')).not.toMatch(/0\.34\)/)
  })

  it('guard: the band, the positioned box and the light it replaces name the same buttons, in Glass, never in a Garden', () => {
    const layered = [] as Rule[]
    glass.walkAtRules('layer', (a: AtRule) => a.walkRules((r) => void (r.selector.includes('[data-card-primary]') && layered.push(r))))
    expect([band.length, hosts.length, layered.length]).toEqual([1, 1, 1])
    const subject = (s: string): string =>
      s
        .replace(/^\[data-style="glass"\] /, '')
        .replace('::after', '')
        .replace(':not([data-k2-focus]:focus-visible)', '')
        .replace(':not(#accent-light #over-the-edge-patch)', '')
        .replace(':not([data-zen-root] *)', '')
    for (const r of [band[0], hosts[0], layered[0]]) {
      expect(r.selectors.map(subject)).toEqual(LIT)
      for (const s of r.selectors) expect([s, s.startsWith('[data-style="glass"] '), s.includes('[data-zen-root] *')]).toEqual([s, true, true])
    }
    // A button that draws its keyboard ring on ::after shows the ring there.
    expect(band[0].selectors.every((s) => s.includes(':not([data-k2-focus]:focus-visible)'))).toBe(true)
    // The old light goes; no shadow is added.
    expect(decls(hosts[0])).toEqual({ '--ring-field': '0 0 #0000', '--tile-sheen': '0 0 #0000', '--k2-accent-light-out': '0px' })
  })

  it('guard: where corners are native squircles the band takes the button\'s corner', () => {
    const sheet = readNativeRules(read('src/renderer/corners-squircle.css'))
    const rule = /:where\(([^{}]*\[data-card-primary\][^{}]*)\):where\([^{}]*::after \{\s*corner-shape: inherit;/.exec(sheet)
    expect(rule?.[1]).toBe('button[class~="bg-[var(--color-accent-fill)]"], button[class~="bg-[var(--color-accent)]"], [data-zen-send], .lv-mon-btn[data-primary], [data-card-primary], button[class~="bg-[var(--color-danger)]"], button[class~="bg-[var(--color-status-error)]"], button[class~="bg-[var(--color-danger-muted)]"], [data-card-danger], [data-dialog-action="main"]')
  })

  it('guard: every button that takes the accent only while it is picked says so, and no other does', () => {
    const files: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(join(repo, dir), { withFileTypes: true })) {
        const p = `${dir}/${e.name}`
        if (e.isDirectory()) walk(p)
        else if (/\.tsx$/.test(e.name) && !/test\.tsx$/.test(e.name)) files.push(p)
      }
    }
    walk('src/renderer/components')
    // A conditional accent that is an action: Create, grey until it can.
    const ACTION = ['src/renderer/components/Sidebar/WorktreeDialog.tsx']
    const fill = /(?<![\w:-])bg-\[var\(--color-accent(?:-fill)?\)\](?![\w/])/
    const wrong: string[] = []
    let picked = 0
    let lit = 0
    for (const f of files) {
      if (f.includes('/components/Zen/')) continue
      for (const m of read(f).matchAll(/<button\b((?:=>|[^>])*)>/g)) {
        if (!fill.test(m[1])) continue
        const choice = new RegExp(`\\?\\s*'[^']*${fill.source}`).test(m[1]) && !ACTION.includes(f)
        const marked = m[1].includes('data-accent-picked')
        if (choice) picked++
        else lit++
        if (choice !== marked) wrong.push(`${f}: ${m[1].trim().slice(0, 90)}`)
      }
    }
    expect(wrong).toEqual([])
    expect([picked, lit > 20]).toEqual([15, true])
  })

  it('guard: every red fill in the source is a button that is lit, or something that only tells you', () => {
    const files: string[] = []
    const walk = (dir: string): void => {
      for (const e of readdirSync(join(repo, dir), { withFileTypes: true })) {
        const p = `${dir}/${e.name}`
        if (e.isDirectory()) walk(p)
        else if (/\.tsx?$/.test(e.name) && !/test\.tsx?$/.test(e.name)) files.push(p)
      }
    }
    walk('src/renderer/components')
    // A solid red fill at rest: not a wash (color-mix), not on hover only.
    const fill = /(?<![\w:-])bg-\[var\(--color-(danger|danger-muted|status-error)\)\](?![\w/])/
    const buttons: string[] = []
    const rest: string[] = []
    for (const f of files) {
      if (f.includes('/components/Zen/')) continue
      const text = read(f)
      const inTags = Array.from(text.matchAll(/<button\b((?:=>|[^>])*)>/g), (m) => m[1]).filter((a) => fill.test(a)).length
      const all = text.split('\n').filter((l) => fill.test(l)).length
      const name = f.replace('src/renderer/components/', '')
      if (inTags) buttons.push(name)
      if (all > inTags) rest.push(name)
    }
    expect(buttons.sort()).toEqual(['AgentCloseDialog/AgentCloseDialog.tsx', 'RemoveWorkspaceDialog/RemoveWorkspaceDialog.tsx'])
    // Through a name: the shared Button and Hang up are lit by the class; the others are dots.
    expect(rest.sort()).toEqual([
      'Settings/sections/AccessAuditSection.tsx',
      'Settings/sections/ConnectionsParts.tsx',
      'Settings/sections/JobsSection.tsx',
      'Settings/sections/MailReaderLogSection.tsx',
      'Settings/sections/WakeSchedulerSection.tsx',
      'Settings/sections/apps-ui.tsx',
      'Settings/sections/usage/UsageActivity.tsx',
      'Voice/CallControls.tsx',
      'Voice/RecordingBadge.tsx',
      'WorkspacePanel/AppsSection.tsx',
      'WorkspacePanel/UrlsPortsSection.tsx',
      'ui/Button.tsx',
    ])
    // A quiet red button only fills on hover: its class is a hover class, which the rule never names.
    expect(read('styles/glass/overrides.css')).not.toMatch(/hover\\:bg-/)
  })
})
