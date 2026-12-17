// Settings → Server handle status card: every state says whether this server can be
// reached, where, and offers the one next step.
import { describe, it, expect } from 'vitest'
import { summarizeTunnel, type TunnelFacts } from './tunnel-status'
import { PRODUCT_NAME } from '@/lib/brand'

const base: TunnelFacts = {
  loaded: true,
  readError: null,
  running: false,
  enabled: true,
  released: false,
  frpcInstalled: true,
  tokenSet: true,
  subdomain: 'alex',
  signedIn: true,
  hasAddresses: true,
  starting: false,
  startError: null,
  listenerName: null,
}

describe('summarizeTunnel', () => {
  it('loading, then a failed read with Try again and the reason', () => {
    expect(summarizeTunnel({ ...base, loaded: false }).state).toBe('loading')
    const failed = summarizeTunnel({ ...base, loaded: false, readError: 'database is locked' })
    expect(failed).toMatchObject({ state: 'read-failed', tone: 'error', action: 'try-again', detail: 'database is locked' })
  })

  it('reachable offers Turn off', () => {
    const s = summarizeTunnel({ ...base, running: true })
    expect(s).toMatchObject({ state: 'reachable', tone: 'ok', word: 'Reachable', action: 'turn-off' })
  })

  it('a running tunnel whose listener holds another name needs a repair', () => {
    const s = summarizeTunnel({ ...base, running: true, listenerName: 'old' })
    expect(s).toMatchObject({ state: 'repair', tone: 'warn', action: 'repair' })
    expect(s.hint).toContain('old.k2.dev')
  })

  it('connecting while a Turn on is in flight', () => {
    expect(summarizeTunnel({ ...base, starting: true })).toMatchObject({ state: 'connecting', action: null })
  })

  it('a failed Turn on says what failed, the reason, and Try again', () => {
    const s = summarizeTunnel({ ...base, startError: 'relay refused the connection' })
    expect(s).toMatchObject({ state: 'failed', tone: 'error', action: 'try-again', detail: 'relay refused the connection' })
    expect(s.hint).toContain('alex.k2.dev')
  })

  it('a missing helper program says how to fix it', () => {
    const s = summarizeTunnel({ ...base, frpcInstalled: false })
    expect(s).toMatchObject({ state: 'missing-helper', tone: 'error', action: 'check-again' })
    expect(s.hint).toContain('frpc')
  })

  // 0.47.6: the advice follows the SERVER's OS (this window may be viewing
  // a remote server). Windows Security quarantines frpc.exe; Homebrew is
  // macOS only.
  describe('a missing helper, by the server\'s OS', () => {
    const missing = (os: string | null, frpcExpected: string | null = null) =>
      summarizeTunnel({ ...base, frpcInstalled: false, os, frpcExpected })

    it('windows: Windows Security removed frpc.exe; allow or restore it; names where it belongs', () => {
      const at = 'C:\\Users\\a\\AppData\\Local\\K5\\frpc.exe'
      const s = missing('windows', at)
      expect(s).toMatchObject({ state: 'missing-helper', tone: 'error', action: 'check-again', link: null })
      expect(s.hint).toContain('Windows Security probably removed frpc.exe')
      expect(s.hint).toContain('Virus & threat protection → Protection history')
      expect(s.hint).toContain('Allow on device (or Restore)')
      expect(s.hint).toContain(at)
      expect(missing('windows').hint).not.toContain('looks for it at')
    })

    it('macos: Homebrew or the frp releases page, as before', () => {
      const s = missing('macos')
      expect(s.hint).toContain('Homebrew')
      expect(s.link).toEqual({ href: 'https://github.com/fatedier/frp/releases', label: 'Open the frp releases page' })
    })

    it('linux: reinstall or the package manager', () => {
      const s = missing('linux')
      expect(s.hint).toContain('Reinstall')
      expect(s.hint).toContain('package manager')
      expect(s.link).toBeNull()
    })

    it('an older server that does not say its OS gets neutral advice', () => {
      const s = missing(null)
      expect(s.state).toBe('missing-helper')
      expect(s.hint).toContain('frpc')
      expect(s.hint).toContain('frp releases page')
      expect(s.link?.href).toBe('https://github.com/fatedier/frp/releases')
    })

    // The hints describe the server, which may be another machine, and name the button as it reads.
    it('guard: each hint, word for word: the server, never this computer, and the "Check again" button', () => {
      const at = 'C:\\Users\\a\\AppData\\Local\\K5\\frpc.exe'
      expect(missing('windows', at).hint).toBe(
        `Windows Security probably removed frpc.exe, the helper program the connection needs. On the server, open Windows Security → Virus & threat protection → Protection history, choose Allow on device (or Restore) for frpc.exe, then choose Check again. ${PRODUCT_NAME} looks for it at ${at}.`,
      )
      expect(missing('macos').hint).toBe("The connection needs a helper program called frpc, and it isn't on this server. Install it with Homebrew or from the frp releases page, then choose Check again.")
      expect(missing('linux').hint).toBe(`The connection needs a helper program called frpc, and it isn't on this server. Reinstall ${PRODUCT_NAME}, or install frpc with the package manager, then choose Check again.`)
      expect(missing(null).hint).toBe(`The connection needs a helper program called frpc, and it isn't on this server. Reinstall ${PRODUCT_NAME}, or get frpc from the frp releases page, then choose Check again.`)
      for (const os of ['windows', 'macos', 'linux', null, 'freebsd']) {
        const hint = missing(os).hint
        expect([os, /this computer/i.test(hint)]).toEqual([os, false])
        expect([os, hint.endsWith('then choose Check again.')]).toEqual([os, true])
      }
    })

    it('never says Homebrew outside macOS', () => {
      for (const os of ['windows', 'linux', null, 'freebsd']) {
        const s = missing(os, 'C:\\x\\frpc.exe')
        expect(s.hint, String(os)).not.toMatch(/homebrew|brew/i)
        expect(s.link?.label ?? '', String(os)).not.toMatch(/homebrew|brew/i)
      }
    })
  })

  it('not set up points at the next step for each account state', () => {
    const fresh = { ...base, tokenSet: false, subdomain: '' }
    expect(summarizeTunnel({ ...fresh, signedIn: false }).hint).toContain('Sign in')
    expect(summarizeTunnel(fresh).hint).toContain('Choose')
    expect(summarizeTunnel({ ...fresh, hasAddresses: false }).hint).toContain('no handles')
    expect(summarizeTunnel(fresh)).toMatchObject({ state: 'not-set-up', action: null })
  })

  it('off by choice and ready both offer Turn on', () => {
    expect(summarizeTunnel({ ...base, enabled: false })).toMatchObject({ state: 'paused', action: 'turn-on' })
    expect(summarizeTunnel(base)).toMatchObject({ state: 'ready', action: 'turn-on' })
  })

  it('released asks for a new handle', () => {
    expect(summarizeTunnel({ ...base, tokenSet: false, released: true })).toMatchObject({ state: 'released', tone: 'warn', action: null })
  })
})
