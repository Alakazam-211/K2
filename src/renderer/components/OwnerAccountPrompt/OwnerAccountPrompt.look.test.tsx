// @vitest-environment jsdom
// How the new account form looks: every text field is the shared <Input>
// (its 3:1 edge, readable hint, Terminal cut and focus ring), the colour row
// follows, and the first field has the focus when the form opens. Fields are
// found by place, not by label: the words have their own tests.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/lib/window-chrome', () => ({ getWindowLabel: () => 'main' }))
vi.mock('@/kessel/server-scope', async (orig) => ({
  ...(await orig<typeof import('@/kessel/server-scope')>()),
  primaryScope: () => ({ isRemote: false, label: 'This computer' }),
}))
vi.mock('@/lib/person-pictures', () => ({ usePersonPicture: () => null }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'owner/account-prompt') return { ok: true, show: true, mode: 'create', candidates: [], preselect: null }
    if (route === 'people/color') return { ok: true, palette: [], person: 'owner', color: '#8c62c4', chosen: null, colors: {} }
    throw new Error(`unexpected route ${route}`)
  }),
  daemonCliPost: vi.fn(),
}))

import { cleanup, render, screen } from '@testing-library/react'
import OwnerAccountPrompt from './OwnerAccountPrompt'

afterEach(cleanup)

const EDGE = 'border-[var(--color-control-edge)]'
const HINT = 'placeholder:text-[var(--color-text-muted)]'

async function form(): Promise<{ text: HTMLInputElement[]; well: HTMLElement; auto: HTMLElement; hex: HTMLElement }> {
  render(<OwnerAccountPrompt />)
  const el = await screen.findByTestId('owner-account-create')
  const well = await screen.findByTestId('person-color-well')
  return {
    text: [...el.querySelectorAll<HTMLInputElement>('input:not([type="color"])')],
    well,
    auto: screen.getByTestId('person-color-auto'),
    hex: screen.getByTestId('person-color-hex'),
  }
}

describe('the new account form', () => {
  it('guard: every text field is the shared field, the colour code too', async () => {
    const { text, hex } = await form()
    expect(text).toHaveLength(6)
    expect(text).toContain(hex)
    for (const el of text) {
      expect([...el.classList], el.outerHTML).toEqual(expect.arrayContaining(['k2-focus', EDGE, HINT]))
      expect(el.dataset.k2Chamfer).toBe('control')
    }
  })

  it('guard: the first field has the focus when the form opens', async () => {
    const { text } = await form()
    expect(document.activeElement).toBe(text[0])
  })

  it('guard: the colour code is in the app’s font', async () => {
    const { hex } = await form()
    expect(hex.className).not.toContain('font-mono')
  })

  it('guard: Automatic and the colour well are cut in Terminal, and Automatic has a focus ring', async () => {
    const { auto, well } = await form()
    expect(auto.dataset.k2Chamfer).toBe('control')
    expect(auto.classList).toContain('k2-focus')
    expect(well.dataset.k2Chamfer).toBe('control')
    expect(well.classList).toContain(EDGE)
  })

  it('guard: in a low window the words and fields scroll and the button stays in view', async () => {
    const { text } = await form()
    const dialog = screen.getByTestId('owner-account-prompt')
    expect(dialog.style.maxHeight).toBe('calc(var(--k2-vh) - 32px)')
    const list = dialog.querySelector('[data-scroll-edges-list]')
    for (const el of [...text, dialog.querySelector('h2')]) expect(list?.contains(el)).toBe(true)
    expect(list?.contains(dialog.querySelector('button[type="submit"]'))).toBe(false)
  })

  it('guard: Terminal’s cut well keeps its edge and focus ring clear of the swatch', () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '../../globals.css'), 'utf8')
    const at = css.indexOf('.k2-color-well[data-k2-chamfer]:not([data-zen-root] *, [data-k2-thread-zen] *)::-webkit-color-swatch {')
    expect(at).toBeGreaterThan(0)
    const body = css.slice(at, css.indexOf('}', at))
    expect(body).toContain('--k2-well-in: calc(var(--k2-ch-w) - 1px)')
    expect(body).toContain('clip-path: polygon(')
  })
})
