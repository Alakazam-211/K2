// The sheet "K2 is becoming K5" and the views it turns into (handover v2,
// states 2, 4a, 4a′, 4b, 4c, with 6a–6c's words; K2 Design §B, §C, §D, §G).
// Only the offer view has the ×; 4a has a quiet [Cancel]; the confirm view
// has [Cancel] beside its button; once the move starts nothing closes it.
import { createPortal } from 'react-dom'
import { useId, useState } from 'react'
import { Button, Callout, DialogFrame, DialogScrim, Spinner } from '@/components/ui'
import { useConnectHostStore } from '@/stores/connect-host'
import { useK5BridgeStore, type AuthKind } from '@/stores/k5-bridge'
import { mb, W } from '@/lib/k5-bridge/words'
import { isMacPlatform } from '@/lib/desktop-chrome'
import type { HandoverHost } from '@/lib/k5-bridge/api'
import { BridgeMarks } from './BridgeMarks'

const MUTED = 'type-hint text-[var(--color-text-secondary)] leading-relaxed [text-wrap:pretty]'

/** The saved servers, as the app-set send takes them (no secrets). */
export function savedHosts(): HandoverHost[] {
  return useConnectHostStore
    .getState()
    .hosts.map((h) => ({ hostId: h.id, host: h.hostname, port: h.port, secure: h.secure }))
}

function confirmLabel(kind: AuthKind, waiting: boolean): string {
  if (kind === 'touch-id') return waiting ? W.waitingTouchId : W.confirmTouchId
  if (kind === 'windows-hello') return waiting ? W.waitingWindowsHello : W.confirmWindowsHello
  return waiting ? W.waitingPassword : W.confirmPassword
}

type StepState = 'waiting' | 'running' | 'done' | 'warn'

function StepGlyph({ state }: { state: StepState }): React.JSX.Element {
  if (state === 'running') return <Spinner className="h-3.5 w-3.5" />
  if (state === 'done')
    return (
      <svg width="14" height="14" viewBox="0 0 16 16" className="text-[var(--color-status-ok)]" aria-hidden="true">
        <path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    )
  if (state === 'warn')
    return (
      <svg width="14" height="14" viewBox="0 0 16 16" className="text-[var(--color-status-warn)]" aria-hidden="true">
        <path d="M8 1.5 15 14H1z" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
      </svg>
    )
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" className="text-[var(--color-text-muted)]" aria-hidden="true">
      <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.2" strokeDasharray="2 2" />
    </svg>
  )
}

function Step({ state, label, children }: { state: StepState; label: string; children?: React.ReactNode }): React.JSX.Element {
  return (
    <li className="flex items-start gap-2" data-step-state={state}>
      <span className="mt-0.5 flex h-4 w-4 flex-shrink-0 items-center justify-center">
        <StepGlyph state={state} />
      </span>
      <div className="min-w-0 flex-1">
        <div className="type-row text-[var(--color-text-primary)] [text-wrap:pretty]">{label}</div>
        {children}
      </div>
    </li>
  )
}

/** The "Downloading K5" step: bar, "148 MB of 412 MB", or 6a's stop. */
export function DownloadStep({ state }: { state: 'running' | 'done' | 'warn' }): React.JSX.Element {
  const progress = useK5BridgeStore((s) => s.progress)
  const fail = useK5BridgeStore((s) => s.fail)
  const total = progress?.total ?? 0
  const got = progress?.downloaded ?? 0
  const pct = total > 0 ? Math.min(100, Math.round((got / total) * 100)) : 0
  return (
    <Step state={state} label={W.stepDownload}>
      {state === 'warn' && fail?.code === 'download-stopped' ? (
        <div className={MUTED}>{W.stoppedAt(mb(fail.downloaded ?? got), mb(fail.total ?? total))}</div>
      ) : state === 'running' ? (
        <div className="mt-1 space-y-1">
          <div className="h-1 w-full overflow-hidden rounded-full bg-[var(--color-overlay-soft-bg)]" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
            <div className="h-full bg-[var(--color-accent)] transition-[width]" style={{ width: `${pct}%` }} />
          </div>
          {total > 0 ? <div className={MUTED}>{W.of(mb(got), mb(total))}</div> : null}
        </div>
      ) : null}
    </Step>
  )
}

