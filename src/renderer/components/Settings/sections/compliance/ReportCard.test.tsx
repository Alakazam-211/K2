// @vitest-environment jsdom
// Settings → Logs → Compliance, the SOC 2 report card. Every test renders
// the dev fixtures through the fixture client: no daemon, no network.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

import { ReportCard, DEPTH_INDENT, rowColumns } from './ReportCard'
import { STATUS_SLOT_PX } from '@/components/AgentStatus/StatusGlyphs'
import { COMPLIANCE_STATUS_COLOR, COMPLIANCE_STATUS_TEXT_COLOR } from '@/components/AgentStatus/ComplianceStatusGlyphs'
import {
  COMPLIANCE_FIXTURE_NAMES,
  fixtureComplianceClient,
  loadComplianceFixture,
  type ComplianceFixture,
  type ComplianceFixtureName,
} from './compliance-fixtures'
import type { ComplianceClient, ComplianceStatus } from './compliance-api'
import { useComplianceLocation } from './compliance-location'
import { COMPLIANCE_BANNER, MEMBER_HEADER, MEMBER_NO_AGENTS, MEMBER_NO_AGENTS_TITLE, STATUS_MEANING, ownerLabelText, staleLine } from './compliance-copy'
import { whenWithAge } from './EvidenceDrawer'
import { useConnectHostStore } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'

const THEMES = ['terminal', 'glass'] as const
const STATUSES: ComplianceStatus[] = ['pass', 'gap', 'unknown']

function setTheme(theme: (typeof THEMES)[number]): void {
  document.documentElement.setAttribute('data-style', theme)
}

async function show(source: ComplianceFixtureName | ComplianceFixture, client?: ComplianceClient): Promise<HTMLElement> {
  const c = client ?? fixtureComplianceClient(source)
  const { container } = render(<ReportCard client={c} />)
  await screen.findByTestId('compliance-heading')
  return container
}

/** Open every row that opens, by its disclosure button, until none is left closed. */
function expandAll(): void {
  for (let guard = 0; guard < 50; guard++) {
    const closed = Array.from(document.querySelectorAll<HTMLElement>('[data-compliance-row] button[aria-expanded="false"]'))
    if (closed.length === 0) return
    for (const button of closed) fireEvent.click(button)
  }
  throw new Error('rows kept closing')
}

function rows(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-compliance-row]'))
}

function line(row: HTMLElement): HTMLElement {
  const l = row.querySelector<HTMLElement>(':scope > [data-row-line]')
  if (!l) throw new Error('row without its line')
  return l
}

