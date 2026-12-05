import { describe, expect, it } from 'vitest'
import { confirmWays, thisMachine, thisMachineLower, touchIdOrPassword, touchIdOrVaultPassword } from './desktop-words'

describe('this computer and confirm words', () => {
  it('Windows: this PC, and a password (no Touch ID there)', () => {
    expect(thisMachine('windows')).toBe('This PC')
    expect(thisMachineLower('windows')).toBe('this PC')
    expect(touchIdOrPassword('windows')).toBe('your password')
    // 0.47.0: a confirm takes the person's own password, never the vault password.
    expect(confirmWays('windows')).toBe('your password')
    expect(touchIdOrVaultPassword('windows')).toBe('your password')
  })

  it('macOS and Linux: Touch ID or your password', () => {
    for (const os of ['mac', 'linux'] as const) {
      expect(thisMachine(os)).toBe('This Mac')
      expect(thisMachineLower(os)).toBe('this Mac')
      expect(touchIdOrPassword(os)).toBe('Touch ID or your password')
      expect(confirmWays(os)).toBe('Touch ID or your password')
      expect(touchIdOrVaultPassword(os)).toBe('Touch ID or your password')
    }
  })
})
