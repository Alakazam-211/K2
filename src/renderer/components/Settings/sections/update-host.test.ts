// Unit tests for the Update-connected-host control (P4).
//
// The repo's vitest env is `node` (no jsdom / testing-library), so we lock
// the control's DECISION LOGIC + PHASE STATE MACHINE + COPY via the pure
// helpers the component renders through — the same pattern as
// restart-host.test.ts / server-capabilities.test.ts. This is exactly the
// unmistakable-remote-targeting requirement made testable:
//   - the control is REMOTE-ONLY (never shown for the local Mac),
//   - hidden on an older remote (serverSupports=false) and for Members,
//   - the confirm + phase copy NAME the active host explicitly,
//   - the phase state machine drives staged/terminal/failure transitions.
//
// The host-aware wire contract (check/start/apply = POST, status = GET,
// against the ACTIVE host) is locked separately in
// lib/host-aware-cli-contract.test.ts.

import { describe, it, expect } from 'vitest'
import { CLI_NAME } from '@/lib/brand'
import {
  updateHostVisibility,
  updateHostConfirmCopy,
  updateAvailableCopy,
  hostVersionCopy,
  newerNoArtifactCopy,
  newerViaPackageCopy,
  updatePhaseCopy,
  updateCompleteCopy,
  updateSlowComebackCopy,
  shouldResolveComeback,
  shouldAutoApplyAfterStage,
  updateForbiddenCopy,
  isForbiddenError,
  isStaged,
  isTerminalPhase,
  isFailurePhase,
  type UpdatePhase,
} from './update-host'

describe('updateHostVisibility — REMOTE-only gating (P4)', () => {
  it('is NEVER shown for the local Mac (no ambiguity with "update my Mac")', () => {
    expect(
      updateHostVisibility({ isRemote: false, supportsUpdate: true, role: 'owner' }),
    ).toEqual({ show: false, canUpdate: false })
  })

  it('is hidden on an older remote that lacks the routes (serverSupports=false)', () => {
    expect(
      updateHostVisibility({ isRemote: true, supportsUpdate: false, role: 'owner' }),
    ).toEqual({ show: false, canUpdate: false })
  })

  it('is hidden for a Member viewer (the owner-gated routes would 403)', () => {
    expect(
      updateHostVisibility({ isRemote: true, supportsUpdate: true, role: 'member' }),
    ).toEqual({ show: false, canUpdate: false })
  })

  it('is shown + ENABLED for an Owner on a supported remote', () => {
    expect(
      updateHostVisibility({ isRemote: true, supportsUpdate: true, role: 'owner' }),
    ).toEqual({ show: true, canUpdate: true })
  })

  it('is shown + ENABLED for an Admin on a supported remote', () => {
    expect(
      updateHostVisibility({ isRemote: true, supportsUpdate: true, role: 'admin' }),
    ).toEqual({ show: true, canUpdate: true })
  })

  it('is shown but DISABLED while the role is still unknown (whoami pending)', () => {
    expect(
      updateHostVisibility({ isRemote: true, supportsUpdate: true, role: null }),
    ).toEqual({ show: true, canUpdate: false })
  })
})

describe('phase state machine', () => {
  it('isStaged is true ONLY for the staged phase', () => {
    expect(isStaged('staged')).toBe(true)
    const others: UpdatePhase[] = [
      'downloading', 'verifying', 'applying', 'restarting', 'done', 'failed', 'rolled-back',
    ]
    for (const p of others) expect(isStaged(p)).toBe(false)
    expect(isStaged(null)).toBe(false)
  })

  it('isTerminalPhase stops polling on done/restarting/failed/rolled-back', () => {
    expect(isTerminalPhase('done')).toBe(true)
    expect(isTerminalPhase('restarting')).toBe(true)
    expect(isTerminalPhase('failed')).toBe(true)
    expect(isTerminalPhase('rolled-back')).toBe(true)
    // Mid-flight phases keep the poll loop running.
    expect(isTerminalPhase('downloading')).toBe(false)
    expect(isTerminalPhase('verifying')).toBe(false)
    // staged is NOT terminal — Shape B still needs apply after stage.
    expect(isTerminalPhase('staged')).toBe(false)
    expect(isTerminalPhase('applying')).toBe(false)
    expect(isTerminalPhase(null)).toBe(false)
  })

  it('isFailurePhase is true for failed + rolled-back only', () => {
    expect(isFailurePhase('failed')).toBe(true)
    expect(isFailurePhase('rolled-back')).toBe(true)
    expect(isFailurePhase('done')).toBe(false)
    expect(isFailurePhase('staged')).toBe(false)
    expect(isFailurePhase(null)).toBe(false)
  })
})

