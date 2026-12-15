// Settings → Accessibility: what K2 can reach on this Mac.
//
// Five macOS permissions, one card row each: the name, what K2 uses it for,
// its status and one action on the right. Full Disk Access has four answers
// (Allowed / Some folders / Not allowed / Can't tell), since macOS can allow
// single folders; the rest are on or off.
//
// The page asks macOS when it opens and each time the window comes back to the
// front, so a permission changed in System Settings shows on the way back. No
// timer: each question makes macOS check the disk. macOS gives apps no way to
// check Automation and Local Network: those always read Can't tell, and the
// page says why once, under the card.

import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import type { SettingEntry } from '../searchManifest'
import { Button } from '@/components/ui/Button'
import { Callout } from '@/components/ui/Callout'
import {
  SETTING_ROW_HINT,
  SettingRow,
  SettingsGroup,
  SettingsLoadState,
} from '../controls/SettingControls'
import { HealthWord, StatusDot, type HealthTone } from './ConnectionsParts'
import { PRODUCT_NAME } from '@/lib/brand'

/** How much of the disk macOS opens to the app: everything, single folders,
 *  nothing it guards, or the check didn't work. */
const DISK_ANSWERS = ['all', 'some', 'none', 'unknown'] as const

interface PermissionStatus {
  fullDiskAccess: (typeof DISK_ANSWERS)[number]
  accessibility: boolean
  microphone: boolean
}

interface MicrophoneRequestResult {
  granted: boolean
  openedSettings: boolean
}

type StatusKind = 'allowed' | 'some' | 'not-allowed' | 'unknown'

type ReadState =
  | { kind: 'loading' }
  | { kind: 'ready'; status: PermissionStatus }
  | { kind: 'failed'; detail: string | null }

/** What pressing a row's button last did. */
type RowNote =
  /** System Settings opened, or macOS's own window is over: where to go. */
  | { kind: 'opened' }
  | { kind: 'asking' }
  | { kind: 'failed'; detail: string | null }

interface Permission {
  id: string
  label: string
  /** What K2 uses it for, in one plain line. */
  purpose: string
  /** The field macOS reports, or null when macOS gives apps no way to check. */
  field: keyof PermissionStatus | null
  command: string
}

/** Full Disk Access, in the row and in search: what agents can reach with it. */
const DISK_PURPOSE = 'So your agents can work anywhere on this Mac, including Documents, Downloads, Desktop and iCloud Drive.'

const PERMISSIONS: Permission[] = [
  {
    id: 'permissions-microphone',
    label: 'Microphone',
    purpose: 'So macOS Dictation works in terminal panes. Press the Globe key twice to start.',
    field: 'microphone',
    command: 'permissions_request_microphone',
  },
  {
    id: 'permissions-full-disk-access',
    label: 'Full Disk Access',
    purpose: DISK_PURPOSE,
    field: 'fullDiskAccess',
    command: 'permissions_request_full_disk_access',
  },
  {
    id: 'permissions-accessibility',
    label: 'Accessibility',
    purpose: `So ${PRODUCT_NAME} can type keystrokes for you and work with automation tools.`,
    field: 'accessibility',
    command: 'permissions_request_accessibility',
  },
  {
    id: 'permissions-apple-events',
    label: 'Automation',
    purpose: `So ${PRODUCT_NAME} can ask other Mac apps to do things, like opening a file in your editor.`,
    field: null,
    command: 'permissions_request_apple_events',
  },
  {
    id: 'permissions-local-network',
    label: 'Local Network',
    purpose: `So ${PRODUCT_NAME} can find servers on your network and the ${PRODUCT_NAME} Companion app on your phone.`,
    field: null,
    command: 'permissions_request_local_network',
  },
]