beforeEach(() => {
  cleanup()
  useComplianceLocation.setState({ href: 'compliance' })
  useConnectHostStore.setState({ activeHost: 'local' })
  setTheme('terminal')
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

describe('status glyphs', () => {
  it.each(THEMES)('pass, gap and unknown each draw their own SVG at STATUS_SLOT_PX (%s)', async (theme) => {
    setTheme(theme)
    const container = await show('expected-current-build')
    expandAll()
    const tree = screen.getByTestId('compliance-tree')
    for (const status of STATUSES) {
      const glyphs = tree.querySelectorAll<SVGElement>(`svg[data-compliance-glyph="${status}"]`)
      expect(glyphs.length, status).toBeGreaterThan(0)
      for (const g of glyphs) {
        expect(g.getAttribute('width')).toBe(String(STATUS_SLOT_PX))
        expect(g.getAttribute('height')).toBe(String(STATUS_SLOT_PX))
        expect(g.style.color).toBe(COMPLIANCE_STATUS_COLOR[status])
      }
      const g = glyphs[0]
      if (status === 'pass') {
        expect(g.querySelector('circle[data-glyph-shape="circle"][data-glyph-fill="filled"]')).not.toBeNull()
        expect(g.querySelector('[data-glyph-mark="tick"]')).not.toBeNull()
      } else if (status === 'gap') {
        expect(g.querySelector('[data-glyph-shape="triangle"][data-glyph-fill="filled"]')).not.toBeNull()
        expect(g.querySelector('[data-glyph-mark="bang"]')).not.toBeNull()
      } else {
        const ring = g.querySelector('circle[data-glyph-shape="circle"][data-glyph-fill="hollow"]')
        expect(ring).not.toBeNull()
        expect(ring!.getAttribute('fill')).toBe('none')
        expect(ring!.getAttribute('stroke-dasharray')).toBeTruthy()
        expect(g.querySelector('[data-glyph-mark="question"]')).not.toBeNull()
      }
    }
    // A shape takes the status colour itself: a shape needs only 3:1.
    expect(COMPLIANCE_STATUS_COLOR).toEqual({
      pass: 'var(--color-status-ok)',
      gap: 'var(--color-status-warn-amber)',
      unknown: 'var(--color-text-muted)',
    })
    // The word takes the same hue's -soft ink: text needs 4.5:1, which the
    // base ok and amber miss on the light palettes.
    expect(COMPLIANCE_STATUS_TEXT_COLOR).toEqual({
      pass: 'var(--color-status-ok-soft)',
      gap: 'var(--color-status-warn-amber-soft)',
      unknown: 'var(--color-text-muted)',
    })
    // Gap is amber, never red; the agent StatusGlyph set isn't on the card.
    expect(container.innerHTML).not.toContain('--color-status-error')
    expect(container.querySelector('[data-status-shape]')).toBeNull()
  })

  it('draws the same shapes in Terminal and Glass', async () => {
    const shapes: Record<string, Record<string, string>> = {}
    for (const theme of THEMES) {
      cleanup()
      setTheme(theme)
      await show('expected-current-build')
      expandAll()
      shapes[theme] = {}
      for (const s of STATUSES) shapes[theme][s] = document.querySelector(`svg[data-compliance-glyph="${s}"]`)!.outerHTML
    }
    expect(shapes.glass).toEqual(shapes.terminal)
  })
})

describe('status words', () => {
  it.each(THEMES)('each word is lower case, at row text size, in its shape’s hue: the shape in the status colour, the word in the readable -soft ink (%s)', async (theme) => {
    setTheme(theme)
    await show('expected-current-build')
    expandAll()
    const words = Array.from(document.querySelectorAll<HTMLElement>('[data-status-word]'))
    expect(words.length).toBeGreaterThan(31)
    for (const w of words) {
      const status = w.textContent as ComplianceStatus
      expect(STATUSES).toContain(status)
      expect(status).toBe(status.toLowerCase())
      expect(w.classList.contains('type-row')).toBe(true)
      expect(w.style.color).toBe(COMPLIANCE_STATUS_TEXT_COLOR[status])
      const glyph = w.parentElement!.querySelector<SVGElement>('svg[data-compliance-glyph]')!
      expect(glyph.getAttribute('data-compliance-glyph')).toBe(status)
      expect(glyph.style.color).toBe(COMPLIANCE_STATUS_COLOR[status])
    }
  })
})

describe('fixed status column', () => {
  it.each(THEMES)('the status cell is at the same x for area, group, check and item rows; titles indent by depth (%s)', async (theme) => {
    setTheme(theme)
    await show('expected-current-build')
    expandAll()
    const all = rows()
    const depths = new Set(all.map((r) => Number(r.dataset.depth)))
    expect([...depths].sort()).toEqual([0, 1, 2, 3])
    expect(new Set(all.map((r) => r.dataset.complianceRow))).toEqual(new Set(['area', 'group', 'check', 'item']))
    const template = rowColumns(false)
    for (const row of all) {
      const l = line(row)
      const depth = Number(row.dataset.depth)
      // One grid for every row: the columns before the status never change.
      expect(l.style.gridTemplateColumns).toBe(template)
      const [title, status] = Array.from(l.children) as HTMLElement[]
      expect(title.dataset.cell).toBe('title')
      expect(status.dataset.cell).toBe('status')
      // Only the title moves with depth: the depth indent, set per row.
      expect(title.className).toContain(DEPTH_INDENT)
      expect(title.style.getPropertyValue('--k2-depth')).toBe(String(depth))
      expect(status.className).not.toContain(DEPTH_INDENT)
      expect(status.style.paddingLeft).toBe('')
      expect(status.style.marginLeft).toBe('')
      expect(status.style.transform).toBe('')
      expect(status.getAttribute('style')).toBeNull()
      // The shape and word sit in the status cell, never in the title.
      expect(title.querySelector('[data-compliance-status]')).toBeNull()
      if (row.dataset.complianceRow !== 'group') expect(status.querySelector('[data-compliance-status]')).not.toBeNull()
    }
  })
})

describe('disclosure', () => {
  it('a row that opens has a real button with aria-expanded and the Settings chevron; the keyboard opens and closes it', async () => {
    await show('expected-current-build')
    const area = screen.getByTestId('compliance-area-access')
    const toggle = line(area).querySelector<HTMLButtonElement>('[data-cell="title"] > button')!
    expect(toggle.tagName).toBe('BUTTON')
    expect(toggle.getAttribute('type')).toBe('button')
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    expect(toggle.hasAttribute('data-k2-focus')).toBe(true)
    expect(toggle.querySelector('[aria-hidden="true"]')!.textContent).toBe('›')
    // The status and Evidence buttons sit beside it, never inside.
    expect(toggle.querySelector('button')).toBeNull()

    fireEvent.click(toggle)
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    const group = document.getElementById(toggle.getAttribute('aria-controls')!)!
    expect(group.tagName).toBe('UL')
    expect(area.contains(group)).toBe(true)
    fireEvent.keyDown(toggle, { key: 'ArrowLeft' })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    fireEvent.keyDown(toggle, { key: 'ArrowRight' })
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
  })

  it('a line that doesn’t open has no button for it, and keeps the chevron’s slot', async () => {
    await show('expected-current-build')
    expandAll()
    const item = rows().find((r) => r.dataset.complianceRow === 'item')!
    const title = line(item).querySelector<HTMLElement>('[data-cell="title"]')!
    expect(title.querySelector('button')).toBeNull()
    expect(title.querySelector('[aria-hidden="true"]')!.textContent).toBe('')
  })
})

describe('one filter row', () => {
  it('Segmented "Show" with All 31, Gaps 7, Unknown 15, then "9 pass" as text; Gaps sets compliance?filter=gap', async () => {
    await show('expected-current-build')
    const row = screen.getByTestId('compliance-filters')
    const group = within(row).getByRole('radiogroup', { name: 'Show' })
    const radios = within(group).getAllByRole('radio')
    expect(radios.map((r) => r.textContent)).toEqual(['All 31', 'Gaps 7', 'Unknown 15'])
    expect(radios[0].getAttribute('aria-checked')).toBe('true')
    expect(within(row).getByTestId('compliance-pass-count').textContent).toBe('9 pass')
    // No separate counts line.
    expect(screen.getAllByText(/\b31\b/).length).toBe(1)

    fireEvent.click(screen.getByTestId('compliance-filter-gap'))
    expect(useComplianceLocation.getState().href).toBe('compliance?filter=gap')
    await waitFor(() => expect(screen.getByTestId('compliance-filter-gap').getAttribute('aria-checked')).toBe('true'))
    const checks = rows().filter((r) => r.dataset.complianceRow === 'check')
    expect(checks.length).toBe(7)
    for (const c of checks) expect(c.getAttribute('aria-label')).toMatch(/, gap: /)
    for (const a of rows().filter((r) => r.dataset.complianceRow === 'area')) expect(a.getAttribute('aria-label')).toMatch(/, gap: /)
  })
})

describe('owner column', () => {
  it('is hidden on a self-hosted card (every check platform)', async () => {
    await show('expected-current-build')
    expandAll()
    expect(document.querySelector('[data-cell="owner"]')).toBeNull()
    for (const r of rows()) expect(line(r).style.gridTemplateColumns).toBe(rowColumns(false))
  })

  it('shows on a rented card (platform and client)', async () => {
    const fx = await loadComplianceFixture('expected-current-build')
    fx.card.ownerSplit = 'hosted'
    for (const a of fx.card.areas) for (const c of a.checks) c.ownerLabel = a.area === 'agents' ? 'client' : 'platform'
    await show(fx)
    fireEvent.click(line(screen.getByTestId('compliance-area-access')))
    fireEvent.click(line(screen.getByTestId('compliance-area-agents')))
    fireEvent.click(line(rows().find((r) => r.getAttribute('aria-label') === 'Set-up')!))
    const cells = Array.from(document.querySelectorAll<HTMLElement>('[data-cell="owner"]'))
    expect(cells.length).toBeGreaterThan(0)
    expect(cells.map((c) => c.textContent)).toContain('Software')
    expect(cells.map((c) => c.textContent)).toContain('You')
    for (const r of rows()) expect(line(r).style.gridTemplateColumns).toBe(rowColumns(true))
    const isolation = line(screen.getByTestId('compliance-check-agents.isolation'))
    expect(isolation.querySelector('[data-cell="owner"]')!.textContent).toBe('You')
  })

  it('says who looks after a check in plain words; the card’s own values never show', async () => {
    const fx = await loadComplianceFixture('expected-current-build')
    fx.card.ownerSplit = 'hosted'
    for (const a of fx.card.areas) for (const c of a.checks) c.ownerLabel = a.area === 'access' ? 'alakazam' : 'platform'
    const container = await show(fx)
    expandAll()
    const words = new Set(Array.from(document.querySelectorAll<HTMLElement>('[data-cell="owner"]')).map((c) => c.textContent))
    expect(words).toContain('Software')
    expect(words).toContain('Hosting provider')
    expect(container.textContent!.toLowerCase()).not.toContain('alakazam')
  })

  it('an owner value it doesn’t know shows as it comes', () => {
    expect(ownerLabelText('platform')).toBe('Software')
    expect(ownerLabelText('client')).toBe('You')
    expect(ownerLabelText('operator')).toBe('You')
    expect(ownerLabelText('inherited')).toBe('Data centre')
    expect(ownerLabelText('someone-new')).toBe('someone-new')
    expect(ownerLabelText('toString')).toBe('toString')
  })
})

describe('banner', () => {
  it.each(COMPLIANCE_FIXTURE_NAMES)('%s: the banner is the existing Callout in the info tone', async (name) => {
    await show(name)
    const banner = screen.getByTestId('compliance-banner')
    expect(banner.textContent).toBe(COMPLIANCE_BANNER)
    expect(banner.getAttribute('data-k2-chamfer')).toBe('surface')
    expect(banner.className).toContain('text-[var(--color-accent-hover)]')
  })

  it('shows while loading and when the server can’t be reached', async () => {
    const pending: ComplianceClient = { ...fixtureComplianceClient('never-run'), getCard: () => new Promise(() => {}) }
    render(<ReportCard client={pending} />)
    expect(screen.getByTestId('compliance-loading')).toBeTruthy()
    expect(screen.getByTestId('compliance-banner')).toBeTruthy()
    cleanup()
    const down: ComplianceClient = { ...fixtureComplianceClient('never-run'), getCard: async () => ({ kind: 'unreachable', message: 'connection refused' }) }
    render(<ReportCard client={down} />)
    await screen.findByTestId('compliance-unreachable')
    expect(screen.getByTestId('compliance-banner')).toBeTruthy()
    // Never a card shown as current.
    expect(screen.queryByTestId('compliance-tree')).toBeNull()
  })
})

describe('failed collector', () => {
  it('"1 collector failed" shows only that collector’s checks, each unknown; All clears it', async () => {
    await show('failed-collector')
    const link = screen.getByTestId('compliance-failed-link')
    expect(link.textContent).toBe('1 collector failed')
    expect(link.className).toContain('--color-status-error')
    fireEvent.click(link)
    expect(useComplianceLocation.getState().href).toBe('compliance?collector=agents.privilege%401')
    await waitFor(() => expect(rows().filter((r) => r.dataset.complianceRow === 'check').length).toBe(1))
    const check = rows().find((r) => r.dataset.complianceRow === 'check')!
    expect(check.dataset.testid).toBe('compliance-check-agents.no_owner_token_or_sudo')
    expect(check.getAttribute('aria-label')).toMatch(/, unknown: /)
    // The filter row then shows no choice.
    for (const r of within(screen.getByRole('radiogroup', { name: 'Show' })).getAllByRole('radio')) {
      expect(r.getAttribute('aria-checked')).toBe('false')
    }
    fireEvent.click(screen.getByTestId('compliance-filter-all'))
    expect(useComplianceLocation.getState().href).toBe('compliance')
    await waitFor(() => expect(rows().filter((r) => r.dataset.complianceRow === 'area').length).toBe(9))
  })
})

describe('running', () => {
  it('Run checks is disabled and reads "Checking… 12 of 24"; the last results stay; no spinner', async () => {
    const container = await show('running')
    const button = screen.getByTestId('compliance-run') as HTMLButtonElement
    expect(button.disabled).toBe(true)
    expect(button.textContent).toBe('Checking… 12 of 24')
    expect(rows().filter((r) => r.dataset.complianceRow === 'area').length).toBe(9)
    expect(container.querySelector('[data-k2-spinner]')).toBeNull()
    expect(document.querySelector('[data-k2-spinner]')).toBeNull()
  })
})

describe('screen readers', () => {
  it('each row’s accessible name is "<title>, <status>: <reason>"; no title attributes; the meaning is a tooltip', async () => {
    await show('expected-current-build')
    const access = screen.getByRole('listitem', { name: 'Access, gap: 5 standing grants have no expiry or review' })
    expect(access.dataset.complianceRow).toBe('area')
    expandAll()
    for (const r of rows()) {
      const name = r.getAttribute('aria-label')!
      if (r.dataset.complianceRow === 'group') {
        expect(name).not.toMatch(/, (pass|gap|unknown): /)
        continue
      }
      const word = line(r).querySelector('[data-status-word]')!.textContent
      const reason = line(r).querySelector('[data-cell="reason"]')!.textContent
      const title = line(r).querySelector('[data-cell="title"]')!.textContent!.replace(/^›/, '')
      expect(name).toBe(`${title}, ${word}: ${reason}`)
      // A row's disclosure button carries the same name.
      const toggle = line(r).querySelector('[data-cell="title"] > button')
      if (toggle) expect(toggle.getAttribute('aria-label')).toBe(name)
    }
    expect(screen.getByTestId('compliance-tree').querySelectorAll('[title]').length).toBe(0)

    const status = line(access).querySelector<HTMLElement>('[data-compliance-status]')!
    expect(status.tagName).toBe('BUTTON')
    const tip = document.getElementById(status.getAttribute('aria-describedby')!)!
    expect(tip.getAttribute('role')).toBe('tooltip')
    expect(tip.getAttribute('data-float')).toBe('popover')
    expect(tip.textContent).toBe(STATUS_MEANING.gap)
    expect(tip.hidden).toBe(true)
    fireEvent.focus(status)
    expect(tip.hidden).toBe(false)
    fireEvent.blur(status)
    expect(tip.hidden).toBe(true)
    fireEvent.mouseEnter(status)
    expect(tip.hidden).toBe(false)
    fireEvent.mouseLeave(status)
    expect(tip.hidden).toBe(true)
  })
})

describe('fixtures render with no daemon', () => {
  it.each(COMPLIANCE_FIXTURE_NAMES.flatMap((n) => THEMES.map((t) => [n, t] as const)))('%s in %s', async (name, theme) => {
    const net = vi.spyOn(globalThis, 'fetch').mockImplementation(() => {
      throw new Error('no network in fixture tests')
    })
    setTheme(theme)
    await show(name)
    expect(screen.getByTestId('compliance-heading').textContent).toContain('server-01')
    expect(net).not.toHaveBeenCalled()
  })
})

describe('evidence drawer', () => {
  it('opens as AccessSheet; local time with the age in brackets; a fix naming a Settings page links to it', async () => {
    const fx = await loadComplianceFixture('expected-current-build')
    await show(fx)
    fireEvent.click(line(screen.getByTestId('compliance-area-access')))
    const check = screen.getByTestId('compliance-check-access.standing_grants')
    fireEvent.click(within(line(check)).getByRole('button', { name: 'Evidence' }))
    const drawer = await screen.findByTestId('compliance-evidence-drawer')
    expect(drawer.getAttribute('role')).toBe('dialog')
    const ev = fx.evidence[fx.card.areas[0].checks.find((c) => c.id === 'access.standing_grants')!.evidenceId!]
    await waitFor(() => expect(within(drawer).getByTestId('compliance-drawer-collected').textContent).toBe(whenWithAge(ev.collectedAt, Date.parse(fx.now))))
    expect(within(drawer).getByTestId('compliance-drawer-collected').textContent).toMatch(/\(\d+m ago\)$/)
    expect(within(drawer).getByTestId('compliance-drawer-from').textContent).toBe(ev.source.ref)
    // The record's basis (an unsigned snapshot, or self-reported) under its own name.
    expect(within(drawer).getByText('Basis').tagName).toBe('DT')
    const link = drawer.querySelector<HTMLElement>('[data-fix-link]')!
    expect(link.textContent).toBe('Settings → Agents')
    useSettingsStore.setState({ activeSection: 'compliance' })
    fireEvent.click(link)
    expect(useSettingsStore.getState().activeSection).toBe('projects')
  })

  it('opens from a status; a stale item says how old it is', async () => {
    await show('stale')
    fireEvent.click(line(screen.getByTestId('compliance-area-access')))
    const check = screen.getByTestId('compliance-check-access.named_logins')
    expect(check.getAttribute('aria-label')).toMatch(/, unknown: Evidence is 31 h old \(limit 26 h\)/)
    fireEvent.click(line(check).querySelector('[data-compliance-status]')!)
    const drawer = await screen.findByTestId('compliance-evidence-drawer')
    await waitFor(() => expect(within(drawer).getByTestId('compliance-drawer-stale').textContent).toBe(staleLine(31, 26)))
  })

  it('a failed collector shows its error and that the check reads unknown until it runs', async () => {
    await show('failed-collector')
    fireEvent.click(line(screen.getByTestId('compliance-area-agents')))
    fireEvent.click(line(rows().find((r) => r.getAttribute('aria-label') === 'Set-up')!))
    const check = screen.getByTestId('compliance-check-agents.no_owner_token_or_sudo')
    fireEvent.click(within(line(check)).getByRole('button', { name: 'Evidence' }))
    const drawer = await screen.findByTestId('compliance-evidence-drawer')
    await waitFor(() => expect(within(drawer).getByTestId('compliance-drawer-failed').textContent).toContain('This check reads as unknown until the collector runs.'))
  })

  it('Owner and Admin can view raw; a Member gets the note instead', async () => {
    await show('member')
    fireEvent.click(line(screen.getByTestId('compliance-area-agents')))
    fireEvent.click(line(rows().find((r) => r.getAttribute('aria-label') === 'Set-up')!))
    fireEvent.click(within(line(screen.getByTestId('compliance-check-agents.named_principal'))).getByRole('button', { name: 'Evidence' }))
    const drawer = await screen.findByTestId('compliance-evidence-drawer')
    await waitFor(() => expect(within(drawer).getByTestId('compliance-drawer-raw').textContent).toContain('for Owners and Admins'))
    expect(within(drawer).queryByTestId('compliance-view-raw')).toBeNull()
  })
})

describe('Member views', () => {
  it('member: the header line, and counts for own lines only; no Run checks', async () => {
    await show('member')
    expect(screen.getByTestId('compliance-member-header').textContent).toBe(MEMBER_HEADER)
    const radios = within(screen.getByRole('radiogroup', { name: 'Show' })).getAllByRole('radio')
    expect(radios.map((r) => r.textContent)).toEqual(['All 8', 'Gaps 4', 'Unknown 3'])
    expect(screen.getByTestId('compliance-pass-count').textContent).toBe('1 pass')
    expect(rows().filter((r) => r.dataset.complianceRow === 'area').map((r) => r.dataset.testid)).toEqual(['compliance-area-agents'])
    expect(screen.queryByTestId('compliance-run')).toBeNull()
  })

  it('member-no-agents: the no-agents line', async () => {
    await show('member-no-agents')
    expect(screen.getByTestId('compliance-member-no-agents').textContent).toContain(MEMBER_NO_AGENTS_TITLE)
    expect(screen.getByTestId('compliance-member-no-agents').textContent).toContain(MEMBER_NO_AGENTS)
    expect(screen.getByTestId('compliance-member-header').textContent).toBe(MEMBER_HEADER)
    expect(screen.queryByTestId('compliance-tree')).toBeNull()
  })
})

describe('no browser storage', () => {
  it.each(COMPLIANCE_FIXTURE_NAMES)('%s: no card or evidence JSON is written to browser storage; the filter lives in the location', async (name) => {
    const local = vi.spyOn(Storage.prototype, 'setItem')
    const idb = vi.fn()
    const cache = vi.fn()
    vi.stubGlobal('indexedDB', { open: idb })
    vi.stubGlobal('caches', { open: cache })
    try {
      await show(name)
      const tree = screen.queryByTestId('compliance-tree')
      if (tree) {
        fireEvent.click(screen.getByTestId('compliance-filter-unknown'))
        expect(useComplianceLocation.getState().href).toBe('compliance?filter=unknown')
        const check = rows().find((r) => r.dataset.complianceRow === 'check')!
        fireEvent.click(within(line(check)).getByRole('button', { name: 'Evidence' }))
        const drawer = await screen.findByTestId('compliance-evidence-drawer')
        await waitFor(() => expect(within(drawer).queryByText('Loading the evidence…')).toBeNull())
      }
      expect(local).not.toHaveBeenCalled()
      expect(idb).not.toHaveBeenCalled()
      expect(cache).not.toHaveBeenCalled()
    } finally {
      vi.unstubAllGlobals()
    }
  })
})

describe('staleness and roll-up on the page', () => {
  it('a check past its window reads unknown even when the card says pass, and its area rolls up', async () => {
    const fx = await loadComplianceFixture('expected-current-build')
    // Read the card 30 h after it was collected: every check is past 26 h.
    fx.now = new Date(Date.parse(fx.now) + 30 * 3_600_000).toISOString()
    await show(fx)
    const radios = within(screen.getByRole('radiogroup', { name: 'Show' })).getAllByRole('radio')
    expect(radios.map((r) => r.textContent)).toEqual(['All 31', 'Gaps 0', 'Unknown 31'])
    expect(screen.getByTestId('compliance-area-access').getAttribute('aria-label')).toMatch(/^Access, unknown: Evidence is \d+ h old \(limit 26 h\)/)
  })

  it('an area is the worst of its checks (gap > unknown > pass)', async () => {
    await show('expected-current-build')
    const label = (a: string): string => screen.getByTestId(`compliance-area-${a}`).getAttribute('aria-label')!
    expect(label('access')).toMatch(/, gap: /)
    expect(label('change')).toMatch(/, unknown: /)
    expect(label('vendors')).toMatch(/, unknown: /)
  })
})

describe('Run checks', () => {
  it('Owner/Admin start a saved run while collection is on', async () => {
    const client = fixtureComplianceClient('expected-current-build')
    const run = vi.spyOn(client, 'run')
    await show('expected-current-build', client)
    fireEvent.click(screen.getByTestId('compliance-run'))
    await waitFor(() => expect(run).toHaveBeenCalledWith(undefined))
    await waitFor(() => expect(screen.getByTestId('compliance-run').textContent).toMatch(/^Checking… \d+ of 24$/))
  })
})
