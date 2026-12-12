// Unit tests for the "Clone to" orchestration (clone-to.ts).
//
// We exercise `cloneWorkspaceTo` with a fully-mocked dep bag and assert the
// STEP SEQUENCING — the load-bearing property (each daemon call targets the
// then-active host, so order is correctness):
//   1. happy path: bundle → size-probe → switch → wait → picker → fs/info →
//      read → upload → unpack, in order, with the right args.
//   2. folder-picker cancel → abort: NO upload, NO unpack.
//   3. sign-in cancel (waitForHostConnected rejects) → abort: bundle built
//      + sized, but NO byte read / picker / upload / unpack.
//   4. an error in a middle step (upload) surfaces + stops (no unpack).
//   5. LARGE bundle → chunked streaming upload (GH #3): read-range loop +
//      fs/upload-chunk, NOT the single-shot read + fs/upload-binary.
// Hooks (onStage/onBundled/onDone/onError/onUploadProgress) are asserted too.

import { describe, it, expect, vi, beforeEach } from 'vitest'

import {
  cloneUploadDir,
  cloneWorkspaceTo,
  CloneCancelledError,
  basename,
  CLONE_SINGLE_SHOT_MAX_BYTES,
  CLONE_UPLOAD_CHUNK_BYTES,
  type CloneDeps,
  type CloneBundleResult,
  type CloneUnpackResult,
} from './clone-to'
import type { ConnectHost } from '@/stores/connect-host'
import { primaryScope } from '@/kessel/server-scope'

import { primaryOnly } from '@/test-utils/scope'
const DEST: ConnectHost = {
  id: 'host-1',
  label: 'Hetzner box',
  hostname: 'rosita.k2.dev',
  username: 'rosita',
  port: 443,
  secure: true,
  token: 'tok',
  remember: true,
  lastConnectedAt: null,
}

const BUNDLE: CloneBundleResult = {
  bundle_path: '/tmp/k2so-clone/myworkspace.tar.gz',
  manifest_summary: { entry_count: 42, scrubbed_secret_count: 3, size_bytes: 1234 },
}

const UNPACK: CloneUnpackResult = {
  project: { id: 'remote-proj', name: 'myworkspace', path: '/home/rosita/work/myworkspace' },
  dest_path: '/home/rosita/work/myworkspace',
}

/** Build a dep bag whose calls are recorded into `order` (a flat call log)
 *  so we can assert sequencing. Individual steps are overridable. */
