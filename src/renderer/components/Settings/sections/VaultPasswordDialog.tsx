// Settings → Vault → set up (or change) the vault password: one form and
// one submit (0.47.0). Who you are comes first (on a brand-new server, the
// username and sign-in password that make you its Owner; with several
// Owner logins, which one is yours; then your sign-in password), and the
// new vault password last. The typed passwords live in this dialog only
// and are emptied once saved.

import React, { useEffect, useId, useRef, useState } from 'react'
import { Button, Callout, Input, Radio } from '@/components/ui'
import { daemonErrorOf, daemonErrorText } from '@/lib/daemon-error'
import { AccessSheet as Sheet, DIALOG_FIELD as FIELD, DIALOG_LABEL as LABEL, FailedNote, Field } from './AccessDialogs'
import { lockoutSecondsOf, ownerOnlyLine, signInPasswordMinLen, vaultApi, vaultPasswordMinLen, type VaultSetupForm } from './vault-api'

/** The form's top line: what each of the two passwords is for. */
export function vaultPasswordIntro(changing: boolean): string {
  return `Your sign-in password proves you’re the Owner. The vault password locks your saved secrets: keep it somewhere safe.${
    changing ? ' Saved secrets stay as they are.' : ''
  }`
}

/** "Too many tries. Wait 3 minutes, then try again." */
export function lockoutWords(seconds: number): string {
  const s = Math.max(1, Math.ceil(seconds))
  const wait = s < 60 ? `${s} second${s === 1 ? '' : 's'}` : `${Math.ceil(s / 60)} minute${Math.ceil(s / 60) === 1 ? '' : 's'}`
  return `Too many tries. Wait ${wait}, then try again.`
}

const atLeast = (n: number): string => `${n} characters or more.`

/** Set up (or change) the vault password (0.47.0): an Owner only, in one
 *  form and one submit: the Owner's own sign-in password and the new vault
 *  password (twice). No confirm sheet, no Touch ID step, never the vault
 *  password as the check. On a brand-new server with no Owner login the
 *  same form asks for a username and the sign-in password again: the
 *  server makes that Owner login in the same step. */
