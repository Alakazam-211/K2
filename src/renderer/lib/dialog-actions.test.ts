// The last row of a dialog or a small form built by hand (styles/glass/overrides.css,
// `data-dialog-action`): Terminal's own block in the text colour, and in Glass
// the shared Button's look.
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, it } from 'vitest'

const repo = join(__dirname, '..', '..', '..')
const read = (p: string): string => readFileSync(join(repo, p), 'utf8')
const sources = (dir: string): string[] =>
  readdirSync(join(repo, dir), { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? sources(`${dir}/${e.name}`) : /\.tsx$/.test(e.name) && !/test\.tsx$/.test(e.name) ? [`${dir}/${e.name}`] : []))

it('guard: no button is a block in the text colour without the Glass look, or painted where Glass can’t reach', () => {
  const bare: string[] = []
  let marked = 0
  for (const f of sources('src/renderer/components')) {
    for (const [tag] of read(f).matchAll(/<button\b(?:=>|[^>])*>/g)) {
      // An inline fill beats every rule of a style.
      if (/background(?:Color)?:\s*['"`]var\(--color-(?:accent|danger|status-error|text-primary)/.test(tag)) bare.push(`${f}, inline`)
      if (!/(?<![\w:-])bg-\[var\(--color-text-primary\)\]/.test(tag)) continue
      if (tag.includes('data-dialog-action="main"')) marked++
      else bare.push(f)
    }
  }
  expect(bare).toEqual([])
  expect(marked).toBe(8)
})

it('guard: in Glass they take the shared Button’s colours and corner, at their own size, never in a Garden', () => {
  const css = read('styles/glass/overrides.css')
  const rule = (what: string): string => {
    const at = css.indexOf(`[data-style="glass"] button[data-dialog-action${what}]:not([data-zen-root] *) {`)
    expect(at, what).toBeGreaterThan(-1)
    return css.slice(at, css.indexOf('}', at))
  }
  const button = read('src/renderer/components/ui/Button.tsx')
  expect(rule('')).toContain('border-radius: var(--radius-field)')
  for (const [what, tokens] of [['="main"', ['accent-fill', 'on-accent']], ['="danger"', ['danger-muted', 'on-danger']]] as const) {
    for (const t of tokens) expect([what, rule(what).includes(`var(--color-${t})`), button.includes(`var(--color-${t})`)]).toEqual([what, true, true])
  }
  expect(rule('="cancel"')).toContain('border-color: var(--color-control-edge)')
  // Drawn once: by its own border, or inside where it has none.
  expect(css).toContain('[data-style="glass"] button[data-dialog-action="cancel"]:not(.border):not([data-zen-root] *) { box-shadow: inset 0 0 0 1px var(--color-control-edge); }')
  for (const what of ['', '="main"', '="danger"', '="cancel"']) expect(rule(what)).not.toMatch(/padding|border:|border-width|height|margin/)
})

it('guard: a dialog’s hand-built Cancel takes the shared quiet button’s look in Glass', () => {
  // A button whose whole text is Cancel, Close, Skip or Not now. Garden widgets
  // theme themselves and stay out.
  const bare = new Map<string, number>()
  for (const f of sources('src/renderer/components')) {
    if (f.includes('/Zen/widgets/')) continue
    for (const [tag] of read(f).matchAll(/<button\b(?:=>|[^>])*>\s*(?:Cancel|Close|Skip|Not now)\s*<\/button>/g)) {
      if (!tag.includes('data-dialog-action="cancel"')) bare.set(f.replace('src/renderer/components/', ''), (bare.get(f.replace('src/renderer/components/', '')) ?? 0) + 1)
    }
  }
  // Not yet moved, each that many times. The list may only shrink. Two are not a
  // dialog's Cancel and stay as they are: VoicePopover's steps back from a
  // confirm inside the popover, beside a "Leave and join" of the same plain
  // look, and AddConnectionPicker's un-picks a row inside the picker, beside a
  // plain Connect; a quiet button there would outweigh the action it sits by.
  const WAITING = new Map([
    ['Changes/ChangesNotesList.tsx', 1],
    ['HomeChat/HomeChatCall.tsx', 1],
    ['PasswordRotationStep.tsx', 1],
    ['Presence/PresenceKickButton.tsx', 1],
    ['SessionView/GitAccessSetupForm.tsx', 1],
    ['SessionView/PermissionReveal.tsx', 1],
    ['SessionView/SecretCard.tsx', 1],
    ['SessionView/WorkspaceApiKeyForm.tsx', 1],
    ['Settings/sections/AddConnectionPicker.tsx', 1],
    ['Settings/sections/DataSourceConfirm.tsx', 1],
    ['Settings/sections/DataSourceReview.tsx', 1],
    ['Settings/sections/DataSourceTriggers.tsx', 1],
    ['Settings/sections/SimulateDialog.tsx', 1],
    ['SetupChecklist/SetupChecklist.tsx', 1],
    ['TransferProgress/TransferProgress.tsx', 1],
    ['Voice/VideoDemo.tsx', 1],
    ['Voice/VideoStage.tsx', 1],
    ['Voice/VoicePopover.tsx', 1],
    ['WorkspacePanel/SitePinForm.tsx', 1],
  ])
  const over = [...bare].filter(([f, n]) => n > (WAITING.get(f) ?? 0))
  const under = [...WAITING].filter(([f, n]) => (bare.get(f) ?? 0) < n)
  expect(over, 'a new hand-built Cancel: add data-dialog-action="cancel", or use the shared Button').toEqual([])
  expect(under, 'fewer than listed: lower the count in WAITING (or drop the row)').toEqual([])
  // Where it has no padding of its own, Glass gives it the shared Button's small one.
  expect(read('styles/glass/overrides.css')).toContain('[data-style="glass"] button[data-dialog-action="cancel"]:not([class*="px-"]):not([data-zen-root] *) { padding: 0.25rem 0.75rem; }')
})
