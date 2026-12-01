import { daemonCliGet } from '@/lib/daemon-cli'
import { RESUMABLE_CLI_TOOLS } from '@shared/constants'
import type { ServerScope } from '@/kessel/server-scope'

/**
 * Session-selection flags stripped from preset args before appending an
 * explicit resume target (mirrors ChatHistory's SESSION_FLAGS_TO_STRIP).
 * Matters most for Pi: its `--resume` is an interactive picker, so a
 * leftover preset flag would shadow the appended `--session <uuid>`.
 */
const SESSION_FLAGS_TO_STRIP = new Set(['--resume', '-r', '--continue', '-c', '--session'])

/**
 * Resolve the user's enabled preset args for an agent command (e.g.
 * claude's --dangerously-skip-permissions). Lazy-imports the presets
 * store so module-load doesn't cascade through settings.ts (which calls
 * invoke and breaks vitest environments without a window). Strips any
 * pre-existing session-selection flag so callers can append their own
 * deterministically. Returns `[]` when no enabled preset is configured.
 */
async function resolvePresetArgs(command: string): Promise<string[]> {
  try {
    const { usePresetsStore } = await import('@/stores/presets')
    const presets = usePresetsStore.getState().presets
    const preset = presets.find((p) => p.command.split(/\s+/)[0] === command && p.enabled)
    if (!preset) return []
    const parts = preset.command.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g) || []
    const cleaned = parts.map((p: string) => p.replace(/^["']|["']$/g, ''))
    return cleaned.slice(1).filter((a: string) => !SESSION_FLAGS_TO_STRIP.has(a))
  } catch {
    return []
  }
}

/**
 * Agent-degeneralization S4 — resolve the launch (command + args) that
 * resumes a DISCOVERED session in its own provider's grammar.
 *
 * The daemon's `chat/list` aggregator is the provider oracle: its rows
 * are parsed from each provider's on-disk session store, so a row's
 * presence both names the harness AND proves the conversation exists on
 * disk. Sessions not found there (or a null id) degrade to claude
 * grammar — the pre-S4 behavior and the only honest guess.
 */
async function resolveSessionResumeLaunch(
  scope: ServerScope,
  projectPath: string,
  sessionId: string | null,
): Promise<{ command: string; args: string[]; provider: string; listed: boolean }> {
  let provider = 'claude'
  let listed = false
  if (sessionId) {
    try {
      const rows = await daemonCliGet<
        Array<{ sessionId: string; provider?: string; archived?: boolean }>
      >(scope, 'chat/list', { project_path: projectPath })
      // Archived sessions are not resume-eligible until restored.
      const row = rows.find((r) => r.sessionId === sessionId && !r.archived)
      if (row) {
        provider = row.provider || 'claude'
        listed = true
      }
    } catch { /* daemon read failed — claude fallback */ }
  }
  // Invert RESUMABLE_CLI_TOOLS (command → tool) to provider → command.
  const entry = Object.entries(RESUMABLE_CLI_TOOLS)
    .find(([, tool]) => tool.provider === provider)
  const [command, tool] = entry ?? ['claude', RESUMABLE_CLI_TOOLS['claude']]
  let args: string[]
  if (tool.resumeSubcommand) {
    // Subcommand-style (codex): keep Settings → LLMs flags in front of
    // `resume <id>` (`codex --yolo resume <uuid>`).
    args = [...(await resolvePresetArgs(command)), tool.resumeSubcommand, sessionId ?? '']
  } else {
    args = [...(await resolvePresetArgs(command)), tool.resumeFlag ?? '--resume', sessionId ?? '']
  }
  return { command, args, provider, listed }
}

export { resolveSessionResumeLaunch }

/**
 * The pinned-tab ensures in flight, by workspace key, for one tabs store.
 * An empty workspace's default-agent spawn (`launchDefaultAgent`) waits
 * for its key's ensure ({@link PinnedEnsures.settled}) and stands down once
 * the pinned Chat is in. Racing it, the spawn started an extra harness tab
 * (a side chat, `<ws>/1`) and, landing after the ensure, replaced the strip
 * with that tab: the pinned Chat was gone, with its cards and the steps
 * only it may run (0.46.19 field report, a new server agent on a remote
 * server).
 */
export interface PinnedEnsures {
  /** Record `ensured` as `key`'s ensure until it settles; returns it. */
  track: (key: string | null, ensured: Promise<void>) => Promise<void>
  /** Resolves once `key`'s ensure in flight (if any) has settled. */
  settled: (key: string) => Promise<void>
}

export function createPinnedEnsures(): PinnedEnsures {
  const inFlight = new Map<string, Promise<void>>()
  return {
    track: (key, ensured) => {
      if (key) {
        inFlight.set(key, ensured)
        const clear = (): void => {
          if (inFlight.get(key) === ensured) inFlight.delete(key)
        }
        ensured.then(clear, clear)
      }
      return ensured
    },
    settled: async (key) => {
      await inFlight.get(key)?.catch(() => undefined)
    },
  }
}
