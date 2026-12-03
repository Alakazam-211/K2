// @vitest-environment jsdom
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

let workspaceSwitchFocus: string = 'terminal'
let settingsOpen = false
vi.mock('@/stores/settings', () => ({
  useSettingsStore: {
    getState: () => ({ workspaceSwitchFocus, settingsOpen }),
  },
}))

let page = 'agents'
vi.mock('@/stores/page-view', async () => {
  const real = await vi.importActual<typeof import('@/stores/page-view')>('@/stores/page-view')
  return {
    isRoomPage: real.isRoomPage,
    usePageViewStore: {
      getState: () => ({ page }),
    },
  }
})

import {
  applyWorkspaceSwitchFocus,
  composeBarMayTakeFocus,
  findVisibleComposeTextarea,
  focusComposeAfterAttach,
  focusThreadComposeSlotTextarea,
  tryFocusPreferredInputInDashboardPane,
  __resetWorkspaceSwitchFocusForTests,
} from './workspace-switch-focus'

function mountPair(opts: { compose?: boolean; composeHidden?: boolean } = {}): {
  textarea: HTMLTextAreaElement | null
  terminal: HTMLDivElement
} {
  document.body.innerHTML = ''
  const terminal = document.createElement('div')
  terminal.setAttribute('data-terminal-container', '')
  terminal.setAttribute('data-terminal-visible', 'true')
  terminal.tabIndex = -1
  document.body.appendChild(terminal)

  let textarea: HTMLTextAreaElement | null = null
  if (opts.compose) {
    const bar = document.createElement('div')
    bar.setAttribute('data-compose-bar', '')
    if (opts.composeHidden) bar.style.display = 'none'
    textarea = document.createElement('textarea')
    bar.appendChild(textarea)
    document.body.appendChild(bar)
  }
  return { textarea, terminal }
}

