// Settings → Language Models → Subs / Tokens: the sheet that adds a token
// ("Add a token", or a provider's own Add) and signs one in again. (A
// wallet login internally; routes keep those names.)
//
// One short flow in the shared dialog frame (the same frame, width and
// place as Admin Access's dialogs): choose a provider and how to add it →
// sign in in the browser, or paste an API token → done (what is now saved,
// where it applies) or failed (what failed, the server's reason quietly,
// what to do next: try again, or paste an API token instead).
//
// Sign-in: the daemon runs the tool's OWN login command in a daemon-owned
// terminal on the server. This sheet turns that into buttons a phone can
// use: Open sign-in page (in the viewer's own browser), Copy link, Copy code
// (device code), Paste code (sent to the login terminal). The raw terminal
// text stays under "Show terminal" as the fallback.
//
// The sign-in link is never cut (0.46.3 S1): Open and Copy link always use
// the whole stored `login.url`, never text read back from the page, and the
// full link can be shown wrapped (no ellipsis, no max length).
//
// Signed in: when the daemon offers Kessel (`offer: "meet_kessel"`, prd-setup-checklist-v1
// §10.1), the success state leads to it (`KesselOffer`).
//
// Sign in to an AI tool (`kind: 'choose'`): the same sheet opened by setup's
// row or Kessel's tool step, with every tool side by side and none picked,
// Antigravity too (it signs in by itself, so it has no form). A tool Kessel
// can't run on (lib/ai-tools) says so and goes on to making another agent
// with it. Setup's also has Do this later, the row's Skip.
//
// An API token is a password field with Show; it is sent once and cleared
// from state right after. Afterwards the sheet shows at most its last four
// characters.

import React from 'react'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { openUrl } from '@tauri-apps/plugin-opener'
import type { ServerScope } from '@/kessel/server-scope'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { Button, Callout, Input, Radio, Segmented, Spinner, Surface } from '@/components/ui'
import { SETTING_ROW_LABEL } from '../controls/SettingControls'
import { AccessSheet, DIALOG_FIELD, DIALOG_LABEL, DIALOG_MUTED, FailedNote, Field } from '../sections/AccessDialogs'
import {
  addApiKey,
  addLogin,
  cancelLogin,
  errorText,
  loginAgain,
  loginStatus,
  sendLoginInput,
  serverInSentence,
  switchLogin,
  WALLET_TOOLS,
  LOGIN_POLL_MS,
  LOGIN_STATE_LABELS,
  type LlmLogin,
  type LoginMode,
  useLlmAccountsStore,
  watchLlmAccounts,
} from '@/stores/llm-accounts'
import { useFirstRunStore } from '@/stores/first-run'
import { useSettingsStore } from '@/stores/settings'
import { KesselOffer } from '@/components/KesselSheet/KesselOffer'
import { PRODUCT_NAME } from '@/lib/brand'
import { aiToolLabel, ANTIGRAVITY, kesselCantRunText, kesselRunsOn } from '@/lib/ai-tools'
import { ensureOneCli, installingCliLabel, isInstallableCli, NeedsNodeError } from '@/lib/ensure-cli'
import { openCreateAgentSheetWithTool } from '@/stores/agent-templates'

export type LoginSheetStart =
  /** Add a token: choose the provider here (or start on `tool`) and how. */
  | { kind: 'new'; tool?: string; method?: AddMethod }
  /** Sign in to an AI tool: every tool side by side and none picked, from
   *  setup's sign-in row or from Kessel's tool step. */
  | { kind: 'choose'; from: 'setup' | 'kessel' }
  /** Add a subscription for `tool` (the provider and sign-in chosen).
   *  `from: 'agent'`: up in the Create an agent sheet's place. */
  | { kind: 'add'; tool: string; toolLabel: string; from?: 'agent' }
  /** Sign a saved subscription in again. */
  | { kind: 'relogin'; tool: string; toolLabel: string; accountId: string; label: string }

export type AddMethod = 'signin' | 'key'

/** What the sheet added, for the page's saved note. */
export interface LoginSheetResult {
  tool: string
  label: string
  method: AddMethod | 'relogin'
}

const FINAL = new Set(['signed_in', 'failed', 'cancelled', 'timed_out'])

/** The host to show for a sign-in URL: the daemon's `urlHost`, else parsed here. */
export function signInHost(login: Pick<LlmLogin, 'url' | 'urlHost'>): string | null {
  if (login.urlHost) return login.urlHost
  if (!login.url) return null
  try {
    return new URL(login.url).host || null
  } catch {
    return null
  }
}

/** At most the last four characters of a key, masked; nothing for a key
 *  too short to show any of it safely. */
export function maskedTail(key: string): string | null {
  return key.length >= 12 ? `•••• ${key.slice(-4)}` : null
}

/** A provider the sheet can add a token for. */
interface Provider {
  tool: string
  display: string
  subscription: boolean
  apiKeys: boolean
}

function providerHint(p: Provider, choosing = false): string {
  if (choosing && !kesselRunsOn(p.tool)) return [p.apiKeys ? 'API tokens only.' : null, kesselCantRunText(p.display)].filter(Boolean).join(' ')
  if (p.subscription && p.apiKeys) return 'Sign in with a subscription, or paste an API token.'
  if (p.subscription) return 'Sign in with a subscription.'
  return 'API tokens only.'
}

