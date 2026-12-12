// K2 Connect — "Clone to" orchestration (renderer half).
//
// PRD: .k2/prds/k2-connect-clone-to.md (P2 — Clone to / high bar).
//
// The backend is DONE on main:
//   - daemon `POST /cli/clone/bundle  { project_path } -> { bundle_path, manifest_summary }`
//   - daemon `POST /cli/clone/unpack  { bundle_path, dest_parent } -> { project, dest_path }`
//   - daemon `POST /cli/fs/upload-binary { dir, filename, base64 } -> { path }`  (small bundles)
//   - daemon `POST /cli/fs/upload-chunk  { upload_id, dir, filename, offset, base64, is_last }`
//       -> { path, done } | { received, done } — streaming upload for LARGE bundles (GH #3)
//   - Tauri  `read_local_file_base64(path) -> base64`        (whole file, ≤ single-shot cap)
//   - Tauri  `local_file_size(path) -> u64` + `read_local_file_range(path, offset, len) -> base64`
//   - daemon `GET  /cli/fs/info -> { home, separator, os }`  (host fs probe)
//
// This module sequences those calls so the user can clone a LOCAL workspace
// onto a connected K2 Connect host. The ORDER is load-bearing: each daemon
// call targets the THEN-ACTIVE host (daemonCliPost reads `activeHost` at
// call time), so we build + read the bundle while LOCAL is active, THEN
// switch hosts, THEN browse + upload + unpack against the destination. No
// host-targeting plumbing is needed — only correct sequencing.
//
// `cloneWorkspaceTo` takes all of its side-effecting collaborators as
// injected deps (a `CloneDeps` bag) so the sequencing is unit-testable with
// mocks. The default wiring (`defaultCloneDeps`) binds the real stores /
// daemon-cli / invoke. The progress modal owns the `hooks` (stage updates +
// summary surfacing); the orchestration is otherwise UI-free.

import type { ConnectHost } from '@/stores/connect-host'
import type { ServerScope } from '@/kessel/server-scope'
import {
  askVaultRecipient,
  vaultBundleFields,
  vaultOutcome,
  vaultUnpackFields,
  type CloneVaultCarryReport,
  type CloneVaultOptions,
  type CloneVaultOutcome,
  type CloneVaultUnpackFields,
  type VaultRecipientLookup,
  type VaultRecipientResponse,
} from './clone-vault'
import type { CloneExtras } from './clone-options'

/** Manifest summary the daemon returns from `clone/bundle`. */
export interface CloneManifestSummary {
  entry_count: number
  scrubbed_secret_count: number
  size_bytes: number
  /** Optional: scrubbed secrets by relative path, if the backend surfaces
   *  them. Absent today (the summary only carries the COUNT) — see the
   *  re-supply note in the done screen. Kept optional so we light it up
   *  for free when the backend starts returning it. */
  scrubbed_secrets?: string[]
}

/** `clone/bundle` response. */
export interface CloneBundleResult {
  bundle_path: string
  manifest_summary: CloneManifestSummary
  /** Opaque sealed vault carry for the destination (0.46.0), when the
   *  vault checkbox was ticked and the source had secrets to move. */
  vault_carry_b64?: string
  /** Names-only report of that carry (or why there is none). */
  vault_carry?: CloneVaultCarryReport
}

/** Minimal project shape the unpack route returns (the freshly-registered
 *  remote project). We don't model the whole row — the done screen only
 *  needs the path. */
export interface ClonedProject {
  id?: string
  name?: string
  path?: string
  [k: string]: unknown
}

/** `clone/unpack` response (plus the vault fields when a carry rode it). */
export interface CloneUnpackResult extends CloneVaultUnpackFields {
  project: ClonedProject
  dest_path: string
  /** Clone carries its Threads (0.46.0, slice B): counts and the import
   *  report the destination answers; older daemons omit them. */
  threads_imported?: number
  threads_skipped?: number
  threads?: CloneThreadsReport | null
  threads_error?: string | null
}

