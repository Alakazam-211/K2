// The progress calls: the routes and bodies the daemon's tour contract
// names (POST first-run/tour, /tour/finish, /tour/stop), Status `tours[]`
// read leniently, and a daemon that can't answer leaving the tour alone.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const post = vi.fn()
const get = vi.fn()
vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: (...a: unknown[]) => post(...a), daemonCliGet: (...a: unknown[]) => get(...a) }))

import { TOUR_FINISH_PATH, TOUR_PROGRESS_PATH, TOUR_STOP_PATH, daemonTourClient, parseTours } from './tour-client'

beforeEach(() => {
  vi.spyOn(console, 'warn').mockImplementation(() => {})
  post.mockReset()
  get.mockReset()
})

describe('parseTours', () => {
  it('reads Status tours[] and drops what it can’t read', () => {
    expect(
      parseTours({
        rows: [],
        tours: [
          { id: 'tour_app', available: true, step: 3, finished: false, startedAt: 1700000000, stoppedAt: 1700000100 },
          { id: 'tour_workspace', available: false, step: 0, finished: true, startedAt: 'soon' },
          { id: '', step: 1 },
          'junk',
          { id: 'x', step: -2 },
          { id: 'x', step: 4 },
        ],
      }),
    ).toEqual([
      { id: 'tour_app', available: true, step: 3, finished: false, startedAt: 1700000000, stoppedAt: 1700000100 },
      { id: 'tour_workspace', available: false, step: 0, finished: true },
      { id: 'x', available: true, step: 0, finished: false },
    ])
  })

  it('is the setup list’s parser (one parser for tours[])', async () => {
    const store = await import('@/stores/first-run')
    expect(parseTours).toBe(store.parseTours)
  })

  it('an older daemon’s Status (no tours) is no tours', () => {
    expect(parseTours({ rows: [] })).toEqual([])
    expect(parseTours(null)).toEqual([])
  })
})

describe('daemonTourClient', () => {
  it('posts each call to its route with only the tour and step (the person is the caller)', async () => {
    post.mockResolvedValue({ tours: [{ id: 't', step: 2, finished: false }] })
    expect(await daemonTourClient.progress('t', 2)).toEqual([{ id: 't', available: true, step: 2, finished: false }])
    await daemonTourClient.stop('t', 4)
    await daemonTourClient.finish('t')
    const calls = post.mock.calls.map(([, route, body]) => [route, body])
    expect(calls).toEqual([
      [TOUR_PROGRESS_PATH, { tour: 't', step: 2 }],
      [TOUR_STOP_PATH, { tour: 't', step: 4 }],
      [TOUR_FINISH_PATH, { tour: 't' }],
    ])
    expect([TOUR_PROGRESS_PATH, TOUR_FINISH_PATH, TOUR_STOP_PATH]).toEqual([
      'first-run/tour',
      'first-run/tour/finish',
      'first-run/tour/stop',
    ])
  })

  it('a failed call answers null and doesn’t throw', async () => {
    post.mockRejectedValue(Object.assign(new Error('not found'), { status: 404 }))
    await expect(daemonTourClient.progress('t', 0)).resolves.toBeNull()
    get.mockRejectedValue(new Error('down'))
    await expect(daemonTourClient.load()).resolves.toBeNull()
  })
})