function makeDeps(
  order: string[],
  overrides: Partial<CloneDeps> = {},
): { deps: CloneDeps; spies: Record<string, ReturnType<typeof vi.fn>> } {
  const daemonCliPost = vi.fn(async (route: string, _body?: unknown) => {
    order.push(`post:${route}`)
    if (route === 'clone/bundle') return BUNDLE as unknown
    if (route === 'fs/upload-binary') return { path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz' } as unknown
    if (route === 'fs/upload-chunk') {
      // Mirror the daemon: only the final chunk returns the assembled path.
      const b = (_body ?? {}) as { is_last?: boolean }
      return (b.is_last
        ? { path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz', done: true }
        : { done: false }) as unknown
    }
    if (route === 'clone/unpack') return UNPACK as unknown
    return {} as unknown
  }) as CloneDeps['daemonCliPost'] & ReturnType<typeof vi.fn>
  const daemonCliGet = vi.fn(async (route: string) => {
    order.push(`get:${route}`)
    if (route === 'fs/info') return { home: '/home/rosita', separator: '/', os: 'linux' } as unknown
    return {} as unknown
  }) as CloneDeps['daemonCliGet'] & ReturnType<typeof vi.fn>
  const readLocalFileBase64 = vi.fn(async (_path: string) => {
    order.push('read-base64')
    return 'BASE64BYTES'
  })
  // Default: a small bundle → the single-shot path. Override in the chunked
  // test to a size above CLONE_SINGLE_SHOT_MAX_BYTES.
  const localFileSize = vi.fn(async (_path: string) => {
    order.push('size-probe')
    return 1234
  })
  const readLocalFileRange = vi.fn(async (_path: string, _offset: number, _len: number) => {
    order.push('read-range')
    return 'CHUNKB64'
  })
  const pickHost = vi.fn((_host: ConnectHost) => {
    order.push('pickHost')
  })
  const waitForHostConnected = vi.fn(async (_host: ConnectHost) => {
    order.push('waitForHostConnected')
  })
  const pickRemoteFolder = vi.fn(async () => {
    order.push('pickRemoteFolder')
    return '/home/rosita/work'
  })
  const destVaultRecipient = vi.fn(async (_host: ConnectHost) => {
    order.push('dest-vault-recipient')
    return { recipient: 'age1destrecipient', fingerprint: 'fp', vaultId: 'vault-dest-1' }
  })

  const deps: CloneDeps = {
    daemonCliPost,
    daemonCliGet,
    readLocalFileBase64,
    localFileSize,
    readLocalFileRange,
    pickHost,
    waitForHostConnected,
    pickRemoteFolder,
    destVaultRecipient,
    ...overrides,
  }
  // Home M1: the code passes the scope first. The spies keep the pre-M1
  // argument list; `primaryOnly` fails loudly unless the scope is primary.
  deps.daemonCliPost = primaryOnly(
    deps.daemonCliPost as unknown as (...a: unknown[]) => Promise<unknown>,
  ) as unknown as CloneDeps['daemonCliPost']
  deps.daemonCliGet = primaryOnly(
    deps.daemonCliGet as unknown as (...a: unknown[]) => Promise<unknown>,
  ) as unknown as CloneDeps['daemonCliGet']
  return {
    deps,
    spies: {
      daemonCliPost,
      daemonCliGet,
      readLocalFileBase64,
      localFileSize,
      readLocalFileRange,
      pickHost,
      waitForHostConnected,
      pickRemoteFolder,
      destVaultRecipient,
    } as Record<string, ReturnType<typeof vi.fn>>,
  }
}

describe('basename', () => {
  it('takes the last segment for unix and windows paths', () => {
    expect(basename('/tmp/a/b.tar.gz')).toBe('b.tar.gz')
    expect(basename('C:\\tmp\\a\\b.tar.gz')).toBe('b.tar.gz')
    expect(basename('bare.tar.gz')).toBe('bare.tar.gz')
  })
})

describe('cloneWorkspaceTo — happy path', () => {
  let order: string[]
  let deps: CloneDeps
  let spies: Record<string, ReturnType<typeof vi.fn>>

  beforeEach(() => {
    order = []
    ;({ deps, spies } = makeDeps(order))
  })

  it('runs bundle → read → switch → wait → picker → fs/info → upload → unpack in order', async () => {
    const onStage = vi.fn()
    const onBundled = vi.fn()
    const onDone = vi.fn()
    const onError = vi.fn()

    const result = await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {
      onStage,
      onBundled,
      onDone,
      onError,
    })

    expect(result).toEqual(UNPACK)
    expect(order).toEqual([
      'post:clone/bundle',
      'size-probe',
      'pickHost',
      'waitForHostConnected',
      'pickRemoteFolder',
      'get:fs/info',
      'read-base64',
      'post:fs/upload-binary',
      'post:clone/unpack',
    ])

    // Right args at each step. carry_secrets + all-history both default to
    // include (live_only defaults false).
    expect(spies.daemonCliPost).toHaveBeenNthCalledWith(1, 'clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
    expect(spies.readLocalFileBase64).toHaveBeenCalledWith(BUNDLE.bundle_path)
    expect(spies.pickHost).toHaveBeenCalledWith(DEST)
    expect(spies.waitForHostConnected).toHaveBeenCalledWith(DEST)
    // Upload targets the host temp dir derived from fs/info home, carries the
    // bundle basename + the base64 read locally.
    expect(spies.daemonCliPost).toHaveBeenCalledWith('fs/upload-binary', {
      dir: '/home/rosita/.k2/clone-tmp',
      filename: 'myworkspace.tar.gz',
      base64: 'BASE64BYTES',
    })
    // Unpack uses the UPLOADED remote path + the chosen parent.
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/unpack', {
      bundle_path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz',
      dest_parent: '/home/rosita/work',
    })

    // Hooks.
    expect(onBundled).toHaveBeenCalledWith(BUNDLE.manifest_summary)
    expect(onDone).toHaveBeenCalledWith(UNPACK)
    expect(onError).not.toHaveBeenCalled()
    expect(onStage.mock.calls.map((c) => c[0])).toEqual([
      'bundling',
      'connecting',
      'choosing-folder',
      'uploading',
      'unpacking',
      'done',
    ])
  })

  it("uploads into the folder the server says it uses, and into .k2 when an older server says none", () => {
    const info = (k2Home?: unknown, home = '/home/rosita', separator = '/') => ({ home, separator, os: 'linux', k2Home })
    // K5 on a computer that never had K2.
    expect(cloneUploadDir(info('/home/rosita/.k5'))).toBe('/home/rosita/.k5/clone-tmp')
    // K2, or a server that moved from K2.
    expect(cloneUploadDir(info('/home/rosita/.k2'))).toBe('/home/rosita/.k2/clone-tmp')
    // An older server: no such field.
    expect(cloneUploadDir(info())).toBe('/home/rosita/.k2/clone-tmp')
    expect(cloneUploadDir(info('C:\\Users\\r\\.k2', 'C:\\Users\\r\\', '\\'))).toBe('C:\\Users\\r\\.k2\\clone-tmp')
    // Anything that isn't a plain folder inside the home it names.
    for (const bad of ['', '.k5', '/etc', '/home/rosita', '/home/rosita/', '/home/rosita/../other/.k5', '/home/rosita/./.k5', '/home/rosita2/.k5', '/home/rosita/.k5/', '/home/rosita/a\nb', 5, {}]) {
      expect(cloneUploadDir(info(bad)), JSON.stringify(bad)).toBeNull()
    }
    expect(cloneUploadDir(info('rel/.k5', 'rel'))).toBeNull()
  })

  it('sends nothing when the server names a folder outside its home', async () => {
    const get = deps.daemonCliGet
    deps.daemonCliGet = (async (scope: never, route: string) =>
      route === 'fs/info'
        ? { home: '/home/rosita', separator: '/', os: 'linux', k2Home: '/etc' }
        : get(scope, route as never)) as typeof deps.daemonCliGet
    await expect(cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps)).rejects.toThrow('Nothing was sent')
    expect(order).not.toContain('post:fs/upload-binary')
    expect(order).not.toContain('post:clone/unpack')
  })

  it('sizes the bundle while local is active, then reads bytes lazily after the switch', async () => {
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps)
    const bundleIdx = order.indexOf('post:clone/bundle')
    const sizeIdx = order.indexOf('size-probe')
    const switchIdx = order.indexOf('pickHost')
    const readIdx = order.indexOf('read-base64')
    // Bundle is BUILT + sized while local is active (both precede the switch).
    expect(bundleIdx).toBeGreaterThanOrEqual(0)
    expect(sizeIdx).toBeGreaterThan(bundleIdx)
    expect(switchIdx).toBeGreaterThan(sizeIdx)
    // The bytes are read LAZILY, AFTER the switch — read_local_file_* are local
    // Tauri commands (host-independent), so this keeps memory flat (GH #3) and
    // is safe despite the active host now being remote.
    expect(readIdx).toBeGreaterThan(switchIdx)
  })

  it('falls back to dest_parent for the upload dir when fs/info fails', async () => {
    order = []
    ;({ deps, spies } = makeDeps(order, {
      daemonCliGet: (vi.fn(async (route: string) => {
        order.push(`get:${route}`)
        throw new Error('fs/info not supported')
      }) as unknown) as CloneDeps['daemonCliGet'],
    }))
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('fs/upload-binary', {
      dir: '/home/rosita/work',
      filename: 'myworkspace.tar.gz',
      base64: 'BASE64BYTES',
    })
  })
})

