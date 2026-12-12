// @vitest-environment jsdom
//
// Terminal notifications sit at the top right of the visible pane.
// Fail loud: a window-fixed or bottom-anchored stack is a regression.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore, type AppPage } from '@/stores/page-view'
import { useToastStore } from '@/stores/toast'
import Toast, { TOAST_TEXT } from './Toast'

function stack(): HTMLElement {
  const el = document.querySelector('[data-toast-stack]')
  if (!(el instanceof HTMLElement)) throw new Error('toast stack missing')
  return el
}

function expectTopRightOf(host: HTMLElement): void {
  const el = stack()
  if (el.parentElement !== host) {
    throw new Error('toast stack is not inside the visible pane')
  }
  if (el.style.position === 'fixed' || el.classList.contains('fixed')) {
    throw new Error('toast stack is position:fixed on the window')
  }
  expect(el.style.position).toBe('absolute')
  expect(el.style.top).not.toBe('')
  expect(el.style.right).not.toBe('')
  expect(el.style.bottom).toBe('')
  expect(el.className).not.toContain('bottom-4')
  expect(el.className).not.toMatch(/\bfixed\b/)
  expect(el.className).toContain('flex-col')
  expect(el.className).not.toContain('flex-col-reverse')
  expect(document.querySelectorAll('[data-toast-stack]')).toHaveLength(1)
}

function expectBottomRightOf(host: HTMLElement): void {
  const el = stack()
  expect(el.parentElement).toBe(host)
  expect(el.style.position).toBe('absolute')
  expect(el.style.bottom).toBe('16px')
  expect(el.style.right).toBe('16px')
  expect(el.style.top).toBe('')
  expect(el.style.left).toBe('')
  expect(el.style.transform).toBe('')
}

function show(message: string): void {
  act(() => {
    useToastStore.getState().addToast(message, 'info')
  })
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'setInterval', 'clearTimeout', 'clearInterval'] })
  useToastStore.setState({ toasts: [] })
  useSettingsStore.setState({ settingsOpen: false })
  usePageViewStore.setState({ page: 'agents', wikiProjectPath: null })
})

afterEach(() => {
  cleanup()
  useToastStore.setState({ toasts: [] })
  useSettingsStore.setState({ settingsOpen: false })
  usePageViewStore.setState({ page: 'agents', wikiProjectPath: null })
  vi.useRealTimers()
})