/** 4a's failure line (6a, 6b, or a check K5 didn't pass). */
export function failLine(code: string | undefined, needBytes?: number | null): string {
  if (code === 'download-stopped') return W.downloadStopped
  if (code === 'no-space') return W.needSpace(mb(needBytes ?? 0))
  return W.checkFailed
}

function OfferView(): React.JSX.Element {
  const startDownload = useK5BridgeStore((s) => s.startDownload)
  const remindLater = useK5BridgeStore((s) => s.remindLater)
  const command = useK5BridgeStore((s) => s.packageCommand)
  const [copied, setCopied] = useState(false)
  return (
    <>
      <div className="space-y-4 px-5 pb-1">
        <p className={MUTED}>{W.sheetBody}</p>
        <div className="grid grid-cols-2 gap-4">
          <div>
            <div className="type-section text-[var(--color-text-secondary)]">{W.whatChanges}</div>
            <ul className="mt-1 space-y-1">
              {W.whatChangesItems.map((t) => (
                <li key={t} className="type-row text-[var(--color-text-primary)] [text-wrap:pretty]">
                  {t}
                </li>
              ))}
            </ul>
          </div>
          <div>
            <div className="type-section text-[var(--color-text-secondary)]">{W.whatStays}</div>
            <ul className="mt-1 space-y-1">
              {W.whatStaysItems.map((t) => (
                <li key={t} className="type-row text-[var(--color-text-primary)] [text-wrap:pretty]">
                  {t}
                </li>
              ))}
            </ul>
          </div>
        </div>
        <p className={MUTED}>{W.afterSwitch}</p>
        {command ? (
          <div className="space-y-1" data-testid="k5-package-command">
            <p className={MUTED}>{W.packageIntro}</p>
            <pre className="select-text overflow-x-auto rounded-[var(--radius-field)] bg-[var(--color-overlay-soft-bg)] px-2 py-1.5 font-mono text-[11px] text-[var(--color-text-primary)]">
              {command}
            </pre>
          </div>
        ) : null}
      </div>
      <Footer>
        <Button variant="quiet" onClick={remindLater} data-testid="k5-remind-later">
          {W.remindLater}
        </Button>
        {command ? (
          <Button
            variant="accent"
            onClick={() => {
              void navigator.clipboard?.writeText(command).then(() => setCopied(true))
            }}
          >
            {copied ? W.copied : W.copy}
          </Button>
        ) : (
          <Button variant="accent" onClick={() => void startDownload()} data-testid="k5-download">
            {W.download}
          </Button>
        )}
      </Footer>
    </>
  )
}

function DownloadView(): React.JSX.Element {
  const fail = useK5BridgeStore((s) => s.fail)
  const cancelDownload = useK5BridgeStore((s) => s.cancelDownload)
  const startDownload = useK5BridgeStore((s) => s.startDownload)
  return (
    <>
      <div className="space-y-3 px-5 pb-1">
        <ol className="space-y-3">
          <DownloadStep state={fail ? 'warn' : 'running'} />
          <Step state="waiting" label={W.stepMoveWithServer} />
          <Step state="waiting" label={W.stepOpen} />
        </ol>
        {fail ? (
          <Callout tone="warn" data-testid="k5-download-fail" className="[text-wrap:pretty]">
            {failLine(fail.code, fail.needBytes)}
          </Callout>
        ) : null}
      </div>
      <Footer>
        <Button variant="quiet" onClick={() => void cancelDownload()} data-testid="k5-download-cancel">
          {W.cancel}
        </Button>
        {fail ? (
          <Button variant="accent" onClick={() => void startDownload()}>
            {W.tryAgain}
          </Button>
        ) : null}
      </Footer>
    </>
  )
}

function Item({ label, sub }: { label: string; sub?: string }): React.JSX.Element {
  return (
    <li className="flex items-start gap-2">
      <svg width="12" height="12" viewBox="0 0 16 16" className="mt-1 flex-shrink-0 text-[var(--color-text-muted)]" aria-hidden="true">
        <rect x="2.5" y="2.5" width="11" height="11" rx="2" fill="none" stroke="currentColor" strokeWidth="1.3" />
      </svg>
      <div className="min-w-0">
        <div className="type-row text-[var(--color-text-primary)] [text-wrap:pretty]">{label}</div>
        {sub ? <div className={MUTED}>{sub}</div> : null}
      </div>
    </li>
  )
}

