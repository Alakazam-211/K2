import { daemonCliPost } from '@/lib/daemon-cli'
import { parseCommand } from '@/lib/agent-resolve'
import { useToastStore } from '@/stores/toast'
import { create } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'

/** Installers the daemon will run. Copy buttons use these same strings. */
export const CLI_INSTALL_COMMANDS = {
  claude: 'curl -fsSL https://claude.ai/install.sh | bash',
  codex: 'curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_NON_INTERACTIVE=1 sh',
  grok: 'curl -fsSL https://x.ai/cli/install.sh | bash',
  gemini: 'npm install -g --prefix "$HOME/.local" @google/gemini-cli',
  agy: 'curl -fsSL https://antigravity.google/cli/install.sh | bash',
} as const

export type InstallableCli = keyof typeof CLI_INSTALL_COMMANDS

export const CLI_INSTALL_LABELS: Record<InstallableCli, string> = {
  claude: 'Claude',
  codex: 'Codex',
  grok: 'Grok',
  gemini: 'Gemini',
  agy: 'Antigravity',
}

/** Delay before the GUI says an install is running. A basename that is
 * already on the daemon PATH returns before this, so it never shows. */
export const CLI_INSTALL_NOTICE_MS = 250

export function isInstallableCli(command: string): command is InstallableCli {
  return Object.prototype.hasOwnProperty.call(CLI_INSTALL_COMMANDS, command)
}

export function installingCliLabel(program: InstallableCli): string {
  return `Installing ${CLI_INSTALL_LABELS[program]}…`
}

/**
 * First token of `parseCommand`. A path (`/usr/bin/claude`) or any other
 * basename is not installed.
 */
export function installableCliProgram(commandStr: string): InstallableCli | null {
  const { command } = parseCommand(commandStr)
  if (!command || command.includes('/') || command.includes('\\')) return null
  return isInstallableCli(command) ? command : null
}

interface CliInstallState {
  installing: InstallableCli | null
  setInstalling: (program: InstallableCli | null) => void
}

export const useCliInstallStore = create<CliInstallState>((set) => ({
  installing: null,
  setInstalling: (program) => set({ installing: program }),
}))

export interface EnsureCliResult {
  ok: true
  installed: boolean
}

/** A shell's "command not found" exit code. */
const NOT_FOUND_EXIT = 127

/** What to say when `program`'s npm installer couldn't run npm: Node.js is
 *  missing on the server. */
export function needsNodeText(program: InstallableCli): { what: string; next: string } {
  return { what: `${CLI_INSTALL_LABELS[program]} needs Node.js first.`, next: 'Install it from nodejs.org, then try again.' }
}

/** The installer's exit code in the daemon's refusal (`installer exited N`,
 *  ensure_cli's own form), or null. */
function installerExit(err: unknown): number | null {
  const m = /^installer exited (\d+)\b/.exec(err instanceof Error ? err.message : String(err))
  return m ? Number(m[1]) : null
}

/** `program`'s installer is npm and the shell couldn't find npm. */
export function installNeedsNode(program: InstallableCli, err: unknown): boolean {
  return CLI_INSTALL_COMMANDS[program].startsWith('npm ') && installerExit(err) === NOT_FOUND_EXIT
}

/** Thrown by {@link ensureOneCli} when Node.js is missing: its words. */
export class NeedsNodeError extends Error {
  readonly next: string
  constructor(program: InstallableCli) {
    const t = needsNodeText(program)
    super(t.what)
    this.name = 'NeedsNodeError'
    this.next = t.next
  }
}

/** In-flight ensures by `<scope id>|<program>`: one per server and CLI. */
const inflight = new Map<string, Promise<EnsureCliResult>>()

export function resetEnsureCliForTests(): void {
  inflight.clear()
  useCliInstallStore.setState({ installing: null })
}

/**
 * Ask the daemon to install one CLI if it is missing. Throws on installer
 * failure, timeout, or "installed but not on PATH" — callers must not open
 * a tab after a throw. An already-present basename resolves without the
 * installing notice. `scope` is the server the agent's terminal runs on —
 * the CLI must exist there (a pinned room's server, not the window's).
 */
export function ensureOneCli(scope: ServerScope, program: InstallableCli): Promise<EnsureCliResult> {
  const key = `${scope.id}|${program}`
  const existing = inflight.get(key)
  if (existing) return existing
  const pending = runEnsure(scope, program).finally(() => {
    inflight.delete(key)
  })
  inflight.set(key, pending)
  return pending
}

async function runEnsure(scope: ServerScope, program: InstallableCli): Promise<EnsureCliResult> {
  let showed = false
  const timer = setTimeout(() => {
    showed = true
    useCliInstallStore.getState().setInstalling(program)
  }, CLI_INSTALL_NOTICE_MS)
  try {
    const result = await daemonCliPost<EnsureCliResult>(scope, 'agents/ensure-cli', { program })
    if (result?.installed !== true && result?.installed !== false) {
      throw new Error('ensure-cli returned an unexpected body')
    }
    if (!result.installed) {
      clearTimeout(timer)
      if (showed) useCliInstallStore.getState().setInstalling(null)
    }
    return { ok: true, installed: result.installed }
  } catch (err) {
    clearTimeout(timer)
    if (installNeedsNode(program, err)) {
      const node = new NeedsNodeError(program)
      useToastStore.getState().addToast(`${node.message} ${node.next}`, 'error')
      throw node
    }
    const message = err instanceof Error && err.message ? err.message : 'CLI install failed'
    useToastStore.getState().addToast(message, 'error')
    throw err instanceof Error && err.message ? err : new Error(message)
  } finally {
    clearTimeout(timer)
    if (useCliInstallStore.getState().installing === program) {
      useCliInstallStore.getState().setInstalling(null)
    }
  }
}
