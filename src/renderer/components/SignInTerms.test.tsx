// @vitest-environment jsdom
//
// The brand's terms on a sign-in form (card #15706): where a brand sets
// links.terms and links.privacy, "By signing in, you agree to <company>'s
// Terms and Privacy Policy" above the password field, each word a link in
// a new tab; one link alone shows that one; neither (our brand) shows
// nothing.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'connect_hosts_read') return '[]'
    if (cmd === 'connect_hosts_write') return undefined
    if (cmd === 'k2_secret_get') return null
    throw new Error(`unexpected invoke: ${cmd}`)
  }),
}))
vi.mock('./TopBar/GateChrome', () => ({ default: () => <div data-testid="gate-chrome" /> }))

import { SignInTerms } from './SignInTerms'
import { BRAND_ID, COMPANY_NAME, PRIVACY_URL, TERMS_URL } from '@/lib/brand'

afterEach(() => {
  cleanup()
  vi.doUnmock('@/lib/brand')
  vi.resetModules()
})

/** The xy brand's own links (brand/xy/brand.toml). */
const XY = { company: 'Globex Corporation', terms: 'https://desk.example.invalid/terms', privacy: 'https://desk.example.invalid/privacy' }

describe('SignInTerms', () => {
  it('a brand with both links: the sentence, each word a link in a new tab (brand/xy)', () => {
    render(<SignInTerms {...XY} />)
    const p = screen.getByTestId('sign-in-terms')
    expect(p.textContent).toBe("By signing in, you agree to Globex Corporation's Terms and Privacy Policy")
    const terms = screen.getByRole('link', { name: 'Terms' })
    const privacy = screen.getByRole('link', { name: 'Privacy Policy' })
    expect(terms.getAttribute('href')).toBe(XY.terms)
    expect(privacy.getAttribute('href')).toBe(XY.privacy)
    for (const a of [terms, privacy]) {
      expect(a.getAttribute('target')).toBe('_blank')
      expect(a.getAttribute('rel')).toBe('noopener')
    }
  })

  it('one link shows alone', () => {
    const { unmount } = render(<SignInTerms company="Acme" terms="https://a.example/t" privacy="" />)
    expect(screen.getByTestId('sign-in-terms').textContent).toBe("By signing in, you agree to Acme's Terms")
    expect(screen.queryByRole('link', { name: 'Privacy Policy' })).toBeNull()
    unmount()
    render(<SignInTerms company="Acme" terms={null} privacy="https://a.example/p" />)
    expect(screen.getByTestId('sign-in-terms').textContent).toBe("By signing in, you agree to Acme's Privacy Policy")
    expect(screen.queryByRole('link', { name: 'Terms' })).toBeNull()
  })

  it('neither link shows nothing', () => {
    const { container } = render(<SignInTerms company="Acme" terms="" privacy="" />)
    expect(container.innerHTML).toBe('')
  })

  it('brand/k2 sets neither, so its sign-in shows nothing (unchanged)', () => {
    if (BRAND_ID !== 'k2') return
    expect([TERMS_URL, PRIVACY_URL]).toEqual(['', ''])
    const { container } = render(<SignInTerms />)
    expect(container.innerHTML).toBe('')
    expect(COMPANY_NAME).toBe('Alakazam Labs')
  })
})

describe('RemoteSignIn: the terms come before the password field', () => {
  it('a brand with both links shows them above the password input', async () => {
    vi.resetModules()
    vi.doMock('@/lib/brand', async (orig) => ({
      ...(await orig<typeof import('@/lib/brand')>()),
      COMPANY_NAME: XY.company,
      TERMS_URL: XY.terms,
      PRIVACY_URL: XY.privacy,
    }))
    const { RemoteSignIn } = await import('./RemoteSignIn')
    const host = {
      id: 'rpm', label: 'RPM box', hostname: 'rpm.k2.dev', username: 'alice', port: 443, secure: true,
      token: '', remember: false, lastConnectedAt: null,
    }
    render(<RemoteSignIn host={host} />)
    const terms = screen.getByTestId('sign-in-terms')
    const password = screen.getByPlaceholderText('Server password')
    expect(terms.textContent).toBe("By signing in, you agree to Globex Corporation's Terms and Privacy Policy")
    expect(terms.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('our brand shows no terms line on the form', async () => {
    if (BRAND_ID !== 'k2') return
    const { RemoteSignIn } = await import('./RemoteSignIn')
    const host = {
      id: 'rpm', label: 'RPM box', hostname: 'rpm.k2.dev', username: 'alice', port: 443, secure: true,
      token: '', remember: false, lastConnectedAt: null,
    }
    render(<RemoteSignIn host={host} />)
    expect(screen.getByPlaceholderText('Server password')).toBeTruthy()
    expect(screen.queryByTestId('sign-in-terms')).toBeNull()
  })
})
