// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { useState } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { applyAppZoomForTest, resetAppZoomForTest, setScreenRect, setWindowSize } from '@/test-utils/app-zoom'
import { menuLayerForTrigger, SaveError, SaveNote, SETTING_LIST_ROW_BAND, SETTING_LIST_ROW_HOVER, SETTING_ROW_HINT, SETTING_SERVER_REASON, SettingDropdown, SettingRow, SettingsGroup, SettingsLoadState, useSaveStatus } from './SettingControls'

function triggerUnder(...layers: Array<{ zIndex?: string; position?: string }>): HTMLElement {
  const root = document.createElement('div')
  let parent: HTMLElement = root
  for (const layer of layers) {
    const el = document.createElement('div')
    if (layer.position !== undefined) el.style.position = layer.position
    if (layer.zIndex !== undefined) el.style.zIndex = layer.zIndex
    parent.appendChild(el)
    parent = el
  }
  const trigger = document.createElement('button')
  parent.appendChild(trigger)
  document.body.appendChild(root)
  return trigger
}

function WorkspaceDropdown({ zIndex }: { zIndex: number }) {
  const [value, setValue] = useState('a')
  return (
    <div style={{ position: 'static', zIndex }}>
      <SettingDropdown
        ariaLabel="Workspace"
        value={value}
        onChange={setValue}
        options={[
          { value: 'a', label: 'Alpha' },
          { value: 'b', label: 'Beta' },
        ]}
      />
    </div>
  )
}

afterEach(() => {
  cleanup()
  document.body.replaceChildren()
})

describe('menuLayerForTrigger', () => {
  it('stays at 400 when the highest ancestor is 200', () => {
    const trigger = triggerUnder({ zIndex: '200', position: 'static' })
    expect(menuLayerForTrigger(trigger)).toBe(400)
  })

  it('stays at 400 when no ancestor has a numeric z-index', () => {
    const trigger = triggerUnder()
    expect(menuLayerForTrigger(trigger)).toBe(400)
  })

  it('stays at 400 when 50 is inside 200', () => {
    const trigger = triggerUnder(
      { zIndex: '200', position: 'static' },
      { zIndex: '50', position: 'static' },
    )
    expect(menuLayerForTrigger(trigger)).toBe(400)
  })

  it('opens at 1001 above an ancestor of 1000', () => {
    const trigger = triggerUnder({ zIndex: '1000', position: 'static' })
    expect(menuLayerForTrigger(trigger)).toBe(1001)
  })

  it('opens at 100000 above a static ancestor of 99999', () => {
    const trigger = triggerUnder({ zIndex: '99999', position: 'static' })
    expect(getComputedStyle(trigger.parentElement!).position).toBe('static')
    expect(getComputedStyle(trigger.parentElement!).zIndex).toBe('99999')
    expect(menuLayerForTrigger(trigger)).toBe(100000)
  })

  it('ignores an ancestor whose z-index is auto', () => {
    const onlyAuto = triggerUnder({ zIndex: 'auto', position: 'static' })
    expect(menuLayerForTrigger(onlyAuto)).toBe(400)

    const autoInside = triggerUnder(
      { zIndex: '1000', position: 'static' },
      { zIndex: 'auto', position: 'static' },
    )
    expect(getComputedStyle(autoInside.parentElement!).zIndex).toBe('auto')
    expect(menuLayerForTrigger(autoInside)).toBe(1001)
  })
})

describe('SettingDropdown menu layer', () => {
  it('opens at 400 on document.body under a parent z-index of 200', () => {
    render(<WorkspaceDropdown zIndex={200} />)
    fireEvent.click(screen.getByRole('button', { name: 'Workspace' }))
    const menu = screen.getByTestId('setting-dropdown-menu')
    expect(menu.parentElement).toBe(document.body)
    expect(menu.style.zIndex).toBe('400')
    const box = menu.firstElementChild as HTMLElement
    expect(box.className).toContain('bg-[var(--color-bg)]')
    expect(box.className).not.toContain('--color-bg-surface')
    expect(box.className).not.toContain('--color-bg-elevated')
    expect(menu.getAttribute('style') ?? '').not.toContain('z-index: 9999')
  })

  it('is frosted floating chrome in Glass, and keeps the table\'s material in a Garden', () => {
    render(<WorkspaceDropdown zIndex={0} />)
    fireEvent.click(screen.getByRole('button', { name: 'Workspace' }))
    const box = screen.getByTestId('setting-dropdown-menu').firstElementChild as HTMLElement
    expect(box.getAttribute('data-material')).toBe('frost')
    expect(box.getAttribute('data-float')).toBe('menu')
    cleanup()
    render(<div data-zen-root=""><WorkspaceDropdown zIndex={0} /></div>)
    fireEvent.click(screen.getByRole('button', { name: 'Workspace' }))
    const garden = screen.getByTestId('setting-dropdown-menu').firstElementChild as HTMLElement
    expect(garden.getAttribute('data-material')).not.toBe('frost')
  })
})