/** Slice B's `ImportReport` on `clone/unpack` (names and counts only). */
export interface CloneThreadsReport {
  conversations?: { localConversationId: string; role: string; name?: string; imported: number; skipped: number }[]
  docsImported?: number
  docsSkipped?: number
  pending?: boolean
  detached?: number
}

/** Host filesystem info (`fs/info`). */
export interface CloneFsInfo {
  home: string
  separator: string
  os: string
  /** The folder under `home` the server keeps its own files in (0.47.5 on;
   *  an older server sends none and uses `.k2`). */
  k2Home?: unknown
}

/**
 * Where a clone's bundle goes on the server: `clone-tmp` in the folder the
 * server names (`k2Home`), taken only as a plain absolute path inside the
 * home it names. An older server names none: `.k2`. Null when it named one
 * that isn't: nothing may be sent then.
 */
export function cloneUploadDir(info: CloneFsInfo): string | null {
  const sep = info.separator || '/'
  const home = info.home.endsWith(sep) ? info.home.slice(0, -sep.length) : info.home
  const root = `${home}${sep}`
  const named = info.k2Home
  if (named === undefined || named === null) return `${root}.k2${sep}clone-tmp`
  const absolute = sep === '/' ? root.startsWith('/') : sep === '\\' && /^[A-Za-z]:\\/.test(root)
  if (typeof named !== 'string' || !absolute || !named.startsWith(root)) return null
  const parts = named.slice(root.length).split(sep === '/' ? '/' : /[\\/]/)
  // eslint-disable-next-line no-control-regex
  if (parts.some((p) => p === '' || p === '.' || p === '..' || /[\u0000-\u001f\u007f]/.test(p))) return null
  return `${named}${sep}clone-tmp`
}

/** The stages the progress UI moves through. Kept in this module so the
 *  modal + orchestration share one vocabulary. `packing`/`downloading`
 *  are PULL-only ("Clone to this computer" — see clone-pull.ts); the
 *  push flow never emits them. */
export type CloneStage =
  | 'bundling'
  | 'connecting'
  | 'choosing-folder'
  | 'uploading'
  | 'unpacking'
  | 'packing'
  | 'downloading'
  | 'done'
  | 'error'

/** UI callbacks. All optional so a headless caller (tests) can omit them. */
export interface CloneHooks {
  /** Called as the flow advances. */
  onStage?: (stage: CloneStage) => void
  /** Called once the bundle is built, with its manifest summary. */
  onBundled?: (summary: CloneManifestSummary) => void
  /** Called on success with the unpack result. */
  onDone?: (result: CloneUnpackResult) => void
  /** Called on any failure with a human-readable message. */
  onError?: (message: string) => void
  /** Called during a chunked (large-bundle) upload with a 0..1 fraction of
   *  bytes sent. Never called for the single-shot path. Optional — the
   *  progress modal can light up a byte-level bar later for free. */
  onUploadProgress?: (fraction: number) => void
  /** Called before `onDone` when the vault checkbox was ticked, with what
   *  moved (names only) or why nothing did. */
  onVaultCarry?: (outcome: CloneVaultOutcome) => void
}

/**
 * Side-effecting collaborators, injected so the sequencing is testable.
 * The defaults (`defaultCloneDeps`) bind the real implementations.
 */
