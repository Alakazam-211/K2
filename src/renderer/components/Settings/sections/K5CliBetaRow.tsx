import React, { useEffect, useState } from 'react'

import { BetaTag, Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SettingsGroup, SettingSwitchRow } from '../controls/SettingControls'
import { ActionNote, useActionNote, type ActionNoteState } from './ActionNote'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { BRAND_ID, CLI_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'

// The owner's switch for the k5 program on the FOCUSED server (`GET`/`POST
// /cli/k5-cli`, the `k5CliBeta` setting): on, the k2 and k5 commands there
// run the k5 program instead of the shell script, where that server's
// release has it. The daemon owns the switch and re-points the commands;
// these rows only show and flip it. The route answers the owner only, so
// anyone else (and a server from before the switch) sees nothing.
//
// Two faces, by brand ([`k5CliFaceFor`]):
// - Brand k5 (0.47.6): the k5 program is how the commands work (the daemon
//   turns it on by default there). Settings → General → Advanced has one
//   plain row, "Use the old k2 shell script": the same switch the other way
//   round (on = the script).
// - Brand k2: Advanced → its own "Early features" card, "New k5 command
//   (Beta)", off by default, as before.
// Any other brand (a partner's, k5-preview) shows neither: its command is
// its own, and its words are not ours. Either face also hides itself for a
// server that says the switch is fixed (a build with no shell script).

/** Which face of the k5 switch a brand shows: `beta` (brand k2), `script`
 *  (brand k5), or none. */
export function k5CliFaceFor(brandId: string): 'beta' | 'script' | null {
  if (brandId === 'k2') return 'beta'
  if (brandId === 'k5') return 'script'
  return null
}

/** This build's face of the k5 switch. */
export const K5_CLI_FACE: 'beta' | 'script' | null = k5CliFaceFor(BRAND_ID)

/** Brand k5: the k5 program is the default, and the switch shows as the
 *  fallback to the shell script. */
export const K5_CLI_IS_DEFAULT: boolean = K5_CLI_FACE === 'script'

/** The Beta switch's words; it carries a Beta tag on screen. */
export const K5_CLI_NAME = 'New k5 command'
/** The accessible name: the words plus "(Beta)", which the tag says on screen. */
export const K5_CLI_LABEL = `${K5_CLI_NAME} (Beta)`
export const K5_CLI_LINE = `On: the ${CLI_NAME} and k5 commands run the new k5 program instead of the shell script, where this server's release has it. Off by default: the shell script, as before. Not on Windows yet.`

/** Brand k5: the fallback row's name (on = the shell script). */
export const SHELL_SCRIPT_LABEL = 'Use the old k2 shell script'
/** Brand k5: when you'd want it, and what the default is. */
export const SHELL_SCRIPT_LINE = `For an old habit or tool that only works with the shell script. Off by default: the ${CLI_NAME} and k2 commands run the k5 program.`

/** `GET /cli/k5-cli`. `runs` and `note` come with the links' choice: what
 *  the commands run now, and why the script when the switch is on.
 *  `fixed`: a build with no shell script, where the switch can't be
 *  turned off. */
export interface K5CliState {
  on: boolean
  runs?: 'script' | 'binary'
  note?: string | null
  fixed?: true
}

/** The answer, read strictly: anything else is an error, never "off". */
export function readK5CliState(v: unknown): K5CliState {
  const o = v as Record<string, unknown> | null
  if (!o || typeof o !== 'object' || typeof o.on !== 'boolean') {
    throw new Error("the server's answer has no on/off for the k5 command")
  }
  const runs = o.runs === 'script' || o.runs === 'binary' ? o.runs : undefined
  const note = typeof o.note === 'string' ? o.note : null
  return o.fixed === true ? { on: o.on, runs, note, fixed: true } : { on: o.on, runs, note }
}

/** One line under the switch: what the commands run now. Brand k5
 *  (`asDefault`) says only what needs saying: that the commands still run
 *  the script though the switch asks for the k5 program, and why. */
export function k5CliStatusLine(s: K5CliState, asDefault: boolean = K5_CLI_IS_DEFAULT): string | null {
  if (!s.runs) return null
  if (s.runs === 'binary') return asDefault ? null : `The ${CLI_NAME} and k5 commands run the k5 program.`
  if (s.on && s.note) return `The ${CLI_NAME} command still runs the shell script: ${s.note}.`
  return null
}

/** The switch's state on `scope` (null: not the owner, or an older server)
 *  and a flip that posts `{"on": next}` and shows the daemon's answer. */
function useK5CliSwitch(
  scope: ServerScope,
  words: { done: (s: K5CliState) => string; failed: (next: boolean) => string },
): { state: K5CliState | null; busy: boolean; flip: (next: boolean) => Promise<void>; note: ActionNoteState | null } {
  const [state, setState] = useState<K5CliState | null>(null)
  const [busy, setBusy] = useState(false)
  const { note, done, failed, clear } = useActionNote()
  // The window's server: a switch in Settings keeps the page mounted, and
  // `scope` (the primary scope) is the same object for every server.
  const hostKey = useConnectHostStore((s) => activeHostKey(s.activeHost))

  useEffect(() => {
    let cancelled = false
    setState(null)
    void (async () => {
      try {
        const s = readK5CliState(await daemonCliGet<unknown>(scope, 'k5-cli'))
        if (!cancelled) setState(s)
      } catch {
        // Not the owner, or a server from before the switch: nothing shown.
        if (!cancelled) setState(null)
      }
    })()
    return () => {
      cancelled = true
    }
  }, [scope, hostKey])

  const flip = async (next: boolean): Promise<void> => {
    if (busy) return
    clear()
    setBusy(true)
    try {
      const s = readK5CliState(await daemonCliPost<unknown>(scope, 'k5-cli', { on: next }))
      setState(s)
      done(words.done(s))
    } catch (e) {
      failed(words.failed(next), e)
    } finally {
      setBusy(false)
    }
  }
  return { state, busy, flip, note }
}

const BETA_WORDS = {
  done: (s: K5CliState) => (s.on ? 'On.' : 'Off. The commands run the shell script.'),
  failed: (next: boolean) => (next ? 'Couldn’t turn the new k5 command on.' : 'Couldn’t turn the new k5 command off.'),
}

const SCRIPT_WORDS = {
  // Back on the k5 program: say it runs only when the server says so (else
  // the status line under the switch says why it still runs the script).
  done: (s: K5CliState) =>
    !s.on ? 'On. The commands run the shell script.' : s.runs === 'binary' ? 'Off. The commands run the k5 program.' : 'Off.',
  failed: (next: boolean) => (next ? 'Couldn’t switch back to the k5 program.' : 'Couldn’t switch to the shell script.'),
}

function StatusAndNote({ status, note }: { status: string | null; note: ActionNoteState | null }): React.JSX.Element {
  return (
    <>
      {status ? (
        <div className={SETTING_ROW_HINT} data-testid="k5-cli-status">
          {status}
        </div>
      ) : null}
      {note ? (
        <div className="mt-2">
          <ActionNote note={note} />
        </div>
      ) : null}
    </>
  )
}

/** Brand k2 (every brand but k5): "New k5 command (Beta)" in its own
 *  "Early features" card. Off by default. */
export function K5CliBetaRow({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const { state, busy, flip, note } = useK5CliSwitch(scope, BETA_WORDS)
  if (!state || state.fixed) return null

  const status = k5CliStatusLine(state, false)
  return (
    <SettingsGroup title="Early features" card testId="k5-cli-card">
      <SettingSwitchRow
        settingId="general.k5-cli-beta"
        control={
          <Toggle
            checked={state.on}
            onChange={(v: boolean) => void flip(v)}
            disabled={busy}
            aria-label={K5_CLI_LABEL}
            aria-busy={busy || undefined}
          />
        }
      >
        <div className="type-row text-[var(--color-text-primary)] flex items-center gap-2">
          <span>{K5_CLI_NAME}</span>
          <BetaTag />
        </div>
        <div className={SETTING_ROW_HINT}>{K5_CLI_LINE}</div>
        <StatusAndNote status={status} note={note} />
      </SettingSwitchRow>
    </SettingsGroup>
  )
}

/** Brand k5: "Use the old k2 shell script", one plain row (no card of its
 *  own), the k5 switch the other way round: on = the script (`k5CliBeta`
 *  off). Nothing for a build with no shell script (`fixed`). */
export function ShellScriptRow({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const { state, busy, flip, note } = useK5CliSwitch(scope, SCRIPT_WORDS)
  if (!state || state.fixed) return null

  const status = k5CliStatusLine(state, true)
  return (
    <SettingSwitchRow
      settingId="general.shell-script"
      testId="shell-script-row"
      control={
        <Toggle
          checked={!state.on}
          onChange={(script: boolean) => void flip(!script)}
          disabled={busy}
          aria-label={SHELL_SCRIPT_LABEL}
          aria-busy={busy || undefined}
        />
      }
    >
      <div className="type-row text-[var(--color-text-primary)]">{SHELL_SCRIPT_LABEL}</div>
      <div className={SETTING_ROW_HINT}>{SHELL_SCRIPT_LINE}</div>
      <StatusAndNote status={status} note={note} />
    </SettingSwitchRow>
  )
}