describe('applyWorkspaceSwitchFocus', () => {
  beforeEach(() => {
    workspaceSwitchFocus = 'terminal'
    settingsOpen = false
    page = 'agents'
    document.body.innerHTML = ''
    __resetWorkspaceSwitchFocusForTests()
  })

  afterEach(() => {
    __resetWorkspaceSwitchFocusForTests()
    document.body.innerHTML = ''
  })

  it('focuses the compose textarea when set to composer', () => {
    const { textarea, terminal } = mountPair({ compose: true })
    workspaceSwitchFocus = 'composer'

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(textarea)
    expect(document.activeElement).not.toBe(terminal)
  })

  it('focuses the visible terminal when set to terminal', () => {
    const { textarea, terminal } = mountPair({ compose: true })
    workspaceSwitchFocus = 'terminal'
    textarea?.focus()
    expect(document.activeElement).toBe(textarea)

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(terminal)
  })

  it('does not steal to the terminal while the compose bar is still missing', () => {
    const { terminal } = mountPair({ compose: false })
    workspaceSwitchFocus = 'composer'
    document.body.focus?.()
    terminal.blur()

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).not.toBe(terminal)
  })

  it('does not steal to the terminal while the compose bar is hidden', () => {
    const { textarea, terminal } = mountPair({ compose: true, composeHidden: true })
    workspaceSwitchFocus = 'composer'

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).not.toBe(terminal)
    expect(document.activeElement).not.toBe(textarea)
  })

  it('focuses the compose bar when it appears after apply', () => {
    workspaceSwitchFocus = 'composer'
    mountPair({ compose: false })
    applyWorkspaceSwitchFocus()

    const { textarea } = mountPair({ compose: true })
    applyWorkspaceSwitchFocus()
    expect(document.activeElement).toBe(textarea)
  })

  it('ignores a compose bar parked in a hidden tab (display:none + aria-hidden)', () => {
    workspaceSwitchFocus = 'composer'
    document.body.innerHTML = ''

    const hiddenWrap = document.createElement('div')
    hiddenWrap.style.display = 'none'
    hiddenWrap.setAttribute('aria-hidden', 'true')
    const hiddenBar = document.createElement('div')
    hiddenBar.setAttribute('data-compose-bar', '')
    const hiddenTa = document.createElement('textarea')
    hiddenTa.setAttribute('data-test', 'hidden')
    hiddenBar.appendChild(hiddenTa)
    hiddenWrap.appendChild(hiddenBar)
    document.body.appendChild(hiddenWrap)

    const visibleBar = document.createElement('div')
    visibleBar.setAttribute('data-compose-bar', '')
    const visibleTa = document.createElement('textarea')
    visibleTa.setAttribute('data-test', 'visible')
    visibleBar.appendChild(visibleTa)
    document.body.appendChild(visibleBar)

    expect(findVisibleComposeTextarea()).toBe(visibleTa)

    applyWorkspaceSwitchFocus()
    expect(document.activeElement).toBe(visibleTa)
    expect(document.activeElement).not.toBe(hiddenTa)
  })

  it('composer pref prefers the thread-column bar over an earlier PTY bar', () => {
    workspaceSwitchFocus = 'composer'
    document.body.innerHTML = ''

    const ptyBar = document.createElement('div')
    ptyBar.setAttribute('data-compose-bar', '')
    const ptyTa = document.createElement('textarea')
    ptyTa.setAttribute('data-test', 'pty')
    ptyBar.appendChild(ptyTa)
    document.body.appendChild(ptyBar)

    const slot = document.createElement('div')
    slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    const threadBar = document.createElement('div')
    threadBar.setAttribute('data-compose-bar', '')
    const threadTa = document.createElement('textarea')
    threadTa.setAttribute('data-test', 'thread')
    threadBar.appendChild(threadTa)
    slot.appendChild(threadBar)
    document.body.appendChild(slot)

    expect(findVisibleComposeTextarea()).toBe(threadTa)

    applyWorkspaceSwitchFocus()
    expect(document.activeElement).toBe(threadTa)
    expect(document.activeElement).not.toBe(ptyTa)
  })

  it('falls through to the PTY bar when the thread slot is hidden', () => {
    workspaceSwitchFocus = 'composer'
    document.body.innerHTML = ''

    const ptyBar = document.createElement('div')
    ptyBar.setAttribute('data-compose-bar', '')
    const ptyTa = document.createElement('textarea')
    ptyTa.setAttribute('data-test', 'pty')
    ptyBar.appendChild(ptyTa)
    document.body.appendChild(ptyBar)

    const slot = document.createElement('div')
    slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    slot.style.display = 'none'
    const threadBar = document.createElement('div')
    threadBar.setAttribute('data-compose-bar', '')
    const threadTa = document.createElement('textarea')
    threadTa.setAttribute('data-test', 'thread')
    threadBar.appendChild(threadTa)
    slot.appendChild(threadBar)
    document.body.appendChild(slot)

    expect(findVisibleComposeTextarea()).toBe(ptyTa)
  })

  it('off moves nothing, not even to the terminal', () => {
    const { textarea, terminal } = mountPair({ compose: true })
    workspaceSwitchFocus = 'off'

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(document.body)
    expect(document.activeElement).not.toBe(textarea)
    expect(document.activeElement).not.toBe(terminal)
  })

  it('does not steal focus from an open dialog', () => {
    const { textarea } = mountPair({ compose: true })
    workspaceSwitchFocus = 'composer'
    const dialog = document.createElement('div')
    dialog.setAttribute('role', 'dialog')
    const ok = document.createElement('button')
    dialog.appendChild(ok)
    document.body.appendChild(dialog)
    ok.focus()

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(ok)
    expect(document.activeElement).not.toBe(textarea)
  })

  it('a hidden (closed) dialog does not block', () => {
    const { textarea } = mountPair({ compose: true })
    workspaceSwitchFocus = 'composer'
    const dialog = document.createElement('div')
    dialog.setAttribute('aria-modal', 'true')
    dialog.style.display = 'none'
    document.body.appendChild(dialog)

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(textarea)
  })

  it('does not steal from a field the user is typing in, but moves off a compose bar', () => {
    const { textarea } = mountPair({ compose: true })
    workspaceSwitchFocus = 'terminal'
    const field = document.createElement('input')
    document.body.appendChild(field)
    field.focus()

    applyWorkspaceSwitchFocus()
    expect(document.activeElement).toBe(field)

    // The caret in a compose bar (the room we are leaving) is ours to move.
    textarea!.focus()
    applyWorkspaceSwitchFocus()
    expect(document.activeElement).not.toBe(textarea)
    expect(document.activeElement?.hasAttribute('data-terminal-container')).toBe(true)
  })

  it('is a no-op when Settings is open', () => {
    const { textarea, terminal } = mountPair({ compose: true })
    workspaceSwitchFocus = 'composer'
    settingsOpen = true
    terminal.focus()

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(terminal)
    expect(document.activeElement).not.toBe(textarea)
  })

  it('is a no-op when the page is not agents', () => {
    const { textarea, terminal } = mountPair({ compose: true })
    workspaceSwitchFocus = 'composer'
    page = 'projects'
    terminal.focus()

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(terminal)
    expect(document.activeElement).not.toBe(textarea)
  })

  it('applies on Home (the Agents room shell)', () => {
    const { textarea } = mountPair({ compose: true })
    workspaceSwitchFocus = 'composer'
    page = 'home'

    applyWorkspaceSwitchFocus()

    expect(document.activeElement).toBe(textarea)
  })
})

