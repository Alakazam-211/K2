// @vitest-environment jsdom
// The two setup-row guides: Link your subdomain (sign in, then choose an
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
import { ACCOUNT_NAME, LEAD_AGENT_NAME } from '@/lib/brand-copy'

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

describe('Link your subdomain', () => {
  it('rings the sign-in, then the address choice, in words that say what the page does', () => {
    const tour = tunnelGuide()
    expect(tour.id).toBe(GUIDE_TUNNEL_ID)
    expect(tour.steps.map((s) => [s.id, s.target])).toEqual([
      ['sign-in', 'tunnel-sign-in'],
      ['address', 'tunnel-address'],
    ])
    expect(GUIDE_TUNNEL_COPY.signIn).toBe(
      `Your ${ACCOUNT_NAME} account holds the addresses you’ve bought. Sign in to choose this server’s address.`,
    )
    // No free name to pick: an address you've bought, chosen after sign-in.
    expect(GUIDE_TUNNEL_COPY.address).toMatch(/^Choose the address this server uses, from the ones you’ve bought\./)
    expect(`${GUIDE_TUNNEL_COPY.signIn} ${GUIDE_TUNNEL_COPY.address}`).not.toMatch(/pick a name/i)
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
  it('rings Pair a phone, then the code, with the scan line', () => {
    const tour = phoneGuide()
    expect(tour.id).toBe(GUIDE_PHONE_ID)
    expect(tour.steps.map((s) => [s.id, s.target])).toEqual([
      ['pair', 'phone-pair'],
      ['code', 'phone-pair-code'],
    ])
    expect(GUIDE_PHONE_COPY.pair).toBe('A one-time code signs your phone in to this server. Choose Pair a phone to make one.')
    expect(GUIDE_PHONE_COPY.code).toBe(`Scan this with ${PRODUCT_NAME} Companion on your phone.`)
    expect(tour.steps[1].advance).toBe('next')
  })

  it('is for every role, as the row is', () => {
    const tour = phoneGuide()
    for (const role of ['owner', 'admin', 'member'] as const) {
      expect(tour.steps.filter((s) => !s.when || s.when(CTX(role))).map((s) => s.id)).toEqual(['pair', 'code'])
    }
  })

  it('moves on to the code once it shows, untracked', async () => {
    anchor('phone-pair')
    expect(await startPhoneGuide()).toBe(true)
    expect(stepId()).toBe('pair')
    anchor('phone-pair-code', { 'data-pair-code': '' })
    await vi.advanceTimersByTimeAsync(150)
    expect(stepId()).toBe('code')
    nextStep()
    expect(useTourRunner.getState().status).toBe('stopped')
    expect(calls).toEqual([])
  })

  it('a code already up: starts at the code', async () => {
    anchor('phone-pair-code', { 'data-pair-code': '' })
    await startPhoneGuide()
    expect(useTourRunner.getState().steps.map((s) => s.id)).toEqual(['code'])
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