describe('cloneWorkspaceTo — carry_secrets toggle', () => {
  it('passes carry_secrets: true to clone/bundle by default (include)', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
  })

  it('passes carry_secrets: true when explicitly opted in', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {}, true)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
  })

  it('passes carry_secrets: false to clone/bundle when the toggle is unchecked', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {}, false)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: false,
      live_only: false,
    })
  })
})

describe('cloneWorkspaceTo — include-all-history toggle (GitHub #21)', () => {
  it('passes live_only: false (carry ALL history) by default', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
  })

  it('passes live_only: false when all-history is explicitly opted in', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {}, true, true)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
  })

  it('passes live_only: true when the all-history toggle is unchecked', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {}, true, false)
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: true,
    })
  })
})

describe('cloneWorkspaceTo — cancellation & errors', () => {
  it('aborts (no upload/unpack) when the folder picker is cancelled', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order, {
      pickRemoteFolder: vi.fn(async () => {
        order.push('pickRemoteFolder')
        return null
      }),
    })
    const onError = vi.fn()
    const onDone = vi.fn()

    await expect(
      cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onError, onDone }),
    ).rejects.toBeInstanceOf(CloneCancelledError)

    expect(spies.daemonCliPost).not.toHaveBeenCalledWith('fs/upload-binary', expect.anything())
    expect(spies.daemonCliPost).not.toHaveBeenCalledWith('clone/unpack', expect.anything())
    expect(onDone).not.toHaveBeenCalled()
    expect(onError).toHaveBeenCalledOnce()
  })

  it('aborts when sign-in is cancelled (waitForHostConnected rejects)', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order, {
      waitForHostConnected: vi.fn(async () => {
        order.push('waitForHostConnected')
        throw new CloneCancelledError('Sign-in cancelled.')
      }),
    })
    const onError = vi.fn()

    await expect(
      cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onError }),
    ).rejects.toBeInstanceOf(CloneCancelledError)

    // Bundle + size-probe happened; byte read / picker / upload / unpack did
    // NOT (the read moved to after the host switch, which we never reached).
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/bundle', expect.anything())
    expect(spies.localFileSize).toHaveBeenCalled()
    expect(spies.readLocalFileBase64).not.toHaveBeenCalled()
    expect(spies.pickRemoteFolder).not.toHaveBeenCalled()
    expect(spies.daemonCliPost).not.toHaveBeenCalledWith('fs/upload-binary', expect.anything())
    expect(spies.daemonCliPost).not.toHaveBeenCalledWith('clone/unpack', expect.anything())
    expect(onError).toHaveBeenCalledOnce()
  })

  it('surfaces + stops on a mid-step error (upload fails → no unpack)', async () => {
    const order: string[] = []
    const failingPost = vi.fn(async (route: string) => {
      order.push(`post:${route}`)
      if (route === 'clone/bundle') return BUNDLE as unknown
      if (route === 'fs/upload-binary') throw new Error('disk full on host')
      if (route === 'clone/unpack') return UNPACK as unknown
      return {} as unknown
    }) as unknown as CloneDeps['daemonCliPost']
    const { deps } = makeDeps(order, { daemonCliPost: failingPost })
    const onError = vi.fn()
    const onDone = vi.fn()
    const onStage = vi.fn()

    await expect(
      cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onError, onDone, onStage }),
    ).rejects.toThrow('disk full on host')

    // unpack never fired.
    expect(order).not.toContain('post:clone/unpack')
    expect(onDone).not.toHaveBeenCalled()
    expect(onError).toHaveBeenCalledWith('disk full on host')
    expect(onStage).toHaveBeenLastCalledWith('error')
  })

  it('surfaces a bundle-step failure before any host switch', async () => {
    const order: string[] = []
    const failingPost = vi.fn(async (route: string) => {
      order.push(`post:${route}`)
      if (route === 'clone/bundle') throw new Error('no such project')
      return {} as unknown
    }) as unknown as CloneDeps['daemonCliPost']
    const { deps, spies } = makeDeps(order, { daemonCliPost: failingPost })
    const onError = vi.fn()

    await expect(
      cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onError }),
    ).rejects.toThrow('no such project')

    expect(spies.pickHost).not.toHaveBeenCalled()
    expect(spies.readLocalFileBase64).not.toHaveBeenCalled()
    expect(onError).toHaveBeenCalledWith('no such project')
  })
})