const STATUS: Record<StatusKind, { tone: HealthTone; word: string }> = {
  allowed: { tone: 'ok', word: 'Allowed' },
  some: { tone: 'neutral', word: 'Some folders' },
  'not-allowed': { tone: 'warn', word: 'Not allowed' },
  unknown: { tone: 'neutral', word: 'Can’t tell' },
}

/** Full Disk Access: what the status means, under it. */
const DISK_LINE: Partial<Record<StatusKind, string>> = {
  some: `${PRODUCT_NAME} can open workspaces in the folders you allowed under Privacy & Security → Files & Folders. For your agents to work anywhere on this Mac, turn on Full Disk Access for ${PRODUCT_NAME}.`,
  'not-allowed': 'Workspaces in Documents, Downloads, Desktop or iCloud Drive may not open.',
  unknown: `${PRODUCT_NAME} couldn’t check this one. System Settings shows what it can open.`,
}

const DISK_KIND: Record<PermissionStatus['fullDiskAccess'], StatusKind> = {
  all: 'allowed',
  some: 'some',
  none: 'not-allowed',
  unknown: 'unknown',
}

/** A row's status, from macOS's last good answer (null: none yet). */
function kindOf(perm: Permission, status: PermissionStatus | null): StatusKind {
  if (!status || !perm.field) return 'unknown'
  if (perm.field === 'fullDiskAccess') return DISK_KIND[status.fullDiskAccess]
  return status[perm.field] ? 'allowed' : 'not-allowed'
}

function isStatus(v: unknown): v is PermissionStatus {
  if (!v || typeof v !== 'object') return false
  const s = v as Record<string, unknown>
  return DISK_ANSWERS.some((a) => a === s.fullDiskAccess) && typeof s.accessibility === 'boolean' && typeof s.microphone === 'boolean'
}

function reasonOf(err: unknown): string | null {
  const raw = err instanceof Error ? err.message : typeof err === 'string' ? err : ''
  return raw.trim().replace(/[.\s]+$/, '') || null
}

function StatusLine({ kind }: { kind: StatusKind }): React.JSX.Element {
  const { tone, word } = STATUS[kind]
  return (
    <span className="inline-flex items-center gap-2 type-row" data-permission-status={kind}>
      <StatusDot tone={tone} />
      <HealthWord tone={tone}>{word}</HealthWord>
    </span>
  )
}

function Note({ perm, kind, note }: { perm: Permission; kind: StatusKind; note: RowNote | undefined }): React.JSX.Element | null {
  if (!note) return null
  if (note.kind === 'failed') {
    return (
      <div role="alert" className="mt-1">
        <p className="type-hint text-[var(--color-status-error-soft)] leading-relaxed max-w-[75ch]">
          Couldn&rsquo;t open System Settings. Open it yourself, then go to Privacy &amp; Security &rarr; {perm.label}.
        </p>
        {note.detail && <p className={SETTING_ROW_HINT}>Reason: {note.detail}.</p>}
      </div>
    )
  }
  if (kind === 'allowed') {
    return (
      // Not announced here: the page says the status change (`said`).
      <p key="on" className="mt-1 flex items-center gap-1 type-hint text-[var(--color-status-ok-soft)]">
        <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" className="w-3 h-3">
          <path d="M3.5 8.5 6.5 11.5 12.5 4.5" />
        </svg>
        {perm.label} is on. Nothing else to do.
      </p>
    )
  }
  // True wherever the link lands: macOS moves these pages between versions.
  const where = `In System Settings, go to Privacy & Security → ${perm.label}`
  const updates = `This row updates when you come back to ${PRODUCT_NAME}.`
  // Full Disk Access on macOS 27.3: the list is empty until an app has asked,
  // with a + to add one, and macOS may offer single folders instead. With
  // some folders allowed, the app is listed already and the choice was made.
  const disk =
    perm.field === 'fullDiskAccess' && kind !== 'some'
      ? ` If ${PRODUCT_NAME} isn’t in the list, click + below it and choose ${PRODUCT_NAME} from Applications. If macOS asks whether to choose folders instead, it’s your choice. We suggest Bypass System Protections, so your agents can work anywhere on this Mac. Choose Folders is enough for workspaces inside the folders you pick.`
      : ''
  const text =
    note.kind === 'asking'
      ? `macOS is asking you now. Choose Allow in its window, and this row updates when you’re back in ${PRODUCT_NAME}.`
      : !perm.field
        ? `${where} and turn on ${PRODUCT_NAME}. If ${PRODUCT_NAME} isn’t listed yet, macOS asks you the first time it’s needed. macOS doesn’t tell apps about this one, so this row stays at Can’t tell.`
        : `${where} and turn on ${PRODUCT_NAME}.${disk} ${updates}`
  return (
    <p key="next" role="status" className={`${SETTING_ROW_HINT} mt-1`}>
      {text}
    </p>
  )
}

