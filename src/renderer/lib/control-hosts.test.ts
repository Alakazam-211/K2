import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { connectUrls, controlHostFallbackOn, fetchInOrder, setControlHostFallback } from './control-hosts'

let fetchMock: ReturnType<typeof vi.fn>

beforeEach(() => {
  setControlHostFallback(false)
  fetchMock = vi.fn()
  vi.stubGlobal('fetch', fetchMock)
})

afterEach(() => {
  setControlHostFallback(false)
  vi.unstubAllGlobals()
})

describe('connectUrls', () => {
  it('is connect.k2.dev alone with the switch off', () => {
    expect(connectUrls('/compute/enroll-ticket', false)).toEqual(['https://connect.k2.dev/compute/enroll-ticket'])
  })

  it('is connect.k2.dev then connect.k5.dev with the switch on', () => {
    expect(connectUrls('/x', true)).toEqual(['https://connect.k2.dev/x', 'https://connect.k5.dev/x'])
  })

  it('the switch is off until the settings store turns it on', () => {
    expect(controlHostFallbackOn()).toBe(false)
    setControlHostFallback(true)
    expect(controlHostFallbackOn()).toBe(true)
  })
})

describe('fetchInOrder', () => {
  const urls = ['https://connect.k2.dev/x', 'https://connect.k5.dev/x']

  it('moves on when a fetch rejects (no connection)', async () => {
    fetchMock.mockRejectedValueOnce(new TypeError('Failed to fetch')).mockResolvedValueOnce(new Response('ok', { status: 200 }))
    const res = await fetchInOrder(urls, { method: 'POST', body: '{}' })
    expect(res.status).toBe(200)
    expect(fetchMock.mock.calls.map((c) => c[0])).toEqual(urls)
    expect(fetchMock.mock.calls[1][1]).toEqual({ method: 'POST', body: '{}' })
  })

  for (const status of [500, 503, 404, 401]) {
    it(`an HTTP ${status} is the answer: the twin is never asked`, async () => {
      fetchMock.mockResolvedValueOnce(new Response('no', { status })).mockResolvedValueOnce(new Response('ok', { status: 200 }))
      const res = await fetchInOrder(urls, {})
      expect(res.status).toBe(status)
      expect(fetchMock).toHaveBeenCalledTimes(1)
      expect(fetchMock.mock.calls[0][0]).toBe(urls[0])
    })
  }

  it("throws the last URL's rejection when none connects", async () => {
    fetchMock.mockRejectedValueOnce(new TypeError('first')).mockRejectedValueOnce(new TypeError('last'))
    await expect(fetchInOrder(urls, {})).rejects.toThrow('last')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('one URL is one fetch', async () => {
    fetchMock.mockRejectedValueOnce(new TypeError('down'))
    await expect(fetchInOrder([urls[0]], {})).rejects.toThrow('down')
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})
