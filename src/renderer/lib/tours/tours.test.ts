// The three guided tours' content: which steps each window gets (role, web,
// one server or several, mail and Org on or off, the bar's switch, where
// the window is), that every target is anchored on a component, that click
// steps say what to click, and that the registry hands out all three.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { beforeEach, describe, expect, it, vi } from 'vitest'

/** The window, as the tours read it (`live.ts`). */
const win = {
  spot: 'agents' as string,
  mode: 'server' as 'home' | 'server',
  sides: { files: 'left', workspace: 'left', history: 'right', agent: 'right' } as Record<string, 'left' | 'right'>,
  open: { left: true, right: true } as Record<'left' | 'right', boolean>,
  chord: '⌃⌘0' as string | null,
  lead: 'Lead' as string | null,
  phones: false,
}

vi.mock('./live', () => ({
  navModeNow: () => win.mode,
  onPage: (p: string) => win.spot === p,
  navToggleChord: () => win.chord,
  drawerSideOf: (tab: string) => win.sides[tab] ?? null,
  drawerOpen: (side: 'left' | 'right') => win.open[side],
  leadAgentName: () => win.lead,
  serverRunsPhones: () => win.phones,
  pinnedChatView: () => null,
  shown: () => false,
  createAgentSheetOpen: () => false,
  agentList: async () => ({ ids: () => new Set(), onChange: () => () => undefined, refresh: async () => undefined }),
  openPickedAgentInSplit: () => undefined,
  serverSwitcherOpen: () => false,
  spotNow: () => win.spot,
}))
vi.mock('./closers', () => ({ closeTourContextMenu: () => undefined, closeTourServerSwitcher: () => undefined }))

import type { Tour, TourContext } from './types'
import { tourHello } from './tour-hello'
import { tourApp } from './tour-app'
import { tourWorkspace } from './tour-workspace'
import { tourMakeAgent } from './tour-make-agent'
import { TOUR_IDS, tourById } from './registry'
import { EXTERNAL_TOUR_ANCHORS, missingTourTargets } from './target-walk'
import { TOUR_APP_COPY, TOUR_WORKSPACE_COPY } from './copy'
import { CLI_NAME } from '@/lib/brand'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'

const CTX: TourContext = {
  role: 'owner',
  web: false,
  multiHost: true,
  mail: false,
  orgChart: false,
  homeServerNav: true,
  oneServer: true,
  leadAdminAgent: false,
}

/** A step's words now. */
const words = (s: Tour['steps'][number]): string => (typeof s.copy === 'string' ? s.copy : s.copy())

/** The step ids a window with `ctx` gets, in order. */
function ids(tour: Tour, ctx: Partial<TourContext> = {}): string[] {
  const c = { ...CTX, ...ctx }
  return tour.steps.filter((s) => !s.when || s.when(c)).map((s) => s.id)
}

beforeEach(() => {
  win.spot = 'agents'
  win.mode = 'server'
  win.sides = { files: 'left', workspace: 'left', history: 'right', agent: 'right' }
  win.open = { left: true, right: true }
  win.chord = '⌃⌘0'
  win.lead = 'Lead'
  win.phones = false
})