describe('cloneWorkspaceTo — large bundle (chunked streaming, GH #3)', () => {
  // A size just over the single-shot threshold forces the chunked path, with a
  // final 1-byte chunk so we also cover the partial-tail case.
  const LARGE = CLONE_SINGLE_SHOT_MAX_BYTES + 1
  const expectedChunks = Math.ceil(LARGE / CLONE_UPLOAD_CHUNK_BYTES)

  it('streams via read-range + fs/upload-chunk and never the single-shot path', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order, {
      localFileSize: vi.fn(async () => {
        order.push('size-probe')
        return LARGE
      }),
    })
    const onUploadProgress = vi.fn()

    const result = await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {
      onUploadProgress,
    })
    expect(result).toEqual(UNPACK)

    // The single-shot path was NOT used.
    expect(spies.readLocalFileBase64).not.toHaveBeenCalled()
    expect(spies.daemonCliPost).not.toHaveBeenCalledWith('fs/upload-binary', expect.anything())

    // Chunked path: exactly one read-range + one upload-chunk per chunk.
    expect(spies.readLocalFileRange).toHaveBeenCalledTimes(expectedChunks)
    const chunkCalls = spies.daemonCliPost.mock.calls.filter((c) => c[0] === 'fs/upload-chunk')
    expect(chunkCalls).toHaveLength(expectedChunks)

    const bodies = chunkCalls.map(
      (c) =>
        c[1] as {
          upload_id: string
          dir: string
          filename: string
          offset: number
          is_last: boolean
        },
    )
    // First chunk starts at 0 and is not final; offsets are contiguous.
    expect(bodies[0].offset).toBe(0)
    expect(bodies[0].is_last).toBe(false)
    for (let i = 0; i < bodies.length; i++) {
      expect(bodies[i].offset).toBe(Math.min(i * CLONE_UPLOAD_CHUNK_BYTES, LARGE))
    }
    // All chunks share ONE upload_id (so the daemon appends to one .part).
    const ids = new Set(bodies.map((b) => b.upload_id))
    expect(ids.size).toBe(1)
    expect([...ids][0]).toMatch(/^clone-/)
    // Only the final chunk is flagged is_last; it carries the partial tail.
    const last = bodies[bodies.length - 1]
    expect(last.is_last).toBe(true)
    expect(last.offset).toBe(LARGE - 1)
    expect(bodies.slice(0, -1).every((b) => b.is_last === false)).toBe(true)
    expect(bodies.every((b) => b.dir === '/home/rosita/.k2/clone-tmp')).toBe(true)
    expect(bodies.every((b) => b.filename === 'myworkspace.tar.gz')).toBe(true)

    // The finalized chunk path flows into unpack.
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/unpack', {
      bundle_path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz',
      dest_parent: '/home/rosita/work',
    })

    // Progress was reported and ends at 1.0 (last chunk completes the transfer).
    expect(onUploadProgress).toHaveBeenCalled()
    const lastFraction = onUploadProgress.mock.calls.at(-1)?.[0]
    expect(lastFraction).toBeCloseTo(1, 5)
  })

  it('aborts the chunked upload if a chunk POST fails (no unpack)', async () => {
    const order: string[] = []
    const failingPost = vi.fn(async (route: string, _body?: unknown) => {
      order.push(`post:${route}`)
      if (route === 'clone/bundle') return BUNDLE as unknown
      if (route === 'fs/upload-chunk') throw new Error('relay dropped the chunk')
      if (route === 'clone/unpack') return UNPACK as unknown
      return {} as unknown
    }) as unknown as CloneDeps['daemonCliPost']
    const { deps } = makeDeps(order, {
      daemonCliPost: failingPost,
      localFileSize: vi.fn(async () => LARGE),
    })
    const onError = vi.fn()

    await expect(
      cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onError }),
    ).rejects.toThrow('relay dropped the chunk')
    expect(order).not.toContain('post:clone/unpack')
    expect(onError).toHaveBeenCalledWith('relay dropped the chunk')
  })
})

