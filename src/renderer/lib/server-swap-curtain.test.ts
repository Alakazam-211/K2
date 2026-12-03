// @vitest-environment jsdom
// The server swap curtain: a still, inert copy of the window that loads and
// runs nothing, sits under the top bar, takes every press on it itself (so
// none lands on the new server's app hidden under it), and comes down on the
// new app's first content (with a short fade, or at once with reduced
// motion), soon after its first paint, at its cap, on the first press or key
// press, or at once when asked.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  SWAP_CURTAIN_FADE_MS,
  SWAP_CURTAIN_LINGER_MS,
  SWAP_CURTAIN_MAX_MS,
  dropSwapCurtain,
  raiseSwapCurtain,
  resetSwapCurtainForTests,
  swapCurtainAppPainted,
  swapCurtainContentPainted,
  swapCurtainUp,
} from './server-swap-curtain'

const curtains = (): HTMLElement[] => Array.from(document.querySelectorAll<HTMLElement>('[data-server-swap-curtain]'))

let root: HTMLElement
let clicks = 0
let keys = 0

beforeEach(() => {
  clicks = 0
  keys = 0
  root = document.createElement('div')
  root.id = 'root'
  root.innerHTML = `
    <div data-shell="">
      <div data-chrome="bar" id="bar">bar</div>
      <button id="go" data-testid="go">Open</button>
      <input name="mode" type="radio" checked />
      <textarea data-composer=""></textarea>
      <iframe src="https://old.example.test/frame"></iframe>
      <video src="https://old.example.test/clip.mp4"></video>
      <script>window.__ran = 1</script>
      <svg><defs><linearGradient id="g1"></linearGradient></defs></svg>
      <span>last screen</span>
    </div>`
  document.body.appendChild(root)
  root.querySelector('#go')!.addEventListener('click', () => { clicks += 1 })
  root.querySelector('textarea')!.addEventListener('keydown', () => { keys += 1 })
  ;(root.querySelector('textarea') as HTMLTextAreaElement).value = 'draft'
})

afterEach(() => {
  resetSwapCurtainForTests()
  root.remove()
  vi.useRealTimers()
  vi.restoreAllMocks()
  delete (HTMLElement.prototype as { animate?: unknown }).animate
  delete (window as { matchMedia?: unknown }).matchMedia
})

describe('the copy', () => {
  it('shows the last screen, the copy inert and hidden from assistive tech', () => {
    expect(raiseSwapCurtain(root)).toBe(true)
    const [c] = curtains()
    expect(c.textContent).toContain('last screen')
    expect(c.firstElementChild?.hasAttribute('inert')).toBe(true)
    expect(c.getAttribute('aria-hidden')).toBe('true')
    expect(c.style.position).toBe('fixed')
    // Outside the app's root: React never sees it.
    expect(root.contains(c)).toBe(false)
    expect(swapCurtainUp()).toBe(true)
  })

  it('loads and runs nothing, and ties nothing to the live page', () => {
    raiseSwapCurtain(root)
    const [c] = curtains()
    expect(c.querySelector('iframe, video, script')).toBe(null)
    expect(Array.from(c.querySelectorAll('[id]')).map((n) => n.getAttribute('id'))).toEqual(['g1'])
    expect(c.querySelector('[data-testid]')).toBe(null)
    expect(c.querySelector('[name]')).toBe(null)
    // An icon's gradient keeps its id inside its own <svg>.
    expect(c.querySelector('[id="g1"]')?.closest('svg')).not.toBe(null)
    // The live radio keeps its checked state.
    expect((root.querySelector('input[type=radio]') as HTMLInputElement).checked).toBe(true)
    // What was typed shows in the copy.
    expect((c.querySelector('textarea') as HTMLTextAreaElement).value).toBe('draft')
  })

  it('no click or key on the copy reaches the old screen', () => {
    raiseSwapCurtain(root)
    const [c] = curtains()
    ;(c.querySelector('button') as HTMLButtonElement).click()
    c.querySelector('textarea')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }))
    expect(clicks).toBe(0)
    expect(keys).toBe(0)
  })

  it('sits below the top bar, so the live bar above it shows', () => {
    const rect = (top: number, height: number) =>
      ({ x: 0, y: top, left: 0, top, width: 800, height, right: 800, bottom: top + height, toJSON: () => ({}) }) as DOMRect
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return this.getAttribute('data-chrome') === 'bar' ? rect(8, 40) : rect(0, 600)
    })
    raiseSwapCurtain(root)
    expect(curtains()[0].getAttribute('style')).toContain('clip-path:inset(48px 0 0 0)')
    // The connecting bar is lifted above it while it is up.
    expect(document.head.textContent).toContain('[data-gate-connecting] > [data-chrome="bar"]')
    dropSwapCurtain('gate', false)
    expect(document.head.textContent).not.toContain('[data-gate-connecting]')
  })

  it('raises nothing for an empty window, or over Zen (which stays live)', () => {
    const empty = document.createElement('div')
    expect(raiseSwapCurtain(empty)).toBe(false)
    root.querySelector('[data-shell]')!.setAttribute('data-zen-parked', '')
    expect(raiseSwapCurtain(root)).toBe(false)
    expect(curtains()).toHaveLength(0)
  })

  it('a parked subtree (display none) is copied as an empty box', () => {
    const parked = document.createElement('div')
    parked.style.display = 'none'
    parked.setAttribute('data-parked-shell', '')
    parked.innerHTML = '<span data-deep="">hidden shell</span>'
    root.appendChild(parked)
    raiseSwapCurtain(root)
    const [c] = curtains()
    expect(c.querySelector('[data-parked-shell]')).not.toBe(null)
    expect(c.querySelector('[data-deep]')).toBe(null)
  })

  it('one curtain at a time', () => {
    raiseSwapCurtain(root)
    raiseSwapCurtain(root)
    expect(curtains()).toHaveLength(1)
  })
})