describe('Toast stack placement', () => {
  it('pins one toast to the top right inside the visible terminal pane', () => {
    render(
      <>
        <div data-terminal-container="" data-testid="grid" />
        <Toast />
      </>,
    )
    show('Saved')

    const host = screen.getByTestId('grid')
    expectTopRightOf(host)
    expect(host.contains(stack())).toBe(true)
    expect(screen.getByText('Saved')).toBeTruthy()
  })

  it('in a pane, the stack spans it and a toast wraps in the app’s words, never the terminal’s no-wrap monospace', () => {
    render(
      <>
        <div data-terminal-container="" data-testid="grid" style={{ whiteSpace: 'pre', fontFamily: 'monospace' }} />
        <Toast />
      </>,
    )
    show('Answer what Antigravity asks in the terminal on the left. Your agent starts once you have.')
    expect(stack().style.left).toBe('12px')
    expect(stack().hasAttribute('data-toast-pane')).toBe(true)
    const box = document.querySelector('[data-toast-item] > div') as HTMLElement
    for (const c of TOAST_TEXT.split(' ')) expect(box.className).toContain(c)
  })

  it('not in a pane (Projects): the stack keeps to its corner, with no pane width rule', () => {
    usePageViewStore.setState({ page: 'projects' })
    render(
      <>
        <div data-toast-host="projects" data-testid="page-host" />
        <Toast />
      </>,
    )
    show('Removed Notes from Spring launch.')
    expect(stack().hasAttribute('data-toast-pane')).toBe(false)
    expect(stack().style.left).toBe('')
  })

  it('prefers the on-screen grid over the session body and a pane wrapper', () => {
    render(
      <>
        <div data-testid="agent-session-terminal">
          <div data-toast-host="pane" data-testid="pane">
            <div data-terminal-container="" data-testid="grid" />
          </div>
        </div>
        <Toast />
      </>,
    )
    show('Grid')

    expectTopRightOf(screen.getByTestId('grid'))
    expect(screen.getByTestId('pane')).not.toBe(stack().parentElement)
  })

  it('anchors to the session body when the grid is display:none', () => {
    render(
      <>
        <div data-testid="agent-session-terminal" data-test-session="">
          <div style={{ display: 'none' }}>
            <div data-terminal-container="" data-testid="grid" />
          </div>
        </div>
        <Toast />
      </>,
    )
    show('Chat')

    const session = document.querySelector('[data-test-session]')
    if (!(session instanceof HTMLElement)) throw new Error('session stand-in missing')
    expectTopRightOf(session)
    expect(screen.getByTestId('grid').contains(stack())).toBe(false)
  })

  it('anchors a file or browser pane under the tab strip when no grid is visible', () => {
    render(
      <>
        <div data-toast-host="pane" data-testid="file-pane">
          <button type="button">file</button>
        </div>
        <Toast />
      </>,
    )
    show('File')

    expectTopRightOf(screen.getByTestId('file-pane'))
  })

  it('keeps a single stack on the focused pane when two grids are visible', () => {
    render(
      <>
        <div data-pane-item-id="a">
          <div data-terminal-container="" data-testid="grid-a" tabIndex={0} />
        </div>
        <div data-pane-item-id="b">
          <div data-terminal-container="" data-testid="grid-b" tabIndex={0} />
        </div>
        <Toast />
      </>,
    )
    show('Split')
    expect(document.querySelectorAll('[data-toast-stack]')).toHaveLength(1)

    act(() => {
      screen.getByTestId('grid-b').focus()
      screen.getByTestId('grid-b').dispatchEvent(new FocusEvent('focusin', { bubbles: true }))
    })

    expectTopRightOf(screen.getByTestId('grid-b'))
    expect(screen.getByTestId('grid-a').contains(stack())).toBe(false)
  })

  it('appends the next toast below the first', () => {
    render(
      <>
        <div data-terminal-container="" data-testid="grid" />
        <Toast />
      </>,
    )
    show('First')
    show('Second')

    const text = stack().textContent ?? ''
    const firstAt = text.indexOf('First')
    const secondAt = text.indexOf('Second')
    if (firstAt < 0 || secondAt < 0 || firstAt > secondAt) {
      throw new Error(`expected First above Second, got ${text}`)
    }
    expectTopRightOf(screen.getByTestId('grid'))
  })

  it('keeps the centered bottom branch while Settings is open', () => {
    useSettingsStore.setState({ settingsOpen: true })
    render(
      <>
        <div data-terminal-container="" data-testid="grid" />
        <Toast />
      </>,
    )
    show('Settings saved')

    const el = stack()
    expect(screen.getByTestId('grid').contains(el)).toBe(false)
    expect(el.classList.contains('fixed')).toBe(true)
    expect(el.className).toContain('bottom-4')
    expect(el.style.left).toBe('50%')
    expect(el.style.transform).toContain('translateX(-50%)')
    expect(el.style.top).toBe('')
    expect(el.style.right).toBe('')
  })

  it('pins Projects, Feedback, and Wiki to that page, not a buried terminal', () => {
    const pages: Array<Extract<AppPage, 'projects' | 'feedback' | 'wiki'>> = [
      'projects',
      'feedback',
      'wiki',
    ]
    const expectOn = (host: HTMLElement, page: string): void => {
      // Projects: bottom right, clear of the project bar's Layout and Chat
      // and the tiles' bars (the right edge, as the other pages).
      if (page !== 'projects') return expectTopRightOf(host)
      expectBottomRightOf(host)
    }
    for (const page of pages) {
      cleanup()
      useToastStore.setState({ toasts: [] })
      usePageViewStore.setState({ page, wikiProjectPath: null })
      render(
        <>
          <div data-terminal-container="" data-testid="grid" />
          <div data-toast-host={page} data-testid="page-host" />
          <Toast />
        </>,
      )
      show(page)

      expectOn(screen.getByTestId('page-host'), page)
      expect(screen.getByTestId('grid').contains(stack())).toBe(false)
    }
  })

  it('does not portal into a terminal while the front page host is display:none', () => {
    usePageViewStore.setState({ page: 'projects' })
    render(
      <>
        <div data-terminal-container="" data-testid="grid" />
        <div data-toast-host="projects" style={{ display: 'none' }} />
        <Toast />
      </>,
    )
    show('Buried')

    expect(document.querySelector('[data-toast-stack]')).toBeNull()
    expect(screen.queryByText('Buried')).toBeNull()
  })

  it("Projects: an open dashboard's canvas hosts the toasts, at its bottom right", () => {
    usePageViewStore.setState({ page: 'projects' })
    render(
      <>
        <div data-toast-host="projects" data-testid="page-host" />
        <div data-toast-host="projects-canvas" data-testid="canvas-host" />
        <Toast />
      </>,
    )
    show('Removed Notes from Spring launch.')
    expectBottomRightOf(screen.getByTestId('canvas-host'))
    expect(screen.getByTestId('page-host').contains(stack())).toBe(false)
  })

  it('Projects with no dashboard open: the page hosts them, at its bottom right', () => {
    usePageViewStore.setState({ page: 'projects' })
    render(
      <>
        <div data-toast-host="projects" data-testid="page-host" />
        <div data-toast-host="projects-canvas" style={{ display: 'none' }} />
        <Toast />
      </>,
    )
    show('Saved.')
    expectBottomRightOf(screen.getByTestId('page-host'))
  })

  it('a modal sheet over the page hosts the toasts, at its bottom centre (not under its scrim)', () => {
    usePageViewStore.setState({ page: 'projects' })
    render(
      <>
        <div data-toast-host="projects" data-testid="page-host" />
        <div data-toast-host="projects-canvas" />
        <div data-toast-host="sheet" data-testid="sheet-host" />
        <Toast />
      </>,
    )
    show('Added Notes to Spring launch.')
    const el = stack()
    expect(el.parentElement).toBe(screen.getByTestId('sheet-host'))
    expect(el.style.position).toBe('absolute')
    expect(el.style.bottom).toBe('16px')
    expect(el.style.top).toBe('')
    expect(screen.getByTestId('page-host').contains(el)).toBe(false)
  })

  it('a toast is a cut box in Terminal (a drop-shadow wrapper), its kind a dot, with a named Dismiss', () => {
    render(
      <>
        <div data-terminal-container="" data-testid="grid" />
        <Toast />
      </>,
    )
    act(() => {
      useToastStore.getState().addToast('Couldn’t save.', 'error')
    })
    const item = document.querySelector<HTMLElement>('[data-toast-item="error"]')
    expect(item?.getAttribute('data-k2-chamfer-float')).toBe('menu')
    const box = item?.firstElementChild as HTMLElement
    expect(box.getAttribute('data-k2-chamfer')).toBe('surface')
    expect(box.className).not.toContain('overflow-hidden')
    expect(screen.getByRole('button', { name: 'Dismiss' })).toBeTruthy()
  })
})
