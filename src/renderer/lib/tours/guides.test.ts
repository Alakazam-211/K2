// @vitest-environment jsdom
// The two setup-row guides: Choose your server handle (sign in, then choose an
// address you've bought; the owner's, as the row is) and Connect your phone
// (Pair a phone, then the code). Their steps and words, that they wait for
// their page and start where the page is, that they run untracked (no
// progress call: they have no daemon id), that their anchors are on the
// components, and that their words name nothing by hand.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ role: 'owner' as string | null }))

vi.mock('@/lib/zen/zen-view', () => ({ zenShownNow: () => false }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))
vi.mock('./context', () => ({
  readTourContext: async () => ({ role: h.role, web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false }),
}))

import { GUIDE_TUNNEL_COPY, GUIDE_TUNNEL_ID, startTunnelGuide, tunnelGuide } from './guide-tunnel'
import { GUIDE_PHONE_COPY, GUIDE_PHONE_ID, phoneGuide, startPhoneGuide } from './guide-phone'
import { GUIDE_READY_WAIT_MS } from './guides'
import { __resetTourRunnerForTests, __setTourDepsForTests, currentTourStep, nextStep, useTourRunner } from './runner'
import { missingTourTargets } from './target-walk'
import type { TourClient } from './tour-client'
import type { TourContext } from './types'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { TOURS_SWITCH_KEY } from './switch'
import { PRODUCT_NAME, SERVER_AGENT_NAME } from '@/lib/brand'
import { ACCOUNT_SITE, LEAD_AGENT_NAME } from '@/lib/brand-copy'

const calls: string[] = []
const client: TourClient = {
  load: async () => {
    calls.push('load')
    return null
  },
  progress: async (t, s) => {
    calls.push(`progress ${t} ${s}`)
    return null
  },
  finish: async (t) => {
    calls.push(`finish ${t}`)
    return null
  },
  stop: async (t, s) => {
    calls.push(`stop ${t} ${s}`)
    return null
  },
}

function anchor(id: string, attrs: Record<string, string> = {}): HTMLElement {
  const el = document.createElement('div')
  el.setAttribute('data-tour', id)
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v)
  document.body.appendChild(el)
  return el
}

const stepId = (): string | null => currentTourStep()?.id ?? null
const CTX = (role: TourContext['role']): TourContext => ({ role, web: false, multiHost: true, mail: false, orgChart: false, homeServerNav: true, oneServer: true, leadAdminAgent: false })

beforeEach(() => {
  setLocalFlag(TOURS_SWITCH_KEY, true)
  vi.useFakeTimers()
  calls.length = 0
  h.role = 'owner'
  __setTourDepsForTests({ client, zenShown: () => false })
})