describe('guard: a press during a swap', () => {
  it('the curtain takes the press itself: nothing under it gets it, and the top bar above it stays uncovered', () => {
    const rect = (top: number, height: number) =>
      ({ x: 0, y: top, left: 0, top, width: 800, height, right: 800, bottom: top + height, toJSON: () => ({}) }) as DOMRect
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return this.getAttribute('data-chrome') === 'bar' ? rect(8, 40) : rect(0, 600)
    })
    // A fade that is still running: the curtain stays in the page meanwhile.
    ;(HTMLElement.prototype as { animate?: unknown }).animate = vi.fn(() => ({ onfinish: null, oncancel: null }))
    raiseSwapCurtain(root)
    const [c] = curtains()
    // What a browser's hit test stops at: the curtain takes pointer events
    // and isn't inert (an inert box lets the press through to what's under).
    expect(c.style.pointerEvents).toBe('auto')
    expect(c.hasAttribute('inert')).toBe(false)
    expect(c.closest('[inert]')).toBe(null)
    // The live top bar stays above it: the curtain starts at the bar's bottom.
    expect(c.getAttribute('style')).toContain('clip-path:inset(48px 0 0 0)')
    // The new server's app, listening the way the page does.
    const reached: string[] = []
    const note = (e: Event): void => void reached.push(e.type)
    for (const t of ['pointerdown', 'mousedown', 'click']) document.addEventListener(t, note)
    try {
      const down = new Event('pointerdown', { bubbles: true, cancelable: true })
      c.dispatchEvent(down)
      c.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }))
      c.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))
      expect(down.defaultPrevented).toBe(true)
      expect(c.isConnected).toBe(true)
      expect(reached).toEqual([])
      expect(clicks).toBe(0)
    } finally {
      for (const t of ['pointerdown', 'mousedown', 'click']) document.removeEventListener(t, note)
    }
  })

  it('the first press takes the curtain down, so the live app shows', () => {
    raiseSwapCurtain(root)
    curtains()[0].dispatchEvent(new Event('pointerdown', { bubbles: true, cancelable: true }))
    expect(swapCurtainUp()).toBe(false)
    expect(curtains()).toHaveLength(0)
  })

  it('a key press takes it down too, and nothing listens once it is gone', () => {
    const remove = vi.spyOn(window, 'removeEventListener')
    raiseSwapCurtain(root)
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }))
    expect(swapCurtainUp()).toBe(false)
    expect(remove.mock.calls.some(([type]) => type === 'keydown')).toBe(true)
  })
})

