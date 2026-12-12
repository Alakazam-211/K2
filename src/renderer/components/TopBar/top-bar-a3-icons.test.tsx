// @vitest-environment jsdom
//
// Icon style A3 (mock-up `mockup-icon-styles-v1.html`):
// the top bar's Run and drawer toggles draw the shared `K2Icons` (squared
// Lucide, 16px, 1.75 stroke). Buttons keep their size, hover, tooltip and
// accessible name; the drawer icon still shows open (solid divider) vs
// closed (dashed divider). The stopwatch (clock) and Help (was the K2
// cheat sheet) draw theirs too (the clock, mug, and cheat sheet;
// Help 2026-10-16). The page
// tabs, Settings cog, server switcher, Admin profile and the Keep awake
// mug's fill levels are covered in their own test files.

import { afterEach, describe, expect, it, vi, beforeEach } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'project-config/has-run-command') return { hasRunCommand: true }
    if (route === 'project-config/run-command') return { command: 'bun dev' }
    throw new Error(`unexpected route ${route}`)
  }),
}))
vi.mock('./ServerSwitcher', () => ({ default: () => <span data-stub="server" /> }))
vi.mock('./PageTabs', () => ({ default: () => <span data-stub="tabs" /> }))
vi.mock('./DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('./DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="chrome-right">{children}</div>,
}))
vi.mock('./K2MarkButton', () => ({ default: () => <span data-stub="mark" /> }))
vi.mock('./TopBarUtilities', () => ({
  default: ({ leading, children }: { leading?: React.ReactNode; children?: React.ReactNode }) => (
    <div data-stub="utilities">
      {leading}
      {children}
    </div>
  ),
}))

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import TopBar from './TopBar'
import TimerButton from '@/components/Timer/TimerButton'
import HelpButton from '@/components/Help/HelpButton'
import { useTimerStore } from '@/stores/timer'
import {
  AdminIcon,
  AgentsIcon,
  ClockIcon,
  MugIcon,
  DrawerIcon,
  HelpIcon,
  HomeIcon,
  K2_ICON_PX,
  K2_ICON_STROKE,
  ProjectsIcon,
  TOP_BAR_ICON_ACTIVE_CLASS,
  TOP_BAR_ICON_REST_CLASS,
  RunIcon,
  SERVER_LED,
  ServerIcon,
  SettingsIcon,
  TicketsIcon,
  WikiIcon,
} from '@/components/icons/K2Icons'

afterEach(cleanup)

function svgIn(el: HTMLElement): SVGSVGElement {
  const svgs = el.querySelectorAll('svg')
  expect(svgs).toHaveLength(1)
  const svg = svgs[0]
  if (!(svg instanceof SVGSVGElement)) throw new Error('not an svg')
  return svg
}

function divider(svg: SVGSVGElement): Element {
  const path = svg.querySelector('path')
  if (!path) throw new Error('drawer icon has no divider')
  return path
}