describe('applyWorkspaceSwitchFocus: the 10 s watch after a switch', () => {
  beforeEach(() => {
    vi.useFakeTimers({
      toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'requestAnimationFrame', 'cancelAnimationFrame'],
    })
    workspaceSwitchFocus = 'composer'
    settingsOpen = false
    page = 'home'
    document.body.innerHTML = ''
    __resetWorkspaceSwitchFocusForTests()
  })

  afterEach(() => {
    __resetWorkspaceSwitchFocusForTests()
    document.body.innerHTML = ''
    vi.useRealTimers()
  })

  /** The Home groups bar: one focusable group icon. */
  function mountGroupIcon(): HTMLButtonElement {
    const bar = document.createElement('div')
    bar.setAttribute('data-home-group-bar', '')
    const icon = document.createElement('button')
    icon.textContent = 'Ops'
    bar.appendChild(icon)
    document.body.appendChild(bar)
    return icon
  }

  /** The name tip GroupBarTip portals into body on keyboard focus. */
  function mountNameTip(): HTMLDivElement {
    const tip = document.createElement('div')
    tip.setAttribute('aria-hidden', 'true')
    tip.setAttribute('data-group-bar-tip', '')
    tip.textContent = 'Ops ⌥⌘1'
    document.body.appendChild(tip)
    return tip
  }

  function mountComposeBar(): HTMLTextAreaElement {
    const bar = document.createElement('div')
    bar.setAttribute('data-compose-bar', '')
    const textarea = document.createElement('textarea')
    bar.appendChild(textarea)
    document.body.appendChild(bar)
    return textarea
  }

  it('the user does nothing: the message box gets focus when it mounts late', async () => {
    mountPair({ compose: false })
    applyWorkspaceSwitchFocus()
    await vi.advanceTimersByTimeAsync(3_000)

    const textarea = mountComposeBar()
    await vi.advanceTimersByTimeAsync(0)

    expect(document.activeElement).toBe(textarea)
  })

  it('the user does nothing: the message box already on screen gets focus and keeps it', async () => {
    const { textarea } = mountPair({ compose: true })
    applyWorkspaceSwitchFocus()
    await vi.advanceTimersByTimeAsync(10_000)

    expect(document.activeElement).toBe(textarea)
  })

  it('keyboard focus on a group icon inside the window stays there (its name tip, the late bar and the retries move nothing)', async () => {
    mountPair({ compose: false })
    const icon = mountGroupIcon()
    applyWorkspaceSwitchFocus()
    await vi.advanceTimersByTimeAsync(20)

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', bubbles: true }))
    icon.focus()
    mountNameTip()
    await vi.advanceTimersByTimeAsync(100)
    expect(document.activeElement).toBe(icon)

    mountComposeBar()
    await vi.advanceTimersByTimeAsync(10_000)
    expect(document.activeElement).toBe(icon)
  })

  it('focus the user moves off the message box (pointer) is not pulled back by the retries', async () => {
    const { textarea } = mountPair({ compose: true })
    const icon = mountGroupIcon()
    applyWorkspaceSwitchFocus()
    expect(document.activeElement).toBe(textarea)

    icon.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    icon.focus()
    mountNameTip()
    await vi.advanceTimersByTimeAsync(10_000)

    expect(document.activeElement).toBe(icon)
  })

  it('a name tip or overlay mounting is not a page change: it moves nothing', async () => {
    const { textarea } = mountPair({ compose: true, composeHidden: true })
    applyWorkspaceSwitchFocus()
    await vi.advanceTimersByTimeAsync(3_000)
    expect(document.activeElement).not.toBe(textarea)

    // The bar's tab comes forward without remounting (only a style
    // change); then a tip and a popover mount.
    ;(textarea!.parentElement as HTMLElement).style.display = ''
    mountNameTip()
    const popover = document.createElement('div')
    popover.setAttribute('role', 'tooltip')
    document.body.appendChild(popover)
    await vi.advanceTimersByTimeAsync(0)

    expect(document.activeElement).not.toBe(textarea)
  })
})