afterEach(() => {
  __resetTourRunnerForTests()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

describe('Choose your server handle', () => {
  it('rings the sign-in, then the address choice, in words that say what the page does', () => {
    const tour = tunnelGuide()
    expect(tour.id).toBe(GUIDE_TUNNEL_ID)
    expect(tour.steps.map((s) => [s.id, s.target])).toEqual([
      ['sign-in', 'tunnel-sign-in'],
      ['address', 'tunnel-address'],
    ])
    expect(GUIDE_TUNNEL_COPY.signIn).toBe(
      `Your phone, other people and agents reach this server at a server handle you get at ${ACCOUNT_SITE}. If you have one, sign in to choose it. If not, get one there first.`,
    )
    expect(GUIDE_TUNNEL_COPY.address).toBe(
      'Choose this server’s handle. Your phone, other people and agents reach the server there once its connection is on.',
    )
    expect(tour.steps[0].advance).not.toBe('next')
    expect(tour.steps[1].advance).toBe('next')
  })

  it('is the owner’s only, as the row is', () => {
    const tour = tunnelGuide()
    for (const role of ['admin', 'member', null] as const) {
      expect(tour.steps.filter((s) => !s.when || s.when(CTX(role)))).toEqual([])
    }
    expect(tour.steps.filter((s) => !s.when || s.when(CTX('owner'))).map((s) => s.id)).toEqual(['sign-in', 'address'])
  })

  it('waits for the page, rings sign-in, moves on when the address choice shows, and reports nothing', async () => {
    const started = startTunnelGuide()
    await vi.advanceTimersByTimeAsync(300)
    expect(useTourRunner.getState().tour).toBeNull()
    const form = anchor('tunnel-sign-in')
    await vi.advanceTimersByTimeAsync(150)
    expect(await started).toBe(true)
    expect(stepId()).toBe('sign-in')
    expect(useTourRunner.getState().phase).toBe('shown')
    // Signing in swaps the form for the Address row in one render.
    form.remove()
    anchor('tunnel-address')
    await vi.advanceTimersByTimeAsync(150)
    expect(stepId()).toBe('address')
    nextStep()
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(calls).toEqual([])
  })

  it('signed in already: starts at the address choice', async () => {
    anchor('tunnel-address')
    expect(await startTunnelGuide()).toBe(true)
    expect(useTourRunner.getState().steps.map((s) => s.id)).toEqual(['address'])
    expect(stepId()).toBe('address')
  })

  it('a page that never shows its account part starts nothing', async () => {
    const started = startTunnelGuide()
    await vi.advanceTimersByTimeAsync(GUIDE_READY_WAIT_MS + 200)
    expect(await started).toBe(false)
    expect(useTourRunner.getState().tour).toBeNull()
  })

  it('for anyone but the owner, nothing is drawn', async () => {
    h.role = 'admin'
    anchor('tunnel-sign-in')
    await startTunnelGuide()
    expect(useTourRunner.getState().tour).toBeNull()
    expect(calls).toEqual([])
  })
})

describe('Connect your phone', () => {
  const words = (): string => useTourRunner.getState().copy
  const steps = (): string[] => useTourRunner.getState().steps.map((s) => s.id)
  /** The Companion page has read that a phone can reach the server. */
  const reachable = (): HTMLElement => {
    const el = document.createElement('div')
    el.setAttribute('data-testid', 'companion-status-row')
    document.body.appendChild(el)
    return el
  }
  /** ...or that it can't: the tunnel is off. */
  const off = (): void => {
    reachable()
    anchor('phone-tunnel-off')
    anchor('phone-open-tunnel')
  }

  it.each(['owner', 'admin', 'member'] as const)('the tunnel is on: what makes a code, then the code (%s)', async (role) => {
    h.role = role
    reachable()
    anchor('phone-pair')
    expect(phoneGuide().id).toBe(GUIDE_PHONE_ID)
    expect(await startPhoneGuide()).toBe(true)
    expect(steps()).toEqual(['pair', 'code'])
    expect(words()).toBe('A one-time code signs your phone in to this server. Choose Pair a phone to make one.')
    anchor('phone-pair-code', { 'data-pair-code': '' })
    await vi.advanceTimersByTimeAsync(150)
    expect(stepId()).toBe('code')
    expect(words()).toBe(`Scan this with your phone’s camera, or type the code in the ${PRODUCT_NAME} app.`)
    nextStep()
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(calls).toEqual([])
  })

  it.each(['owner', 'admin'] as const)('the tunnel is off: an %s is taken to Open Server handle, and the guide ends there', async (role) => {
    h.role = role
    off()
    anchor('phone-pair')
    expect(await startPhoneGuide()).toBe(true)
    expect(steps()).toEqual(['tunnel-off'])
    expect(currentTourStep()).toMatchObject({ target: 'phone-open-tunnel', advance: 'click' })
    expect(words()).toBe(
      'Your phone reaches this server at its server handle, and its connection is off. Open Server handle and turn it on, then choose Connect your phone again.',
    )
    document.querySelector<HTMLElement>('[data-tour="phone-open-tunnel"]')!.click()
    await vi.advanceTimersByTimeAsync(50)
    expect(useTourRunner.getState().tour).toBeNull()
  })

  it.each(['member', null] as const)('the tunnel is off: a Member (or an unknown role: %s) is told who turns it on', async (role) => {
    h.role = role
    off()
    expect(await startPhoneGuide()).toBe(true)
    expect(steps()).toEqual(['tunnel-off-member'])
    expect(currentTourStep()).toMatchObject({ target: 'phone-tunnel-off', advance: 'next' })
    expect(words()).toBe('Your phone reaches this server at its server handle, and its connection is off. Ask an Owner or Admin to turn it on.')
  })

  it('waits until the page has read the tunnel, whichever part draws first', async () => {
    anchor('phone-pair')
    const started = startPhoneGuide()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(useTourRunner.getState().tour).toBeNull()
    off()
    await vi.advanceTimersByTimeAsync(150)
    expect(await started).toBe(true)
    expect(steps()).toEqual(['tunnel-off'])
  })

  it('the tunnel couldn’t be read: pairing as usual', async () => {
    const el = document.createElement('div')
    el.setAttribute('data-testid', 'companion-status-error')
    document.body.appendChild(el)
    anchor('phone-pair')
    expect(await startPhoneGuide()).toBe(true)
    expect(steps()).toEqual(['pair', 'code'])
  })

  it('a password comes first: says so, also once a login that needs one is chosen', async () => {
    reachable()
    const panel = anchor('phone-pair', { 'data-pair-needs': 'password' })
    await startPhoneGuide()
    expect(words()).toBe('A one-time code signs your phone in to this server. Type your password, then choose Pair a phone.')
    panel.removeAttribute('data-pair-needs')
    await vi.advanceTimersByTimeAsync(150)
    expect(words()).toBe(GUIDE_PHONE_COPY.pair)
  })

  it('no code can be made here: the page says how to pair instead, and nothing is drawn', async () => {
    reachable()
    anchor('phone-pair', { 'data-pair-needs': 'cannot' })
    await startPhoneGuide()
    expect(useTourRunner.getState().tour).toBeNull()
  })

  it('a code already up: starts at the code', async () => {
    reachable()
    anchor('phone-pair-code', { 'data-pair-code': '' })
    await startPhoneGuide()
    expect(steps()).toEqual(['code'])
  })
})

describe('the guides’ anchors and words', () => {
  it('every target is on a component', () => {
    expect(missingTourTargets(tunnelGuide(), { external: [] })).toEqual([])
    expect(missingTourTargets(phoneGuide(), { external: [] })).toEqual([])
  })

  const FILES = ['guide-tunnel.ts', 'guide-phone.ts', 'guides.ts', join('..', '..', 'components', 'SetupChecklist', 'tour-rows-copy.ts')]
  const src = (f: string): string => readFileSync(join(__dirname, f), 'utf8')

  for (const f of FILES) {
    it(`${f}: no literal product, command or lead-agent name`, () => {
      expect(src(f)).not.toMatch(/\bK[25]\b/)
      expect(src(f)).not.toMatch(/\bk[25]\s+[a-z]/)
      for (const name of new Set(['Kessel', SERVER_AGENT_NAME, LEAD_AGENT_NAME].filter(Boolean))) expect(src(f)).not.toContain(name)
    })
  }

  it('names come from the brand modules', () => {
    expect(src('guide-phone.ts')).toMatch(/from '@\/lib\/brand'/)
    expect(src('guide-tunnel.ts')).toMatch(/from '@\/lib\/brand-copy'/)
  })
})
