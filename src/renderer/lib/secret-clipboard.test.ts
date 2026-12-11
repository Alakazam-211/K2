// @vitest-environment jsdom
// copySecret: the clipboard gets the value, and 2 minutes later it is
// cleared, only if the clipboard still holds that value (something copied
// since is left alone). The clipboard is mocked.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { copySecret, SECRET_CLIPBOARD_CLEAR_MS } from './secret-clipboard'

let clip: { text: string; writeText: ReturnType<typeof vi.fn>; readText: ReturnType<typeof vi.fn> }

beforeEach(() => {
  vi.useFakeTimers()
  clip = {
    text: '',
    writeText: vi.fn(async (t: string) => {
      clip.text = t
    }),
    readText: vi.fn(async () => clip.text),
  }
  Object.defineProperty(navigator, 'clipboard', { value: clip, configurable: true })
})
afterEach(() => vi.useRealTimers())

describe('guard: copySecret clears the clipboard after 2 minutes', () => {
  it('guard: the wait is 2 minutes', () => {
    expect(SECRET_CLIPBOARD_CLEAR_MS).toBe(120_000)
  })

  it('guard: writes the value, then clears it 2 minutes later', async () => {
    await copySecret('s3cret-value')
    expect(clip.text).toBe('s3cret-value')
    await vi.advanceTimersByTimeAsync(119_000)
    expect(clip.text).toBe('s3cret-value')
    await vi.advanceTimersByTimeAsync(1_000)
    expect(clip.text).toBe('')
  })

  it('guard: leaves something copied since alone', async () => {
    await copySecret('s3cret-value')
    clip.text = 'something else'
    await vi.advanceTimersByTimeAsync(120_000)
    expect(clip.readText).toHaveBeenCalled()
    expect(clip.text).toBe('something else')
  })

  it('guard: a refused write throws, so the button can say it failed', async () => {
    clip.writeText.mockRejectedValueOnce(new Error('denied'))
    await expect(copySecret('s3cret-value')).rejects.toThrow('denied')
  })
})