export interface CloneDeps {
  /** POST a `/cli/*` route on `scope`'s server (same shape as
   *  `daemonCliPost`). */
  daemonCliPost: <T = unknown>(scope: ServerScope, route: string, body?: unknown) => Promise<T>
  /** GET a `/cli/*` route on `scope`'s server. */
  daemonCliGet: <T = unknown>(
    scope: ServerScope,
    route: string,
    params?: Record<string, string | number | boolean | undefined | null>,
  ) => Promise<T>
  /** Read a LOCAL file's bytes as base64 (Tauri command). */
  readLocalFileBase64: (path: string) => Promise<string>
  /** Size of a LOCAL file in bytes (Tauri command) — used to choose between
   *  the single-shot and chunked upload paths without reading the file. */
  localFileSize: (path: string) => Promise<number>
  /** Read up to `len` bytes of a LOCAL file from `offset`, as base64 (Tauri
   *  command). The chunked-upload primitive for large bundles (GH #3). */
  readLocalFileRange: (path: string, offset: number, len: number) => Promise<string>
  /** Switch + authenticate to a host (connect-host store `pickHost`). */
  pickHost: (host: ConnectHost) => void
  /**
   * Wait until `host` is the active, connected host. Resolves when the
   * switch+auth completes; rejects if the user cancels sign-in or it times
   * out. Implemented over the connect-host store subscription.
   */
  waitForHostConnected: (host: ConnectHost, timeoutMs?: number) => Promise<void>
  /** Open the remote folder picker; resolves with the chosen REMOTE parent
   *  dir, or null on cancel. */
  pickRemoteFolder: () => Promise<string | null>
  /** Ask the DESTINATION daemon for its vault recipient
   *  (`GET vault/recipient`) before bundling — over its saved login, since
   *  the window is still on the source at that point. */
  destVaultRecipient: (host: ConnectHost) => Promise<VaultRecipientResponse>
}

/** Last path segment of a path, tolerating BOTH `/` and `\` separators. */
export function basename(p: string): string {
  const seg = p.split(/[/\\]/).pop()
  return seg && seg.length > 0 ? seg : p
}

/**
 * Bundles at or under this size take the original single-shot
 * `fs/upload-binary` path — one base64 JSON POST. It's universally supported
 * (works against hosts older than 0.40.6 that lack the chunk route) and well
 * under the daemon's 100 MB decoded cap. Larger bundles stream via
 * `fs/upload-chunk` (GH #3). 64 MB leaves headroom under the cap.
 */
export const CLONE_SINGLE_SHOT_MAX_BYTES = 64 * 1024 * 1024
/**
 * Per-chunk decoded size for the streaming path. Kept small so each request
 * body stays tiny (the daemon buffers each one whole, and it sails through the
 * K2 Connect relay) — memory stays flat regardless of total bundle size. Well
 * under the daemon's `MAX_UPLOAD_CHUNK_SIZE` (16 MB) guard.
 */
export const CLONE_UPLOAD_CHUNK_BYTES = 8 * 1024 * 1024

/** Raised when the user cancels a step (sign-in or folder pick). Carries a
 *  flag so callers can treat cancellation as a non-error abort if desired;
 *  the orchestration surfaces it through `onError` like any other failure
 *  message, but never proceeds to upload/unpack. */
export class CloneCancelledError extends Error {
  readonly cancelled = true
  constructor(message = 'Clone cancelled.') {
    super(message)
    this.name = 'CloneCancelledError'
  }
}

/**
 * Orchestrate "Clone to": build a scrubbed bundle of the LOCAL workspace at
 * `projectPath`, switch+auth to `destinationHost`, pick a parent folder
 * there, upload the bundle, and unpack it remotely.
 *
 * PRECONDITION (enforced by the caller, not here): only invoked when the
 * active host is 'local' — the bundle/read steps assume local is active.
 *
 * Step order (each targets the THEN-active host):
 *   0. [dest]    vault/recipient over the destination's saved login — only
 *                when `carryVault` (0.46.0)
 *   1. [local]   clone/bundle  → { bundle_path, manifest_summary[, vault_carry_b64] }
 *   1b.[local]   read_local_file_base64(bundle_path) → base64
 *   2. [switch]  pickHost(dest) + waitForHostConnected(dest)
 *   3. [dest]    pickRemoteFolder() → dest_parent  (cancel → abort)
 *   3b.[dest]    fs/info → host home, to derive a temp upload dir
 *   4. [dest]    fs/upload-binary { dir, filename, base64 } → remoteBundlePath
 *   5. [dest]    clone/unpack { bundle_path: remoteBundlePath, dest_parent[, vault_carry_b64] }
 *                  → { project, dest_path[, vault_imported, vault_skipped] }
 *
 * Returns the unpack result on success. Throws on any failure (including
 * cancellation, as a {@link CloneCancelledError}); the error is also
 * surfaced through `hooks.onError`.
 */
