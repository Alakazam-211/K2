// RemoteSignIn — the full-screen sign-in for a saved K2 server with no
// live session token (or a rejected/expired one). connect-users (#617):
//
//   "Password not remembered (or remembered-but-rejected/expired) →
//    full-screen sign-in for that specific server (pre-filled label +
//    address + username, focus the password field), then connect."
//
// Mounted by ConnectionGate when `pendingSignIn` is set on the
// connect-host store. On success it:
//   - exchanges {username, password} for a session token via
//     loginToHost (POST /cli/auth/login) — which commits the session
//     token into the store + caches it to the keychain
//   - if "Remember password" → caches the PASSWORD to the OS keychain
//     (saveRememberedPassword) and persists remember:true only if that
//     write succeeded; a failed write is toasted (GH #42); else forgets it
//   - selectHost(host) to commit the switch (gate re-polls + mounts)
//
// If the password is already remembered, we auto-login on mount without
// prompting.
//
// Forced rotation (PRD connect-login-edge-only W1–W4): when the login
// answers `mustChangePassword: true` the host is NOT signed in yet — the
// form is replaced by the shared PasswordRotationStep (temp password
// prefilled), which changes the password and re-logs-in; only then do we
// commit + switch. The store's `signInRotate` flag opens the overlay
// DIRECTLY on that step (pickHost's remembered-temp-password auto-login,
// and the W2 data-plane `password_change_required` route-back).
//
// The bar: with the Home | Server bar on, a sign-in that will move a window
// already showing a bar (`swap`) draws the pending bar for this server, as
// the connecting screen does, so the bar stays put through the hand-off.
// The startup sign-in and the tile's management sign-in keep today's bar.
// The card, fields and buttons come from sign-in-look (the shared ones).

import { applyStartPage } from '@/stores/page-view'
import React, { useEffect, useRef, useState } from 'react'
import {
  useConnectHostStore,
  saveRememberedPassword,
  forgetPassword,
  loginToHost,
  hostBaseUrl,
  type ConnectHost,
} from '@/stores/connect-host'
import { resolveCrossBrandLogin, signingInLine } from '@/lib/cross-brand-signin'
import { IconLock } from '@/components/icons/IconLock'
import { isWebClient } from '@/lib/is-web'
import GateChrome from './TopBar/GateChrome'
import { PasswordRotationStep } from './PasswordRotationStep'
import { useToastStore } from '@/stores/toast'
import { Checkbox } from '@/components/ui'
import { SignInButton, SignInCard, SignInField } from './sign-in-look'
import { SignInTerms } from './SignInTerms'
import { useSingleFlight } from '@/lib/use-single-flight'
import { autoSignIn, blockedNote, canForgetSaved, savedPasswordFor } from '@/lib/auto-sign-in'

/** Shown when the host says "remember" but the keychain has no password
 *  (GH #42) — instead of a checked box over a silently empty field. */
export const REMEMBERED_PASSWORD_MISSING =
  'Your saved password was not found in the keychain. Enter it again to sign in and save it.'

/** The pending rotation: the host carrying its RESTRICTED session token,
 *  the temporary password we know (may be empty on the W2 route-back), and
 *  the remember intent to apply to the NEW password once set. */
interface RotationState {
  host: ConnectHost
  tempPassword: string
  rememberPw: boolean
}