describe('tour A: the top bar', () => {
  it('one server: six steps, in the bar’s order', () => {
    expect(ids(tourApp())).toEqual(['one-agents', 'one-projects', 'one-tickets', 'usage', 'help', 'settings'])
    // Whatever else the bar shows, it isn't toured.
    expect(ids(tourApp(), { mail: true, orgChart: true })).toHaveLength(6)
  })

  it('several servers, two more: the toggle first, and the flip to Server before Agents', () => {
    win.mode = 'home'
    expect(ids(tourApp(), { oneServer: false })).toEqual([
      'toggle',
      'home-projects',
      'home-tickets',
      'to-server',
      'server-agents',
      'usage',
      'help',
      'settings',
    ])
    win.mode = 'server'
    expect(ids(tourApp(), { oneServer: false }).slice(0, 2)).toEqual(['toggle-to-home', 'home-projects'])
    expect(ids(tourApp(), { oneServer: false })).toHaveLength(8)
  })

  it('a Member, or an unknown role: Settings without people', () => {
    for (const role of ['member', null] as const) expect(ids(tourApp(), { role }).at(-1)).toBe('settings-member')
    for (const role of ['owner', 'admin'] as const) expect(ids(tourApp(), { role }).at(-1)).toBe('settings')
  })

  it('says what was agreed', () => {
    const say = (id: string): string => words(tourApp().steps.find((s) => s.id === id)!)
    expect(say('one-agents')).toBe('Agents has every agent on this server. Open one to write to it or see its work. Open Agents to go on.')
    expect(say('server-agents')).toBe(say('one-agents'))
    expect(say('usage')).toBe('How much of your AI plans you’ve used, and when each limit starts over. Open Usage, then close it to go on.')
    expect(say('help')).toBe(`Help has a glossary, guides and every ${CLI_NAME} command, and you can search it. Open Help, then close it to go on.`)
    expect(say('settings')).toBe('Settings has the rest: your AI tools, people, servers and each agent’s settings. Open Settings to finish.')
    expect(say('settings-member')).toBe('Settings has the rest: your AI tools, servers and each agent’s settings. Open Settings to finish.')
  })

  it('the toggle and the flip name the person’s chord, or none', () => {
    const copy = (id: string): string => words(tourApp().steps.find((s) => s.id === id)!)
    expect(copy('toggle')).toMatch(/\(⌃⌘0\)\.$/)
    expect(copy('toggle-to-home')).toMatch(/Click it, or press ⌃⌘0, to switch to Home\.$/)
    expect(copy('to-server')).toMatch(/Click it, or press ⌃⌘0, to switch to Server\.$/)
    win.chord = null
    expect(copy('toggle')).not.toMatch(/\(/)
    expect(copy('to-server')).toMatch(/Click it to switch to Server\.$/)
  })

  it('the old bar (or a window without the bar): no steps at all', () => {
    expect(ids(tourApp(), { homeServerNav: false })).toEqual([])
    expect(ids(tourApp(), { homeServerNav: false, oneServer: false, role: 'member' })).toEqual([])
  })

  it('Usage and Help move on once opened and closed again, with the surface in the hole', () => {
    const steps = tourApp().steps
    for (const id of ['usage', 'help']) {
      const s = steps.find((x) => x.id === id)!
      expect(typeof s.advance === 'object' && 'appearsThenGone' in s.advance).toBe(true)
      expect(s.opened).toBe((s.advance as { appearsThenGone: string }).appearsThenGone)
    }
  })

  it('every step that opens a page gives it a moment before the next one draws; the last one ends the tour', () => {
    expect(tourApp().steps.filter((s) => s.opensPage).map((s) => s.id)).toEqual([
      'one-agents', 'one-projects', 'one-tickets', 'toggle-to-home', 'home-projects', 'home-tickets', 'to-server', 'server-agents',
    ])
    expect(tourWorkspace().steps.filter((s) => s.opensPage).map((s) => s.id)).toEqual(['to-server', 'to-agents', 'agent-row'])
  })

  it('the Settings step is the last and rings the bar’s cog (Home’s carries no anchor)', () => {
    const src = readFileSync(join(__dirname, '..', '..', 'components', 'TopBar', 'NavLeft.tsx'), 'utf8')
    expect(src).toMatch(/tab === 'settings' && homeNow \? undefined/)
  })
})

describe('tour B: a workspace', () => {
  const BASE = ['agent-row', 'terminal', 'thread', 'view-menu', 'chatter', 'new-tab', 'design', 'files', 'chats', 'chats-list', 'agent', 'permissions', 'settings']

  it('on Agents with both drawers open (the default): the row, split view, views, tabs, drawers, Settings', () => {
    expect(ids(tourWorkspace())).toEqual(BASE)
  })

  it('off Agents: open Agents first; in Home mode with two servers, flip to Server before that', () => {
    win.spot = 'home'
    expect(ids(tourWorkspace()).slice(0, 2)).toEqual(['to-agents', 'agent-row'])
    win.mode = 'home'
    expect(ids(tourWorkspace(), { oneServer: false }).slice(0, 3)).toEqual(['to-server', 'to-agents', 'agent-row'])
    // One server, or the old bar: there is no toggle to flip.
    expect(ids(tourWorkspace(), { oneServer: true })).not.toContain('to-server')
    expect(ids(tourWorkspace(), { oneServer: false, homeServerNav: false })).not.toContain('to-server')
  })

  it('in Settings: open Agents (it closes Settings)', () => {
    win.spot = 'settings'
    expect(ids(tourWorkspace())[0]).toBe('to-agents')
  })

  it('says what was agreed', () => {
    const say = (id: string): string => words(tourWorkspace().steps.find((s) => s.id === id)!)
    expect(say('to-agents')).toBe('Your agents are in Agents. Open Agents to go on.')
    expect(say('agent-row')).toBe('Each row is one agent. Open Lead to go on.')
    expect(say('permissions')).toBe('What this agent may do: its permissions. You can leave them as they are for now.')
    expect(say('permissions-read')).toBe('What this agent may do: its permissions. An owner or admin can change them.')
  })

  it('the row names the lead agent, or asks for the circled one', () => {
    expect(tourWorkspace().steps.find((s) => s.id === 'agent-row')!.copy).toMatch(/Open Lead to go on\.$/)
    win.lead = null
    expect(tourWorkspace().steps.find((s) => s.id === 'agent-row')!.copy).toMatch(/Open this one to go on\.$/)
  })

  it('the row opens the agent in Split view when the tour moves on', () => {
    expect(tourWorkspace().steps.find((s) => s.id === 'agent-row')!.close).toBeTypeOf('function')
  })

  it('on the web: no Design step', () => {
    expect(ids(tourWorkspace(), { web: true })).not.toContain('design')
  })

  it('Mobile only where the server runs phones; a Member watches', () => {
    win.phones = true
    expect(ids(tourWorkspace())).toContain('mobile')
    expect(ids(tourWorkspace(), { role: 'member' })).toEqual(expect.arrayContaining(['mobile-watch', 'permissions-read']))
    expect(ids(tourWorkspace(), { role: 'member' })).not.toContain('mobile')
  })

  it('a closed drawer: its toggle first, then its tab', () => {
    win.open = { left: false, right: true }
    let got = ids(tourWorkspace())
    expect(got.slice(got.indexOf('open-files'), got.indexOf('open-files') + 2)).toEqual(['open-files', 'files'])
    expect(got).not.toContain('open-chats')
    expect(tourWorkspace().steps.find((s) => s.id === 'open-files')!.target).toBe('drawer-toggle-left')

    win.open = { left: true, right: false }
    got = ids(tourWorkspace())
    expect(got).toEqual(expect.arrayContaining(['open-chats', 'chats']))
    expect(got).not.toContain('open-files')
    expect(got).not.toContain('open-agent')
    expect(tourWorkspace().steps.find((s) => s.id === 'open-chats')!.target).toBe('drawer-toggle-right')
  })

  it('tabs moved to one closed side: one toggle step opens it for all', () => {
    win.sides = { files: 'right', workspace: 'left', history: 'right', agent: 'right' }
    win.open = { left: true, right: false }
    const got = ids(tourWorkspace())
    expect(got.filter((id) => id.startsWith('open-'))).toEqual(['open-files'])
  })

  it('Design and Mobile ring the tab only and never ask anyone to use the page', () => {
    for (const copy of [TOUR_WORKSPACE_COPY.design, TOUR_WORKSPACE_COPY.mobile(true), TOUR_WORKSPACE_COPY.mobile(false)]) {
      expect(copy).not.toMatch(/\b(click|open|choose|go on)\b/i)
    }
    const steps = tourWorkspace().steps
    expect(steps.find((s) => s.id === 'design')!.advance).toBe('next')
    expect(steps.find((s) => s.id === 'mobile')!.advance).toBe('next')
  })

  it('the drawer copy doesn’t say “tab” after a drawer tab’s name', () => {
    for (const copy of [TOUR_WORKSPACE_COPY.files, TOUR_WORKSPACE_COPY.chats, TOUR_WORKSPACE_COPY.agent]) {
      expect(copy).not.toMatch(/\btab\b/i)
    }
  })

  it('the admin-agent switch: an Owner on a lead agent that is an admin agent, right after the permissions', () => {
    const got = ids(tourWorkspace(), { leadAdminAgent: true })
    expect(got).toEqual([...BASE.slice(0, BASE.indexOf('permissions') + 1), 'admin-agent', 'settings'])
    const step = tourWorkspace().steps.find((s) => s.id === 'admin-agent')!
    expect(step.target).toBe('agent-panel-admin-agent')
    expect(step.advance).toBe('next')
    expect(step.copy).toBe(`Lets ${LEAD_AGENT_NAME} manage your other agents’ permissions. Only an Owner turns it on or off.`)
    // Without it, the list is the base list, unchanged.
    expect(ids(tourWorkspace())).toEqual(BASE)
    // Only an Owner turns it on or off; nobody else gets the step.
    for (const role of ['admin', 'member', null] as const) {
      expect(ids(tourWorkspace(), { role, leadAdminAgent: true })).not.toContain('admin-agent')
    }
  })

  it('the view menu waits for Thread view, and the tour closes the menus it rings', () => {
    const steps = tourWorkspace().steps
    expect(steps.find((s) => s.id === 'view-menu')!.copy).toMatch(/choose Thread to go on\.$/)
    expect(steps.find((s) => s.id === 'view-menu')!.close).toBeTypeOf('function')
    expect(steps.find((s) => s.id === 'new-tab')!.close).toBeTypeOf('function')
  })
})

describe('tour C: make an agent', () => {
  it('on Agents: Add, then Create an agent', () => {
    expect(ids(tourMakeAgent())).toEqual(['add', 'create'])
  })

  it('off Agents: a step there first (after the flip to Server with two servers)', () => {
    win.spot = 'home'
    expect(ids(tourMakeAgent())).toEqual(['to-agents', 'add', 'create'])
    win.mode = 'home'
    expect(ids(tourMakeAgent(), { oneServer: false })).toEqual(['to-server', 'to-agents', 'add', 'create'])
  })

  it('says what was agreed, with no Done on the last step', () => {
    const steps = tourMakeAgent().steps
    const say = (id: string): string => words(steps.find((s) => s.id === id)!)
    expect(say('to-agents')).toBe('New agents are made in Agents. Open Agents to go on.')
    expect(say('add')).toBe('Add makes a new agent, or turns a folder you already have into one. Click Add to go on.')
    expect(say('create')).toBe('You choose what kind of agent it is, its name and its AI tool. It gets a folder of its own. Click Create an agent to go on.')
    expect(steps.at(-1)!.primary?.()).toBe(false)
  })

  it('every role at Member and up gets it, on the web too', () => {
    for (const role of ['owner', 'admin', 'member'] as const) expect(ids(tourMakeAgent(), { role })).toEqual(['add', 'create'])
    expect(ids(tourMakeAgent(), { web: true, homeServerNav: false, multiHost: false })).toEqual(['add', 'create'])
  })

  it('ends on Create an agent (never a step inside the sheet)', () => {
    const steps = tourMakeAgent().steps
    expect(steps.at(-1)!.target).toBe('sidebar-add-create')
    expect(steps.some((s) => /create-agent-sheet/.test(s.target))).toBe(false)
  })
})

describe('the tours’ anchors and words', () => {
  it('every target of the tours is on a component', () => {
    expect(missingTourTargets(tourHello())).toEqual([])
    for (const side of ['left', 'right'] as const) {
      win.sides = { files: side, workspace: side, history: side, agent: side }
      for (const tour of [tourApp(), tourWorkspace(), tourMakeAgent()]) expect([tour.id, missingTourTargets(tour)]).toEqual([tour.id, []])
    }
  })

  it('the admin-agent step’s anchor is on the switch row the agent panel draws', () => {
    expect(missingTourTargets({ id: 'x', steps: tourWorkspace().steps.filter((s) => s.id === 'admin-agent') })).toEqual([])
    const panel = readFileSync(join(__dirname, '..', '..', 'components', 'AgentPanel', 'AgentPanel.tsx'), 'utf8')
    expect(panel).toMatch(/<AgentAdminAgentToggle\b/)
  })

  it('only the drawer tabs are external, and TabbedPanel builds them from its tab', () => {
    const src = readFileSync(join(__dirname, '..', '..', 'components', 'TabbedPanel', 'TabbedPanel.tsx'), 'utf8')
    expect(src).toContain('data-tour={`drawer-tab-${tab}`}')
    expect(EXTERNAL_TOUR_ANCHORS.every((id) => id.startsWith('drawer-tab-'))).toBe(true)
  })

  it('every click step says what to click', () => {
    for (const tour of [tourApp(), tourWorkspace(), tourMakeAgent()]) {
      for (const s of tour.steps) {
        if (s.advance === 'next') continue
        expect([tour.id, s.id, words(s)]).toEqual([tour.id, s.id, expect.stringMatching(/\b(Open|Click|choose)\b[^.]*\.$/)])
      }
    }
  })

  it('copy is at most three sentences and names no place on screen', () => {
    const all = [tourApp(), tourWorkspace(), tourMakeAgent()].flatMap((t) => t.steps.map(words))
    for (const copy of all) {
      expect(copy.split(/(?<=[.!?])\s+(?=[A-Z])/).length).toBeLessThanOrEqual(3)
      expect(copy).not.toMatch(/\b(left|right|top|bottom|corner|above|below|sidebar)\b/i)
    }
  })

  it('Home’s Projects and Tickets promise nothing across servers', () => {
    for (const copy of [TOUR_APP_COPY.projects, TOUR_APP_COPY.tickets]) {
      expect(copy).not.toMatch(/server(s)? you|every server|any server|across/i)
    }
  })
})

describe('the registry', () => {
  it('hands out every tour, saying hello first, each with steps', () => {
    expect(TOUR_IDS[0]).toBe('tour_hello')
    for (const id of TOUR_IDS) {
      const tour = tourById(id)
      expect(tour?.id).toBe(id)
      expect(tour!.steps.length).toBeGreaterThan(0)
    }
  })

  it('step ids are unique within each tour', () => {
    for (const id of TOUR_IDS) {
      const steps = tourById(id)!.steps.map((s) => s.id)
      expect(new Set(steps).size).toBe(steps.length)
    }
  })
})

describe('the one-line bar’s line, per step', () => {
  it('every step whose own surface can be open says what to do while it is', async () => {
    const { tourApp } = await import('./tour-app')
    const { tourWorkspace } = await import('./tour-workspace')
    const { TOUR_UI_COPY } = await import('./copy')
    const { stepSurface } = await import('./runner')
    const lines: Record<string, string> = {}
    for (const tour of [tourApp(), tourWorkspace()]) {
      for (const st of tour.steps) if (stepSurface(st)) lines[st.id] = st.compact ?? TOUR_UI_COPY.closeToGoOn
    }
    expect(lines).toEqual({
      usage: 'Close it to go on.',
      help: 'Close it to go on.',
      'view-menu': 'Choose Thread to go on.',
      'new-tab': 'Close it, or press Next.',
    })
  })
})

describe('each step’s own number', () => {
  /** What the daemon may hold from before 0.47.5: the step's place in the
   *  lists as they were then. A number here never moves to another step. */
  const KEPT: Record<string, Record<string, number>> = {
    tour_app: {
      'one-agents': 2, 'one-projects': 3, 'one-tickets': 4, toggle: 10, 'toggle-to-home': 11, 'home-projects': 13, 'home-tickets': 14,
      'to-server': 18, 'server-agents': 20, usage: 23, help: 26, settings: 28, 'settings-member': 29,
    },
    tour_workspace: {
      'to-server': 0, 'to-agents': 1, 'agent-row': 2, terminal: 3, thread: 4, 'view-menu': 5, chatter: 6, 'new-tab': 7, design: 8, mobile: 9,
      'mobile-watch': 10, 'open-files': 11, files: 12, 'open-chats': 13, chats: 14, 'chats-list': 15, 'open-agent': 16, agent: 17, permissions: 18,
      'permissions-read': 19, 'admin-agent': 20, settings: 21,
    },
    tour_make_agent: { 'to-server': 1, 'to-agents': 2, add: 3, create: 4 },
    tour_hello: { agent: 0, write: 1, answer: 2 },
  }

  it('is as it always was, is its own, rises along the tour, and fits what the daemon keeps', () => {
    for (const id of TOUR_IDS) {
      const steps = tourById(id)!.steps
      expect([id, Object.fromEntries(steps.map((s) => [s.id, s.num]))]).toEqual([id, KEPT[id]])
      const nums = steps.map((s) => s.num!)
      expect([...nums].sort((a, b) => a - b)).toEqual(nums)
      expect(new Set(nums).size).toBe(nums.length)
      expect(Math.max(...nums)).toBeLessThanOrEqual(64)
    }
  })

  it('a tour left partway before goes on at the first step still there, or the last one', async () => {
    const { resumeIndex } = await import('./runner')
    const at = (tour: Tour, kept: number, ctx: Partial<TourContext> = {}): string => {
      const steps = tour.steps.filter((s) => !s.when || s.when({ ...CTX, ...ctx }))
      return steps[resumeIndex(tour, steps, kept)].id
    }
    // One server: the picker (0), Chats (1), Agents, Projects, Tickets, then
    // Mail, the Library, Org, Gardens (5-9); Keep awake (24) and the profile (27).
    expect([0, 1, 2, 3, 4, 5, 7, 9, 23, 24, 26, 27, 28].map((n) => at(tourApp(), n))).toEqual([
      'one-agents', 'one-agents', 'one-agents', 'one-projects', 'one-tickets', 'usage', 'usage', 'usage', 'usage', 'help', 'help', 'settings', 'settings',
    ])
    // A Member whose kept step was the Owner's Settings step.
    expect(at(tourApp(), 28, { role: 'member' })).toBe('settings-member')
    // Two servers: Home's Chats (12), Mail, Gardens (15-17), Server's picker (19), Library, Org.
    win.mode = 'home'
    expect([10, 12, 15, 17, 18, 19, 21, 22].map((n) => at(tourApp(), n, { oneServer: false }))).toEqual([
      'toggle', 'home-projects', 'to-server', 'to-server', 'to-server', 'server-agents', 'usage', 'usage',
    ])
    // Home's + (0) of making an agent.
    win.mode = 'server'
    win.spot = 'home'
    expect([0, 2, 3, 4].map((n) => at(tourMakeAgent(), n))).toEqual(['to-agents', 'to-agents', 'add', 'create'])
    // Past the end: the last step shown.
    expect(at(tourApp(), 64)).toBe('settings')
    expect(at(tourMakeAgent(), 40)).toBe('create')
  })
})