export async function cloneWorkspaceTo(
  scope: ServerScope,
  projectPath: string,
  destinationHost: ConnectHost,
  deps: CloneDeps,
  hooks: CloneHooks = {},
  /**
   * Whether to carry secrets (.env, .auth/, in-workspace tokens) into the
   * bundle. Default `true` (include): the bundle travels over the encrypted
   * K2 Connect link between the user's own machines. When `false`, the
   * daemon scrubs secrets and the user re-supplies them on the host (the
   * done screen's re-supply checklist). Threaded into the `clone/bundle`
   * call as `carry_secrets`.
   */
  carrySecrets = true,
  /**
   * Whether to carry ALL Claude Code chat history (every session `.jsonl`),
   * not just the newest-mtime live one. Default `true` (include): Clone-to
   * is a true workspace-migration tool, so the full transcript history
   * travels by default (GitHub #21). When `false`, the daemon slims the
   * bundle down to just the live session. Threaded into the `clone/bundle`
   * call as `live_only` (the daemon's inverse-of-this flag).
   */
  includeAllHistory = true,
  /**
   * Bring vault secrets (0.46.0, per-secret choices). Default `false`. When
   * set, the destination is asked for its vault recipient before bundling,
   * the source seals the chosen secrets into the bundle response, and the
   * opaque carry rides to `clone/unpack`. Any problem is a note, never a
   * failed clone.
   */
  carryVault = false,
  /** The Secrets block's choices, clone id and `clone-carry` confirm
   *  token (any copy needs one; see `clone/vault/plan`). */
  vaultOptions: CloneVaultOptions = {},
  /** Thread / per-secret choices + person-confirm tokens (0.46.0,
   *  clone-options.ts). Spread into the `clone/bundle` body. */
  extras?: CloneExtras,
): Promise<CloneUnpackResult> {
  // This flow SWITCHES THE WINDOW to the destination (step 2) and keeps
  // talking to "the window's server" across that switch: bundle on the
  // source, then upload + unpack on the destination. Only the primary scope
  // follows a switch, so a pinned scope here would be a wrong-server bug.
  if (!scope.isPrimary) {
    throw new Error('cloneWorkspaceTo switches the window, so it runs on the primary scope only')
  }
  const { onStage, onBundled, onDone, onError, onVaultCarry } = hooks
  try {
    // ── 1. Build the bundle on the SOURCE (local is active) ──────────────
    onStage?.('bundling')
    // 0a. Vault checkbox: ask the destination for its vault first, so the
    //     source can seal this workspace's secrets to it while bundling.
    const vaultLookup: VaultRecipientLookup | null = carryVault
      ? vaultOptions.target
        ? { target: vaultOptions.target }
        : await askVaultRecipient(() => deps.destVaultRecipient(destinationHost), destinationHost.label)
      : null
    const bundle = await deps.daemonCliPost<CloneBundleResult>(scope, 'clone/bundle', {
      project_path: projectPath,
      carry_secrets: carrySecrets,
      live_only: !includeAllHistory,
      ...(extras ?? {}),
      ...vaultBundleFields(vaultLookup, vaultOptions),
    })
    if (!bundle?.bundle_path) {
      throw new Error('Bundle step returned no bundle_path.')
    }
    onBundled?.(bundle.manifest_summary)

    // 1b. Probe the bundle's size to choose the upload strategy below. The
    //     BYTES are read lazily during upload (step 4) — both reads are local
    //     Tauri commands (host-independent), so they work after the host
    //     switch and never hold the whole multi-GB bundle in memory (GH #3).
    const bundleSize = await deps.localFileSize(bundle.bundle_path)

    // ── 2. Switch + authenticate to the destination ─────────────────────
    onStage?.('connecting')
    deps.pickHost(destinationHost)
    await deps.waitForHostConnected(destinationHost)

    // ── 3. Pick the parent folder on the destination ────────────────────
    onStage?.('choosing-folder')
    const destParent = await deps.pickRemoteFolder()
    if (destParent === null) {
      throw new CloneCancelledError('Clone cancelled — no destination folder chosen.')
    }

    // 3b. Pick a temp dir on the host for the bundle upload. Prefer
    //     `clone-tmp` in the folder the server says it uses (fs/info); fall
    //     back to dest_parent if fs/info isn't available, so the upload still
    //     lands somewhere writable on the host. The daemon create_dir_all's it on first write.
    let uploadDir: string | null = destParent
    try {
      const info = await deps.daemonCliGet<CloneFsInfo>(scope, 'fs/info')
      if (info?.home) uploadDir = cloneUploadDir(info)
    } catch {
      // fs/info unavailable (old host) — upload alongside the dest parent.
    }
    if (uploadDir === null) {
      throw new Error("The other server named a folder for its files that isn't inside its home folder. Nothing was sent.")
    }

    // ── 4. Upload the bundle to the destination ─────────────────────────
    //     Small bundles take the single-shot base64 POST (works against any
    //     host, incl. pre-0.40.6). Large bundles stream in chunks so neither
    //     side buffers the whole file and the 100 MB single-shot cap is moot
    //     (GH #3). The bundle bytes are read here, lazily, via local Tauri
    //     commands — host-independent, so reading after the switch is fine.
    onStage?.('uploading')
    const filename = basename(bundle.bundle_path)
    let remoteBundlePath: string
    if (bundleSize <= CLONE_SINGLE_SHOT_MAX_BYTES) {
      const base64 = await deps.readLocalFileBase64(bundle.bundle_path)
      const uploaded = await deps.daemonCliPost<{ path: string }>(scope, 'fs/upload-binary', {
        dir: uploadDir,
        filename,
        base64,
      })
      if (!uploaded?.path) {
        throw new Error('Upload step returned no remote path.')
      }
      remoteBundlePath = uploaded.path
    } else {
      remoteBundlePath = await uploadBundleChunked(scope, deps, bundle.bundle_path, bundleSize, {
        dir: uploadDir,
        filename,
        onProgress: hooks.onUploadProgress,
      })
    }

    // ── 5. Unpack on the destination ────────────────────────────────────
    onStage?.('unpacking')
    const result = await deps.daemonCliPost<CloneUnpackResult>(scope, 'clone/unpack', {
      bundle_path: remoteBundlePath,
      dest_parent: destParent,
      ...vaultUnpackFields(vaultLookup, bundle.vault_carry_b64),
    })
    if (!result?.dest_path) {
      throw new Error('Unpack step returned no dest_path.')
    }
    const vault = vaultOutcome(vaultLookup, bundle.vault_carry, bundle.vault_carry_b64, result)
    if (vault) onVaultCarry?.(vault)

    onStage?.('done')
    onDone?.(result)
    return result
  } catch (err: unknown) {
    const message = err instanceof Error ? err.message : String(err)
    onStage?.('error')
    onError?.(message)
    throw err
  }
}