describe('K2Icons (A3)', () => {
  it('one size, one stroke: 16px on a 24 grid at 1.75, squared Lucide except the gear', () => {
    expect([K2_ICON_PX, K2_ICON_STROKE]).toEqual([16, 1.75])
    const squared = [
      ['home', HomeIcon],
      ['agents', AgentsIcon],
      ['projects', ProjectsIcon],
      ['tickets', TicketsIcon],
      ['wiki', WikiIcon],
      ['server', ServerIcon],
      ['admin', AdminIcon],
      ['run', RunIcon],
      ['clock', ClockIcon],
      ['mug', () => <MugIcon fill="half" />],
      ['help', HelpIcon],
    ] as const
    for (const [name, Icon] of squared) {
      const { container } = render(<Icon />)
      const svg = svgIn(container)
      expect([
        name,
        svg.getAttribute('data-k2-icon'),
        svg.getAttribute('width'),
        svg.getAttribute('height'),
        svg.getAttribute('viewBox'),
        svg.getAttribute('fill'),
        svg.getAttribute('stroke'),
        svg.getAttribute('stroke-width'),
        svg.getAttribute('stroke-linecap'),
        svg.getAttribute('stroke-linejoin'),
        svg.getAttribute('aria-hidden'),
      ]).toEqual([name, name, '16', '16', '0 0 24 24', 'none', 'currentColor', '1.75', 'square', 'miter', 'true'])
      // No rounded corners anywhere.
      expect(svg.querySelectorAll('[rx]')).toHaveLength(0)
      cleanup()
    }
    const { container } = render(<SettingsIcon />)
    const gear = svgIn(container)
    expect([gear.getAttribute('stroke-linecap'), gear.getAttribute('stroke-linejoin'), gear.getAttribute('width')]).toEqual([
      'round',
      'round',
      '16',
    ])
  })

  it('WikiIcon: Lucide library (four straight strokes), squared caps, nothing else', () => {
    const svg = svgIn(render(<WikiIcon />).container)
    expect(Array.from(svg.querySelectorAll('path')).map((p) => p.getAttribute('d'))).toEqual([
      'm16 6 4 14',
      'M12 6v14',
      'M8 8v12',
      'M4 4v16',
    ])
    expect(svg.querySelectorAll('rect, circle')).toHaveLength(0)
    expect([svg.getAttribute('stroke-linecap'), svg.getAttribute('stroke-linejoin')]).toEqual(['square', 'miter'])
  })

  it('NOTICE lists every Lucide source, library (Wiki) included', async () => {
    const { readFileSync } = await import('node:fs')
    const notice = readFileSync(`${process.cwd()}/NOTICE.md`, 'utf8')
    const row = notice.split('\n').find((l) => l.includes('lucide-static@1.58.0/icons/'))
    if (!row) throw new Error('NOTICE has no Lucide source row')
    for (const name of ['house', 'bot', 'layout-dashboard', 'ticket', 'library', 'settings', 'server', 'circle-user', 'play', 'panel-left', 'clock', 'coffee', 'circle-help']) {
      expect([name, row.includes('`' + name + '`')]).toEqual([name, true])
    }
    expect(notice).toContain('Home, Agents, Projects, Tickets, Wiki,')
  })

  it('ServerIcon LEDs are bars 2x the old square\'s width, just under half the frame; status colour or currentColor', () => {
    // The old LED was a 3.5 square at x 4.25; the bar keeps x, y and height
    // and is twice as wide: just under half the frame's inside width
    // (x 2.875 to 21.125).
    const inner = 22 - 1.75 / 2 - (2 + 1.75 / 2)
    expect(SERVER_LED).toEqual({ x: 4.25, width: 2 * 3.5, height: 3.5, y: [4.25, 16.25] })
    expect(SERVER_LED.width < inner / 2 && SERVER_LED.width > inner / 2 - 2.5).toBe(true)
    const plain = render(<ServerIcon />)
    const a = svgIn(plain.container)
    const bars = Array.from(a.querySelectorAll('[data-led]'))
    expect(bars.map((l) => [l.getAttribute('x'), l.getAttribute('y'), l.getAttribute('width'), l.getAttribute('height')])).toEqual([
      ['4.25', '4.25', '7', '3.5'],
      ['4.25', '16.25', '7', '3.5'],
    ])
    expect(bars.map((l) => [l.getAttribute('fill'), l.getAttribute('stroke')])).toEqual([
      ['currentColor', 'none'],
      ['currentColor', 'none'],
    ])
    // Inside the frames' inner edge (x 2 + half the 1.75 stroke to 22 - it).
    for (const l of bars) {
      const x = Number(l.getAttribute('x'))
      const right = x + Number(l.getAttribute('width'))
      expect(x > 2 + 1.75 / 2 && right < 22 - 1.75 / 2).toBe(true)
    }
    expect(a.querySelectorAll('path')).toHaveLength(0)
    expect(a.getAttribute('data-testid')).toBeNull()
    cleanup()
    const lit = render(<ServerIcon ledColor="#3fb950" label="Connection: connected" />)
    const b = svgIn(lit.container)
    expect(Array.from(b.querySelectorAll('[data-led]')).map((l) => [l.getAttribute('fill'), l.getAttribute('width')])).toEqual([
      ['#3fb950', '7'],
      ['#3fb950', '7'],
    ])
    expect([b.getAttribute('role'), b.getAttribute('aria-label'), b.getAttribute('aria-hidden')]).toEqual([
      'img',
      'Connection: connected',
      null,
    ])
  })

  it('DrawerIcon: Lucide panel-left squared, mirrored for the right, dashed divider when closed', () => {
    const cases = [
      { side: 'left', open: true, d: 'M9 3v18', dash: null },
      { side: 'left', open: false, d: 'M9 3v18', dash: '0.5 4' },
      { side: 'right', open: true, d: 'M15 3v18', dash: null },
      { side: 'right', open: false, d: 'M15 3v18', dash: '0.5 4' },
    ] as const
    for (const c of cases) {
      const { container } = render(<DrawerIcon side={c.side} open={c.open} />)
      const svg = svgIn(container)
      const frame = svg.querySelector('rect')
      expect([frame?.getAttribute('x'), frame?.getAttribute('y'), frame?.getAttribute('width'), frame?.getAttribute('rx')]).toEqual([
        '3',
        '3',
        '18',
        null,
      ])
      expect([divider(svg).getAttribute('d'), divider(svg).getAttribute('stroke-dasharray')]).toEqual([c.d, c.dash])
      cleanup()
    }
  })
})

