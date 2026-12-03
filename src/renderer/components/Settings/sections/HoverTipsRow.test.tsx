// @vitest-environment jsdom
// Settings → General → This computer → "Show hover tips": on by default,
// this install's localStorage only; off hides `title` hover tips app-wide
// (lib/tip.ts).
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { HoverTipsRow, HOVER_TIPS_LABEL } from './HoverTipsRow'
import {
  LS_SHOW_HOVER_TIPS,
  followHoverTipsAcrossWindows,
  readShowHoverTips,
  useHoverTipsStore,
  writeShowHoverTips,
} from '@/stores/hover-tips'

let uninstall: (() => void) | null = null

beforeEach(() => {
  localStorage.removeItem(LS_SHOW_HOVER_TIPS)
  useHoverTipsStore.setState({ shown: readShowHoverTips() })
})

afterEach(() => {
  uninstall?.()
  uninstall = null
  cleanup()
  vi.restoreAllMocks()
  localStorage.removeItem(LS_SHOW_HOVER_TIPS)
  useHoverTipsStore.setState({ shown: true })
})

describe('hover tips setting storage', () => {
  it('is on when unset, and only "0" means off', () => {
    expect(readShowHoverTips()).toBe(true)
    localStorage.setItem(LS_SHOW_HOVER_TIPS, 'false')
    expect(readShowHoverTips()).toBe(true)
    localStorage.setItem(LS_SHOW_HOVER_TIPS, '0')
    expect(readShowHoverTips()).toBe(false)
  })

  it('round-trips on this install, and on clears the key', () => {
    writeShowHoverTips(false)
    expect(localStorage.getItem(LS_SHOW_HOVER_TIPS)).toBe('0')
    writeShowHoverTips(true)
    expect(localStorage.getItem(LS_SHOW_HOVER_TIPS)).toBeNull()
  })

  it('a blocked store reads as on, and a blocked write still flips it for this session', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('blocked')
    })
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('blocked')
    })
    expect(readShowHoverTips()).toBe(true)
    act(() => useHoverTipsStore.getState().setShown(false))
    expect(useHoverTipsStore.getState().shown).toBe(false)
  })
})

describe('followHoverTipsAcrossWindows', () => {
  it("follows another window's change through the storage event, and stops when undone", () => {
    uninstall = followHoverTipsAcrossWindows()
    localStorage.setItem(LS_SHOW_HOVER_TIPS, '0')
    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: LS_SHOW_HOVER_TIPS, newValue: '0' }))
    })
    expect(useHoverTipsStore.getState().shown).toBe(false)
    uninstall()
    uninstall = null
    localStorage.removeItem(LS_SHOW_HOVER_TIPS)
    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: LS_SHOW_HOVER_TIPS, newValue: null }))
    })
    expect(useHoverTipsStore.getState().shown).toBe(false)
  })

  it('ignores other keys', () => {
    uninstall = followHoverTipsAcrossWindows()
    localStorage.setItem(LS_SHOW_HOVER_TIPS, '0')
    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: 'k2.somethingElse', newValue: '1' }))
    })
    expect(useHoverTipsStore.getState().shown).toBe(true)
  })
})

describe('HoverTipsRow', () => {
  it('shows the label, starts on, and the switch turns it off and on', () => {
    render(<HoverTipsRow />)
    const sw = screen.getByRole('switch', { name: HOVER_TIPS_LABEL })
    expect(sw.getAttribute('aria-checked')).toBe('true')
    act(() => {
      fireEvent.click(sw)
    })
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(useHoverTipsStore.getState().shown).toBe(false)
    expect(localStorage.getItem(LS_SHOW_HOVER_TIPS)).toBe('0')
    act(() => {
      fireEvent.click(sw)
    })
    expect(sw.getAttribute('aria-checked')).toBe('true')
    expect(localStorage.getItem(LS_SHOW_HOVER_TIPS)).toBeNull()
  })

  it('sits under This computer on Settings → General, with a search entry, and the entry follows other windows', () => {
    const src = readFileSync(join(__dirname, 'GeneralSection.tsx'), 'utf8')
    const body = src.slice(src.indexOf('function GeneralTab('))
    const card = body.indexOf('title="This computer"')
    const row = body.indexOf('<HoverTipsRow />')
    expect(card).toBeGreaterThan(0)
    expect(row).toBeGreaterThan(card)
    expect(src).toContain("{ id: 'general.hover-tips', section: 'general', group: 'Server', label: 'Show hover tips'")
    render(<HoverTipsRow />)
    expect(document.querySelector('[data-settings-id="general.hover-tips"]')).not.toBeNull()
    const entry = readFileSync(join(__dirname, '../../../index.tsx'), 'utf8')
    expect(entry).toMatch(/^followHoverTipsAcrossWindows\(\)$/m)
  })
})
