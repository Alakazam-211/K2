// States 5 and 5′ as one plain full-window screen, nothing else in K2
// usable (K2 Design §C, §H, §J): the marks at 64px, the title, the line,
// the buttons. A bar keeps the window movable and closable.
import { useEffect, useState } from 'react'
import { Button, Input, Spinner, Surface } from '@/components/ui'
import type { AuthKind } from '@/stores/k5-bridge'
import { desktopOsFromNavigator } from '@/lib/desktop-chrome'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import DesktopChromeLeft from '@/components/TopBar/DesktopChromeLeft'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'
import { moveBackAllowed, restoreAllowed, useK5BridgeScreenStore } from '@/stores/k5-bridge-screen'
import type { BridgeStatus } from '@/lib/k5-bridge/api'
import { mb, W } from '@/lib/k5-bridge/words'
import { BridgeMarks } from './BridgeMarks'
import { failLine } from './K5BridgeSheet'

const MUTED = 'type-hint text-[var(--color-text-secondary)] leading-relaxed [text-wrap:pretty]'

function Bar(): React.JSX.Element {
  return (
    <Surface
      role2="surface"
      data-chrome="bar"
      bordered={false}
      className="flex flex-shrink-0 select-none items-center justify-between px-3"
      onMouseDown={titleBarDragOnMouseDown}
      onDoubleClick={titleBarOnDoubleClick}
      onContextMenu={titleBarOnContextMenu}
      style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
    >
      <DesktopChromeLeft />
      <DesktopChromeRight />
    </Surface>
  )
}

function Downloading(): React.JSX.Element {
  const progress = useK5BridgeScreenStore((s) => s.progress)
  const cancel = useK5BridgeScreenStore((s) => s.cancelDownload)
  const total = progress?.total ?? 0
  const got = progress?.downloaded ?? 0
  const pct = total > 0 ? Math.min(100, Math.round((got / total) * 100)) : 0
  return (
    <div className="w-72 space-y-2" data-testid="k5-screen-downloading">
      <div className="flex items-center gap-2 type-row text-[var(--color-text-primary)]">
        <Spinner className="h-3.5 w-3.5" />
        {W.stepDownload}
      </div>
      <div className="h-1 w-full overflow-hidden rounded-[var(--radius-pill)] bg-[var(--color-overlay-soft-bg)]" role="progressbar" aria-valuenow={pct}>
        <div className="h-full bg-[var(--color-accent)]" style={{ width: `${pct}%` }} />
      </div>
      {total > 0 ? <div className={MUTED}>{W.of(mb(got), mb(total))}</div> : null}
      <div className="flex justify-center">
        <Button variant="quiet" onClick={() => void cancel()} data-testid="k5-screen-cancel">
          {W.cancel}
        </Button>
      </div>
    </div>
  )
}

function restoreLabel(kind: AuthKind): string {
  if (kind === 'touch-id') return W.restoreTouchId
  if (kind === 'windows-hello') return W.restoreWindowsHello
  return W.restorePassword
}

function restoreMuted(kind: AuthKind): string {
  if (kind === 'windows-hello') return W.restoreMutedWindows
  const linux = desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator) === 'linux'
  return linux ? W.restoreMutedLinux : W.restoreMuted
}

/** Linux: the login password, typed here, handed to Rust once and cleared
 *  after the call (never logged, never stored). For Restore or Move back. */
