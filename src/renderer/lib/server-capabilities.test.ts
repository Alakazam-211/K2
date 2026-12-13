// Unit tests for the remote capability layer (#638).
//
// Coverage:
//   - gte() semver edge cases (equal, off-by-one in each component,
//     missing patch, pre-release/build suffix stripping, leading 'v')
//   - serverSupports():
//       * always true for the LOCAL host (regardless of version)
//       * false for a remote with UNKNOWN (null) version
//       * exact-min / below-min / above-min gating for 'fs-info' & 'roles'
//   - featureMinVersion() returns the mapped string
//
// We drive the REAL connect-host store via setState (it needs a
// localStorage stub in node), so the store wiring is exercised, not mocked.

import { describe, it, expect, beforeEach, vi } from 'vitest'

// localStorage stub so the connect-host store loads in node.
const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
})

import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import {
  gte,
  compareVersions,
  serverSupports,
  featureMinVersion,
  FEATURES,
} from './server-capabilities'

function remoteHost(): ConnectHost {
  return {
    id: 'h1',
    label: 'Box',
    hostname: 'box.k2.dev',
    port: 443,
    secure: true,
    token: 'tok',
    remember: false,
    lastConnectedAt: null,
  }
}

/** Put the store into "active remote with version V" (or null). */
function setActiveRemote(version: string | null): void {
  useConnectHostStore.setState({
    activeHost: remoteHost(),
    serverVersion: version,
  })
}

beforeEach(() => {
  // Reset to the local default before each test.
  useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
})

describe('gte (semver)', () => {
  it('is true for equal versions', () => {
    expect(gte('0.39.24', '0.39.24')).toBe(true)
    expect(gte('1.0.0', '1.0.0')).toBe(true)
  })

  it('compares major, then minor, then patch', () => {
    expect(gte('1.0.0', '0.99.99')).toBe(true)
    expect(gte('0.99.99', '1.0.0')).toBe(false)
    expect(gte('0.40.0', '0.39.99')).toBe(true)
    expect(gte('0.39.99', '0.40.0')).toBe(false)
    expect(gte('0.39.25', '0.39.24')).toBe(true)
    expect(gte('0.39.23', '0.39.24')).toBe(false)
  })

  it('treats a missing patch as 0', () => {
    expect(gte('0.39', '0.39.0')).toBe(true)
    expect(gte('0.39', '0.39.1')).toBe(false)
  })

  it('ignores pre-release / build suffixes and a leading v', () => {
    expect(gte('0.39.24-rc.1', '0.39.24')).toBe(true)
    expect(gte('0.39.24+build7', '0.39.24')).toBe(true)
    expect(gte('v0.39.24', '0.39.24')).toBe(true)
    expect(gte('0.39.23-rc.9', '0.39.24')).toBe(false)
  })
})

describe('compareVersions (prerelease-aware ordering)', () => {
  it('orders release candidates SemVer-style: rc.10 above rc.9 (the daemon twin)', () => {
    expect(compareVersions('0.47.6-rc.10', '0.47.6-rc.9')).toBe(1)
    expect(compareVersions('0.47.6-rc.9', '0.47.6-rc.10')).toBe(-1)
    expect(compareVersions('0.47.6-rc.10', '0.47.6')).toBe(-1)
    expect(compareVersions('0.47.6-rc.010', '0.47.6-rc.10')).toBe(0)
    expect(compareVersions('0.47.6-rc.99999999999999999999999', '0.47.6-rc.9')).toBe(1)
    const chain = ['1.0.0-alpha', '1.0.0-alpha.1', '1.0.0-alpha.beta', '1.0.0-beta', '1.0.0-beta.2', '1.0.0-beta.11', '1.0.0-rc.1', '1.0.0']
    for (let i = 0; i + 1 < chain.length; i++) {
      expect(compareVersions(chain[i]!, chain[i + 1]!)).toBe(-1)
      expect(compareVersions(chain[i + 1]!, chain[i]!)).toBe(1)
    }
  })

  // The renderer twin of the daemon's compare_versions — a prerelease
  // sorts BEFORE its release: 0.40.0-rc1 < 0.40.0 < 0.40.1.
  it('orders a prerelease before its release before the next patch', () => {
    expect(compareVersions('0.40.0-rc1', '0.40.0')).toBe(-1)
    expect(compareVersions('0.40.0', '0.40.0-rc1')).toBe(1)
    expect(compareVersions('0.40.0', '0.40.1')).toBe(-1)
    expect(compareVersions('0.40.0-rc1', '0.40.1')).toBe(-1)
    expect(compareVersions('0.40.1', '0.40.0-rc1')).toBe(1)
  })

  it('orders successive prereleases of the same release', () => {
    expect(compareVersions('0.40.0-rc1', '0.40.0-rc2')).toBe(-1)
    expect(compareVersions('0.40.0-rc2', '0.40.0-rc1')).toBe(1)
  })

  it('compares the release core numerically, not lexically', () => {
    expect(compareVersions('0.39.9', '0.39.10')).toBe(-1)
    expect(compareVersions('1.0.0', '0.99.99')).toBe(1)
  })

  it('treats equal versions as equal and ignores build metadata + leading v', () => {
    expect(compareVersions('0.40.0', '0.40.0')).toBe(0)
    expect(compareVersions('0.40.0-rc1', '0.40.0-rc1')).toBe(0)
    expect(compareVersions('0.40.0+build7', '0.40.0')).toBe(0)
    expect(compareVersions('v0.40.0', '0.40.0')).toBe(0)
  })

  it('a prerelease of a higher release still beats a lower bare release', () => {
    expect(compareVersions('0.41.0-rc1', '0.40.0')).toBe(1)
  })
})

