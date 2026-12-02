// The k2.dev account card: sign in to the account, or who is signed in and
// Sign out. The session is kept in this computer's keychain
// (k2-account-session.ts), so the card is the same on every window, a
// remote one too.
//
// Moved whole out of Settings → Tunnel (K2ConnectSection), which renders it
// where it always was and passes its Address row (`address`, the tunnel's
// own picker). The profile panel's Profile page renders it alone. The sign-
// in and sign-out handlers, the keychain calls and the account routes are
// the ones Tunnel used; signing out asks nothing first, as before.

import { useEffect, useState } from 'react'
import { SettingRow, SettingsGroup } from '../controls/SettingControls'
import { BetaTag, Button, Callout, Input } from '@/components/ui'
import {
  signIn as accountSignIn,
  signOut as accountSignOut,
  refreshSession,
  listSubdomains,
  type K2Session,
  type K2Subdomain,
} from '../lib/k2-account'
import { clearAccountSession, readAccountSession, saveAccountSession } from './k2-account-session'
import { ACCOUNT_NAME, ACCOUNT_SITE, ACCOUNT_SITE_URL } from '@/lib/brand-copy'

export interface K2Account {
  session: K2Session | null
  /** The addresses the account owns (Tunnel's picker reads them). */
  subdomains: K2Subdomain[]
  setSubdomains(subs: K2Subdomain[]): void
  email: string
  setEmail(v: string): void
  password: string
  setPassword(v: string): void
  authBusy: boolean
  authError: { what: string; detail: string } | null
  signIn(): Promise<void>
  signOut(): Promise<void>
}

/** The k2.dev account session. While `active`, it is restored from the
 *  keychain (again whenever `reloadKey` changes), refreshed, and its
 *  addresses listed; a session that won't refresh is cleared. */
export function useK2Account(active = true, reloadKey: unknown = null): K2Account {
  const [session, setSession] = useState<K2Session | null>(null)
  const [subdomains, setSubdomains] = useState<K2Subdomain[]>([])
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [authBusy, setAuthBusy] = useState(false)
  const [authError, setAuthError] = useState<{ what: string; detail: string } | null>(null)

  useEffect(() => {
    if (!active) return
    let cancelled = false
    // Restore the k2.dev account session from the keychain (local).
    void (async () => {
      const stored = await readAccountSession()
      if (!stored || cancelled) return
      try {
        const fresh = await refreshSession(stored.refreshToken)
        if (cancelled) return
        setSession(fresh)
        if (fresh.refreshToken !== stored.refreshToken || fresh.email !== stored.email) {
          await saveAccountSession(fresh.refreshToken, fresh.email)
        }
        const subs = await listSubdomains(fresh.accessToken)
        if (!cancelled) setSubdomains(subs)
      } catch {
        await clearAccountSession()
        if (!cancelled) setSession(null)
      }
    })()
    return () => {
      cancelled = true
    }
  }, [active, reloadKey])

  const signIn = async (): Promise<void> => {
    setAuthBusy(true)
    setAuthError(null)
    try {
      const sess = await accountSignIn(email.trim(), password)
      setSession(sess)
      setPassword('')
      await saveAccountSession(sess.refreshToken, sess.email)
      try {
        const subs = await listSubdomains(sess.accessToken)
        setSubdomains(subs)
      } catch (e) {
        setAuthError({ what: "Signed in, but couldn't load your addresses.", detail: e instanceof Error ? e.message : String(e) })
      }
    } catch (e) {
      setAuthError({ what: "Couldn't sign in. Check your email and password.", detail: e instanceof Error ? e.message : String(e) })
    } finally {
      setAuthBusy(false)
    }
  }

  const signOut = async (): Promise<void> => {
    const token = session?.accessToken
    setSession(null)
    setSubdomains([])
    setAuthError(null)
    await clearAccountSession()
    if (token) void accountSignOut(token)
  }

  return {
    session,
    subdomains,
    setSubdomains,
    email,
    setEmail,
    password,
    setPassword,
    authBusy,
    authError,
    signIn,
    signOut,
  }
}

export function K2AccountCard({
  account,
  configured = false,
  address,
  onSignOut,
}: {
  account: K2Account
  /** A tunnel is set up: Sign in is a plain button rather than the accent. */
  configured?: boolean
  /** Rows under "Signed in as" (Tunnel: the Address picker). */
  address?: React.ReactNode
  /** Sign out, when the page has its own state to drop too (Tunnel). */
  onSignOut?: () => Promise<void>
}): React.JSX.Element {
  const { session, email, setEmail, password, setPassword, authBusy, authError } = account
  return (
    <SettingsGroup
      title={`${ACCOUNT_NAME} account`}
      badge={<BetaTag />}
      hint={
        session
          ? "Your account holds the addresses you've bought for your servers."
          : "Your account holds the addresses you've bought. Sign in to choose the one this server uses."
      }
      card
      testId="tunnel-account"
    >
      {!session ? (
        <form
          data-settings-id="k2-connect.account-login"
          aria-label={`Sign in to ${ACCOUNT_NAME}`}
          className="divide-y divide-[var(--color-border)]"
          onSubmit={(e) => {
            e.preventDefault()
            void account.signIn()
          }}
        >
          <SettingRow label="Email" field>
            <Input
              className="w-full type-control"
              type="email"
              autoComplete="email"
              aria-label="Email"
              placeholder="you@example.com"
              value={email}
              onChange={(e) => setEmail(e.target.value)}
            />
          </SettingRow>
          <SettingRow label="Password" field>
            <Input
              className="w-full type-control"
              type="password"
              autoComplete="current-password"
              aria-label="Password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
          </SettingRow>
          <SettingRow
            label="Sign in to choose an address"
            hint={
              <>
                No account yet? Create one at{' '}
                <a href={ACCOUNT_SITE_URL} target="_blank" rel="noreferrer" data-k2-focus="" className="relative px-0.5 -mx-0.5 text-[var(--color-accent-text)] hover:underline no-drag">
                  {ACCOUNT_SITE}
                </a>
                .
              </>
            }
            below={
              authError ? (
                <Callout tone="error" role="alert">
                  <p className="type-hint">{authError.what}</p>
                  <p className="type-hint text-[var(--color-text-secondary)]">The server said: {authError.detail.replace(/[.\s]+$/, '')}.</p>
                </Callout>
              ) : undefined
            }
          >
            <Button type="submit" variant={configured ? 'default' : 'accent'} disabled={authBusy || !email.trim() || !password}>
              {authBusy ? 'Signing in…' : 'Sign in'}
            </Button>
          </SettingRow>
        </form>
      ) : (
        <>
          <SettingRow
            settingId="k2-connect.account-login"
            label={<>Signed in as {session.email || 'your account'}</>}
            hint="Signing out keeps the tunnel as it is."
            below={
              authError ? (
                <Callout tone="error" role="alert">
                  <p className="type-hint">{authError.what}</p>
                  <p className="type-hint text-[var(--color-text-secondary)]">The server said: {authError.detail.replace(/[.\s]+$/, '')}.</p>
                </Callout>
              ) : undefined
            }
          >
            <Button variant="quiet" onClick={() => void (onSignOut ?? account.signOut)()}>
              Sign out
            </Button>
          </SettingRow>
          {address}
        </>
      )}
    </SettingsGroup>
  )
}