function PasswordAsk({ forAction }: { forAction: 'restore' | 'move-back' }): React.JSX.Element {
  const restore = useK5BridgeScreenStore((s) => s.restore)
  const moveBack = useK5BridgeScreenStore((s) => s.moveBack)
  const askPassword = useK5BridgeScreenStore((s) => s.askPassword)
  const [value, setValue] = useState('')
  return (
    <form
      className="flex w-72 flex-col gap-2"
      data-testid="k5-screen-password"
      onSubmit={(e) => {
        e.preventDefault()
        const typed = value
        setValue('')
        if (!typed) return
        void (forAction === 'restore' ? restore(typed) : moveBack(typed))
      }}
    >
      <label className="type-hint text-left text-[var(--color-text-secondary)]" htmlFor="k5-restore-password">
        {W.loginPassword}
      </label>
      <Input id="k5-restore-password" type="password" autoComplete="current-password" autoFocus value={value} onChange={(e) => setValue(e.target.value)} />
      <div className="flex justify-end gap-2">
        <Button variant="quiet" onClick={() => askPassword(null)}>
          {W.cancel}
        </Button>
        <Button variant="accent" type="submit" disabled={!value} data-testid="k5-screen-password-submit">
          {forAction === 'restore' ? W.restorePassword : W.moveBack}
        </Button>
      </div>
    </form>
  )
}

/** Restore's second confirm: K5 stopped while still bringing things over. */
function SecondConfirm(): React.JSX.Element {
  const confirmRestore = useK5BridgeScreenStore((s) => s.confirmRestore)
  const cancelRestore = useK5BridgeScreenStore((s) => s.cancelRestore)
  return (
    <div className="flex max-w-md flex-col items-center gap-3" data-testid="k5-screen-second-confirm">
      <p className="type-row text-[var(--color-text-primary)] [text-wrap:pretty]">{W.secondConfirm}</p>
      <div className="flex items-center gap-2">
        <Button variant="quiet" size="md" onClick={() => void cancelRestore()} data-testid="k5-screen-second-cancel">
          {W.cancel}
        </Button>
        <Button variant="accent" size="md" onClick={() => void confirmRestore()} data-testid="k5-screen-second-restore">
          {W.restore}
        </Button>
      </div>
    </div>
  )
}

function Moved({ status }: { status: BridgeStatus }): React.JSX.Element {
  const open = useK5BridgeScreenStore((s) => s.open)
  const cleanup = useK5BridgeScreenStore((s) => s.cleanup)
  const phase = useK5BridgeScreenStore((s) => s.phase)
  const inTrash = useK5BridgeScreenStore((s) => s.inTrash)
  const note = useK5BridgeScreenStore((s) => s.cleanupNote)
  return (
    <>
      <BridgeMarks size={64} />
      <h1 className="type-title text-[var(--color-text-primary)]">{W.movedTitle}</h1>
      <p className="type-row text-[var(--color-text-secondary)] [text-wrap:pretty]">{W.movedServer}</p>
      <Button variant="accent" size="md" onClick={() => void open()} data-testid="k5-screen-open">
        {W.openNew}
      </Button>
      <p className={MUTED} data-testid="k5-screen-remove-line">
        {inTrash ? W.movedTrashed : W.movedKept}
      </p>
      {status.cleanup?.itemsLeft ? (
        <div className="flex items-center gap-3" data-testid="k5-screen-cleanup">
          {phase === 'cleaning' ? (
            <span className={MUTED}>
              <Spinner className="h-3 w-3" /> {W.cleanupRunning}
            </span>
          ) : (
            <>
              <span className={MUTED} data-testid="k5-screen-cleanup-note">
                {note ?? W.cleanupLine}
              </span>
              <Button variant="quiet" disabled={phase !== 'idle'} onClick={() => void cleanup()}>
                {W.cleanupRetry}
              </Button>
            </>
          )}
        </div>
      ) : null}
    </>
  )
}