describe('TopBar Run draws its A3 icon; no drawer toggles', () => {
  it('Run: the squared play triangle, same button, tooltip and hover colour', async () => {
    const onRun = vi.fn()
    render(<TopBar projectPath="/w/corvina" onRunCommand={onRun} />)
    const run = await waitFor(() => screen.getByTitle('Run workspace command'))
    const svg = svgIn(run)
    expect([svg.getAttribute('data-k2-icon'), svg.getAttribute('width')]).toEqual(['run', '16'])
    expect(svg.querySelector('path')?.getAttribute('d')).toBe('M5 3l14 9-14 9Z')
    for (const cls of ['h-6', 'w-6', 'hover:bg-[var(--color-bg-elevated)]', 'hover:text-[var(--color-status-ok-soft)]']) {
      expect([cls, run.classList.contains(cls)]).toEqual([cls, true])
    }
    fireEvent.click(run)
    await waitFor(() => expect(onRun).toHaveBeenCalledWith('bun dev'))
  })

  it('no drawer toggles: the drawers open from the room and drawer tab bars (0.46.0)', () => {
    render(<TopBar />)
    expect(screen.queryByTitle('Toggle left panel')).toBeNull()
    expect(screen.queryByTitle('Toggle right panel')).toBeNull()
    expect(document.querySelector('[data-k2-icon="drawer"]')).toBeNull()
  })
})

