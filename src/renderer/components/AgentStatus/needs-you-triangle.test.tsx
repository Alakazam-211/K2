// @vitest-environment jsdom
// Needs-you is a warning triangle in the needs-you orange, as done is a check
// and failed a cross: each state its own shape. One drawing (StatusGlyph),
// in the glyph set's box and weight: a filled triangle with the "!" cut out.
// Every place that shows the state draws through it.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { agentStatus } from '@/lib/agent-status'
import { AgentStatusCluster, AgentStatusSlot, StatusSlot } from './AgentStatusCluster'
import { StatusGlyph } from './StatusGlyphs'
import { SessionsButtonView } from '@/components/SessionsPane/SessionsButton'
import { SessionsTrayView } from '@/components/SessionsPane/SessionsTray'
import { buildSessionsModel } from '@/lib/sessions-model'
import type { RosterRow } from '@/stores/session-roster'

afterEach(cleanup)

const TRIANGLE = 'path[data-status-shape="triangle"]'
const isTriangle = (root: ParentNode | null): void => {
  const t = root?.querySelector(TRIANGLE)
  expect(t, 'a triangle').toBeTruthy()
  expect(t!.getAttribute('fill-rule')).toBe('evenodd')
  // The triangle and the "!" (bar and dot) cut out of it.
  expect(t!.getAttribute('d')!.match(/M/g)).toHaveLength(3)
  expect(root!.querySelector('rect')).toBeNull()
}
const waiting = agentStatus({
  rollup: { display: 'waiting', counts: { working: 0, waiting: 1, monitoring: 0, unverifiable: 0, idle: 0 }, busy: 0, live: 1 },
  unseen: null,
  heartbeatEnabled: false,
})
const src = (p: string): string => readFileSync(join(__dirname, '..', p), 'utf8')

describe('needs-you is a warning triangle everywhere', () => {
  it('guard: the glyph is the triangle in the glyph box, and keeps its colour token', () => {
    const { container } = render(<StatusGlyph status="needs-you" />)
    isTriangle(container)
    expect(container.querySelector('svg')?.getAttribute('viewBox')).toBe('0 0 24 24')
  })

  it('guard: the agent rows (Agents, Active, Home, Grok bots) through the cluster, with their label', () => {
    const { container } = render(<AgentStatusCluster view={waiting} index={0} />)
    const slot = container.querySelector<HTMLElement>('[data-slot="status"]')!
    expect(slot.style.color).toBe('var(--color-status-needs-you)')
    expect(slot.getAttribute('aria-label')).toBe('Needs you')
    isTriangle(slot)
  })

  it('guard: tabs and the Running agents panel through StatusSlot / AgentStatusSlot', () => {
    isTriangle(render(<StatusSlot view={waiting} />).container)
    cleanup()
    isTriangle(render(<AgentStatusSlot view={waiting} />).container)
    for (const f of ['TabBar/TabStatus.tsx', 'RunningAgentsPanel/RunningAgentsPanel.tsx']) {
      expect([f, src(f).includes('StatusSlot')]).toEqual([f, true])
      expect([f, src(f).includes('status-needs-you')]).toEqual([f, false])
    }
    for (const f of ['Sidebar/Sidebar.tsx', 'Sidebar/ActiveBar.tsx', 'Home/HomeSidebar.tsx', 'GrokBots/GrokBotRows.tsx']) {
      expect([f, src(f).includes('<AgentStatusCluster')]).toEqual([f, true])
    }
  })

  it('guard: the Sessions pane rows draw the glyph', () => {
    expect(src('SessionsPane/SessionRow.tsx')).toContain('<StatusGlyph status="needs-you"')
  })

  it('guard: the Sessions button shows the triangle, and says the same words', () => {
    render(<SessionsButtonView floating count={4} needsYou={1} open={false} onToggle={() => {}} />)
    const b = screen.getByRole('button', { name: 'Sessions: 4, 1 needs you' })
    isTriangle(b.querySelector('[data-sessions-button-ny]'))
  })

  it('guard: the tray’s needs-you row shows the triangle; other rows keep their dot', () => {
    const row = (over: Partial<RosterRow>): RosterRow => ({
      address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
      title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
      worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
    })
    const model = buildSessionsModel({
      rows: [row({ role: 'main', agentName: 'p-site' }), row({ agentName: 'tab-a', handle: 'reviewer', state: 'waiting' }), row({ agentName: 'tab-b', handle: 'docs', state: 'working' })],
      ended: [], sidecars: { live: 2, cap: 8 }, activity: { rows: new Map(), unseenDone: new Map() }, unread: () => null, nowMs: Date.now(),
    })
    render(<SessionsTrayView model={model} shownAgent="tab-b" workspaceName="site" anchor={{ right: 1400, bottom: 60 }} onPick={() => {}} onMenu={() => {}} onNew={() => {}} onClose={() => {}} />)
    const ny = document.querySelector('[data-tray-state="needs-you"]')
    isTriangle(ny)
    expect(ny?.textContent?.length).toBeGreaterThan(0)
    expect(document.querySelector('[data-tray-state="working"] i')).not.toBeNull()
  })

  it('guard: sharp in Terminal, its corners softened in Glass, as the other marks', () => {
    const css = readFileSync(join(__dirname, '..', '..', 'globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')
    const at = css.indexOf('html[data-style="glass"] [data-status-shape="triangle"]')
    expect(at).toBeGreaterThan(0)
    expect(css.slice(at, css.indexOf('}', at))).toContain('stroke-linejoin: round')
    expect(render(<StatusGlyph status="needs-you" />).container.querySelector(TRIANGLE)?.getAttribute('stroke-linejoin')).toBe('miter')
  })
})
