// @vitest-environment jsdom
//
// The What's new dialog draws its controls with the shared UI kit, so the
// radius roles, the Corners setting and Glass's Corner shape reach them, and
// Terminal cuts them like every other dialog's buttons. Only the edges are
// faked: the daemon (`daemon-cli`), Tauri, Markdown and the Garden news card.
//
// Asserted (fail loudly):
//   - ← / →, "Got it" and "Star on GitHub" are the shared Button;
//   - the version chip and the page count are the shared Tag, as written;
//   - the file writes no corner size, font stack or colour fallback of its
//     own: the code chips read the radius role and the code font token;
//   - the radius allowlist no longer lists the file.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn(async () => undefined) }))
vi.mock('../Markdown/Markdown', () => ({ default: ({ children }: { children: string }) => <div>{children}</div> }))
vi.mock('./ZenGardenNewsCard', () => ({ ZenGardenNewsCard: () => null }))
vi.mock('@/lib/brand', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/brand')>()), OFFERS_RELEASE_REPO: true }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'whats_new') {
      return {
        current_version: '9.8.2',
        last_seen_version: '9.8.0',
        has_new: true,
        content: '## 9.8.2 — Second page\n\nNewer `sample` notes.\n\n## 9.8.1 — First page\n\nOlder notes.\n',
      }
    }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async () => ({ ok: true })),
  daemonCliPostQuery: vi.fn(async () => ({ ok: true })),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))

import { act } from 'react'
import { cleanup, render } from '@testing-library/react'
import WhatsNewModal from './WhatsNewModal'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const REPO = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..')
const FILE = 'src/renderer/components/WhatsNewModal/WhatsNewModal.tsx'
const SOURCE = readFileSync(join(REPO, FILE), 'utf8')

afterEach(() => cleanup())

async function open(): Promise<void> {
  render(<WhatsNewModal mode="button-only" />)
  await act(async () => void window.dispatchEvent(new Event('k2:show-whats-new')))
}

function button(label: string): HTMLButtonElement {
  const found = Array.from(document.querySelectorAll('button')).find(
    (b) => b.getAttribute('aria-label') === label || b.textContent?.trim() === label
  )
  if (!found) throw new Error(`no button "${label}"\n${document.body.innerHTML.slice(0, 2000)}`)
  return found
}

function byText(text: string): HTMLElement {
  const found = Array.from(document.querySelectorAll<HTMLElement>('span, div')).find((n) => n.textContent === text && n.children.length === 0)
  if (!found) throw new Error(`no "${text}"\n${document.body.innerHTML.slice(0, 2000)}`)
  return found
}

/** The shared Button's marks: the control cut and its radius role. */
function expectSharedButton(b: HTMLButtonElement): void {
  expect(b.getAttribute('data-k2-chamfer')).toBe('control')
  expect(b.className).toContain('rounded-[var(--radius-field)]')
  expect(b.className).toContain('k2-focus')
}

describe("What's new uses the shared controls", () => {
  it('guard: ← / →, Got it and Star on GitHub are the shared Button, keeping their words', async () => {
    await open()
    const prev = button('Previous version')
    const next = button('Next version')
    expect(prev.textContent).toBe('←')
    expect(next.textContent).toBe('→')
    expectSharedButton(prev)
    expectSharedButton(next)
    expect(prev.disabled).toBe(false)
    expect(next.disabled).toBe(true)
    expectSharedButton(button('Got it'))
    const star = button('Star on GitHub')
    expectSharedButton(star)
    // Primary actions take the accent variant.
    expect(button('Got it').className).toContain('bg-[var(--color-accent-fill)]')
    expect(star.className).toContain('bg-[var(--color-accent-fill)]')
  })

  it('guard: the version chip and the page count are the shared Tag, as written', async () => {
    await open()
    const chip = byText('v9.8.2')
    expect(chip.classList.contains('k2-tag')).toBe(true)
    expect(chip.getAttribute('data-k2-chamfer')).toBe('chip')
    expect(chip.getAttribute('data-case')).toBe('as-written')
    const count = byText('2 / 2')
    expect(count.classList.contains('k2-tag')).toBe(true)
    expect(count.getAttribute('data-case')).toBe('as-written')
  })
})

describe("What's new reads the tokens", () => {
  it('guard: no corner size, font stack or colour fallback written in the file', () => {
    // A number for a corner: CSS, JS style or a Tailwind size.
    expect(SOURCE).not.toMatch(/border-radius:\s*\d/)
    expect(SOURCE).not.toMatch(/borderRadius:\s*['"]?\d/)
    expect(SOURCE).not.toMatch(/\brounded-(?:sm|md|lg|xl|\[\d)/)
    // A font stack instead of --font-ui / --font-display / --font-code.
    expect(SOURCE).not.toMatch(/-apple-system|BlinkMacSystemFont|SF Pro|MesloLGM|Menlo|Monaco|system-ui/)
    // A hex fallback for the accent.
    expect(SOURCE).not.toMatch(/#4a9eff/i)
    expect(SOURCE).not.toMatch(/var\(--color-accent,\s*#/)
  })

  it('guard: the body code chips read the radius role and the code font, like the markdown pane', () => {
    const rule = SOURCE.match(/\.whats-new-body code\s*\{([^}]*)\}/)?.[1] ?? ''
    expect(rule).toContain('font-family: var(--font-code)')
    expect(rule).toContain('border-radius: var(--radius-box)')
  })

  it('guard: the radius allowlist no longer lists the file', () => {
    const allow = JSON.parse(readFileSync(join(REPO, 'styles/radius-allowlist.json'), 'utf8')) as { files: Record<string, unknown> }
    expect(Object.keys(allow.files)).not.toContain(FILE)
  })
})