/**
 * Stream a large local bundle to the destination host in ordered chunks via
 * `fs/upload-chunk`, returning the finalized remote bundle path — the fix
 * for GH #3. The loop itself is the SHARED `uploadFileChunked` (0.40.22:
 * drag-drop uploads stream through the same seam), fed clone-to's injected
 * deps so the mock-based sequencing tests keep driving the real loop.
 */
async function uploadBundleChunked(
  scope: ServerScope,
  deps: CloneDeps,
  localPath: string,
  size: number,
  opts: { dir: string; filename: string; onProgress?: (fraction: number) => void },
): Promise<string> {
  const { uploadFileChunked } = await import('./upload-to-remote')
  return uploadFileChunked(
    scope,
    { daemonCliPost: deps.daemonCliPost, readLocalFileRange: deps.readLocalFileRange },
    localPath,
    size,
    {
      dir: opts.dir,
      filename: opts.filename,
      idPrefix: 'clone',
      chunkBytes: CLONE_UPLOAD_CHUNK_BYTES,
      onProgress: (sent, total) => opts.onProgress?.(sent / total),
    },
  )
}

/**
 * Build the default (real) dep bag for {@link cloneWorkspaceTo}. Bound
 * lazily inside the function bodies so importing this module in a headless
 * test env (vitest) never pulls Tauri/store side effects until called.
 *
 * `waitForHostConnected` resolves when the connect-host store reports the
 * destination host active AND connected, and rejects if the user cancels
 * sign-in (pendingSignIn cleared back to null without a connect) or a
 * timeout elapses.
 */
