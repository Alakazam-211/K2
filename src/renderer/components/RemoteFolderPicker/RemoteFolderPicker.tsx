import React, { useEffect, useState, useCallback } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { DialogCloseButton, useDialogCancel } from '@/components/ui'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { normalizeFsReadDir } from '@/lib/fs-read-dir'
import { useRemoteFolderPickerStore } from '@/stores/remote-folder-picker'
import { useConnectHostStore } from '@/stores/connect-host'
import { useServerSupports, featureMinVersion } from '@/lib/server-capabilities'
import { primaryScope } from '@/kessel/server-scope'
import { HOST_PICKER_Z } from '@/lib/overlay-layers'
import { BrowserOverlayClaim } from '@/lib/browser-overlay'
import { useTip } from '@/lib/tip'

// A lightweight, self-contained directory browser over the REMOTE daemon's
// filesystem. Deliberately does NOT reuse the full FileTree component (too
// coupled to its store / local-fs assumptions) — this is a purpose-built
// folder picker that only needs: list dirs, enter a dir, go up, and confirm
// the current directory.
//
// All fs reads go through the host-aware `daemonCliGet`, so the browser
// automatically targets whichever remote is active (connect-host store).
//
// Opened via the promise-based `useRemoteFolderPickerStore.open()` —
// resolves with the chosen path, or null on cancel. `open({ mode: 'file' })`
// switches to FILE selection: files (optionally filtered via `accept`)
// are listed alongside folders, and clicking a file resolves with the
// file's remote path; folders remain navigable for traversal.

interface DirEntry {
  name: string
  path: string
  isDirectory: boolean
}

interface FsInfo {
  home: string
  separator: string
  os: string
}

/** Compute the parent directory of `path` using the host separator.
 *  Returns null at the filesystem root (no further "up"). */
function parentDir(path: string, sep: string): string | null {
  if (!path || path === sep) return null
  // Strip a single trailing separator (but never reduce the root away).
  let p = path
  if (p.length > sep.length && p.endsWith(sep)) p = p.slice(0, -sep.length)
  const idx = p.lastIndexOf(sep)
  if (idx < 0) return null
  if (idx === 0) return sep // parent is the root ("/")
  return p.slice(0, idx)
}