describe('featureMinVersion', () => {
  it('returns the mapped minimum version', () => {
    expect(featureMinVersion('fs-info')).toBe('0.39.24')
    expect(featureMinVersion('roles')).toBe('0.39.23')
    expect(featureMinVersion('fs-info')).toBe(FEATURES['fs-info'])
  })
})

describe('serverSupports — local host', () => {
  it('is always true for local, even with a null version', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
    expect(serverSupports('fs-info')).toBe(true)
    expect(serverSupports('roles')).toBe(true)
  })

  it('is true for local even if a stale older version lingers', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: '0.1.0' })
    expect(serverSupports('fs-info')).toBe(true)
  })
})

describe('serverSupports — remote, unknown version', () => {
  it('returns false for gated features when version is null', () => {
    setActiveRemote(null)
    expect(serverSupports('fs-info')).toBe(false)
    expect(serverSupports('roles')).toBe(false)
  })
})

describe('serverSupports — remote, fs-info gating (min 0.39.24)', () => {
  it('false below min', () => {
    setActiveRemote('0.39.23')
    expect(serverSupports('fs-info')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.39.24')
    expect(serverSupports('fs-info')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.40.0')
    expect(serverSupports('fs-info')).toBe(true)
  })
})

describe('serverSupports — remote, daemon-restart gating (min 0.39.32)', () => {
  it('false below min (older remote hides the Restart-host button)', () => {
    setActiveRemote('0.39.31')
    expect(serverSupports('daemon-restart')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.39.32')
    expect(serverSupports('daemon-restart')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.40.0')
    expect(serverSupports('daemon-restart')).toBe(true)
  })
  it('always true for the local Mac (paired with this app)', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
    expect(serverSupports('daemon-restart')).toBe(true)
  })
})

describe('serverSupports — remote, remote-update gating (min 0.39.33)', () => {
  it('false below min (older remote hides the Update-host control)', () => {
    setActiveRemote('0.39.32')
    expect(serverSupports('remote-update')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.39.33')
    expect(serverSupports('remote-update')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.40.0')
    expect(serverSupports('remote-update')).toBe(true)
  })
  it('always true for the local Mac (the Tauri auto-updater owns local)', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
    expect(serverSupports('remote-update')).toBe(true)
  })
})

describe('serverSupports — remote, daemon-broadcasts gating (min 0.39.39)', () => {
  it('maps to 0.39.39', () => {
    expect(featureMinVersion('daemon-broadcasts')).toBe('0.39.39')
    expect(FEATURES['daemon-broadcasts']).toBe('0.39.39')
  })
  it('false below min (older remote keeps its renderer polling fallback)', () => {
    setActiveRemote('0.39.38')
    expect(serverSupports('daemon-broadcasts')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.39.39')
    expect(serverSupports('daemon-broadcasts')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.40.0')
    expect(serverSupports('daemon-broadcasts')).toBe(true)
  })
  it('always true for the local Mac (byte-paired with this app)', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
    expect(serverSupports('daemon-broadcasts')).toBe(true)
  })
})

describe('serverSupports — remote, roles gating (min 0.39.23)', () => {
  it('false below min', () => {
    setActiveRemote('0.39.22')
    expect(serverSupports('roles')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.39.23')
    expect(serverSupports('roles')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.39.24')
    expect(serverSupports('roles')).toBe(true)
  })
})

describe('viewer-role capability is gone (prd-remove-viewer-role-v1.md)', () => {
  it('is not a feature key any more', () => {
    expect(Object.keys(FEATURES)).not.toContain('viewer-role')
  })
})

describe('serverSupports — remote, users-audit gating (min 0.40.144)', () => {
  it('maps to 0.40.144', () => {
    expect(featureMinVersion('users-audit')).toBe('0.40.144')
    expect(FEATURES['users-audit']).toBe('0.40.144')
  })
  it('false below min (older remote shows the update copy — no 404 hammer)', () => {
    setActiveRemote('0.40.143')
    expect(serverSupports('users-audit')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.40.144')
    expect(serverSupports('users-audit')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.40.145')
    expect(serverSupports('users-audit')).toBe(true)
  })
  it('always true for the local daemon (byte-paired with this app)', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
    expect(serverSupports('users-audit')).toBe(true)
  })
})

describe('serverSupports — remote, publish-services gating (min 0.40.106)', () => {
  it('maps to 0.40.106', () => {
    expect(featureMinVersion('publish-services')).toBe('0.40.106')
    expect(FEATURES['publish-services']).toBe('0.40.106')
  })
  it('false below min (older remote hides Start/Stop; nested URLs still render)', () => {
    setActiveRemote('0.40.105')
    expect(serverSupports('publish-services')).toBe(false)
  })
  it('true at exactly min', () => {
    setActiveRemote('0.40.106')
    expect(serverSupports('publish-services')).toBe(true)
  })
  it('true above min', () => {
    setActiveRemote('0.41.0')
    expect(serverSupports('publish-services')).toBe(true)
  })
  it('always true for the local daemon (byte-paired with this app)', () => {
    useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
    expect(serverSupports('publish-services')).toBe(true)
  })
})