describe('shouldAutoApplyAfterStage — Shape A vs Shape B (Bug A / #55)', () => {
  it('standalone must auto-apply after staged', () => {
    expect(shouldAutoApplyAfterStage('standalone')).toBe(true)
  })

  it('undefined installKind (older hosts) is treated as Shape B — must apply', () => {
    expect(shouldAutoApplyAfterStage(undefined)).toBe(true)
  })

  it('unknown installKind is treated as Shape B — must apply', () => {
    expect(shouldAutoApplyAfterStage('unknown')).toBe(true)
  })

  it('bundled-app must NOT auto-apply after staged (Shape A — app installs itself)', () => {
    expect(shouldAutoApplyAfterStage('bundled-app')).toBe(false)
  })
})

describe('updatePhaseCopy — host-named phase lines', () => {
  it('NAMES the host in every phase line', () => {
    const phases: UpdatePhase[] = [
      'downloading', 'verifying', 'staged', 'applying', 'restarting', 'done', 'failed', 'rolled-back',
    ]
    for (const p of phases) {
      expect(updatePhaseCopy(p, 'Hetzner box')).toContain('Hetzner box')
    }
  })

  it('threads download progress as a percentage', () => {
    expect(updatePhaseCopy('downloading', 'box', { progress: 42 })).toContain('42%')
    // No progress → no stray "(NaN%)"
    expect(updatePhaseCopy('downloading', 'box')).not.toContain('%')
  })

  it('frames failed/rolled-back as the host staying on its current version', () => {
    const failed = updatePhaseCopy('failed', 'box', { current: '0.39.30' })
    expect(failed).toContain('still on 0.39.30')
    const rolled = updatePhaseCopy('rolled-back', 'box', { current: '0.39.30' })
    expect(rolled).toContain('Update rolled back')
    expect(rolled).toContain('still on 0.39.30')
  })

  it('restarting copy promises auto-reconnect', () => {
    expect(updatePhaseCopy('restarting', 'box')).toContain('reconnect automatically')
  })
})

describe('updateCompleteCopy — the comeback watcher resolution (0.40.48)', () => {
  it('verified success when the host is back on the expected version', () => {
    const copy = updateCompleteCopy('AFSROW', '0.40.47', '0.40.47')
    expect(copy).toContain('AFSROW')
    expect(copy).toContain('v0.40.47')
    expect(copy).toContain('reconnected')
  })

  it('never claims success on a version mismatch — surfaces a possible rollback', () => {
    const copy = updateCompleteCopy('AFSROW', '0.40.48', '0.40.47')
    expect(copy).toContain('v0.40.47')
    expect(copy).toContain('v0.40.48')
    expect(copy).toContain('rolled back')
    expect(copy).not.toContain('updated to')
  })

  it('older daemons omit version — success without a number, still host-named', () => {
    const copy = updateCompleteCopy('box', undefined, undefined)
    expect(copy).toContain('box')
    expect(copy).toContain('reconnected')
  })

  it('boot version alone is enough (check state was reset mid-watch)', () => {
    expect(updateCompleteCopy('box', undefined, '0.40.47')).toContain('v0.40.47')
  })
})

describe('updateSlowComebackCopy — honest past-deadline copy (0.40.48)', () => {
  it('names the host and admits the wait without claiming failure', () => {
    const copy = updateSlowComebackCopy('AFSROW')
    expect(copy).toContain('AFSROW')
    expect(copy).toContain('longer than expected')
    expect(copy).toContain('Still watching')
  })
})

describe('shouldResolveComeback — the Baden false-rollback rule', () => {
  it('THE BUG: ready + old version + never seen down = the pre-update daemon still running — keep watching', () => {
    expect(
      shouldResolveComeback({
        phase: 'ready',
        version: '0.40.44',
        expected: '0.40.47',
        sawDown: false,
      }),
    ).toBe('keep-watching')
  })

  it('ready on the EXPECTED version is success even without a seen outage (sub-poll restart)', () => {
    expect(
      shouldResolveComeback({
        phase: 'ready',
        version: '0.40.47',
        expected: '0.40.47',
        sawDown: false,
      }),
    ).toBe('success')
  })

  it('seen down + back ready on the OLD version is wrong-version — update did not take', () => {
    expect(
      shouldResolveComeback({
        phase: 'ready',
        version: '0.40.44',
        expected: '0.40.47',
        sawDown: true,
      }),
    ).toBe('wrong-version')
  })

  it('seen down + back ready with NO version (old daemon) is success numberlessly', () => {
    expect(
      shouldResolveComeback({
        phase: 'ready',
        version: undefined,
        expected: '0.40.47',
        sawDown: true,
      }),
    ).toBe('success')
  })

  it('never resolves on a non-ready phase, regardless of anything else', () => {
    expect(
      shouldResolveComeback({
        phase: 'migrating',
        version: '0.40.47',
        expected: '0.40.47',
        sawDown: true,
      }),
    ).toBe('keep-watching')
    expect(
      shouldResolveComeback({
        phase: undefined,
        version: undefined,
        expected: undefined,
        sawDown: true,
      }),
    ).toBe('keep-watching')
  })

  it('no expected version (check state lost) + never seen down: ready alone still does not resolve', () => {
    expect(
      shouldResolveComeback({
        phase: 'ready',
        version: '0.40.44',
        expected: undefined,
        sawDown: false,
      }),
    ).toBe('keep-watching')
  })

  it('seen down + ready + no expected: success (honest post-restart, numberless expected)', () => {
    expect(
      shouldResolveComeback({
        phase: 'ready',
        version: '0.40.44',
        expected: undefined,
        sawDown: true,
      }),
    ).toBe('success')
  })
})