describe('taking it down', () => {
  it('first content: a short opacity fade, then gone', () => {
    const box: { anim: { onfinish: (() => void) | null; oncancel: (() => void) | null } | null } = { anim: null }
    const animate = vi.fn(() => {
      box.anim = { onfinish: null, oncancel: null }
      return box.anim
    })
    ;(HTMLElement.prototype as { animate?: unknown }).animate = animate
    raiseSwapCurtain(root)
    const [c] = curtains()
    swapCurtainContentPainted()
    expect(swapCurtainUp()).toBe(false)
    expect(animate).toHaveBeenCalledTimes(1)
    const [frames, opts] = animate.mock.calls[0] as unknown as [Keyframe[], KeyframeAnimationOptions]
    expect(frames).toEqual([{ opacity: 1 }, { opacity: 0 }])
    expect(opts.duration).toBe(SWAP_CURTAIN_FADE_MS)
    expect(opts.fill).toBeUndefined()
    // The end value is set, so nothing flashes back after the fade.
    expect(c.style.opacity).toBe('0')
    expect(c.isConnected).toBe(true)
    box.anim?.onfinish?.()
    expect(c.isConnected).toBe(false)
  })

  it('reduced motion: gone at once, no animation', () => {
    const animate = vi.fn()
    ;(HTMLElement.prototype as { animate?: unknown }).animate = animate
    ;(window as { matchMedia?: unknown }).matchMedia = (q: string) => ({ matches: q.includes('reduce') })
    raiseSwapCurtain(root)
    swapCurtainContentPainted()
    expect(animate).not.toHaveBeenCalled()
    expect(curtains()).toHaveLength(0)
  })

  it('a fade that never finishes still ends', () => {
    vi.useFakeTimers()
    ;(HTMLElement.prototype as { animate?: unknown }).animate = vi.fn(() => ({ onfinish: null, oncancel: null }))
    raiseSwapCurtain(root)
    swapCurtainContentPainted()
    expect(curtains()).toHaveLength(1)
    vi.advanceTimersByTime(SWAP_CURTAIN_FADE_MS + 250)
    expect(curtains()).toHaveLength(0)
  })

  it('first paint without content: gone SWAP_CURTAIN_LINGER_MS later', () => {
    vi.useFakeTimers()
    raiseSwapCurtain(root)
    swapCurtainAppPainted()
    vi.advanceTimersByTime(SWAP_CURTAIN_LINGER_MS - 1)
    expect(curtains()).toHaveLength(1)
    vi.advanceTimersByTime(1)
    expect(curtains()).toHaveLength(0)
  })

  it('a slow server: gone at the cap, so the connecting screen shows', () => {
    vi.useFakeTimers()
    raiseSwapCurtain(root)
    vi.advanceTimersByTime(SWAP_CURTAIN_MAX_MS - 1)
    expect(curtains()).toHaveLength(1)
    vi.advanceTimersByTime(1)
    expect(curtains()).toHaveLength(0)
  })

  it('a drop without a fade also clears one still fading', () => {
    ;(HTMLElement.prototype as { animate?: unknown }).animate = vi.fn(() => ({ onfinish: null, oncancel: null }))
    raiseSwapCurtain(root)
    swapCurtainContentPainted()
    expect(curtains()).toHaveLength(1)
    dropSwapCurtain('signin', false)
    expect(curtains()).toHaveLength(0)
  })
})

describe('guard: the key that drops the curtain', () => {
  it('is consumed, so an Enter never presses something on the new screen not yet seen', () => {
    raiseSwapCurtain(root)
    const reached: string[] = []
    const note = (e: KeyboardEvent): void => void reached.push(e.key)
    document.addEventListener('keydown', note)
    try {
      const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
      document.body.dispatchEvent(enter)
      expect(enter.defaultPrevented).toBe(true)
      expect(reached).toEqual([])
    } finally {
      document.removeEventListener('keydown', note)
    }
  })

  it('a shortcut with ⌘ or Ctrl still goes through (Settings, the server menu)', () => {
    raiseSwapCurtain(root)
    const reached: string[] = []
    const note = (e: KeyboardEvent): void => void reached.push(e.key)
    document.addEventListener('keydown', note)
    try {
      const cmdComma = new KeyboardEvent('keydown', { key: ',', metaKey: true, bubbles: true, cancelable: true })
      document.body.dispatchEvent(cmdComma)
      expect(cmdComma.defaultPrevented).toBe(false)
      expect(reached).toEqual([','])
    } finally {
      document.removeEventListener('keydown', note)
    }
  })
})