export default function RemoteFolderPicker(): React.JSX.Element | null {
  const tip = useTip()
  const isOpen = useRemoteFolderPickerStore((s) => s.isOpen)
  const select = useRemoteFolderPickerStore((s) => s.select)
  const cancel = useRemoteFolderPickerStore((s) => s.cancel)
  // File-selection mode (opt-in via open({ mode: 'file', … })): files are
  // listed too (through `accept`) and clicking one resolves the promise
  // with the FILE's remote path. Folder mode is byte-for-byte the
  // historical behavior.
  const mode = useRemoteFolderPickerStore((s) => s.mode)
  const accept = useRemoteFolderPickerStore((s) => s.accept)
  const titleOverride = useRemoteFolderPickerStore((s) => s.title)

  // #638: when the active host is too OLD to serve GET /cli/fs/info, the
  // fetch below 404s and we fall back to browsing from '/'. That still
  // works — but we show the user a muted note explaining why we didn't
  // start at their home folder, and which host version unlocks it.
  // `serverVersion` is the active host's cached marketing version (null for
  // local / not-yet-known).
  const supportsFsInfo = useServerSupports('fs-info')
  const serverVersion = useConnectHostStore((s) => s.serverVersion)
  const showOldHostNote = serverVersion !== null && !supportsFsInfo

  const [sep, setSep] = useState('/')
  const [cwd, setCwd] = useState<string | null>(null)
  const [entries, setEntries] = useState<DirEntry[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // 0.39.45 (GH #26): inline "new folder" affordance. The native macOS
  // picker has a New Folder button; the remote picker had none, so a
  // K2 Connect user could only ADOPT an existing folder — there was no
  // way to create a fresh workspace folder on the host at all.
  const [newFolderName, setNewFolderName] = useState<string | null>(null)
  const [creating, setCreating] = useState(false)

  // Load the directory listing for `dir`. Folder mode: directories only
  // (historical behavior). File mode: directories (for traversal) followed
  // by the files that pass `accept`.
  const browse = useCallback(
    async (dir: string): Promise<void> => {
      setLoading(true)
      setError(null)
      try {
        const all = normalizeFsReadDir(
          await daemonCliGet(primaryScope(), 'fs/read-dir', { path: dir }),
        ) as DirEntry[]
        const byName = (a: DirEntry, b: DirEntry): number => a.name.localeCompare(b.name)
        const dirs = all.filter((e) => e.isDirectory).sort(byName)
        const files =
          mode === 'file'
            ? all.filter((e) => !e.isDirectory && (accept ? accept(e.name) : true)).sort(byName)
            : []
        setEntries(dirs.concat(files))
        setCwd(dir)
      } catch (err: unknown) {
        setError(err instanceof Error ? err.message : String(err))
        // Keep cwd unchanged so the user can retry / go elsewhere.
      } finally {
        setLoading(false)
      }
    },
    [mode, accept],
  )

  // On open: fetch host fs/info, seed at home (fallback '/').
  useEffect(() => {
    if (!isOpen) return
    let cancelled = false
    setEntries([])
    setCwd(null)
    setError(null)
    setLoading(true)
    ;(async () => {
      let start = '/'
      let separator = '/'
      try {
        const info = await daemonCliGet<FsInfo>(primaryScope(), 'fs/info')
        if (info.separator) separator = info.separator
        if (info.home) start = info.home
      } catch {
        // fall back to root with '/' separator
      }
      if (cancelled) return
      setSep(separator)
      await browse(start)
    })()
    return () => {
      cancelled = true
    }
  }, [isOpen, browse])

  // Esc dismisses the new-folder input first, then cancels (nothing is
  // picked); the × and a press outside cancel.
  const dialogCancel = useDialogCancel(isOpen ? cancel : undefined, false, {
    asked: true,
    escape: () => {
      if (newFolderName === null) return false
      setNewFolderName(null)
      return true
    },
  })

  // Create `<cwd>/<name>` on the HOST via the daemon's fs/create route,
  // then navigate into it so "Select this folder" picks it directly.
  const createFolder = async (): Promise<void> => {
    if (!cwd || creating) return
    const name = (newFolderName ?? '').trim()
    if (!name) return
    if (name.includes(sep) || name === '.' || name === '..') {
      setError(`Folder name can't contain '${sep}' or be '.'/'..'`)
      return
    }
    setCreating(true)
    setError(null)
    try {
      const base = cwd.endsWith(sep) ? cwd : `${cwd}${sep}`
      const fullPath = `${base}${name}`
      await daemonCliPost(primaryScope(), 'fs/create', { path: fullPath, is_directory: true })
      setNewFolderName(null)
      await browse(fullPath)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setCreating(false)
    }
  }

  if (!isOpen) return null

  const parent = cwd ? parentDir(cwd, sep) : null

  return (
    <div
      data-testid="remote-folder-picker"
      className="fixed inset-0 flex items-center justify-center no-drag"
      // Above the Settings overlay: this picker is opened from Settings
      // (agent image Upload, New Workspace on a remote server). At z-60 it
      // opened hidden behind Settings (z-200).
      data-scrim=""
      style={{ zIndex: HOST_PICKER_Z, backgroundColor: 'rgba(0, 0, 0, 0.6)' }}
    >
      <BrowserOverlayClaim />
      <div
        {...floatMaterial('dialog')} className="w-[560px] max-h-[calc(var(--k2-vh)*0.8)] flex flex-col border border-[var(--color-border)] bg-[var(--color-bg-surface)] shadow-2xl"
        {...dialogCancel}
      >
        {/* Header */}
        <div className="px-5 pt-5 pb-3 border-b border-[var(--color-border)]">
          <div className="flex items-start justify-between gap-2">
            <h2 className="text-sm font-medium text-[var(--color-text-primary)]">
              {titleOverride ?? (mode === 'file' ? 'Choose File on Host' : 'Open Folder on Host')}
            </h2>
            <DialogCloseButton className="-mt-3 -mr-3" onClick={cancel} />
          </div>
          <div className="flex items-center gap-2 mt-2">
            <button
              className="px-2 py-1 text-[11px] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] border border-[var(--color-border)] disabled:opacity-30 disabled:cursor-default"
              onClick={() => parent && browse(parent)}
              disabled={!parent || loading}
              title={tip('Up one level')}
            >
              ↑ Up
            </button>
            <p className="flex-1 text-[10px] text-[var(--color-text-muted)] break-all font-mono">
              {cwd ?? '…'}
            </p>
            {mode === 'folder' && (
              <button
                className="px-2 py-1 text-[11px] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] border border-[var(--color-border)] disabled:opacity-30 disabled:cursor-default"
                onClick={() => setNewFolderName((v) => (v === null ? '' : null))}
                disabled={!cwd || loading}
                title={tip('Create a new folder inside the current directory')}
              >
                + New Folder
              </button>
            )}
          </div>
          {newFolderName !== null && (
            <div className="flex items-center gap-2 mt-2">
              <input
                autoFocus
                className="flex-1 px-2 py-1 text-xs bg-[var(--color-bg)] border border-[var(--color-border)] text-[var(--color-text-primary)] outline-none focus:border-[var(--color-text-muted)]"
                placeholder="New folder name"
                value={newFolderName}
                onChange={(e) => setNewFolderName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') void createFolder()
                }}
                disabled={creating}
              />
              <button
                data-dialog-action="main"
                className="px-3 py-1 text-xs font-medium text-[var(--color-bg)] bg-[var(--color-text-primary)] hover:bg-[var(--color-text-secondary)] disabled:opacity-40"
                onClick={() => void createFolder()}
                disabled={creating || !(newFolderName ?? '').trim()}
              >
                {creating ? 'Creating…' : 'Create'}
              </button>
            </div>
          )}
          {showOldHostNote && (
            <p className="mt-2 text-[10px] text-[var(--color-text-muted)] leading-relaxed">
              This host is on v{serverVersion} — update it to v{featureMinVersion('fs-info')}{' '}
              to start at your home folder.
            </p>
          )}
        </div>

        {/* Listing */}
        <div className="flex-1 overflow-y-auto min-h-[200px]">
          {error ? (
            <div className="px-5 py-4">
              <div className="border border-[color-mix(in_srgb,var(--color-status-error)_30%,transparent)] bg-[color-mix(in_srgb,var(--color-status-error)_10%,transparent)] px-3 py-2">
                <p className="text-[11px] text-[var(--color-status-error-soft)] whitespace-pre-wrap">{error}</p>
              </div>
            </div>
          ) : loading ? (
            <div className="px-5 py-6 text-center text-xs text-[var(--color-text-muted)]">
              Loading…
            </div>
          ) : entries.length === 0 ? (
            <div className="px-5 py-6 text-center text-xs text-[var(--color-text-muted)]">
              {mode === 'file' ? 'No matching files here' : 'No sub-folders here'}
            </div>
          ) : (
            <div className="py-1">
              {entries.map((e) => (
                <button
                  key={e.path}
                  className="w-full flex items-center gap-2 px-5 py-1.5 text-left text-xs text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-wash-1)]"
                  onDoubleClick={() => (e.isDirectory ? browse(e.path) : select(e.path))}
                  onClick={() => (e.isDirectory ? browse(e.path) : select(e.path))}
                >
                  {e.isDirectory ? (
                    <svg className="w-3.5 h-3.5 shrink-0 text-[var(--color-text-muted)]" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                      <path strokeLinecap="round" strokeLinejoin="round" d="M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2V7z" />
                    </svg>
                  ) : (
                    <svg className="w-3.5 h-3.5 shrink-0 text-[var(--color-text-muted)]" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                      <path strokeLinecap="round" strokeLinejoin="round" d="M7 3h7l5 5v13a1 1 0 01-1 1H7a1 1 0 01-1-1V4a1 1 0 011-1z" />
                      <path strokeLinecap="round" strokeLinejoin="round" d="M14 3v5h5" />
                    </svg>
                  )}
                  <span className="truncate">{e.name}</span>
                </button>
              ))}
            </div>
          )}
        </div>

        {/* Actions */}
        <div className="px-5 py-3 flex gap-2 justify-end border-t border-[var(--color-border)]">
          {mode === 'file' && (
            <p className="flex-1 self-center text-[10px] text-[var(--color-text-muted)]">
              Click a file to select it
            </p>
          )}
          <button
            data-dialog-action="cancel"
            className="px-3 py-1.5 text-xs text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]"
            onClick={cancel}
          >
            Cancel
          </button>
          {mode === 'folder' && (
            <button
              data-dialog-action="main"
              className="px-3 py-1.5 text-xs font-medium text-[var(--color-bg)] bg-[var(--color-text-primary)] hover:bg-[var(--color-text-secondary)] disabled:opacity-40"
              onClick={() => cwd && select(cwd)}
              disabled={!cwd || loading}
            >
              Select this folder
            </button>
          )}
        </div>
      </div>
    </div>
  )
}