export function defaultCloneDeps(): CloneDeps {
  return {
    daemonCliPost: async (scope, route, body) => {
      const { daemonCliPost } = await import('./daemon-cli')
      return daemonCliPost(scope, route, body)
    },
    daemonCliGet: async (scope, route, params) => {
      const { daemonCliGet } = await import('./daemon-cli')
      return daemonCliGet(scope, route, params)
    },
    readLocalFileBase64: async (path) => {
      const { invoke } = await import('@tauri-apps/api/core')
      return invoke<string>('read_local_file_base64', { path })
    },
    localFileSize: async (path) => {
      const { invoke } = await import('@tauri-apps/api/core')
      return invoke<number>('local_file_size', { path })
    },
    readLocalFileRange: async (path, offset, len) => {
      const { invoke } = await import('@tauri-apps/api/core')
      return invoke<string>('read_local_file_range', { path, offset, len })
    },
    pickHost: (host) => {
      void import('@/stores/connect-host').then(({ useConnectHostStore }) => {
        useConnectHostStore.getState().pickHost(host)
      })
    },
    waitForHostConnected: async (host, timeoutMs = 60000) => {
      const { useConnectHostStore, activeHostKey } = await import('@/stores/connect-host')
      const targetKey = activeHostKey(host)
      const store = useConnectHostStore
      // Already active + connected? Resolve immediately.
      const now = store.getState()
      if (
        activeHostKey(now.activeHost) === targetKey &&
        now.connectionStatus === 'connected'
      ) {
        return
      }
      await new Promise<void>((resolve, reject) => {
        let settled = false
        const finish = (fn: () => void): void => {
          if (settled) return
          settled = true
          clearTimeout(timer)
          unsub()
          fn()
        }
        const timer = setTimeout(() => {
          finish(() => reject(new CloneCancelledError(
            `Timed out connecting to ${host.label}.`,
          )))
        }, timeoutMs)
        const unsub = store.subscribe((state) => {
          const onTarget = activeHostKey(state.activeHost) === targetKey
          if (onTarget && state.connectionStatus === 'connected') {
            finish(resolve)
            return
          }
          // User cancelled the sign-in overlay: pendingSignIn was raised for
          // our host and then cleared back to null WITHOUT the host becoming
          // active. Treat as a cancel so we don't hang for the full timeout.
          if (
            !onTarget &&
            state.pendingSignIn === null &&
            activeHostKey(state.activeHost) === 'local'
          ) {
            finish(() => reject(new CloneCancelledError(
              `Sign-in to ${host.label} was cancelled.`,
            )))
          }
        })
      })
    },
    pickRemoteFolder: async () => {
      const { useRemoteFolderPickerStore } = await import('@/stores/remote-folder-picker')
      return useRemoteFolderPickerStore.getState().open()
    },
    destVaultRecipient: async (host) => {
      const [{ daemonCliGet }, { scopeForHost }] = await Promise.all([
        import('./daemon-cli'),
        import('@/kessel/server-scope'),
      ])
      return daemonCliGet<VaultRecipientResponse>(scopeForHost(host), 'vault/recipient')
    },
  }
}