describe('Hints', () => {
  it('wrap at a reading measure, in rows and under a group title', () => {
    render(
      <SettingsGroup title="Group" hint="Group hint" card>
        <SettingRow label="Row" hint="Row hint"><span /></SettingRow>
      </SettingsGroup>,
    )
    expect(screen.getByText('Group hint').className).toContain('max-w-[75ch]')
    expect(screen.getByText('Row hint').className).toContain('max-w-[75ch]')
    expect(SETTING_ROW_HINT).toContain('max-w-[75ch]')
  })
})

describe('SettingRow stack', () => {
  it('puts the control under the label and hint, left-aligned, then the row below', () => {
    render(
      <SettingsGroup title="Group" card>
        <SettingRow label="Opens in" hint="Where it opens." testId="row" below={<p>Below</p>} stack>
          <button>Choice</button>
        </SettingRow>
      </SettingsGroup>,
    )
    const row = screen.getByTestId('row')
    const parts = Array.from(row.children).map((el) => el.textContent)
    expect(parts).toEqual(['Opens in', 'Where it opens.', 'Choice', 'Below'])
    const slot = row.querySelector('[data-setting-row-control="stack"]') as HTMLElement
    expect(slot.className).not.toContain('justify-between')
    expect(slot.className).toContain('flex-wrap')
    expect(row.className).toContain('px-4')
  })

  it('a stacked field keeps the shared field width', () => {
    render(
      <SettingRow label="Name" hint="Shown to others." testId="row" field stack>
        <input aria-label="Name" />
      </SettingRow>,
    )
    const slot = screen.getByTestId('row').querySelector('[data-setting-row-control="stack"]') as HTMLElement
    expect(slot.className).toContain('w-60')
  })
})

// Under the app zoom the trigger's rect and the window are window px; the
// menu's fixed top/right are CSS px, which the zoom scales. The voice list's
// device pickers and every Settings dropdown open from here.
describe('SettingDropdown under the app zoom', () => {
  afterEach(() => {
    resetAppZoomForTest()
    setWindowSize(1024, 768)
  })

  for (const z of [1, 1.25, 1.5]) {
    it(`at ${z * 100}%: opens just under the trigger, right edges lined up`, () => {
      setWindowSize(1000, 800)
      applyAppZoomForTest(z)
      render(<WorkspaceDropdown zIndex={1} />)
      const button = screen.getByRole('button', { name: 'Workspace' })
      const wrap = button.parentElement as HTMLElement
      const trig = { left: 700, top: 120 * z, width: 160 * z, height: 28 * z }
      setScreenRect(wrap, trig)
      fireEvent.click(button)
      const menu = screen.getByTestId('setting-dropdown-menu')
      const px = (v: string): number => {
        if (!v.endsWith('px')) throw new Error(`not px: "${v}"`)
        return Number(v.slice(0, -2))
      }
      // On screen: top = top × z; right edge = window − right × z.
      expect(px(menu.style.top) * z).toBeCloseTo(trig.top + trig.height + 2 * z, 5)
      expect(1000 - px(menu.style.right) * z).toBeCloseTo(trig.left + trig.width, 5)
      expect(px(menu.style.minWidth) * z).toBeCloseTo(trig.width, 5)
    })
  }
})

describe('SettingDropdown flip under the app zoom', () => {
  afterEach(() => {
    resetAppZoomForTest()
    setWindowSize(1024, 768)
  })

  it('at 150%, opens up when the menu (CSS px) would not fit below on screen', () => {
    const z = 1.5
    setWindowSize(1000, 800)
    applyAppZoomForTest(z)
    render(<WorkspaceDropdown zIndex={1} />)
    const button = screen.getByRole('button', { name: 'Workspace' })
    // 70 window px below the trigger: room for 46 CSS px, and the two-row
    // menu is about 56 CSS px (84 on screen).
    setScreenRect(button.parentElement as HTMLElement, { left: 700, top: 800 - 70 - 28 * z, width: 160 * z, height: 28 * z })
    fireEvent.click(button)
    const menu = screen.getByTestId('setting-dropdown-menu')
    expect(menu.style.top).toBe('')
    expect(menu.style.bottom).not.toBe('')
  })
})