function mountDashPane(
  workspaceId: string,
  opts: { compose?: boolean; threadCompose?: boolean; otherPane?: boolean } = {},
): {
  compose: HTMLTextAreaElement | null
  threadCompose: HTMLTextAreaElement | null
  terminal: HTMLDivElement
  kessel: HTMLTextAreaElement
} {
  const pane = document.createElement('div')
  pane.setAttribute('data-dash-pane-ws', workspaceId)
  const terminal = document.createElement('div')
  terminal.setAttribute('data-terminal-container', '')
  terminal.tabIndex = -1
  const kessel = document.createElement('textarea')
  kessel.setAttribute('data-kessel-shadow', '')
  terminal.appendChild(kessel)
  pane.appendChild(terminal)
  let compose: HTMLTextAreaElement | null = null
  if (opts.compose) {
    const bar = document.createElement('div')
    bar.setAttribute('data-compose-bar', '')
    compose = document.createElement('textarea')
    bar.appendChild(compose)
    pane.appendChild(bar)
  }
  let threadCompose: HTMLTextAreaElement | null = null
  if (opts.threadCompose) {
    const slot = document.createElement('div')
    slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    const bar = document.createElement('div')
    bar.setAttribute('data-compose-bar', '')
    threadCompose = document.createElement('textarea')
    threadCompose.setAttribute('data-test', 'thread')
    bar.appendChild(threadCompose)
    slot.appendChild(bar)
    pane.appendChild(slot)
  }
  document.body.appendChild(pane)

  if (opts.otherPane) {
    const other = document.createElement('div')
    other.setAttribute('data-dash-pane-ws', 'other-ws')
    const otherBar = document.createElement('div')
    otherBar.setAttribute('data-compose-bar', '')
    const otherTa = document.createElement('textarea')
    otherTa.setAttribute('data-test', 'other')
    otherBar.appendChild(otherTa)
    other.appendChild(otherBar)
    document.body.appendChild(other)
  }

  return { compose, threadCompose, terminal, kessel }
}