describe('the clock, mug and Help draw A3 icons', () => {
  it('Lucide clock / coffee / circle-help bodies, squared (circles stay round)', () => {
    const clock = svgIn(render(<ClockIcon />).container)
    expect(clock.querySelector('circle')?.getAttribute('r')).toBe('10')
    expect(clock.querySelector('path')?.getAttribute('d')).toBe('M12 6v6l4 2')
    cleanup()
    const mug = svgIn(render(<MugIcon fill="none" />).container)
    expect(Array.from(mug.querySelectorAll('path')).map((p) => p.getAttribute('d'))).toEqual([
      'M6 2v2',
      'M10 2v2',
      'M14 2v2',
      'M3 8h14v13H3Z',
      'M17 8h1a4 4 0 0 1 0 8h-1',
    ])
    cleanup()
    const help = svgIn(render(<HelpIcon />).container)
    const ring = help.querySelector('circle')
    expect([ring?.getAttribute('cx'), ring?.getAttribute('cy'), ring?.getAttribute('r')]).toEqual(['12', '12', '10'])
    expect(Array.from(help.querySelectorAll('path')).map((p) => p.getAttribute('d'))).toEqual([
      'M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3',
      'M12 17h.01',
    ])
    expect([help.getAttribute('stroke-linecap'), help.getAttribute('stroke-linejoin')]).toEqual(['square', 'miter'])
  })

  it('the stopwatch button draws the A3 clock; same button, tooltip and colours', () => {
    useTimerStore.setState({ visible: true, status: 'idle', showMemoDialog: false })
    render(<TimerButton />)
    const start = screen.getByTitle('Start stopwatch')
    const svg = svgIn(start)
    expect([svg.getAttribute('data-k2-icon'), svg.getAttribute('data-testid'), svg.getAttribute('width')]).toEqual([
      'clock',
      'timer-icon',
      '16',
    ])
    for (const cls of ['h-6', 'w-5', ...TOP_BAR_ICON_REST_CLASS.split(' ')]) {
      expect([cls, start.classList.contains(cls)]).toEqual([cls, true])
    }
  })

  it('a running timer shows the brighter active colour; paused rests', () => {
    useTimerStore.setState({ visible: true, status: 'running', showMemoDialog: false, pausedElapsed: 0, resumeTime: Date.now() })
    const { rerender } = render(<TimerButton />)
    const pause = screen.getByTitle('Pause timer')
    for (const cls of TOP_BAR_ICON_ACTIVE_CLASS.split(' ')) expect([cls, pause.classList.contains(cls)]).toEqual([cls, true])
    expect(screen.getByTestId('timer-elapsed').classList.contains('text-[var(--color-text-primary)]')).toBe(true)
    useTimerStore.setState({ status: 'paused', resumeTime: null, pausedElapsed: 5000 })
    rerender(<TimerButton />)
    const resume = screen.getByTitle('Resume timer')
    for (const cls of TOP_BAR_ICON_REST_CLASS.split(' ')) expect([cls, resume.classList.contains(cls)]).toEqual([cls, true])
    expect(screen.getByTestId('timer-elapsed').classList.contains('text-[var(--color-text-muted)]')).toBe(true)
    useTimerStore.setState({ status: 'idle', pausedElapsed: 0, resumeTime: null })
  })

  it('the Help button draws the A3 circle-help; label and tooltip "Help", same size', () => {
    render(<HelpButton />)
    const button = screen.getByRole('button', { name: 'Help' })
    expect(button.getAttribute('title')).toBe('Help')
    expect(screen.queryByRole('button', { name: 'K2 cheat sheet' })).toBeNull()
    const svg = svgIn(button)
    expect([svg.getAttribute('data-k2-icon'), svg.getAttribute('width'), svg.getAttribute('aria-hidden')]).toEqual([
      'help',
      '16',
      'true',
    ])
    for (const cls of ['h-6', 'w-6', ...TOP_BAR_ICON_REST_CLASS.split(' ')]) {
      expect([cls, button.classList.contains(cls)]).toEqual([cls, true])
    }
    expect(button.getAttribute('aria-pressed')).toBe('false')
    // Open: the brighter active colour while the explorer is up.
    fireEvent.click(button)
    expect(button.getAttribute('aria-pressed')).toBe('true')
    for (const cls of TOP_BAR_ICON_ACTIVE_CLASS.split(' ')) expect([cls, button.classList.contains(cls)]).toEqual([cls, true])
    expect(button.classList.contains('text-[var(--color-text-secondary)]')).toBe(false)
  })
})

// The earlier top bar: these tests are about it. The Home | Server bar is on
// by default; '0' on this computer turns it off (stores/nav-mode.ts).
beforeEach(() => {
  localStorage.setItem('k2.nav.homeServer', '0')
})