export function RemoteSignIn({
  host,
  swap = false,
}: {
  host: ConnectHost
  /** The window has shown a connected bar (not the startup sign-in). */
  swap?: boolean
}): React.JSX.Element {
  const selectHost = useConnectHostStore((s) => s.selectHost)
  const addHost = useConnectHostStore((s) => s.addHost)
  const cancelSignIn = useConnectHostStore((s) => s.cancelSignIn)
  // false ⇒ tile "Sign in" for management: cache the token but DON'T switch the
  // active daemon (the overlay just closes, staying on the current view).
  const activate = useConnectHostStore((s) => s.signInActivate)
  // true ⇒ open straight on the rotation step with `host.token` (restricted).
  const openOnRotate = useConnectHostStore((s) => s.signInRotate)

  // Hosted web / first-time same-origin hosts often have no saved username
  // (boot seeds hostname only). Always allow editing; pre-fill when known.
  const [username, setUsername] = useState(host.username ?? '')
  const [password, setPassword] = useState('')
  const web = isWebClient()
  // Default the remember toggle to the host's saved intent. The hosted web
  // client never remembers a password (no toggle; sign in again).
  const hostRemember = !web && host.remember
  const [remember, setRemember] = useState(hostRemember)
  const [busy, setBusy] = useState(false)
  const flight = useSingleFlight()
  const [error, setError] = useState<string | null>(null)
  // "Forget saved password" after the server refused it: offered, then done.
  const [forget, setForget] = useState<'none' | 'ask' | 'done'>('none')
  const [rotation, setRotation] = useState<RotationState | null>(() =>
    openOnRotate && host.token
      ? { host, tempPassword: '', rememberPw: hostRemember }
      : null,
  )
  const usernameRef = useRef<HTMLInputElement | null>(null)
  const passwordRef = useRef<HTMLInputElement | null>(null)
  // Username is locked only when a non-empty value was already configured
  // on a desktop saved host (classic flow). Web / empty always editable.
  const usernameLocked = !web && Boolean(host.username?.trim())

  // 0.46.20: a server of another brand says so before a password is typed
  // ("Signing in to <host> (<product>)"), or why it can't be signed in to
  // from this app. Hosts outside the built-in zone list read nothing.
  const [brandLine, setBrandLine] = useState<string | null>(null)
  useEffect(() => {
    let live = true
    void resolveCrossBrandLogin(hostBaseUrl(host)).then((plan) => {
      if (!live) return
      if (plan.kind === 'edge') setBrandLine(signingInLine(host.hostname, plan.productName))
      else if (plan.kind === 'refused') setError(plan.reason)
    })
    return () => {
      live = false
    }
  }, [host])

  const address = host.secure && host.port === 443
    ? host.hostname
    : `${host.hostname}:${host.port}`

  // The commit half of a sign-in: loginToHost already committed the session
  // token + lastConnectedAt into the store; persist remember intent + the
  // keychain side, then switch (or just close for the management path).
  // Shared by the password form and the rotation step (which arrives here
  // with the NEW password).
  const finalize = async (
    uname: string,
    token: string,
    pw: string,
    rememberPw: boolean,
  ): Promise<void> => {
    // Keychain first (GH #42): "remember" is only saved when the password
    // really landed in the keychain; a failed write is shown, not swallowed.
    let remembered = false
    if (rememberPw) {
      const failure = await saveRememberedPassword(host.id, pw)
      if (failure) {
        useToastStore.getState().addToast(failure, 'error', 12000)
      } else {
        remembered = true
      }
    } else {
      await forgetPassword(host.id)
    }
    const refreshed = useConnectHostStore.getState().hosts.find((h) => h.id === host.id)
    const updated: ConnectHost = {
      ...(refreshed ?? { ...host, username: uname }),
      username: uname,
      token,
      remember: remembered,
      lastConnectedAt: Date.now(),
    }
    addHost(updated) // re-persists the (token-less) list with remember + lastConnectedAt
    // Switcher path ⇒ switch (the gate re-polls against the new host and
    // mounts on accept). Management path ⇒ just close the overlay; the token is
    // cached so the tile's owner controls work, and we stay on the current view.
    if (activate) {
      selectHost(updated)
      // Signed in and switched: the window opens on the start page (unless
      // a page was already chosen here).
      applyStartPage()
    } else {
      cancelSignIn()
    }
  }

  // Shared login path used by both the auto-login effect and the submit
  // handler. 'done' → committed + switched/closed; 'rotate' → the daemon
  // wants a new password first (rotation step now showing, NOT signed in);
  // 'failed' → reason surfaced, form left for manual entry.
  const doLogin = async (
    pw: string,
    rememberPw: boolean,
    user = username,
    auto = false,
  ): Promise<'done' | 'rotate' | 'failed'> => {
    const uname = user.trim()
    if (!uname) {
      setError('Enter your username.')
      return 'failed'
    }
    const hostWithUser: ConnectHost = { ...host, username: uname }
    const result = auto ? await autoSignIn(hostWithUser, pw) : await loginToHost(hostWithUser, pw)
    if (!result.ok) {
      setError(result.reason || null)
      return 'failed'
    }
    if (result.mustChangePassword) {
      setError(null)
      setRotation({
        host: { ...hostWithUser, token: result.token },
        tempPassword: pw,
        rememberPw,
      })
      return 'rotate'
    }
    await finalize(uname, result.token, pw, rememberPw)
    return 'done'
  }

  // Auto-login if the password was remembered AND we have a username;
  // otherwise focus username (if empty) or password for manual entry.
  // (connect-users #617: "If the password was remembered, auto-login
  // without prompting.")
  //
  // Opened on the rotation step (signInRotate): no auto-login — the session
  // already exists — and no prefill: the saved password is not read back
  // after a must-change answer elsewhere; the person types it. (A rotation
  // this form's own sign-in opens keeps the password it just sent.)
  useEffect(() => {
    let cancelled = false
    void (async () => {
      if (openOnRotate && host.token) return
      if (hostRemember && host.username?.trim()) {
        // Through the gate: null once the server refused it (or wants a
        // new one), so it is not read, held or sent again.
        const pw = await savedPasswordFor(host)
        if (cancelled) return
        if (pw) {
          setBusy(true)
          // The saved password goes through the automatic sign-in gate: no
          // try when one already failed for this server (shows why).
          const outcome = await flight.run(() => doLogin(pw, true, host.username, true))
          if (cancelled) return
          if (outcome === 'done') return // switched away — overlay will unmount
          // 'rotate': the step is showing. 'failed': remembered password was
          // rejected/expired → fall through to manual entry.
          setBusy(false)
          if (outcome === 'rotate') return
        } else {
          // Blocked: say why. Else saved as remembered, but the keychain
          // has nothing (GH #42).
          setError(blockedNote(host) ?? REMEMBERED_PASSWORD_MISSING)
        }
        // Refused or must-change: offer to forget it from the keychain.
        if ((await canForgetSaved(host)) && !cancelled) setForget('ask')
      }
      if (!username.trim()) {
        usernameRef.current?.focus()
      } else {
        passwordRef.current?.focus()
      }
    })()
    return () => { cancelled = true }
    // host id is the stable identity; doLogin closes over `host` which is
    // stable for a given pendingSignIn render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [host.id])

  // The person chose to forget the refused saved password: out of the
  // keychain, and this server no longer says it remembers one.
  const forgetSaved = async (): Promise<void> => {
    await forgetPassword(host.id)
    const saved = useConnectHostStore.getState().hosts.find((h) => h.id === host.id)
    if (saved) addHost({ ...saved, remember: false })
    setRemember(false)
    setForget('done')
  }

  // One request per submit: Enter + click or a double click before the
  // re-render would otherwise each send the password (the ref guard is
  // shared with the auto-login above). Re-enabled on the answer.
  const submit = (): Promise<unknown> =>
    flight.run(async () => {
      if (!username.trim()) {
        setError('Enter your username.')
        usernameRef.current?.focus()
        return
      }
      if (!password) {
        setError('Enter the server password.')
        return
      }
      setBusy(true)
      setError(null)
      const outcome = await doLogin(password, remember)
      if (outcome !== 'done') setBusy(false)
    })

  // The pending bar for this server, only when signing in moves the window.
  const bar = <GateChrome signInTo={swap && activate ? host : undefined} />

  if (rotation) {
    return (
      <div className="fixed inset-0 z-[10000] flex flex-col bg-[var(--color-bg)] text-[var(--color-text-primary)]">
        {bar}
        <div className="flex-1 min-h-0 flex items-center justify-center">
          <SignInCard className="flex flex-col gap-3.5">
            <div className="flex items-center gap-1 text-[12px] text-[var(--color-text-muted)] font-mono">
              {host.secure && <IconLock className="w-3 h-3 flex-shrink-0" />}
              {rotation.host.username ? `${rotation.host.username}@` : ''}
              {address}
            </div>
            <PasswordRotationStep
              host={rotation.host}
              initialCurrentPassword={rotation.tempPassword}
              variant="overlay"
              onDone={({ token, newPassword }) =>
                finalize(rotation.host.username ?? username, token, newPassword, rotation.rememberPw)
              }
              onCancel={() => {
                // Back out: a restricted session is useless — drop the step
                // and (re-auth path) return to the password form, or close.
                if (openOnRotate) {
                  cancelSignIn()
                } else {
                  setRotation(null)
                  setPassword('')
                }
              }}
            />
          </SignInCard>
        </div>
      </div>
    )
  }

  return (
    <div className="fixed inset-0 z-[10000] flex flex-col bg-[var(--color-bg)] text-[var(--color-text-primary)]">
      {bar}
      <div className="flex-1 min-h-0 flex items-center justify-center">
      <SignInCard>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          void submit()
        }}
        className="flex flex-col gap-3.5"
      >
        <div className="flex flex-col gap-1">
          <div className="text-[15px] font-semibold text-[var(--color-text-primary)]">
            Sign in to {host.label}
          </div>
          <div className="flex items-center gap-1 text-[12px] text-[var(--color-text-muted)] font-mono">
            {host.secure && <IconLock className="w-3 h-3 flex-shrink-0" />}
            {address}
          </div>
          {brandLine ? (
            <div className="text-[12px] text-[var(--color-text-secondary)]" data-cross-brand-line>
              {brandLine}
            </div>
          ) : null}
        </div>

        <label className="flex flex-col gap-1.5 text-[12px] text-[var(--color-text-secondary)]">
          Username
          <SignInField
            ref={usernameRef}
            type="text"
            value={username}
            readOnly={usernameLocked}
            disabled={busy}
            onChange={(e) => setUsername(e.target.value)}
            placeholder="Your username on this server"
            autoComplete="username"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            // Locked to this server's login: the name reads quieter, the
            // field keeps its full edge (3:1), as a read-only field does.
            className={`${usernameLocked ? 'text-[var(--color-text-secondary)] ' : ''}disabled:opacity-60`}
          />
        </label>

        <SignInTerms />

        <label className="flex flex-col gap-1.5 text-[12px] text-[var(--color-text-secondary)]">
          Password
          <SignInField
            ref={passwordRef}
            type="password"
            value={password}
            disabled={busy}
            onChange={(e) => setPassword(e.target.value)}
            placeholder="Server password"
            autoComplete="current-password"
            className="disabled:opacity-60"
          />
        </label>

        {!web && (
          <label className="flex items-center gap-2 text-[12px] text-[var(--color-text-secondary)] cursor-pointer select-none">
            <Checkbox
              checked={remember}
              disabled={busy}
              onChange={(e) => setRemember(e.target.checked)}
            />
            Remember password (stored in your OS keychain)
          </label>
        )}

        {error && (
          <div className="text-[12px] text-[var(--color-status-error-soft)]" role="alert">
            {error}
          </div>
        )}
        {forget === 'ask' && (
          <button
            type="button"
            onClick={() => void forgetSaved()}
            className="self-start text-[12px] text-[var(--color-text-secondary)] underline hover:text-[var(--color-text-primary)] cursor-pointer"
          >
            Forget saved password
          </button>
        )}
        {forget === 'done' && (
          <div className="text-[12px] text-[var(--color-text-muted)]" role="status">
            Saved password forgotten.
          </div>
        )}

        <div className="flex gap-2 mt-1">
          <SignInButton primary type="submit" disabled={busy}>
            {busy ? 'Connecting…' : 'Connect'}
          </SignInButton>
          <SignInButton onClick={cancelSignIn} disabled={busy}>
            Cancel
          </SignInButton>
        </div>
      </form>
      </SignInCard>
      </div>
    </div>
  )
}