describe('tryFocusPreferredInputInDashboardPane', () => {
  beforeEach(() => {
    workspaceSwitchFocus = 'terminal'
    settingsOpen = false
    page = 'projects'
    document.body.innerHTML = ''
  })

  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('⌘N with Message agent focuses that pane compose bar, not kessel', () => {
    const { compose, kessel } = mountDashPane('ws-a', { compose: true, otherPane: true })
    workspaceSwitchFocus = 'composer'
    kessel.focus()

    const ok = tryFocusPreferredInputInDashboardPane('ws-a')
    expect(ok).toBe(true)
    expect(document.activeElement).toBe(compose)
    expect(document.activeElement).not.toBe(kessel)
    const other = document.querySelector('[data-test="other"]')
    expect(document.activeElement).not.toBe(other)
  })

  it('⌘N with Terminal focuses the pane terminal, not compose', () => {
    const { compose, terminal } = mountDashPane('ws-a', { compose: true })
    workspaceSwitchFocus = 'terminal'
    compose?.focus()

    const ok = tryFocusPreferredInputInDashboardPane('ws-a')
    expect(ok).toBe(true)
    expect(document.activeElement).toBe(terminal)
    expect(document.activeElement).not.toBe(compose)
  })

  it('composer pref does not fall through to kessel when the bar is missing', () => {
    const { kessel } = mountDashPane('ws-a', { compose: false })
    workspaceSwitchFocus = 'composer'
    kessel.focus()

    const ok = tryFocusPreferredInputInDashboardPane('ws-a')
    expect(ok).toBe(false)
    expect(document.activeElement).toBe(kessel)
  })

  it('⌘N composer pref prefers the thread-slot bar over the PTY bar', () => {
    const { compose, threadCompose, kessel } = mountDashPane('ws-a', {
      compose: true,
      threadCompose: true,
    })
    workspaceSwitchFocus = 'composer'
    kessel.focus()

    const ok = tryFocusPreferredInputInDashboardPane('ws-a')
    expect(ok).toBe(true)
    expect(document.activeElement).toBe(threadCompose)
    expect(document.activeElement).not.toBe(compose)
    expect(document.activeElement).not.toBe(kessel)
  })

  it('an agent tile in Thread view focuses its Thread box, whatever the pref', () => {
    const { threadCompose, kessel } = mountDashPane('ws-a', { compose: true, threadCompose: true })
    const pane = document.querySelector('[data-dash-pane-ws="ws-a"]') as HTMLElement
    const tile = document.createElement('div')
    tile.setAttribute('data-tile-view', 'thread')
    while (pane.firstChild) tile.appendChild(pane.firstChild)
    pane.appendChild(tile)
    workspaceSwitchFocus = 'terminal'
    kessel.focus()

    expect(tryFocusPreferredInputInDashboardPane('ws-a')).toBe(true)
    expect(document.activeElement).toBe(threadCompose)
  })

  it('an agent tile in Chatter or Heartbeats view takes no input (just the flash)', () => {
    const { kessel, compose } = mountDashPane('ws-a', { compose: true })
    const pane = document.querySelector('[data-dash-pane-ws="ws-a"]') as HTMLElement
    for (const view of ['chatter', 'heartbeats']) {
      pane.setAttribute('data-tile-view', view)
      workspaceSwitchFocus = 'composer'
      kessel.blur()
      expect(tryFocusPreferredInputInDashboardPane('ws-a')).toBe(false)
      expect(document.activeElement).not.toBe(compose)
      expect(document.activeElement).not.toBe(kessel)
    }
  })

  it('an agent tile in Terminal view goes on as before', () => {
    const { terminal } = mountDashPane('ws-a', { compose: true })
    ;(document.querySelector('[data-dash-pane-ws="ws-a"]') as HTMLElement).setAttribute('data-tile-view', 'terminal')
    workspaceSwitchFocus = 'terminal'
    expect(tryFocusPreferredInputInDashboardPane('ws-a')).toBe(true)
    expect(document.activeElement).toBe(terminal)
  })

  it('unknown pane id is a no-op', () => {
    const { compose } = mountDashPane('ws-a', { compose: true })
    workspaceSwitchFocus = 'composer'
    compose?.blur()

    const ok = tryFocusPreferredInputInDashboardPane('missing')
    expect(ok).toBe(false)
    expect(document.activeElement).not.toBe(compose)
  })
})