const ORDER: readonly string[] = WALLET_TOOLS

/** The sheet's words when a person chooses the tool their agents think
 *  with (setup, Kessel), rather than adding one more token. */
export const CHOOSE_TOOL_COPY = {
  title: 'Sign in to an AI tool',
  intro: 'Your agents think with it. Choose the one you use.',
  legend: 'AI tool',
  problem: 'Choose the tool you use.',
  /** Setup's way on without a tool: the row's Skip. */
  later: 'Do this later',
  /** The way on for a tool Kessel can't run on. */
  makeAgent: (display: string): string => `Make an agent with ${display}`,
  /** Such a tool that already has a token here. */
  alreadySaved: (display: string): string => `A ${display} API token is already saved on this server, so an agent can use it now.`,
  /** Antigravity has no form: it signs in with a Google account, in its own
   *  terminal (its first screen: Continue with Google, or enterprise SSO). */
  signsInItself: (display: string): string =>
    `${display} signs in with your Google account in its own terminal, so there’s nothing to save here. Make an agent with it, then sign in there.`,
  installFailed: (display: string) => ({ what: `${PRODUCT_NAME} couldn’t install ${display}.`, next: 'No agent was made. Try again.' }),
  /** A pasted token that is now the one agents use. */
  inUse: (display: string): string => `It’s the ${display} server default, so your agents use it. ${display} bills it per token.`,
  laterFailed: { what: `${PRODUCT_NAME} couldn’t put this step off.`, next: 'Try again, or press Cancel to go back to setup.' },
} as const

/** The list of providers couldn't be read. */
export const PROVIDERS_FAILED = {
  what: `${PRODUCT_NAME} couldn’t load the tools this server can sign in to.`,
  next: 'Nothing was changed. Try again.',
} as const

/** A tool the server can't sign in to or hold a token for: what to do. */
export function noSignInHereText(display: string): string {
  return `${PRODUCT_NAME} can’t sign in to ${display} for you. Make an agent with it, then sign in from that agent’s terminal.`
}

