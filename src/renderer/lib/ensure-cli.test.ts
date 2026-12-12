import { afterEach, describe, expect, it, vi } from 'vitest'
import * as daemonCli from '@/lib/daemon-cli'
import { useToastStore } from '@/stores/toast'
import { primaryScope } from '@/kessel/server-scope'
import {
  CLI_INSTALL_COMMANDS,
  CLI_INSTALL_NOTICE_MS,
  ensureOneCli,
  installableCliProgram,
  installingCliLabel,
  installNeedsNode,
  NeedsNodeError,
  needsNodeText,
  resetEnsureCliForTests,
  useCliInstallStore,
} from '@/lib/ensure-cli'

vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  resetEnsureCliForTests()
  useToastStore.setState({ toasts: [] })
})

describe('CLI install commands', () => {
  it('copies the four installer strings and no other package', () => {
    expect(CLI_INSTALL_COMMANDS.claude).toBe('curl -fsSL https://claude.ai/install.sh | bash')
    expect(CLI_INSTALL_COMMANDS.codex).toBe(
      'curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_NON_INTERACTIVE=1 sh',
    )
    expect(CLI_INSTALL_COMMANDS.grok).toBe('curl -fsSL https://x.ai/cli/install.sh | bash')
    expect(CLI_INSTALL_COMMANDS.gemini).toBe(
      'npm install -g --prefix "$HOME/.local" @google/gemini-cli',
    )
    expect(CLI_INSTALL_COMMANDS.gemini).not.toContain('@anthropic-ai/gemini-cli')
    expect(CLI_INSTALL_COMMANDS.grok).not.toContain('claude.ai')
    expect(CLI_INSTALL_COMMANDS.grok).not.toContain('chatgpt.com')
    expect(installingCliLabel('claude')).toBe('Installing Claude…')
    expect(installingCliLabel('codex')).toBe('Installing Codex…')
    expect(installingCliLabel('grok')).toBe('Installing Grok…')
    expect(installingCliLabel('gemini')).toBe('Installing Gemini…')
  })

  it('installs Antigravity with Google’s installer, not the Gemini CLI package', () => {
    expect(CLI_INSTALL_COMMANDS.agy).toBe('curl -fsSL https://antigravity.google/cli/install.sh | bash')
    expect(CLI_INSTALL_COMMANDS.agy).not.toContain('gemini-cli')
    expect(installingCliLabel('agy')).toBe('Installing Antigravity…')
    expect(installableCliProgram('agy --dangerously-skip-permissions')).toBe('agy')
    expect(installableCliProgram('antigravity')).toBeNull()
  })

  it('matches grok --always-approve and ignores a path token', () => {
    expect(installableCliProgram('grok --always-approve')).toBe('grok')
    expect(installableCliProgram('claude --dangerously-skip-permissions')).toBe('claude')
    expect(installableCliProgram('codex --yolo')).toBe('codex')
    expect(installableCliProgram('gemini --yolo')).toBe('gemini')
    expect(installableCliProgram('/usr/bin/claude')).toBeNull()
    expect(installableCliProgram('/opt/homebrew/bin/grok --always-approve')).toBeNull()
    expect(installableCliProgram('aider --model gpt-4')).toBeNull()
  })
})

describe('ensureOneCli notice', () => {
  it('does not show Installing when the binary is already present', async () => {
    vi.useFakeTimers()
    vi.spyOn(daemonCli, 'daemonCliPost').mockResolvedValue({ ok: true, installed: false })
    const pending = ensureOneCli(primaryScope(), 'grok')
    await pending
    expect(useCliInstallStore.getState().installing).toBeNull()
    await vi.advanceTimersByTimeAsync(CLI_INSTALL_NOTICE_MS + 1000)
    expect(useCliInstallStore.getState().installing).toBeNull()
  })

  it('shows Installing Grok… only while that installer is in flight', async () => {
    vi.useFakeTimers()
    let resolvePost: (value: { ok: true; installed: true }) => void = () => {}
    vi.spyOn(daemonCli, 'daemonCliPost').mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvePost = resolve
        }),
    )
    const pending = ensureOneCli(primaryScope(), 'grok')
    expect(useCliInstallStore.getState().installing).toBeNull()
    await vi.advanceTimersByTimeAsync(CLI_INSTALL_NOTICE_MS)
    expect(useCliInstallStore.getState().installing).toBe('grok')
    expect(installingCliLabel('grok')).toBe('Installing Grok…')
    resolvePost({ ok: true, installed: true })
    await pending
    expect(useCliInstallStore.getState().installing).toBeNull()
  })

  it('toasts the daemon error and does not claim success', async () => {
    vi.spyOn(daemonCli, 'daemonCliPost').mockRejectedValue(
      new Error('grok installed but not on PATH'),
    )
    await expect(ensureOneCli(primaryScope(), 'grok')).rejects.toThrow('installed but not on PATH')
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      'grok installed but not on PATH',
    )
    expect(useCliInstallStore.getState().installing).toBeNull()
  })
})

describe('an npm installer with no npm', () => {
  const refused = (code: number): Error => new Error(`installer exited ${code}: sh: 1: npm: not found`)

  it('is told by the installer and its exit code, never by the shell’s words', () => {
    expect(installNeedsNode('gemini', refused(127))).toBe(true)
    // Another exit code, or an installer that isn't npm: not this.
    expect(installNeedsNode('gemini', refused(1))).toBe(false)
    expect(installNeedsNode('claude', refused(127))).toBe(false)
    expect(installNeedsNode('gemini', new Error('installer timed out after 180s'))).toBe(false)
    expect(installNeedsNode('gemini', new Error('npm: command not found'))).toBe(false)
  })

  it('says Gemini needs Node.js and where to get it; other failures stay as they were', async () => {
    const post = vi.spyOn(daemonCli, 'daemonCliPost').mockRejectedValueOnce(refused(127))
    const err = await ensureOneCli(primaryScope(), 'gemini').catch((e: unknown) => e)
    expect(err).toBeInstanceOf(NeedsNodeError)
    expect((err as NeedsNodeError).message).toBe('Gemini needs Node.js first.')
    expect((err as NeedsNodeError).next).toBe('Install it from nodejs.org, then try again.')
    expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual(['Gemini needs Node.js first. Install it from nodejs.org, then try again.'])
    expect(needsNodeText('gemini').what).toBe('Gemini needs Node.js first.')
    useToastStore.setState({ toasts: [] })
    post.mockRejectedValueOnce(refused(6))
    const other = await ensureOneCli(primaryScope(), 'gemini').catch((e: unknown) => e)
    expect(other).not.toBeInstanceOf(NeedsNodeError)
    expect(useToastStore.getState().toasts.map((t) => t.message)).toEqual(['installer exited 6: sh: 1: npm: not found'])
  })
})