describe('focusThreadComposeSlotTextarea', () => {
  afterEach(() => {
    document.body.innerHTML = ''
  })

  it('slot padding click focuses the textarea inside', () => {
    const slot = document.createElement('div')
    slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    const bar = document.createElement('div')
    bar.setAttribute('data-compose-bar', '')
    const ta = document.createElement('textarea')
    bar.appendChild(ta)
    slot.appendChild(bar)
    document.body.appendChild(slot)

    const ok = focusThreadComposeSlotTextarea(slot, slot)
    expect(ok).toBe(true)
    expect(document.activeElement).toBe(ta)
  })

  it('does not steal from a button inside the slot', () => {
    const slot = document.createElement('div')
    slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    const bar = document.createElement('div')
    bar.setAttribute('data-compose-bar', '')
    const ta = document.createElement('textarea')
    const btn = document.createElement('button')
    btn.type = 'button'
    bar.appendChild(btn)
    bar.appendChild(ta)
    slot.appendChild(bar)
    document.body.appendChild(slot)
    btn.focus()

    const ok = focusThreadComposeSlotTextarea(slot, btn)
    expect(ok).toBe(false)
    expect(document.activeElement).toBe(btn)
    expect(document.activeElement).not.toBe(ta)
  })
})

describe('composeBarMayTakeFocus (compose-bar mount)', () => {
  function room(thread: { hidden?: boolean } | null): { pty: HTMLTextAreaElement; thread: HTMLTextAreaElement | null } {
    document.body.innerHTML = ''
    const wrap = document.createElement('div')
    wrap.setAttribute('data-terminal-pane-wrapper', '')
    const ptyBar = document.createElement('div')
    ptyBar.setAttribute('data-compose-bar', '')
    const pty = document.createElement('textarea')
    ptyBar.appendChild(pty)
    wrap.appendChild(ptyBar)
    let threadTa: HTMLTextAreaElement | null = null
    if (thread) {
      const slot = document.createElement('div')
      slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
      if (thread.hidden) slot.style.display = 'none'
      const bar = document.createElement('div')
      bar.setAttribute('data-compose-bar', '')
      threadTa = document.createElement('textarea')
      bar.appendChild(threadTa)
      slot.appendChild(bar)
      wrap.appendChild(slot)
    }
    document.body.appendChild(wrap)
    return { pty, thread: threadTa }
  }

  beforeEach(() => {
    workspaceSwitchFocus = 'composer'
    settingsOpen = false
  })

  it('Thread first: the PTY bar yields when the Thread composer is on screen', () => {
    const { pty, thread } = room({})
    expect(composeBarMayTakeFocus(pty)).toBe(false)
    expect(composeBarMayTakeFocus(thread!)).toBe(true)
  })

  it('the PTY bar takes it when the Thread is closed or hidden', () => {
    expect(composeBarMayTakeFocus(room(null).pty)).toBe(true)
    expect(composeBarMayTakeFocus(room({ hidden: true }).pty)).toBe(true)
  })

  it('never from another message box the person is in: a Thread box, or one with words', () => {
    // The pinned Chat: the Thread column sits outside the terminal pane.
    document.body.innerHTML = ''
    const body = document.createElement('div')
    body.setAttribute('data-testid', 'agent-session-terminal')
    const wrap = document.createElement('div')
    wrap.setAttribute('data-terminal-pane-wrapper', '')
    const ptyBar = document.createElement('div')
    ptyBar.setAttribute('data-compose-bar', '')
    const pty = document.createElement('textarea')
    ptyBar.appendChild(pty)
    wrap.appendChild(ptyBar)
    const slot = document.createElement('div')
    slot.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    const threadBar = document.createElement('div')
    threadBar.setAttribute('data-compose-bar', '')
    const thread = document.createElement('textarea')
    threadBar.appendChild(thread)
    slot.appendChild(threadBar)
    body.append(wrap, slot)
    document.body.appendChild(body)
    // Thread first, across the pane's edge.
    expect(composeBarMayTakeFocus(pty)).toBe(false)
    thread.focus()
    expect(composeBarMayTakeFocus(pty)).toBe(false)
    // A box with words keeps it, even from a Thread box.
    const other = room(null)
    other.pty.value = 'half typed'
    other.pty.focus()
    const slot2 = document.createElement('div')
    slot2.setAttribute('data-testid', 'agent-session-thread-compose-slot')
    const bar2 = document.createElement('div')
    bar2.setAttribute('data-compose-bar', '')
    const thread2 = document.createElement('textarea')
    bar2.appendChild(thread2)
    slot2.appendChild(bar2)
    document.body.appendChild(slot2)
    expect(composeBarMayTakeFocus(thread2)).toBe(false)
    // An empty PTY box still gives the caret to the Thread box (Thread first).
    other.pty.value = ''
    expect(composeBarMayTakeFocus(thread2)).toBe(true)
  })

  it('never with Terminal or off, nor over a dialog', () => {
    const { thread } = room({})
    workspaceSwitchFocus = 'terminal'
    expect(composeBarMayTakeFocus(thread!)).toBe(false)
    workspaceSwitchFocus = 'off'
    expect(composeBarMayTakeFocus(thread!)).toBe(false)
    workspaceSwitchFocus = 'composer'
    const dialog = document.createElement('div')
    dialog.setAttribute('role', 'alertdialog')
    document.body.appendChild(dialog)
    expect(composeBarMayTakeFocus(thread!)).toBe(false)
  })
})