describe('SettingDropdown Esc (0.46.3)', () => {
  it('Esc closes only the open menu: the Settings panel listener never sees it', () => {
    // Stands in for Settings.tsx: a bubble-phase window listener that
    // closes the panel unless the Esc was claimed (defaultPrevented).
    let panelClosed = 0
    const settingsEsc = (e: KeyboardEvent): void => {
      if (e.key === 'Escape' && !e.defaultPrevented) panelClosed += 1
    }
    window.addEventListener('keydown', settingsEsc)
    try {
      render(<WorkspaceDropdown zIndex={200} />)
      fireEvent.click(screen.getByRole('button', { name: 'Workspace' }))
      expect(screen.getByTestId('setting-dropdown-menu')).toBeTruthy()
      fireEvent.keyDown(screen.getByTestId('setting-dropdown-menu'), { key: 'Escape' })
      expect(screen.queryByTestId('setting-dropdown-menu')).toBeNull()
      expect(panelClosed).toBe(0)
      // With the menu closed, Esc is the panel's again.
      fireEvent.keyDown(document.body, { key: 'Escape' })
      expect(panelClosed).toBe(1)
    } finally {
      window.removeEventListener('keydown', settingsEsc)
    }
  })
})

function SaveHarness({ fail }: { fail?: unknown }): React.JSX.Element {
  const save = useSaveStatus()
  return (
    <>
      <button type="button" onClick={() => (fail === undefined ? save.saved() : save.failed(fail))}>Write</button>
      <SaveNote state={save.state} />
      <SaveError state={save.state} />
    </>
  )
}