// ── Vault secrets ride the clone (0.46.0) ────────────────────────────────
//
// The renderer only carries opaque values between the two daemons: it asks
// the DESTINATION for its vault recipient before bundling, hands it (with
// the Secrets block's choices, the clone id and the confirm token) to the
// source's clone/bundle, and passes the sealed carry to clone/unpack.
// Every vault problem is a note — never a failed clone.

describe('cloneWorkspaceTo — vault carry', () => {
  const VAULT_BUNDLE: CloneBundleResult = {
    ...BUNDLE,
    vault_carry_b64: 'SEALED-CARRY',
    vault_carry: { sealed: true, copied: ['STRIPE_KEY'], blank: [], skipped: [] },
  }

  function vaultDeps(
    order: string[],
    opts: { bundle?: CloneBundleResult; unpack?: CloneUnpackResult } & Partial<CloneDeps> = {},
  ) {
    const { bundle = VAULT_BUNDLE, unpack, ...overrides } = opts
    const daemonCliPost = vi.fn(async (route: string, _body?: unknown) => {
      order.push(`post:${route}`)
      if (route === 'clone/bundle') return bundle as unknown
      if (route === 'fs/upload-binary') return { path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz' } as unknown
      if (route === 'clone/unpack') {
        return (unpack ?? { ...UNPACK, vault_imported: ['STRIPE_KEY'], vault_skipped: [] }) as unknown
      }
      return {} as unknown
    }) as CloneDeps['daemonCliPost'] & ReturnType<typeof vi.fn>
    const built = makeDeps(order, { daemonCliPost, ...overrides })
    built.spies.daemonCliPost = daemonCliPost
    return built
  }

  it('asks the destination vault before bundling and carries the sealed secrets to unpack', async () => {
    const order: string[] = []
    const { deps, spies } = vaultDeps(order)
    const onVaultCarry = vi.fn()
    const onDone = vi.fn()

    await cloneWorkspaceTo(
      primaryScope(),
      '/Users/rosita/myworkspace',
      DEST,
      deps,
      { onVaultCarry, onDone },
      true,
      true,
      true, // carryVault
    )

    // The destination is asked FIRST, over its saved login (before the
    // window switches), then the source bundles with the target.
    expect(order[0]).toBe('dest-vault-recipient')
    expect(order[1]).toBe('post:clone/bundle')
    expect(spies.destVaultRecipient).toHaveBeenCalledWith(DEST)
    expect(spies.daemonCliPost).toHaveBeenNthCalledWith(1, 'clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
      vault_target: { recipient: 'age1destrecipient', vault_id: 'vault-dest-1', label: DEST.label },
    })
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/unpack', {
      bundle_path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz',
      dest_parent: '/home/rosita/work',
      vault_carry_b64: 'SEALED-CARRY',
    })
    expect(onVaultCarry).toHaveBeenCalledTimes(1)
    expect(onVaultCarry).toHaveBeenCalledWith({ imported: ['STRIPE_KEY'], skipped: [], blank: [], note: null })
    expect(onDone).toHaveBeenCalledTimes(1)
  })

  it('never asks or sends vault fields when the box is unticked (a clone for someone else)', async () => {
    const order: string[] = []
    const { deps, spies } = vaultDeps(order)
    const onVaultCarry = vi.fn()

    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onVaultCarry }, true, true, false)

    expect(spies.destVaultRecipient).not.toHaveBeenCalled()
    expect(spies.daemonCliPost).toHaveBeenNthCalledWith(1, 'clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
    // Even if a source answered with a carry, nothing rides to unpack.
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/unpack', {
      bundle_path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz',
      dest_parent: '/home/rosita/work',
    })
    expect(onVaultCarry).not.toHaveBeenCalled()
  })

  it('skips the vault with a note when the destination runs an older K2 (recipient 404)', async () => {
    const order: string[] = []
    const { deps, spies } = vaultDeps(order, {
      bundle: BUNDLE,
      destVaultRecipient: vi.fn(async () => {
        order.push('dest-vault-recipient')
        throw new Error('route not found')
      }),
    })
    const onVaultCarry = vi.fn()

    const result = await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onVaultCarry }, true, true, true)

    expect(result.dest_path).toBe(UNPACK.dest_path)
    expect(spies.daemonCliPost).toHaveBeenNthCalledWith(1, 'clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
    })
    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/unpack', {
      bundle_path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz',
      dest_parent: '/home/rosita/work',
    })
    expect(onVaultCarry).toHaveBeenCalledTimes(1)
    const outcome = onVaultCarry.mock.calls[0][0]
    expect(outcome.imported).toEqual([])
    expect(outcome.note).toMatch(/older K2/)
    expect(outcome.note).toContain(DEST.label)
  })

  it('turns a destination vault refusal into a note naming why', async () => {
    const order: string[] = []
    const { deps, spies } = vaultDeps(order, {
      bundle: BUNDLE,
      destVaultRecipient: vi.fn(async () => {
        throw new Error('{"error":{"code":"vault_admin_required","hint":"this needs an Owner or Admin"}}')
      }),
    })
    const onVaultCarry = vi.fn()

    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onVaultCarry }, true, true, true)

    expect(spies.daemonCliPost.mock.calls[0][1]).not.toHaveProperty('vault_target')
    expect(onVaultCarry.mock.calls[0][0].note).toContain('this needs an Owner or Admin')
  })

  it('shows the source note and sends no carry when the source sealed nothing', async () => {
    const order: string[] = []
    const { deps, spies } = vaultDeps(order, {
      bundle: {
        ...BUNDLE,
        vault_carry: { sealed: false, copied: [], blank: [], skipped: [], reason: 'no_secrets' },
      },
    })
    const onVaultCarry = vi.fn()

    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onVaultCarry }, true, true, true)

    expect(spies.daemonCliPost).toHaveBeenCalledWith('clone/unpack', {
      bundle_path: '/home/rosita/.k2/clone-tmp/myworkspace.tar.gz',
      dest_parent: '/home/rosita/work',
    })
    expect(onVaultCarry).toHaveBeenCalledWith({
      imported: [],
      skipped: [],
      blank: [],
      note: 'This workspace has no vault secrets to copy.',
    })
  })

  it('reports a destination import failure without failing the clone', async () => {
    const order: string[] = []
    const { deps } = vaultDeps(order, {
      unpack: {
        ...UNPACK,
        vault_imported: [],
        vault_skipped: [],
        vault_error: { code: 'vault_not_open', hint: 'The vault on this server isn’t open.' },
      },
    })
    const onVaultCarry = vi.fn()
    const onDone = vi.fn()
    const onError = vi.fn()

    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onVaultCarry, onDone, onError }, true, true, true)

    expect(onError).not.toHaveBeenCalled()
    expect(onDone).toHaveBeenCalledTimes(1)
    expect(onVaultCarry.mock.calls[0][0].imported).toEqual([])
    expect(onVaultCarry.mock.calls[0][0].note).toContain('isn’t open')
  })

  it('lists skipped names from the destination (kept its own copy)', async () => {
    const order: string[] = []
    const { deps } = vaultDeps(order, {
      unpack: {
        ...UNPACK,
        vault_imported: ['STRIPE_KEY'],
        vault_skipped: ['OPENAI_KEY: already here (kept this box\'s)'],
      },
    })
    const onVaultCarry = vi.fn()

    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, { onVaultCarry }, true, true, true)

    expect(onVaultCarry).toHaveBeenCalledWith({
      imported: ['STRIPE_KEY'],
      skipped: ['OPENAI_KEY: already here (kept this box\'s)'],
      blank: [],
      note: null,
    })
  })

  it('sends the Secrets block (choices, clone id, confirm token) with the target', async () => {
    const order: string[] = []
    const { deps, spies } = vaultDeps(order)

    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/myworkspace', DEST, deps, {}, true, true, true, {
      cloneId: 'clone-7',
      secrets: { GMAIL_TOKEN: 'skip', OPENAI_KEY: 'copy' },
      confirmToken: 'k2vc_x',
    })

    expect(spies.daemonCliPost).toHaveBeenNthCalledWith(1, 'clone/bundle', {
      project_path: '/Users/rosita/myworkspace',
      carry_secrets: true,
      live_only: false,
      vault_target: { recipient: 'age1destrecipient', vault_id: 'vault-dest-1', label: DEST.label },
      clone_id: 'clone-7',
      secrets: { GMAIL_TOKEN: 'skip', OPENAI_KEY: 'copy' },
      confirm_token: 'k2vc_x',
    })
  })
})