export function VaultPasswordDialog({
  onClose,
  onSaved,
  changing = false,
  setupForm,
}: {
  onClose: () => void
  onSaved: (ownerLoginCreated?: string) => void
  changing?: boolean
  /** The server's `setupForm` (vault/status): the right form up front. */
  setupForm?: VaultSetupForm
}): React.JSX.Element {
  const formId = useId()
  const firstId = useId()
  const againId = useId()
  const ownId = useId()
  const ownAgainId = useId()
  const nameId = useId()
  const ownRef = useRef<HTMLInputElement>(null)
  const [first, setFirst] = useState('')
  const [again, setAgain] = useState('')
  const [own, setOwn] = useState('')
  const [ownAgain, setOwnAgain] = useState('')
  const logins = setupForm?.ownerLogins
  const [name, setName] = useState('')
  // What the form needs beyond the two passwords: nothing (one Owner login,
  // or the signed-in Owner), the first Owner login's name (a brand-new
  // server), or which Owner login (several). From the server's
  // `setupForm` up front; an older daemon says so by error code instead.
  const [needs, setNeeds] = useState<'none' | 'new-owner' | 'which-owner'>(() =>
    !logins ? 'none' : logins.length === 0 ? 'new-owner' : logins.length > 1 ? 'which-owner' : 'none',
  )
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)
  // A wrong sign-in password, said on its own field.
  const [ownWrong, setOwnWrong] = useState<string | null>(null)
  const [firstLeft, setFirstLeft] = useState(false)
  const [ownLeft, setOwnLeft] = useState(false)
  const [onlyOwner, setOnlyOwner] = useState(setupForm?.mayAnswer === false)
  // Too many wrong passwords: Save waits until this time.
  const [lockedUntil, setLockedUntil] = useState<number | null>(() => {
    const s = lockoutSecondsOf(setupForm)
    return s ? Date.now() + s * 1000 : null
  })
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (lockedUntil === null) return
    const t = setInterval(() => {
      const at = Date.now()
      setNow(at)
      if (at >= lockedUntil) setLockedUntil(null)
    }, 1000)
    return () => clearInterval(t)
  }, [lockedUntil])
  const lockedFor = lockedUntil !== null && lockedUntil > now ? (lockedUntil - now) / 1000 : 0

  const vaultMin = vaultPasswordMinLen(setupForm)
  // The sign-in rule matters only for a new sign-in password (a brand-new
  // server), and only when the server says it.
  const ownMin = needs === 'new-owner' ? signInPasswordMinLen(setupForm) : null
  const oneLogin = logins && logins.length === 1 ? logins[0] : null
  const picker = needs === 'which-owner' && logins !== undefined && logins.length > 1
  // A typed name: a brand-new server's username, or which Owner login when
  // an older daemon said there are several only after Save.
  const nameField = needs === 'new-owner' || (needs === 'which-owner' && !picker)
  const mismatch = again !== '' && first !== again
  const ownMismatch = needs === 'new-owner' && ownAgain !== '' && own !== ownAgain
  const firstShort = firstLeft && first !== '' && first.length < vaultMin
  const ownShort = ownMin !== null && ownLeft && own !== '' && own.length < ownMin
  const ready =
    first.length >= vaultMin &&
    first === again &&
    own !== '' &&
    (ownMin === null || own.length >= ownMin) &&
    (needs === 'none' || name.trim() !== '') &&
    (needs !== 'new-owner' || own === ownAgain)

  const lockFrom = async (e: unknown): Promise<boolean> => {
    let secs = lockoutSecondsOf(e)
    if (secs === null) {
      try {
        secs = lockoutSecondsOf((await vaultApi.status()).setupForm)
      } catch {
        secs = null
      }
    }
    if (secs === null) return false
    const at = Date.now()
    setNow(at)
    setLockedUntil(at + secs * 1000)
    return true
  }

  const save = async (): Promise<void> => {
    if (!ready || busy || lockedFor > 0) return
    setBusy(true)
    setProblem(null)
    setOwnWrong(null)
    try {
      const r = await vaultApi.setPassword({ password: first, ownerPassword: own, ...(needs === 'none' ? {} : { ownerLogin: name.trim() }) })
      setFirst('')
      setAgain('')
      setOwn('')
      setOwnAgain('')
      onSaved(r.ownerLoginCreated)
    } catch (e) {
      const code = daemonErrorOf(e)?.code
      if (code === 'owner_login_needed') {
        setNeeds('new-owner')
        return
      }
      if (code === 'owner_login_required') {
        setNeeds('which-owner')
        return
      }
      if (code === 'owner_only') {
        setOnlyOwner(true)
        return
      }
      if (code === 'confirm_failed') {
        // Only the sign-in password was wrong: empty it and go back to it;
        // the vault passwords stay as typed.
        const who = needs === 'none' ? oneLogin : name.trim() || null
        setOwn('')
        setOwnLeft(false)
        setOwnWrong(`That isn’t your sign-in password${who ? ` for ${who}` : ''}.`)
        ownRef.current?.focus()
        return
      }
      if (code === 'confirm_locked' && (await lockFrom(e))) return
      setProblem(daemonErrorText(e))
    } finally {
      setBusy(false)
    }
  }

  const title = changing ? 'Change the vault password' : 'Set up a vault password'
  // Not an Owner (an older daemon's `owner_only`): the one line and Close.
  if (onlyOwner) {
    return (
      <Sheet
        title={title}
        onClose={onClose}
        testId="vault-password-setup"
        footer={
          <Button variant="ghost" size="md" onClick={onClose} data-testid="vault-password-close">
            Close
          </Button>
        }
      >
        <p role="alert" data-testid="vault-password-owner-only" className="type-hint text-[var(--color-text-secondary)]">
          {ownerOnlyLine(changing, setupForm)}
        </p>
      </Sheet>
    )
  }

  const ownProblem = lockedFor > 0 ? lockoutWords(lockedFor) : ownWrong ?? (ownShort && ownMin !== null ? atLeast(ownMin) : null)
  return (
    <Sheet
      title={title}
      intro={<span data-testid="vault-password-intro">{vaultPasswordIntro(changing)}</span>}
      onClose={onClose}
      busy={busy}
      testId="vault-password-setup"
      footer={
        <>
          <Button variant="ghost" size="md" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button type="submit" form={formId} variant="accent" size="md" disabled={!ready || busy || lockedFor > 0} data-testid="vault-password-save">
            Save
          </Button>
        </>
      }
    >
      <form
        id={formId}
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault()
          void save()
        }}
      >
        {needs === 'new-owner' ? (
          <Callout tone="info" className="type-hint" data-testid="vault-password-new-owner">
            No one owns this server yet. The username and password below make you its Owner. You’ll use them to sign in.
          </Callout>
        ) : needs === 'which-owner' && !picker ? (
          <Callout tone="info" className="type-hint" data-testid="vault-password-which-owner">
            This server has more than one Owner login. Type yours.
          </Callout>
        ) : null}
        {picker ? (
          <fieldset className="space-y-1.5" data-testid="vault-password-owner-pick">
            <legend className={LABEL}>Your Owner login</legend>
            {(logins ?? []).map((l) => (
              <label key={l} className="flex items-center gap-2 type-row">
                <Radio name="vault-password-owner" checked={name === l} onChange={() => setName(l)} />
                {l}
              </label>
            ))}
          </fieldset>
        ) : nameField ? (
          <Field label={needs === 'new-owner' ? 'Username' : 'Your Owner login'} htmlFor={nameId} hint={needs === 'new-owner' ? 'What you’ll type to sign in, for example sam.' : undefined}>
            <Input
              id={nameId}
              autoComplete="username"
              spellCheck={false}
              className={FIELD}
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoFocus
              data-testid="vault-password-owner-login"
            />
          </Field>
        ) : null}
        <Field
          label={needs === 'none' && oneLogin ? `Your sign-in password for ${oneLogin}` : 'Your sign-in password'}
          htmlFor={ownId}
          hint={needs === 'new-owner' ? `${ownMin !== null ? `${atLeast(ownMin)} ` : ''}Not the vault password.` : 'The password you sign in with. Not the vault password.'}
          problem={ownProblem}
        >
          <Input
            ref={ownRef}
            id={ownId}
            type="password"
            autoComplete={needs === 'new-owner' ? 'new-password' : 'current-password'}
            className={FIELD}
            value={own}
            onChange={(e) => {
              setOwn(e.target.value)
              setOwnWrong(null)
            }}
            onBlur={() => setOwnLeft(true)}
            autoFocus={!nameField}
            aria-invalid={ownProblem ? true : undefined}
            data-testid="vault-password-own"
          />
        </Field>
        {needs === 'new-owner' ? (
          <Field label="Your sign-in password, again" htmlFor={ownAgainId} problem={ownMismatch ? 'The two don’t match.' : undefined}>
            <Input
              id={ownAgainId}
              type="password"
              autoComplete="new-password"
              className={FIELD}
              value={ownAgain}
              onChange={(e) => setOwnAgain(e.target.value)}
              aria-invalid={ownMismatch ? true : undefined}
              data-testid="vault-password-own-again"
            />
          </Field>
        ) : null}
        <Field label="New vault password" htmlFor={firstId} hint={atLeast(vaultMin)} problem={firstShort ? atLeast(vaultMin) : undefined}>
          <Input
            id={firstId}
            type="password"
            autoComplete="new-password"
            className={FIELD}
            value={first}
            onChange={(e) => setFirst(e.target.value)}
            onBlur={() => setFirstLeft(true)}
            aria-invalid={firstShort ? true : undefined}
            data-testid="vault-password-new"
          />
        </Field>
        <Field label="New vault password, again" htmlFor={againId} problem={mismatch ? 'The two don’t match.' : undefined}>
          <Input
            id={againId}
            type="password"
            autoComplete="new-password"
            className={FIELD}
            value={again}
            onChange={(e) => setAgain(e.target.value)}
            aria-invalid={mismatch ? true : undefined}
            data-testid="vault-password-again"
          />
        </Field>
        {problem ? <FailedNote what="Couldn’t set the vault password." detail={problem} next="Nothing changed. Try again." /> : null}
      </form>
    </Sheet>
  )
}