describe('Save confirmation', () => {
  it('shows "Saved" by the control for two seconds after a write lands', () => {
    vi.useFakeTimers()
    try {
      render(<SaveHarness />)
      expect(screen.queryByRole('status')).toBeNull()
      fireEvent.click(screen.getByRole('button', { name: 'Write' }))
      expect(screen.getByRole('status').textContent).toBe('Saved')
      act(() => { vi.advanceTimersByTime(1999) })
      expect(screen.getByRole('status')).toBeTruthy()
      act(() => { vi.advanceTimersByTime(1) })
      expect(screen.queryByRole('status')).toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  it('a failed write says why, that nothing changed, and to try again', () => {
    render(<SaveHarness fail={new Error('the server refused.')} />)
    fireEvent.click(screen.getByRole('button', { name: 'Write' }))
    expect(screen.getByRole('alert').textContent).toBe('Couldn\u2019t save: the server refused. Nothing changed; try again.')
    expect(screen.queryByRole('status')).toBeNull()
  })

  it('a failure with no message still says something', () => {
    render(<SaveHarness fail={{}} />)
    fireEvent.click(screen.getByRole('button', { name: 'Write' }))
    expect(screen.getByRole('alert').textContent).toContain('K2 couldn\u2019t reach this server')
  })
})

describe('SettingsLoadState', () => {
  afterEach(cleanup)
  it('an error is an alert with the plain line first and the reason after', () => {
    render(<SettingsLoadState kind="error" title={"Couldn\u2019t load your domains"} detail="database is locked." action={<button>Try again</button>}>Check this server is running.</SettingsLoadState>)
    const el = screen.getByRole('alert')
    expect(el.textContent).toBe('Couldn\u2019t load your domainsCheck this server is running.The server said: database is locked.Try again')
  })
  it("the server's reason is a quieter line than the plain line above it", () => {
    render(<SettingsLoadState kind="error" title="Couldn\u2019t load" detail="database is locked">Check this server is running.</SettingsLoadState>)
    const plain = screen.getByText('Check this server is running.')
    const reason = screen.getByText('The server said: database is locked.')
    expect(plain.className).toContain('text-[var(--color-text-secondary)]')
    expect(reason.className).toContain('type-hint')
    expect(reason.className).toContain('text-[var(--color-text-muted)]')
    expect(reason.className).not.toContain('text-[var(--color-text-secondary)]')
    expect(SETTING_SERVER_REASON).toBe(reason.className)
  })
  it('loading is a busy status; empty is a status with no reason line', () => {
    const { unmount } = render(<SettingsLoadState kind="loading" title="Loading\u2026" />)
    expect(screen.getByRole('status').getAttribute('aria-busy')).toBe('true')
    unmount()
    render(<SettingsLoadState kind="empty" title="No domains yet" detail="  " />)
    expect(screen.getByRole('status').textContent).toBe('No domains yet')
  })
  it('stands in for a card group under the same title', () => {
    const { unmount } = render(
      <SettingsGroup title="Domains" card state={<SettingsLoadState kind="loading" title={"Loading\u2026"} />}>
        <div>row</div>
      </SettingsGroup>,
    )
    expect(screen.getByText('Domains')).toBeTruthy()
    expect(screen.getByRole('status').textContent).toBe('Loading\u2026')
    expect(screen.queryByText('row')).toBeNull()
    unmount()
    render(<SettingsGroup title="Domains" card><div>row</div></SettingsGroup>)
    expect(screen.getByText('row')).toBeTruthy()
  })
})

// A card group rounds (Glass) or cuts (Terminal) its corners but doesn't clip
// its rows: a row can hold an inline menu or popover that hangs past the card.
// So in Glass the rows that reach the card's edge take its inner curve, and a
// hovered or selected row's band follows the curve instead of painting square
// past it. The card carries a marker so the rule reaches only Settings cards.
describe('Card rows follow the card’s corners', () => {
  const overrides = readFileSync(join(__dirname, '..', '..', '..', '..', '..', 'styles/glass/overrides.css'), 'utf8')
  const rules = Array.from(
    overrides.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{}]+)\{([^}]*)\}/g),
    (m) => ({ selectors: m[1].split(',').map((s) => s.trim()), body: m[2] }),
  )
  const bodyFor = (selector: string): string =>
    rules.filter((r) => r.selectors.includes(selector)).map((r) => r.body).join('')
  const inner = 'calc\\(var\\(--radius-box\\) - var\\(--tile-edge-width\\)\\)'
  const G = '[data-style="glass"] [data-settings-card]'
  const NOT_ZEN = ':not([data-zen-root] *)'

  it('a card group’s card carries the marker, with its rows straight inside', () => {
    render(
      <SettingsGroup title="Tokens" card testId="tokens">
        <div data-testid="first-row">first</div>
        <div data-testid="last-row">last</div>
      </SettingsGroup>,
    )
    const card = screen.getByTestId('tokens').querySelector('[data-settings-card]') as HTMLElement
    expect(card).toBeTruthy()
    expect(card.getAttribute('data-material')).toBe('tile')
    expect(screen.getByTestId('first-row').parentElement).toBe(card)
    expect(screen.getByTestId('last-row').parentElement).toBe(card)
  })

  it('a group without a card, and a card group’s load state, carry no marker', () => {
    const { container, unmount } = render(<SettingsGroup title="Plain"><div>row</div></SettingsGroup>)
    expect(container.querySelector('[data-settings-card]')).toBeNull()
    unmount()
    const { container: c2 } = render(
      <SettingsGroup title="Loading" card state={<SettingsLoadState kind="loading" title="Loading" />}><div>row</div></SettingsGroup>,
    )
    expect(c2.querySelector('[data-settings-card]')).toBeNull()
  })

  it('the band rows carry the class the rule reaches through a list', () => {
    expect(SETTING_LIST_ROW_HOVER.split(/\s+/)).toContain('k2-row-band')
    expect(SETTING_LIST_ROW_BAND.split(/\s+/)).toContain('k2-row-band')
  })

  it('Glass rounds the first row’s top corners to the card’s inner curve, a list’s first band row too', () => {
    for (const sel of [
      `${G} > :first-child${NOT_ZEN}`,
      `${G} > :first-child > .k2-row-band:first-child${NOT_ZEN}`,
      `${G} > :first-child > :first-child > .k2-row-band:first-child${NOT_ZEN}`,
    ]) {
      const body = bodyFor(sel)
      expect(body, sel).toMatch(new RegExp(`border-top-left-radius:\\s*${inner}`))
      expect(body, sel).toMatch(new RegExp(`border-top-right-radius:\\s*${inner}`))
    }
  })

  it('and the last row’s bottom corners', () => {
    for (const sel of [
      `${G} > :last-child${NOT_ZEN}`,
      `${G} > :last-child > .k2-row-band:last-child${NOT_ZEN}`,
      `${G} > :last-child > :last-child > .k2-row-band:last-child${NOT_ZEN}`,
    ]) {
      const body = bodyFor(sel)
      expect(body, sel).toMatch(new RegExp(`border-bottom-left-radius:\\s*${inner}`))
      expect(body, sel).toMatch(new RegExp(`border-bottom-right-radius:\\s*${inner}`))
    }
  })

  it('never clips the card or its rows, so a menu inside a row still hangs past', () => {
    const bodies = rules.filter((r) => r.selectors.some((s) => s.startsWith(G))).map((r) => r.body).join('')
    expect(bodies).not.toMatch(/overflow|clip-path|mask/)
  })
})