describe('updateAvailableCopy — current → latest banner', () => {
  it('NAMES the host and shows the version delta', () => {
    const copy = updateAvailableCopy('Hetzner box', '0.39.30', '0.39.33')
    expect(copy).toContain('Hetzner box')
    expect(copy).toContain('0.39.30')
    expect(copy).toContain('0.39.33')
  })
})

describe('hostVersionCopy — B1 persistent host-version line', () => {
  it('NAMES the host and shows its current version with a v prefix', () => {
    const copy = hostVersionCopy('Hetzner box', '0.40.6')
    expect(copy).toContain('Hetzner box')
    expect(copy).toContain('v0.40.6')
  })
})

describe('newerViaPackageCopy — 0.46.3 package installs', () => {
  it('names the host and version, points at the package manager, never "up to date"', () => {
    const copy = newerViaPackageCopy('arch box', '0.46.3')
    expect(copy).toContain('arch box')
    expect(copy).toContain('v0.46.3')
    expect(copy).toContain('package manager')
    expect(copy).toContain(`sudo pacman -Syu ${CLI_NAME}\``)
    expect(copy.toLowerCase()).not.toContain('up to date')
  })
})

describe('newerNoArtifactCopy — B4 missing-platform-build state', () => {
  it('NAMES the host, the newer version, and the platform — never "up to date"', () => {
    const copy = newerNoArtifactCopy('Hetzner box', '0.40.7', 'linux-aarch64')
    expect(copy).toContain('Hetzner box')
    expect(copy).toContain('v0.40.7')
    expect(copy).toContain('linux-aarch64')
    expect(copy.toLowerCase()).not.toContain('up to date')
  })

  it('falls back to a generic platform phrase when the platform is unknown', () => {
    const copy = newerNoArtifactCopy('Hetzner box', '0.40.7', undefined)
    expect(copy).toContain('this platform')
  })
})

describe('updateHostConfirmCopy — unmistakable remote targeting (P4)', () => {
  it('NAMES the host + version in the title, message, and confirm button', () => {
    const copy = updateHostConfirmCopy('Hetzner box', 'rosson.k2.dev', '0.39.33')
    expect(copy.title).toContain('Hetzner box')
    expect(copy.title).toContain('0.39.33')
    expect(copy.confirmLabel).toContain('Hetzner box')
    expect(copy.message).toContain('Hetzner box')
    // The hostname is shown too, framed as the server you're connected to, not this computer.
    expect(copy.message).toContain('rosson.k2.dev')
    expect(copy.message).toContain("the server you're connected to")
    expect(copy.message).toContain('not this computer')
    expect(copy.message).toContain('0.39.33')
  })

  it('falls back to the hostname when used as the label (never blank copy)', () => {
    const copy = updateHostConfirmCopy('rosson.k2.dev', 'rosson.k2.dev', '0.39.33')
    expect(copy.title).toBe('Update rosson.k2.dev to 0.39.33?')
    expect(copy.confirmLabel).toBe('Install & restart rosson.k2.dev')
  })
})

describe('403 handling', () => {
  it('updateForbiddenCopy NAMES the host and both causes of the 403 (expired sign-in, or not owner/admin)', () => {
    const copy = updateForbiddenCopy('Hetzner box')
    expect(copy).toBe(
      "Hetzner box turned down the update. Your sign-in there may have expired (sign in again), or your login isn't the server's owner or an admin.",
    )
  })

  it('isForbiddenError matches 403 / forbidden / token messages', () => {
    expect(isForbiddenError('daemon returned 403')).toBe(true)
    expect(isForbiddenError('Forbidden')).toBe(true)
    expect(isForbiddenError('invalid or missing token')).toBe(true)
    // A plain network error is NOT a permission failure.
    expect(isForbiddenError('Load failed')).toBe(false)
  })
})