function Pending({ status }: { status: BridgeStatus }): React.JSX.Element {
  const open = useK5BridgeScreenStore((s) => s.open)
  const download = useK5BridgeScreenStore((s) => s.download)
  const restore = useK5BridgeScreenStore((s) => s.restore)
  const moveBack = useK5BridgeScreenStore((s) => s.moveBack)
  const phase = useK5BridgeScreenStore((s) => s.phase)
  const fail = useK5BridgeScreenStore((s) => s.fail)
  const authKind = useK5BridgeScreenStore((s) => s.authKind)
  const askingFor = useK5BridgeScreenStore((s) => s.askingFor)
  const secondConfirm = useK5BridgeScreenStore((s) => s.secondConfirm)
  const restoreError = useK5BridgeScreenStore((s) => s.restoreError)
  const p = status.pending
  if (p?.offer === 'k5-finishing') {
    return (
      <>
        <BridgeMarks size={64} />
        <h1 className="type-title text-[var(--color-text-primary)]">{W.finishingTitle}</h1>
        <p className="type-row text-[var(--color-text-secondary)]">{W.finishingBody}</p>
        <Button variant="accent" size="md" onClick={() => void open()} data-testid="k5-screen-open">
          {W.openNew}
        </Button>
      </>
    )
  }
  const installed = p?.k5Installed ?? false
  const canRestore = restoreAllowed(status)
  const canMoveBack = moveBackAllowed(status)
  return (
    <>
      <BridgeMarks size={64} between="warn" />
      <h1 className="type-title text-[var(--color-text-primary)]" data-testid="k5-screen-title">
        {p?.midSwitch ? W.midSwitchTitle : W.interruptedTitle}
      </h1>
      <p className="max-w-md type-row text-[var(--color-text-secondary)] [text-wrap:pretty]">
        {installed ? W.interruptedBody : W.interruptedGoneBody}
      </p>
      {phase === 'downloading' ? (
        <Downloading />
      ) : phase === 'restoring' ? (
        <div className="flex items-center gap-2 type-row text-[var(--color-text-secondary)]" data-testid="k5-screen-restoring">
          <Spinner className="h-3.5 w-3.5" />
          {W.restoring}
        </div>
      ) : askingFor ? (
        <PasswordAsk forAction={askingFor} />
      ) : secondConfirm ? (
        <SecondConfirm />
      ) : (
        <>
          <div className="flex items-center gap-2">
            {installed ? (
              <Button variant="accent" size="md" onClick={() => void open()} data-testid="k5-screen-open">
                {W.openNew}
              </Button>
            ) : (
              <Button variant="accent" size="md" onClick={() => void download()} data-testid="k5-screen-download">
                {W.download}
              </Button>
            )}
            {canMoveBack ? (
              <Button variant="quiet" size="md" onClick={() => void moveBack()} data-testid="k5-screen-move-back">
                {W.moveBack}
              </Button>
            ) : null}
            {canRestore ? (
              <Button variant="quiet" size="md" onClick={() => void restore()} data-testid="k5-screen-restore">
                {restoreLabel(authKind)}
              </Button>
            ) : null}
          </div>
          {canRestore ? <p className={MUTED}>{restoreMuted(authKind)}</p> : null}
          {restoreError ? (
            <p className="type-hint text-[var(--color-status-warn-amber-soft)] [text-wrap:pretty]" data-testid="k5-screen-restore-note">
              {restoreError}
            </p>
          ) : null}
          {fail ? (
            <p className="type-hint text-[var(--color-status-warn-amber-soft)] [text-wrap:pretty]" data-testid="k5-screen-fail">
              {failLine(fail.code, fail.needBytes)}
            </p>
          ) : null}
        </>
      )}
    </>
  )
}

export default function K5BridgeScreen({ status }: { status: BridgeStatus }): React.JSX.Element {
  const shown = useK5BridgeScreenStore((s) => s.status) ?? status
  useEffect(() => {
    void useK5BridgeScreenStore.getState().load(status)
  }, [status])
  return (
    <div className="fixed inset-0 flex flex-col bg-[var(--color-bg)] text-[var(--color-text-primary)]" data-testid="k5-bridge-screen" data-mode={shown.mode}>
      <Bar />
      <main className="flex flex-1 flex-col items-center justify-center gap-4 px-6 text-center">
        {shown.mode === 'moved' ? <Moved status={shown} /> : <Pending status={shown} />}
      </main>
    </div>
  )
}