export function LlmLoginSheet({
  scope,
  start,
  onClose,
  onDone,
  signedInExtra,
  onMakeAgent,
}: {
  scope: ServerScope
  start: LoginSheetStart
  onClose: () => void
  /** A token was added or signed in again (for the page's saved note). */
  onDone?: (r: LoginSheetResult) => void
  /** Shown in the signed-in step, under the success note and above the
   *  server-default question: a follow-up the caller offers (for example
   *  the Kessel offer). Brings its own buttons. */
  signedInExtra?: React.ReactNode
  /** The person goes on to make an agent with a tool Kessel can't run on:
   *  the caller's own sheet closes too. */
  onMakeAgent?: () => void
}): React.JSX.Element {
  const listEntry = useLlmAccountsStore((s) => s.entries[scope.id])
  const doc = listEntry?.doc ?? null
  const choosing = start.kind === 'choose'
  const inPlace = (start.kind === 'choose' && start.from === 'kessel') || (start.kind === 'add' && start.from === 'agent')
  // A sheet that offers the providers reads the list itself: it can open
  // where nothing else has (a notice, Kessel's tool step).
  const offersList = choosing || start.kind === 'new'
  useEffect(() => (offersList ? watchLlmAccounts(scope) : undefined), [offersList, scope])
  const [listRetrying, setListRetrying] = useState(false)
  const listFailed = !doc && !!listEntry?.error && !listRetrying
  const retryList = (): void => {
    setListRetrying(true)
    void useLlmAccountsStore
      .getState()
      .load(scope)
      .finally(() => setListRetrying(false))
  }
  // Setup's own way on: only from its row, and only while the step is still
  // to do (a done step has nothing to put off).
  const stepToDo = useFirstRunStore((s) => s.entries[scope.id]?.doc?.rows.some((r) => r.id === 'llm_sign_in' && r.state === 'todo') === true)
  const offersLater = start.kind === 'choose' && start.from === 'setup' && stepToDo
  const [putOff, setPutOff] = useState<null | 'busy' | { failed: string }>(null)
  // Only Admin and above may make it the server default (the daemon says
  // so in the list doc); a Member never sees the offer.
  const canChangeDefault = doc?.canChangeDefault !== false
  const airgap = doc?.airgap === true
  const relogin = start.kind === 'relogin'

  const providers: Provider[] = (() => {
    const fromDoc = (doc?.tools ?? [])
      .filter((t) => t.supported && (t.subscription || t.apiKeys))
      .map((t) => ({ tool: t.tool, display: t.display, subscription: t.subscription, apiKeys: t.apiKeys }))
      .sort((a, b) => rank(a.tool) - rank(b.tool))
    // Antigravity isn't in the server's list (it has no token to save), but
    // agents run on it, so the choice offers it too.
    if (start.kind === 'choose')
      return fromDoc.some((p) => p.tool === ANTIGRAVITY)
        ? fromDoc
        : [...fromDoc, { tool: ANTIGRAVITY, display: aiToolLabel(ANTIGRAVITY), subscription: false, apiKeys: false }]
    if (start.kind === 'new') return fromDoc
    // Started on one provider: that one, as the list describes it (or as
    // the caller named it before the list loads).
    const known = fromDoc.find((p) => p.tool === start.tool)
    if (known) return [known]
    // The list is here and this tool isn't one it can sign in to or hold a
    // token for: no form (and never another tool's).
    return doc && start.kind === 'add' ? [] : [{ tool: start.tool, display: start.toolLabel, subscription: true, apiKeys: false }]
  })()
  const noSignInHere = start.kind === 'add' && providers.length === 0

  const [tool, setTool] = useState<string | null>(start.kind === 'choose' ? null : start.kind === 'new' ? (start.tool ?? null) : start.tool)
  const provider = providers.find((p) => p.tool === tool) ?? (providers.length === 1 && !choosing ? providers[0] : null)
  const [method, setMethod] = useState<AddMethod>(start.kind === 'new' && start.method ? start.method : 'signin')
  // A provider without one of the two ways uses the other.
  /** No form: the tool signs in by itself, in an agent's terminal. */
  const noForm = !!provider && !provider.subscription && !provider.apiKeys
  const how: AddMethod = relogin
    ? 'signin'
    : provider && !provider.subscription
      ? 'key'
      : provider && !provider.apiKeys
        ? 'signin'
        : method

  const [label, setLabel] = useState(start.kind === 'relogin' ? start.label : '')
  const [mode, setMode] = useState<LoginMode>(scope.isRemote ? 'other_device' : 'this_computer')
  const [key, setKey] = useState('')
  const [keyShown, setKeyShown] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [login, setLogin] = useState<LlmLogin | null>(null)
  const [pollError, setPollError] = useState<string | null>(null)
  const [keyDone, setKeyDone] = useState<{ label: string; tail: string | null; inUse: boolean } | null>(null)
  /** "Make an agent with …": the tool's own CLI is being installed, or that failed. */
  const [making, setMaking] = useState<null | 'busy' | { failed: string; node?: string }>(null)
  const [paste, setPaste] = useState('')
  const [showTerminal, setShowTerminal] = useState(false)
  const [copied, setCopied] = useState(false)
  const [showLink, setShowLink] = useState(false)
  const [linkCopied, setLinkCopied] = useState(false)
  const [madeActive, setMadeActive] = useState<null | 'active' | 'kept'>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  // The submit button stays live (a dimmed one reads as broken and its
  // edge falls under 3:1); pressing it with something missing says what.
  const [tried, setTried] = useState(false)
  const loginRef = useRef<LlmLogin | null>(null)
  loginRef.current = login
  const reported = useRef(false)
  const ids = { label: useId(), key: useId(), paste: useId(), form: useId() }

  const done = login ? login.done || FINAL.has(login.state) : false
  const signedIn = login?.state === 'signed_in'
  const display = provider?.display ?? (start.kind === 'new' || start.kind === 'choose' ? 'the provider' : start.toolLabel)
  const server = serverInSentence(scope)

  // Poll the login while it runs (no terminal needed on a phone).
  useEffect(() => {
    if (!login || done) return
    let stopped = false
    const id = login.loginId
    const timer = setInterval(() => {
      loginStatus(scope, id)
        .then((next) => {
          if (stopped) return
          setPollError(null)
          setLogin(next)
        })
        .catch((e) => {
          if (!stopped) setPollError(errorText(e))
        })
    }, LOGIN_POLL_MS)
    return () => {
      stopped = true
      clearInterval(timer)
    }
  }, [scope, login?.loginId, done]) // eslint-disable-line react-hooks/exhaustive-deps

  // Tell the page once, when a sign-in lands.
  useEffect(() => {
    if (!signedIn || reported.current || !provider) return
    reported.current = true
    onDone?.({ tool: provider.tool, label: login?.label || label.trim(), method: relogin ? 'relogin' : 'signin' })
  }, [signedIn]) // eslint-disable-line react-hooks/exhaustive-deps

  const begin = useCallback(async () => {
    if (!provider) return
    setBusy(true)
    setError(null)
    setPollError(null)
    setMadeActive(null)
    reported.current = false
    try {
      const out =
        start.kind === 'relogin'
          ? await loginAgain(scope, start.accountId, mode)
          : await addLogin(scope, provider.tool, label.trim(), mode)
      setLogin(out.login)
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy(false)
    }
  }, [scope, start, provider, label, mode])

  const addKey = useCallback(async () => {
    if (!provider) return
    const sentKey = key.trim()
    const name = label.trim()
    setKey('')
    setKeyShown(false)
    setBusy(true)
    setError(null)
    try {
      const added = await addApiKey(scope, provider.tool, name, sentKey)
      // A saved token is used only once it is the server default. A Gemini
      // token added here, for the agent made right after, becomes that when
      // the tool has none (and only for an Admin or Owner, who may change it).
      // Claude, Codex and Grok are left as they are: their server default
      // changes only where the person says so. The token page keeps asking.
      const tool = doc?.tools.find((t) => t.tool === provider.tool)
      let inUse = false
      if (choosing && !kesselRunsOn(provider.tool) && canChangeDefault && tool && tool.activeId === null && added?.account?.id) {
        inUse = await switchLogin(scope, added.account.id).then(
          () => true,
          (e: unknown) => {
            console.warn('[llm-login-sheet] the new token is saved but not the server default:', e)
            return false
          },
        )
      }
      setKeyDone({ label: name, tail: maskedTail(sentKey), inUse })
      onDone?.({ tool: provider.tool, label: name, method: 'key' })
    } catch (e) {
      setError(errorText(e))
    } finally {
      setBusy(false)
    }
  }, [scope, provider, key, label, onDone, doc, choosing, inPlace, canChangeDefault])

  const cancel = useCallback(async () => {
    const current = loginRef.current
    if (current && !(current.done || FINAL.has(current.state))) {
      try {
        const out = await cancelLogin(scope, current.loginId)
        setLogin(out.login)
      } catch (e) {
        setActionError(errorText(e))
        return
      }
    }
    onClose()
  }, [scope, onClose])

  const openSignIn = useCallback(() => {
    if (!login?.url) return
    void openUrl(login.url).catch((e: unknown) => setActionError(errorText(e)))
  }, [login?.url])

  // Copies the whole stored URL, never what the page shows.
  const copyLink = useCallback(() => {
    if (!login?.url) return
    const clip = navigator.clipboard
    if (!clip) {
      setActionError('Copy isn’t available here. Choose Show full link and select it.')
      return
    }
    void clip
      .writeText(login.url)
      .then(() => setLinkCopied(true))
      .catch((e: unknown) => setActionError(errorText(e)))
  }, [login?.url])

  // A new link (the tool issued another one) has not been copied yet.
  useEffect(() => {
    setLinkCopied(false)
  }, [login?.url])

  const copyCode = useCallback(() => {
    if (!login?.code) return
    void navigator.clipboard
      ?.writeText(login.code)
      .then(() => setCopied(true))
      .catch((e: unknown) => setActionError(errorText(e)))
  }, [login?.code])

  const sendPaste = useCallback(async () => {
    if (!login || !paste.trim()) return
    try {
      await sendLoginInput(scope, login.loginId, paste.trim())
      setPaste('')
    } catch (e) {
      setActionError(errorText(e))
    }
  }, [scope, login, paste])

  const makeActive = useCallback(async () => {
    if (!login) return
    setActionError(null)
    try {
      await switchLogin(scope, login.accountId)
      setMadeActive('active')
    } catch (e) {
      setActionError(errorText(e))
    }
  }, [scope, login])

  /** Back to the form, the key way chosen (a failed sign-in). */
  const pasteInstead = (): void => {
    setLogin(null)
    setError(null)
    setActionError(null)
    setMethod('key')
  }

  /** "Do this later": this person's Skip of setup's sign-in row, then back
   *  to the setup list, on its next step. */
  const doLater = async (): Promise<void> => {
    setPutOff('busy')
    await useFirstRunStore.getState().skip('llm_sign_in', scope)
    const failed = useFirstRunStore.getState().entries[scope.id]?.error
    if (failed) {
      setPutOff({ failed })
      return
    }
    onClose()
    useSettingsStore.getState().closeSettings()
    requestAnimationFrame(() => {
      document.querySelector<HTMLElement>('[data-setup-checklist] [aria-current="step"]')?.focus({ preventScroll: true })
    })
  }
  const laterButton = offersLater ? (
    <Button variant="ghost" size="md" className="mr-auto" onClick={() => void doLater()} disabled={busy || putOff === 'busy'} data-testid="llm-do-later">
      {CHOOSE_TOOL_COPY.later}
    </Button>
  ) : null
  const laterFailed =
    putOff && putOff !== 'busy' ? (
      <FailedNote what={CHOOSE_TOOL_COPY.laterFailed.what} next={CHOOSE_TOOL_COPY.laterFailed.next} detail={putOff.failed} />
    ) : null

  /** "Make an agent with …": install the tool's CLI when it's missing, then
   *  Create an agent with that tool chosen, in this sheet's place. */
  const makeAgent = async (p: Provider): Promise<void> => {
    if (isInstallableCli(p.tool)) {
      setMaking('busy')
      try {
        await ensureOneCli(scope, p.tool)
      } catch (e) {
        setMaking(e instanceof NeedsNodeError ? { failed: e.message, node: e.next } : { failed: errorText(e) })
        return
      }
    }
    setMaking(null)
    onClose()
    onMakeAgent?.()
    openCreateAgentSheetWithTool(p.tool)
  }
  const otherAgents = choosing && provider !== null && !kesselRunsOn(provider.tool) ? provider : null
  const makeAgentButton = (variant: 'accent' | 'default'): React.JSX.Element | null =>
    otherAgents ? (
      <Button variant={variant === 'accent' ? 'accent' : undefined} size="md" disabled={making === 'busy'} onClick={() => void makeAgent(otherAgents)} data-testid="llm-make-agent">
        {making === 'busy' && isInstallableCli(otherAgents.tool) ? installingCliLabel(otherAgents.tool) : CHOOSE_TOOL_COPY.makeAgent(otherAgents.display)}
      </Button>
    ) : null
  const makingFailed =
    otherAgents && making && making !== 'busy' ? (
      making.node ? (
        <FailedNote what={making.failed} next={making.node} detail={null} />
      ) : (
        <FailedNote {...CHOOSE_TOOL_COPY.installFailed(otherAgents.display)} detail={making.failed} />
      )
    ) : null
  /** A token for such a tool was saved before: no need to paste another. */
  const savedAlready =
    otherAgents?.apiKeys === true &&
    doc?.tools.find((t) => t.tool === otherAgents.tool)?.accounts.some((a) => a.kind === 'api_key' || a.state === 'signed_in') === true

  const name = (login?.label || label.trim() || (start.kind === 'relogin' ? start.label : '')).trim()

  // ── Done: an API token was added ────────────────────────────────────
  if (keyDone) {
    return (
      <AccessSheet
        title="API token added"
        onClose={onClose}
        testId="llm-login-sheet"
        footer={
          otherAgents ? (
            <>
              <Button variant="ghost" size="md" onClick={onClose} disabled={making === 'busy'}>
                Done
              </Button>
              {makeAgentButton('accent')}
            </>
          ) : (
            <Button variant="accent" size="md" onClick={onClose} autoFocus>
              Done
            </Button>
          )
        }
      >
        <Callout tone="ok" role="status" className="type-hint space-y-0.5" data-testid="llm-login-done">
          <p className="font-medium">
            {display} API token “{keyDone.label}” is saved on {server}.
          </p>
          {keyDone.tail ? <p data-testid="llm-key-tail">Key ending {keyDone.tail}. {PRODUCT_NAME} never shows the whole key again.</p> : null}
        </Callout>
        <p className={DIALOG_MUTED} data-testid="llm-key-use">
          {keyDone.inUse
            ? CHOOSE_TOOL_COPY.inUse(display)
            : `${display} bills every chat that uses it per token. To use it, make it the server default on Subs / Tokens, or pick it for one workspace or chat from its Token menu.`}
        </p>
        {/* Setup goes on to Kessel, as after a subscription's sign-in. */}
        {choosing && start.from === 'setup' && provider && kesselRunsOn(provider.tool) ? <KesselOffer scope={scope} onMeet={onClose} /> : null}
        {makingFailed}
      </AccessSheet>
    )
  }

  // ── A sign-in is running or finished ────────────────────────────────
  if (login) {
    const failed = done && !signedIn
    const title = signedIn ? `Signed in to ${display}` : failed ? 'Sign-in didn’t finish' : `Sign in to ${display}`
    // The daemon installs a missing CLI before its sign-in starts.
    const installing = login.state === 'installing'
    const stateWords = installing ? `Installing ${display}…` : (LOGIN_STATE_LABELS[login.state] ?? login.state)
    // The ×, Esc and a press outside are this step's Cancel (a sign-in under
    // way is cancelled on the server; nothing is saved). Held while starting.
    // Once a sign-in is under way a press outside does nothing: it goes on in
    // the browser, and the click that brings K2 back must not cancel it.
    return (
      <AccessSheet
        title={title}
        onClose={() => (done ? onClose() : void cancel())}
        busy={busy}
        pressOutside={done}
        testId="llm-login-sheet"
        footer={
          <>
            {!done ? (
              <Button variant="ghost" size="md" onClick={() => void cancel()}>
                Cancel sign-in
              </Button>
            ) : signedIn ? (
              login.offerMakeActive && canChangeDefault && madeActive === null ? (
                <>
                  <Button size="md" onClick={() => setMadeActive('kept')}>
                    Keep the current default
                  </Button>
                  <Button variant="accent" size="md" onClick={() => void makeActive()} autoFocus>
                    Make it the default
                  </Button>
                </>
              ) : (
                <Button variant="accent" size="md" onClick={onClose} autoFocus>
                  Done
                </Button>
              )
            ) : (
              <>
                <Button variant="ghost" size="md" onClick={onClose}>
                  Close
                </Button>
                {provider?.apiKeys && !relogin ? (
                  <Button size="md" onClick={pasteInstead}>
                    Paste an API token instead
                  </Button>
                ) : null}
                <Button variant="accent" size="md" onClick={() => void begin()} disabled={busy} autoFocus>
                  {busy ? 'Starting…' : 'Try again'}
                </Button>
              </>
            )}
          </>
        }
      >
        {login.banner && !done ? (
          <Callout tone="warn" className="type-hint" data-testid="llm-login-banner">
            {login.banner}
          </Callout>
        ) : null}

        {!done ? (
          <>
            <div className="flex items-center gap-2" role="status" data-testid="llm-login-state">
              <Spinner />
              <span className={SETTING_ROW_LABEL}>{stateWords}</span>
            </div>
            {installing ? (
              <p className={DIALOG_MUTED} data-testid="llm-login-installing">
                {display} is not on {server} yet. {PRODUCT_NAME} is installing it, then the sign-in starts.
              </p>
            ) : (
              <div className="space-y-2">
                <Button variant="accent" size="md" className="w-full" disabled={!login.url} onClick={openSignIn} autoFocus={!!login.url}>
                  {login.url ? 'Open sign-in page' : 'Waiting for the sign-in page…'}
                </Button>
                {login.url ? (
                  <div className="space-y-1.5" data-testid="llm-login-link">
                    <div className="flex items-center justify-between gap-3">
                      <span className={`${DIALOG_MUTED} min-w-0`}>
                        Sign in at{' '}
                        <span className="font-mono text-[var(--color-text-primary)]" data-testid="llm-login-host">
                          {signInHost(login) ?? 'the sign-in page'}
                        </span>
                      </span>
                      <span className="flex shrink-0 gap-2">
                        <Button variant="quiet" onClick={() => setShowLink((v) => !v)} aria-expanded={showLink}>
                          {showLink ? 'Hide full link' : 'Show full link'}
                        </Button>
                        <Button variant="quiet" onClick={copyLink}>
                          {linkCopied ? 'Link copied' : 'Copy link'}
                        </Button>
                      </span>
                    </div>
                    {showLink ? (
                      <Surface
                        chamfer
                        material="tile"
                        className="font-mono type-hint leading-snug text-[var(--color-text-secondary)] px-3 py-2 select-all"
                        style={{ overflowWrap: 'anywhere', wordBreak: 'break-all', userSelect: 'all', whiteSpace: 'normal' }}
                        data-testid="llm-login-url"
                      >
                        {login.url}
                      </Surface>
                    ) : null}
                  </div>
                ) : null}
              </div>
            )}

            {login.code ? (
              <Surface chamfer material="tile" className="flex items-center justify-between gap-3 px-4 py-2.5">
                <div className="min-w-0">
                  <p className="type-hint text-[var(--color-text-secondary)]">Code to enter on the sign-in page</p>
                  <p className="type-title font-mono tracking-widest text-[var(--color-text-primary)] select-all" data-testid="llm-login-code">
                    {login.code}
                  </p>
                </div>
                <Button className="flex-shrink-0" onClick={copyCode}>
                  {copied ? 'Copied' : 'Copy code'}
                </Button>
              </Surface>
            ) : null}

            {login.state === 'waiting_for_code' || showTerminal ? (
              <div>
                <label htmlFor={ids.paste} className={DIALOG_LABEL}>
                  Code from the sign-in page
                </label>
                <div className="flex items-center gap-2">
                  <Input
                    id={ids.paste}
                    className={`${DIALOG_FIELD} font-mono`}
                    value={paste}
                    onChange={(e) => setPaste(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') void sendPaste()
                    }}
                    placeholder="Paste code"
                    aria-label="Paste code"
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <Button className="flex-shrink-0" disabled={!paste.trim()} onClick={() => void sendPaste()}>
                    Send
                  </Button>
                </div>
                <p className={`${DIALOG_MUTED} mt-1`}>After you sign in, the page shows a code. Paste it here.</p>
              </div>
            ) : null}

            {pollError ? (
              <p className="type-hint text-[var(--color-status-warn-amber-soft)]" role="status" data-testid="llm-login-poll-error">
                Lost touch with the server; still trying. The server said: {pollError.replace(/[.\s]+$/, '')}.
              </p>
            ) : null}
          </>
        ) : null}

        {signedIn ? (
          <>
            <Callout tone="ok" role="status" className="type-hint space-y-0.5" data-testid="llm-login-done">
              <p className="font-medium">
                {display} “{name}” is signed in and saved on {server}.
              </p>
              <p>Workspaces and chats can pick it from their Token menu.</p>
            </Callout>
            {/* Follow-up offers mount here, under the success note and above
                the server-default question, each bringing its own buttons:
                K2 Onboarding's Kessel offer (Meet Kessel / Not now; the daemon says
                when to offer it), then `signedInExtra` from the caller.
                Nothing below says "Not now", so the two never sit side by
                side. */}
            {/* Up in another sheet's place, Done goes back to that sheet. */}
            {inPlace ? null : <KesselOffer scope={scope} onMeet={onClose} />}
            {signedInExtra ? <div data-testid="llm-login-signed-in-extra">{signedInExtra}</div> : null}
            {login.offerMakeActive && canChangeDefault && madeActive === null ? (
              <div data-testid="llm-login-offer">
                <p className={SETTING_ROW_LABEL}>Make it the {display} server default?</p>
                <p className={DIALOG_MUTED}>
                  Every chat set to Server default on this server moves to it, and running chats pick it up.
                </p>
              </div>
            ) : null}
            {madeActive === 'active' ? (
              <p className={DIALOG_MUTED} role="status" data-testid="llm-login-made-default">
                It’s now the {display} server default.
              </p>
            ) : null}
          </>
        ) : null}

        {failed ? (
          <FailedNote
            what={login.state === 'timed_out' ? 'The sign-in timed out.' : login.state === 'cancelled' ? 'The sign-in was cancelled.' : `${PRODUCT_NAME} couldn’t sign in to ${display}.`}
            next={
              provider?.apiKeys && !relogin
                ? 'Nothing was saved. Try again, or paste an API token instead.'
                : 'Nothing was saved. Try again, or open Show terminal to see what the sign-in said.'
            }
            detail={login.error || stateWords}
          />
        ) : null}

        {actionError ? (
          <FailedNote what="That didn’t work." next="Try again in a moment." detail={actionError} />
        ) : null}

        {signedIn ? null : (
          <div>
            <Button variant="quiet" onClick={() => setShowTerminal((v) => !v)} aria-expanded={showTerminal}>
              {showTerminal ? 'Hide terminal' : 'Show terminal'}
            </Button>
            {showTerminal ? (
              <pre
                className="mt-2 max-h-48 overflow-auto bg-[var(--color-bg-elevated)] border border-[var(--color-border)] p-2 type-hint font-mono text-[var(--color-text-secondary)] whitespace-pre-wrap break-all"
                data-testid="llm-login-terminal"
              >
                {login.screen.join('\n')}
              </pre>
            ) : null}
          </div>
        )}
      </AccessSheet>
    )
  }

  // ── The form: provider, how, name, then the sign-in or the key ──────
  const providerProblem = !relogin && !provider ? (choosing ? CHOOSE_TOOL_COPY.problem : 'Choose a provider.') : null
  const nameProblem = provider && !relogin && !label.trim() ? 'Give it a name, like work or personal.' : null
  const keyProblem = provider && how === 'key' && !key.trim() ? `Paste the API token from your ${provider.display} account.` : null
  const airgapProblem = provider && how === 'signin' && airgap && !relogin ? 'Sign-in is off while air-gap mode is on. Paste an API token instead.' : null
  const submit = (): void => {
    if (busy || making === 'busy') return
    if (noForm && otherAgents) {
      void makeAgent(otherAgents)
      return
    }
    if (providerProblem || nameProblem || keyProblem || airgapProblem) {
      setTried(true)
      const first = nameProblem ? ids.label : keyProblem ? ids.key : null
      if (first) document.getElementById(first)?.focus()
      return
    }
    if (how === 'key') void addKey()
    else void begin()
  }
  const title = start.kind === 'relogin' ? `Sign “${start.label}” in again` : choosing ? CHOOSE_TOOL_COPY.title : 'Add a token'
  const intro =
    start.kind === 'relogin'
      ? `${display} runs its own sign-in on the server. ${PRODUCT_NAME} never sees your password.`
      : choosing
        ? CHOOSE_TOOL_COPY.intro
        : `A subscription or API token your agents can use on ${server}. Adding one doesn’t change the server default.`

  // ── The list isn't here yet, or this tool has no sign-in here ────────
  if ((offersList && !doc) || noSignInHere) {
    return (
      <AccessSheet
        title={title}
        intro={noSignInHere ? undefined : intro}
        onClose={onClose}
        testId="llm-login-sheet"
        footer={
          <>
            {laterButton}
            <Button variant="ghost" size="md" onClick={onClose}>
              {noSignInHere ? 'Close' : 'Cancel'}
            </Button>
            {listFailed && !noSignInHere ? (
              <Button variant="accent" size="md" onClick={retryList} autoFocus data-testid="llm-list-retry">
                Try again
              </Button>
            ) : null}
          </>
        }
      >
        {noSignInHere ? (
          <p className={DIALOG_MUTED} data-testid="llm-no-sign-in-here">
            {noSignInHereText(display)}
          </p>
        ) : listFailed ? (
          <FailedNote what={PROVIDERS_FAILED.what} next={listEntry?.reason ? PROVIDERS_FAILED.next : (listEntry?.error ?? PROVIDERS_FAILED.next)} detail={listEntry?.reason ?? null} />
        ) : (
          <div className="flex items-center gap-2" role="status" data-testid="llm-list-loading">
            <Spinner />
            <span className={DIALOG_MUTED}>Loading…</span>
          </div>
        )}
        {laterFailed}
      </AccessSheet>
    )
  }

  return (
    <AccessSheet
      title={title}
      intro={intro}
      onClose={onClose}
      busy={busy}
      testId="llm-login-sheet"
      footer={
        <>
          {laterButton}
          <Button variant="ghost" size="md" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          {noForm ? (
            makeAgentButton('accent')
          ) : how === 'key' ? (
            <Button type="submit" form={ids.form} variant="accent" size="md" disabled={busy} data-testid="llm-key-add">
              {busy ? 'Adding…' : 'Add API token'}
            </Button>
          ) : (
            <Button type="submit" form={ids.form} variant="accent" size="md" disabled={busy} data-testid="llm-login-start">
              {busy ? 'Starting…' : 'Start sign-in'}
            </Button>
          )}
        </>
      }
    >
      <form
        id={ids.form}
        className="space-y-4"
        onSubmit={(e) => {
          e.preventDefault()
          submit()
        }}
      >
        {!relogin && (choosing || providers.length > 1) && providers.length > 0 ? (
          <fieldset className="space-y-2">
            <legend className={DIALOG_LABEL}>{choosing ? CHOOSE_TOOL_COPY.legend : 'Provider'}</legend>
            <div role="radiogroup" aria-label={choosing ? CHOOSE_TOOL_COPY.legend : 'Provider'} className="space-y-2">
              {providers.map((p) => (
                <label key={p.tool} className="flex items-start gap-2 cursor-pointer" data-testid={`llm-provider-${p.tool}`}>
                  <Radio
                    name="llm-provider"
                    className="mt-0.5"
                    checked={provider?.tool === p.tool}
                    aria-label={`${p.display}: ${providerHint(p, choosing)}`}
                    onChange={() => setTool(p.tool)}
                  />
                  <span>
                    <span className={`${SETTING_ROW_LABEL} inline-flex items-center gap-1.5`}>
                      <AgentIcon agent={p.display} size={14} />
                      {p.display}
                    </span>
                    <span className={`block ${DIALOG_MUTED}`}>{providerHint(p, choosing)}</span>
                  </span>
                </label>
              ))}
            </div>
            {tried && providerProblem ? (
              <p className="type-hint text-[var(--color-status-error-soft)]" data-field-problem="">
                {providerProblem}
              </p>
            ) : null}
          </fieldset>
        ) : null}
        {!relogin && providers.length === 0 ? (
          <p className={DIALOG_MUTED} data-testid="llm-no-providers">
            This server has no provider {PRODUCT_NAME} can save a token for yet.
          </p>
        ) : null}

        {provider && !relogin && provider.subscription && provider.apiKeys ? (
          <fieldset className="space-y-2">
            <legend className={DIALOG_LABEL}>How</legend>
            <div role="radiogroup" aria-label="How to add it" className="space-y-2">
              <label className="flex items-start gap-2 cursor-pointer">
                <Radio
                  name="llm-method"
                  className="mt-0.5"
                  checked={how === 'signin'}
                  disabled={airgap}
                  aria-label="Sign in with a subscription"
                  onChange={() => setMethod('signin')}
                />
                <span>
                  <span className={SETTING_ROW_LABEL}>Sign in with a subscription</span>
                  <span className={`block ${DIALOG_MUTED}`}>
                    {airgap ? 'Off while air-gap mode is on.' : `Your ${provider.display} plan and its usage limits. Opens ${provider.display}’s sign-in page.`}
                  </span>
                </span>
              </label>
              <label className="flex items-start gap-2 cursor-pointer">
                <Radio name="llm-method" className="mt-0.5" checked={how === 'key'} aria-label="Paste an API token" onChange={() => setMethod('key')} />
                <span>
                  <span className={SETTING_ROW_LABEL}>Paste an API token</span>
                  <span className={`block ${DIALOG_MUTED}`}>{provider.display} bills it per token.</span>
                </span>
              </label>
            </div>
          </fieldset>
        ) : null}

        {savedAlready && otherAgents ? (
          <Surface chamfer material="tile" className="flex items-center justify-between gap-3 px-4 py-2.5" data-testid="llm-already-saved">
            <p className={DIALOG_MUTED}>{CHOOSE_TOOL_COPY.alreadySaved(otherAgents.display)}</p>
            {makeAgentButton('default')}
          </Surface>
        ) : null}
        {noForm && provider ? (
          <p className={DIALOG_MUTED} data-testid="llm-signs-in-itself">
            {CHOOSE_TOOL_COPY.signsInItself(provider.display)}
          </p>
        ) : null}

        {provider && !relogin && !noForm ? (
          <Field label="Name" htmlFor={ids.label} hint="So you can tell your tokens apart, like work or personal." problem={tried ? nameProblem : null}>
            <Input
              id={ids.label}
              aria-invalid={tried && nameProblem ? true : undefined}
              autoFocus={start.kind === 'add'}
              className={DIALOG_FIELD}
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              data-testid="llm-login-label"
              autoComplete="off"
            />
          </Field>
        ) : null}

        {provider && how === 'signin' ? (
          <div>
            <p className={DIALOG_LABEL}>Sign in from</p>
            <Segmented<LoginMode>
              aria-label="Sign in from"
              value={mode}
              onChange={setMode}
              options={[
                { value: 'this_computer', label: 'This computer' },
                { value: 'other_device', label: 'Another device' },
              ]}
            />
            <p className={`${DIALOG_MUTED} mt-1`}>
              {mode === 'this_computer'
                ? 'The sign-in page opens in a browser on the computer that runs this server.'
                : 'Open the sign-in page on this device, phone or laptop, then paste back the code it shows.'}
            </p>
            {!relogin ? (
              <p className={`${DIALOG_MUTED} mt-1`}>{provider.display} runs its own sign-in on the server. {PRODUCT_NAME} never sees your password.</p>
            ) : null}
            {tried && airgapProblem ? (
              <p className="type-hint text-[var(--color-status-error-soft)] mt-1" data-field-problem="">
                {airgapProblem}
              </p>
            ) : null}
          </div>
        ) : null}

        {provider && how === 'key' && !noForm ? (
          <Field
            label="API token"
            htmlFor={ids.key}
            hint={`From your ${provider.display} account. ${PRODUCT_NAME} keeps it on this server and never shows it again.`}
            problem={tried ? keyProblem : null}
          >
            <div className="flex items-center gap-2">
              <Input
                id={ids.key}
                type={keyShown ? 'text' : 'password'}
                autoComplete="off"
                spellCheck={false}
                className={`${DIALOG_FIELD} font-mono`}
                value={key}
                onChange={(e) => setKey(e.target.value)}
                aria-invalid={error || (tried && keyProblem) ? true : undefined}
                data-testid="llm-key-input"
              />
              <Button variant="quiet" className="flex-shrink-0" onClick={() => setKeyShown((s) => !s)} aria-pressed={keyShown}>
                {keyShown ? 'Hide' : 'Show'}
              </Button>
            </div>
          </Field>
        ) : null}

        {error ? (
          how === 'key' ? (
            <FailedNote what={`${PRODUCT_NAME} couldn’t add the API token.`} next="Nothing was saved. Check that you copied the whole token, paste it again, then try again." detail={error} />
          ) : (
            <FailedNote what="The sign-in didn’t start." next="Nothing was saved. Try again in a moment." detail={error} />
          )
        ) : null}
        {makingFailed}
        {laterFailed}
      </form>
    </AccessSheet>
  )
}

function rank(tool: string): number {
  const i = ORDER.indexOf(tool)
  return i < 0 ? ORDER.length : i
}