function PermissionRow({
  perm,
  kind,
  line,
  note,
  busy,
  onRequest,
}: {
  perm: Permission
  kind: StatusKind
  /** What the status means, under it. */
  line: string | undefined
  note: RowNote | undefined
  busy: boolean
  onRequest: () => void
}): React.JSX.Element {
  const labelId = useId()
  const action =
    kind === 'allowed' ? null : (
      // The one to act on (Not allowed) gets the filled button; a row K2
      // can't read keeps the quieter outline, so the next step stands out.
      <Button
        variant={kind === 'not-allowed' ? 'default' : 'quiet'}
        className="flex-shrink-0"
        aria-describedby={labelId}
        disabled={busy}
        onClick={onRequest}
      >
        {perm.field === 'microphone' && kind === 'not-allowed' ? 'Allow…' : 'Open System Settings'}
      </Button>
    )
  return (
    <SettingRow
      settingId={perm.id}
      label={<span id={labelId}>{perm.label}</span>}
      hint={perm.purpose}
      below={
        <div>
          <StatusLine kind={kind} />
          {line && <p className={SETTING_ROW_HINT}>{line}</p>}
          <Note perm={perm} kind={kind} note={note} />
        </div>
      }
    >
      {action}
    </SettingRow>
  )
}

export function PermissionsSection(): React.JSX.Element {
  const [read, setRead] = useState<ReadState>({ kind: 'loading' })
  const [notes, setNotes] = useState<Record<string, RowNote>>({})
  const [busy, setBusy] = useState<string | null>(null)
  const [retrying, setRetrying] = useState(false)
  /** The last status change, for screen readers: said once, never repeated by
   *  a return that changed nothing. */
  const [said, setSaid] = useState('')
  const alive = useRef(true)
  /** Questions asked, the newest one answered, and how many still wait. */
  const asked = useRef(0)
  const answered = useRef(0)
  const waiting = useRef(0)
  /** The window came back while a question was out: its answer may be from
   *  before, so one more follows it. */
  const cameBack = useRef(false)
  /** The question the last return asked, until it or a newer one is answered
   *  (0: none). macOS's own microphone window is over by then. */
  const returned = useRef(0)
  /** What the rows show: macOS's last good answer, null for none (each row
   *  Can't tell), undefined before the first. */
  const shown = useRef<PermissionStatus | null | undefined>(undefined)

  const show = useCallback((next: PermissionStatus | null): void => {
    const before = shown.current
    shown.current = next
    if (before === undefined) return
    const changed = PERMISSIONS.filter((p) => kindOf(p, before) !== kindOf(p, next))
    if (changed.length === 0) return
    setSaid(changed.map((p) => `${p.label}: ${STATUS[kindOf(p, next)].word}.`).join(' '))
    // What to do next was about the status before; Allowed turns it into
    // "is on".
    setNotes((notes) =>
      Object.fromEntries(
        Object.entries(notes).filter(([id, note]) => {
          const p = changed.find((c) => c.id === id)
          return !p || (kindOf(p, next) === 'allowed' && note.kind !== 'failed')
        }),
      ),
    )
  }, [])

  // Ask macOS. An answer that comes after a newer one is dropped. A failed
  // read after a good one keeps the last answer; only a page that never got
  // one shows Can't tell.
  const fetchStatus: (onReturn?: boolean) => Promise<void> = useCallback(async (onReturn = false): Promise<void> => {
    const mine = ++asked.current
    if (onReturn || cameBack.current) returned.current = mine
    waiting.current += 1
    cameBack.current = false
    let next: unknown = null
    let detail: string | null = null
    try {
      next = await invoke<unknown>('permissions_get_status')
    } catch (err) {
      console.warn('[permissions]', err)
      detail = reasonOf(err)
    } finally {
      waiting.current -= 1
    }
    if (!alive.current) return
    if (cameBack.current && waiting.current === 0) void fetchStatus(true)
    if (mine < answered.current) return
    answered.current = mine
    if (isStatus(next)) {
      setRead({ kind: 'ready', status: next })
      show(next)
    } else if (!shown.current) {
      setRead({ kind: 'failed', detail })
      show(null)
    }
    if (returned.current === 0 || mine < returned.current) return
    returned.current = 0
    setNotes((notes) =>
      Object.values(notes).some((n) => n.kind === 'asking')
        ? Object.fromEntries(Object.entries(notes).map(([id, n]): [string, RowNote] => [id, n.kind === 'asking' ? { kind: 'opened' } : n]))
        : notes,
    )
  }, [show])

  // On open, and once each time the window comes back to the front: in focus
  // and visible. The two events of one return can come in either order, or one
  // alone, so the page keeps the state itself and asks when both hold again.
  // (`document.hasFocus()` can still be false while `focus` is sent.)
  useEffect(() => {
    alive.current = true
    let focused = document.hasFocus()
    let front = focused && !document.hidden
    const look = (): void => {
      const was = front
      front = focused && !document.hidden
      if (!front || was) return
      if (waiting.current > 0) cameBack.current = true
      else void fetchStatus(true)
    }
    const onFocus = (): void => {
      focused = true
      look()
    }
    const onBlur = (): void => {
      focused = false
      look()
    }
    void fetchStatus()
    window.addEventListener('focus', onFocus)
    window.addEventListener('blur', onBlur)
    document.addEventListener('visibilitychange', look)
    return () => {
      alive.current = false
      window.removeEventListener('focus', onFocus)
      window.removeEventListener('blur', onBlur)
      document.removeEventListener('visibilitychange', look)
    }
  }, [fetchStatus])

  const retry = async (): Promise<void> => {
    setRetrying(true)
    await fetchStatus()
    if (alive.current) setRetrying(false)
  }

  const request = async (perm: Permission): Promise<void> => {
    setBusy(perm.id)
    try {
      // Microphone: the first time, macOS shows its own Allow window; after
      // that it only changes in System Settings, which this opens instead.
      const res = await invoke<MicrophoneRequestResult | null>(perm.command)
      if (!alive.current) return
      const asking = perm.field === 'microphone' && !!res && !res.granted && !res.openedSettings
      // A return from before this doesn't end it.
      if (asking) {
        returned.current = 0
        cameBack.current = false
      }
      setNotes((n) => ({ ...n, [perm.id]: { kind: asking ? 'asking' : 'opened' } }))
      void fetchStatus()
    } catch (err) {
      console.warn('[permissions]', err)
      if (!alive.current) return
      setNotes((n) => ({ ...n, [perm.id]: { kind: 'failed', detail: reasonOf(err) } }))
    } finally {
      if (alive.current) setBusy(null)
    }
  }

  const status = read.kind === 'ready' ? read.status : null

  return (
    <div className="w-full max-w-[52rem] space-y-6 pb-6">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Accessibility</h2>
        <p className="type-hint text-[var(--color-text-secondary)] mt-1 leading-relaxed max-w-[75ch]">
          What {PRODUCT_NAME} can reach on this Mac. You turn each one on in System Settings, under Privacy &amp; Security. This page
          checks again when you come back to {PRODUCT_NAME}.
        </p>
        <p role="status" className="sr-only" data-testid="permissions-said">
          {said}
        </p>
      </header>

      {read.kind === 'failed' && (
        <Callout tone="warn" role="alert" className="type-hint" data-testid="permissions-read-failed">
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0 space-y-0.5">
              <p className="font-medium">{PRODUCT_NAME} couldn&rsquo;t read these permissions from macOS.</p>
              <p className="text-[var(--color-text-secondary)]">
                Each one shows Can&rsquo;t tell until it can. You can still check them in System Settings.
              </p>
              {read.detail && <p className="text-[var(--color-text-secondary)]">Reason: {read.detail}.</p>}
            </div>
            <Button className="flex-shrink-0" disabled={retrying} onClick={() => void retry()}>
              {retrying ? 'Checking…' : 'Try again'}
            </Button>
          </div>
        </Callout>
      )}

      <div className="space-y-2">
        <SettingsGroup
          title="Permissions"
          card
          testId="permissions"
          state={
            read.kind === 'loading' ? (
              <SettingsLoadState kind="loading" title="Checking permissions…" testId="permissions-loading">
                Asking macOS what {PRODUCT_NAME} is allowed to use.
              </SettingsLoadState>
            ) : undefined
          }
        >
          {PERMISSIONS.map((perm) => (
            <PermissionRow
              key={perm.id}
              perm={perm}
              kind={kindOf(perm, status)}
              // Only for an answer: a read that failed is said once, above.
              line={status && perm.field === 'fullDiskAccess' ? DISK_LINE[kindOf(perm, status)] : undefined}
              note={notes[perm.id]}
              busy={busy === perm.id}
              onRequest={() => void request(perm)}
            />
          ))}
        </SettingsGroup>

        {read.kind === 'ready' && (
          <p className={SETTING_ROW_HINT} data-testid="permissions-cant-tell">
            Automation and Local Network always show Can&rsquo;t tell: macOS doesn&rsquo;t let apps check them. Open
            System Settings to see whether {PRODUCT_NAME} has them.
          </p>
        )}
      </div>
    </div>
  )
}