describe('cloneWorkspaceTo — 0.46.0 Thread extras and the dialog-made vault target', () => {
  it('passes threads, clone_id and proposal_id through to clone/bundle (no secrets or tokens in extras)', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/ws', DEST, deps, {}, false, true, false, {}, {
      threads: { sinceDays: 30 },
      clone_id: 'clone-1',
      proposal_id: 'cp_1',
    })
    const bundleCall = spies.daemonCliPost.mock.calls.find((c) => c[0] === 'clone/bundle')
    expect(bundleCall?.[1]).toEqual({
      project_path: '/Users/rosita/ws',
      carry_secrets: false,
      live_only: false,
      threads: { sinceDays: 30 },
      clone_id: 'clone-1',
      proposal_id: 'cp_1',
    })
  })

  it('uses the target the dialog confirmed for (no second recipient lookup) and the vault fields win', async () => {
    const order: string[] = []
    const { deps, spies } = makeDeps(order)
    const target = { recipient: 'age1dialog', vault_id: 'vault-d', label: DEST.label }
    await cloneWorkspaceTo(primaryScope(), '/Users/rosita/ws', DEST, deps, {}, true, true, true, {
      target,
      cloneId: 'clone-2',
      secrets: { STRIPE_KEY: 'copy' },
      confirmToken: 'k2vc_final',
    }, { threads: 'all', clone_id: 'clone-2' })
    expect(spies.destVaultRecipient).not.toHaveBeenCalled()
    const bundleCall = spies.daemonCliPost.mock.calls.find((c) => c[0] === 'clone/bundle')
    expect(bundleCall?.[1]).toEqual({
      project_path: '/Users/rosita/ws',
      carry_secrets: true,
      live_only: false,
      threads: 'all',
      vault_target: target,
      clone_id: 'clone-2',
      secrets: { STRIPE_KEY: 'copy' },
      confirm_token: 'k2vc_final',
    })
  })

  it('surfaces a clone-gate refusal verbatim and stops before the host switch', async () => {
    const order: string[] = []
    const hint = 'cloning is not allowed for al on this server: the owner turns on "Can clone" for you'
    const failing = vi.fn(async (route: string) => {
      if (route === 'clone/bundle') throw new Error(hint)
      return {}
    })
    const { deps, spies } = makeDeps(order, {
      daemonCliPost: failing as unknown as CloneDeps['daemonCliPost'],
    })
    const onError = vi.fn()
    await expect(
      cloneWorkspaceTo(primaryScope(), '/Users/rosita/ws', DEST, deps, { onError }, false, true, false, {}, { threads: 'none' }),
    ).rejects.toThrow(hint)
    expect(onError).toHaveBeenCalledWith(hint)
    expect(spies.pickHost).not.toHaveBeenCalled()
  })
})
