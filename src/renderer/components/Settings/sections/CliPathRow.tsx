import React, { useCallback, useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

import { Button, Callout } from '@/components/ui'
import { SettingRow } from '../controls/SettingControls'
import { useToastStore } from '@/stores/toast'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { isWebClient } from '@/lib/is-web'

// Brand k5 (0.47.6): the command needs no install and no version to watch.
// The app and the daemon put it on PATH at every start with no prompt
// (k2_client::cli_install::boot_heal on macOS, the daemon's cli_stage and
// the app's silent heal on Linux and Windows). This row shows only when a
// new Terminal window still won't find it: the person removed the PATH
// line, a heal was skipped, or the shell's PATH can't be set for them.
// Brand k2 keeps the full command card (GeneralSection's CLIVersionRow).

/** The part of `cli_install_status` this row reads. */
export interface CliPathStatus {
  installed: boolean
  path?: {
    userBin: string
    shell: string
    startupFile: string | null
    newTerminalsFindIt: boolean
  } | null
}

/** What the row says and offers: nothing while new Terminal windows find
 *  the command; else why not, and whether one click fixes it. */
export function cliPathGap(status: CliPathStatus | null): { line: string; canAdd: boolean } | null {
  if (!status) return null
  const p = status.path
  if (status.installed && (!p || p.newTerminalsFindIt)) return null
  if (status.installed && p && !p.startupFile) {
    return {
      line: `New Terminal windows won't find it: ${PRODUCT_NAME} can't set PATH for ${p.shell}. Add ${p.userBin} to your PATH.`,
      canAdd: false,
    }
  }
  return { line: "New Terminal windows won't find it.", canAdd: true }
}

/** The hosted web client has no command to put on PATH (its tauri shim
 *  answers every status as missing): no row there. */
export function CliPathRow({ primary }: { primary: boolean }): React.JSX.Element | null {
  return isWebClient() ? null : <CliPathRowDesktop primary={primary} />
}

function CliPathRowDesktop({ primary }: { primary: boolean }): React.JSX.Element | null {
  const [status, setStatus] = useState<CliPathStatus | null>(null)
  const [adding, setAdding] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const read = useCallback(async (): Promise<CliPathStatus | null> => {
    try {
      return await invoke<CliPathStatus>('cli_install_status')
    } catch (e) {
      // Can't tell (an app from before the command): no row.
      console.warn('[cli]', e)
      return null
    }
  }, [])

  useEffect(() => {
    let cancelled = false
    void read().then((s) => {
      if (!cancelled) setStatus(s)
    })
    return () => {
      cancelled = true
    }
  }, [read])

  const add = useCallback(async () => {
    setAdding(true)
    setError(null)
    try {
      await invoke('cli_install')
      const next = await read()
      setStatus(next)
      if (cliPathGap(next)) {
        // The install ran but changed nothing a new window sees (a distro
        // package's copy, say): say so, never a success.
        setError("New Terminal windows still won't find it.")
        return
      }
      useToastStore
        .getState()
        .addToast(`Added the ${CLI_NAME} command to your PATH. Open a new Terminal window to use it.`, 'success', 5000)
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setAdding(false)
    }
  }, [read])

  const gap = cliPathGap(status)
  if (!gap && !error) return null

  const below = error ? (
    <Callout tone="error" role="alert">
      <p className="type-hint break-words">
        Couldn&apos;t add the {CLI_NAME} command to your PATH: {error}
      </p>
    </Callout>
  ) : undefined

  return (
    <SettingRow
      label={`${CLI_NAME} command`}
      hint={gap?.line ?? `Runs ${PRODUCT_NAME} from a terminal; agents use it too.`}
      settingId="general.cli-path"
      below={below}
    >
      {gap?.canAdd && (
        <Button variant={primary ? 'accent' : 'default'} className="flex-shrink-0" onClick={() => void add()} disabled={adding}>
          {adding ? 'Adding…' : 'Add to PATH'}
        </Button>
      )}
    </SettingRow>
  )
}