// Search manifest entries for the global Settings search.
export const PERMISSIONS_MANIFEST: SettingEntry[] = [
  {
    id: 'permissions-microphone',
    section: 'permissions',
    label: 'Microphone',
    description: 'Lets you dictate into terminal panes.',
    keywords: ['microphone', 'mic', 'dictation', 'voice', 'audio', 'permission'],
  },
  {
    id: 'permissions-full-disk-access',
    section: 'permissions',
    label: 'Full Disk Access',
    description: DISK_PURPOSE,
    keywords: ['full disk access', 'fda', 'tcc', 'documents', 'downloads', 'icloud', 'permission'],
  },
  {
    id: 'permissions-accessibility',
    section: 'permissions',
    label: 'Accessibility',
    description: `Lets ${PRODUCT_NAME} type keystrokes for you and work with automation tools.`,
    keywords: ['accessibility', 'a11y', 'keystrokes', 'automation', 'permission'],
  },
  {
    id: 'permissions-apple-events',
    section: 'permissions',
    label: 'Automation',
    description: `Lets ${PRODUCT_NAME} ask other Mac apps to do things.`,
    keywords: ['apple events', 'automation', 'applescript', 'permission'],
  },
  {
    id: 'permissions-local-network',
    section: 'permissions',
    label: 'Local Network',
    description: `Lets ${PRODUCT_NAME} find servers and the ${PRODUCT_NAME} Companion app on your network.`,
    keywords: ['local network', 'lan', 'companion', 'bonjour', 'permission'],
  },
]