describe('focusComposeAfterAttach (a file just attached)', () => {
  function bar(text = '', opts: { hidden?: boolean } = {}): HTMLTextAreaElement {
    const wrap = document.createElement('div')
    if (opts.hidden) wrap.setAttribute('aria-hidden', 'true')
    const el = document.createElement('div')
    el.setAttribute('data-compose-bar', '')
    const ta = document.createElement('textarea')
    ta.value = text
    el.appendChild(ta)
    wrap.appendChild(el)
    document.body.appendChild(wrap)
    return ta
  }

  beforeEach(() => {
    document.body.innerHTML = ''
    settingsOpen = false
  })

  it('takes the caret to the end of the words, whatever the switch setting says', () => {
    for (const pref of ['terminal', 'off', 'composer']) {
      document.body.innerHTML = ''
      workspaceSwitchFocus = pref
      const ta = bar('Have a look')
      ta.setSelectionRange(0, 0)
      expect(focusComposeAfterAttach(ta)).toBe(true)
      expect(document.activeElement).toBe(ta)
      expect([ta.selectionStart, ta.selectionEnd]).toEqual([11, 11])
    }
  })

  it('not a hidden chat, not a box gone from the page, not none', () => {
    const hidden = bar('x', { hidden: true })
    expect(focusComposeAfterAttach(hidden)).toBe(false)
    const gone = bar('x')
    gone.remove()
    expect(focusComposeAfterAttach(gone)).toBe(false)
    expect(focusComposeAfterAttach(null)).toBe(false)
    expect(document.activeElement).toBe(document.body)
  })

  it('not over a dialog', () => {
    const ta = bar()
    const dialog = document.createElement('div')
    dialog.setAttribute('role', 'dialog')
    document.body.appendChild(dialog)
    expect(focusComposeAfterAttach(ta)).toBe(false)
    expect(document.activeElement).not.toBe(ta)
  })

  it("not out of another field or another agent's message box", () => {
    const ta = bar()
    const search = document.createElement('input')
    document.body.appendChild(search)
    search.focus()
    expect(focusComposeAfterAttach(ta)).toBe(false)
    expect(document.activeElement).toBe(search)
    const other = bar()
    other.focus()
    expect(focusComposeAfterAttach(ta)).toBe(false)
    expect(document.activeElement).toBe(other)
  })

  it('a box outside a compose bar (Zen): focused or not, the caret goes to the end; another Zen box keeps it', () => {
    const zen = document.createElement('textarea')
    zen.value = 'Look at this'
    document.body.appendChild(zen)
    expect(focusComposeAfterAttach(zen)).toBe(true)
    expect(document.activeElement).toBe(zen)
    expect([zen.selectionStart, zen.selectionEnd]).toEqual([12, 12])
    // Already focused, caret at the start: still moved to the end.
    zen.setSelectionRange(0, 0)
    expect(focusComposeAfterAttach(zen)).toBe(true)
    expect([zen.selectionStart, zen.selectionEnd]).toEqual([12, 12])
    // Another agent's Zen box has the caret: it stays there.
    const otherZen = document.createElement('textarea')
    document.body.appendChild(otherZen)
    otherZen.focus()
    expect(focusComposeAfterAttach(zen)).toBe(false)
    expect(document.activeElement).toBe(otherZen)
  })
})