function ConfirmView(): React.JSX.Element {
  const authKind = useK5BridgeStore((s) => s.authKind)
  const waiting = useK5BridgeStore((s) => s.waiting)
  const note = useK5BridgeStore((s) => s.note)
  const withServer = useK5BridgeStore((s) => s.withServer)
  const confirm = useK5BridgeStore((s) => s.confirm)
  const cancelConfirm = useK5BridgeStore((s) => s.cancelConfirm)
  const mac = isMacPlatform()
  return (
    <>
      <div className="space-y-3 px-5 pb-1">
        <p className={MUTED}>{W.confirmBody}</p>
        <ul className="space-y-2" data-testid="k5-confirm-list">
          <Item label={W.itemServerList} />
          <Item label={W.itemSignIns} />
          <Item label={W.itemConnect} />
          <Item label={W.itemVault} sub={mac ? W.itemVaultMac : undefined} />
          {withServer ? <Item label={W.itemServer} sub={W.itemServerSub} /> : null}
        </ul>
        <p className={MUTED}>{W.confirmMuted}</p>
        {note ? (
          <Callout tone="warn" data-testid="k5-confirm-note" className="[text-wrap:pretty]">
            {note === 'not-confirmed' ? W.notConfirmed : W.moveFailed}
          </Callout>
        ) : null}
      </div>
      <Footer>
        <Button variant="quiet" onClick={cancelConfirm} data-testid="k5-confirm-cancel">
          {W.cancel}
        </Button>
        <Button variant="accent" disabled={waiting} onClick={() => void confirm(savedHosts())} data-testid="k5-confirm">
          <span className="inline-flex items-center gap-1.5">
            {waiting ? <Spinner className="h-3 w-3" /> : null}
            {confirmLabel(authKind, waiting)}
          </span>
        </Button>
      </Footer>
    </>
  )
}

function MoveView({ opening }: { opening: boolean }): React.JSX.Element {
  const withServer = useK5BridgeStore((s) => s.withServer)
  return (
    <>
      <div className="px-5 pb-1">
        <ol className="space-y-3">
          <Step state="done" label={W.stepDownload} />
          <Step state={opening ? 'done' : 'running'} label={withServer ? W.stepMoveWithServer : W.stepMove} />
          <Step state={opening ? 'running' : 'waiting'} label={W.stepOpen} />
        </ol>
      </div>
      <div className="flex-shrink-0 px-5 pt-3 pb-5">
        <p className={MUTED} data-testid="k5-dont-quit">
          {W.dontQuit}
        </p>
      </div>
    </>
  )
}

function Footer({ children }: { children: React.ReactNode }): React.JSX.Element {
  return <div className="flex flex-shrink-0 justify-end gap-2 px-5 pt-3 pb-5">{children}</div>
}

export default function K5BridgeSheet(): React.JSX.Element | null {
  const view = useK5BridgeStore((s) => s.view)
  const closeSheet = useK5BridgeStore((s) => s.closeSheet)
  const titleId = useId()
  if (view === 'closed') return null
  const title = view === 'confirm' ? W.confirmTitle : W.sheetTitle
  return createPortal(
    <>
      <DialogScrim />
      <DialogFrame
        onCancel={view === 'offer' ? closeSheet : undefined}
        cancelOnPressOutside={false}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="k5-bridge-sheet"
        data-view={view}
        className="flex w-[min(34rem,calc(var(--k2-vw)-2.5rem))] max-h-[calc(var(--k2-vh)-2.5rem)] flex-col overflow-y-auto"
      >
        <div className="flex-shrink-0 space-y-3 px-5 pt-5 pb-3 pr-10">
          <BridgeMarks size={28} />
          <h3 id={titleId} className="type-heading text-[var(--color-text-primary)]">
            {title}
          </h3>
        </div>
        {view === 'offer' ? <OfferView /> : null}
        {view === 'download' ? <DownloadView /> : null}
        {view === 'confirm' ? <ConfirmView /> : null}
        {view === 'move' || view === 'opening' ? <MoveView opening={view === 'opening'} /> : null}
      </DialogFrame>
    </>,
    document.body,
  )
}
