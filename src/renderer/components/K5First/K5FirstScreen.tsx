// K5's first screen beside an idle K2 home (ruling (a)), as K.11 (K5
// Design, the restart flow, 0.47.5) draws it: the app wrote nothing and
// started no daemon, so everything here is a Tauri command.
// - Start fresh, after a confirm (`k11-fresh-confirm`): K5 starts on its
//   own home; K2's stays K2's (`k5_home_choose("fresh")`, the app restarts).
// - Switch from K2, with its ONE confirm:
//   - a Mac: K2's own (`k11-confirm-in-k2`: Download K5 in K2, then Touch
//     ID or the password there); this screen waits for K2's arm and runs
//     the takeover. K2 already armed when the screen opened (K2 0.46.20
//     opens K5 after its arm): no bounce to K2, the takeover runs at once;
//   - Linux: the login password here (never the vault password), handed to
//     Rust once and cleared, then the takeover.
//   Then `k11-switching`, and the app starts again, now with its daemon.
//   A K2 that is still gathering its servers and sign-ins is waited for
//   (Rust asks again, up to 3 minutes), and the line says so.
//   Nothing else is awaited first: this screen runs without ConnectionGate,
//   so the address book never loads here (0.47.3); the servers that came
//   over join at the next start. If the restart fails: `k11-restart-failed`;
//   past WATCHDOG_MS the screen asks the takeover's record: finished,
//   restart; not, `k11-still`.
// - Every return goes back to the choice with one Callout (cancelled, timed
//   out, K2 stopped with its reason, undone, refused), never K2's raw code
//   or the engine's text (lib/k5-first/notes.ts). An undo that didn't
//   finish, and the launch's hold (index.tsx), are `k11-unfinished`.
// - When it opens, the screen shows the last failed switch's reason (its
//   failed import record, `k5_switch_failed`).
import { useEffect, useId, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowRightIcon, InfoIcon, TriangleAlertIcon } from 'lucide-react'
import { Button, Callout, DialogFrame, DialogScrim, Input, Spinner, Surface } from '@/components/ui'
import { desktopOsFromNavigator } from '@/lib/desktop-chrome'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import DesktopChromeLeft from '@/components/TopBar/DesktopChromeLeft'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'
import { chooseHome, startK2Takeover, switchFailed, switchWait, switchWaitingForK2, takeoverStatus, type TakeoverAnswer } from '@/lib/k5-k2-import-apply'
import { F } from '@/lib/k5-first/words'
import { failedRecordNote, isPasswordAnswer, refusedNote, takeoverNote, waitNote, type Note } from '@/lib/k5-first/notes'
import { APP_LOGO, logoRadius } from '@/lib/app-logo'
import { PRODUCT_NAME } from '@/lib/brand'
import k2Logo from '@/assets/k2-logo.png'

const BODY = 'type-row text-[var(--color-text-secondary)] [text-wrap:pretty]'
const MUTED = 'type-hint text-[var(--color-text-secondary)] leading-relaxed [text-wrap:pretty]'
/** How often the Mac wait asks whether K2 armed the switch. */
export const WAIT_POLL_MS = 3000
/** How long "Switching from K2…" shows before the screen checks the
 *  takeover's record itself (finished: start again; not: say so). */
export const WATCHDOG_MS = 90_000
/** How often "Switching from K2…" asks whether it waits for K2 (a Mac). */
export const HANDING_POLL_MS = 1000

/** The screen's states (K.11.2; `data-phase`):
 *  - `choice`: k11-choice, and every return with its Callout;
 *  - `fresh-confirm`: k11-fresh-confirm, the dialog over the choice;
 *  - `password`: Linux's login password;
 *  - `waiting`: k11-confirm-in-k2 (Mac);
 *  - `working`: k11-switching;
 *  - `reopen`: k11-restart-failed (the switch is done, no restart);
 *  - `still`: k11-still (the watchdog found it not finished);
 *  - `unfinished`: k11-unfinished (an undo that didn't finish, or the
 *    launch's hold). */
export type Phase = 'choice' | 'fresh-confirm' | 'password' | 'waiting' | 'working' | 'reopen' | 'still' | 'unfinished'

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
      <div className="flex items-center gap-2">
        <DesktopChromeLeft />
        <img src={APP_LOGO} alt="" className="h-4 w-4" data-testid="k5-first-bar-mark" />
        <span className="type-row font-medium text-[var(--color-text-primary)]">{PRODUCT_NAME}</span>
      </div>
      <DesktopChromeRight />
    </Surface>
  )
}

const MARK_PX = 64
/** The logos' own corner, as K2's half of the switch draws the same pair. */
const MARK_CORNER = { borderRadius: logoRadius(MARK_PX) }

/** The [K2] → [K5] marks, 64px. */
function Marks(): React.JSX.Element {
  return (
    <div className="flex items-center gap-4" data-testid="k5-first-marks" aria-hidden="true">
      <img src={k2Logo} alt="" className="h-16 w-16" style={MARK_CORNER} />
      <ArrowRightIcon className="h-5 w-5 text-[var(--color-text-secondary)]" />
      <img src={APP_LOGO} alt="" className="h-16 w-16" style={MARK_CORNER} />
    </div>
  )
}

/** A step's number: round in Glass, a cut chip in Terminal. The see-through
 *  border keeps the cut's diagonal edge invisible. */
function StepNumber({ n }: { n: number }): React.JSX.Element {
  return (
    <span
      data-k2-chamfer="chip"
      className="type-hint flex h-5 w-5 flex-shrink-0 items-center justify-center rounded-[var(--radius-pill)] border border-transparent bg-[var(--color-bg-hover)] text-[var(--color-text-secondary)]"
    >
      {n}
    </span>
  )
}

function NoteCallout({ note }: { note: Note }): React.JSX.Element {
  const Icon = note.tone === 'warn' ? TriangleAlertIcon : InfoIcon
  return (
    <Callout tone={note.tone} role="status" data-testid="k5-first-note" data-tone={note.tone} className="flex w-full items-start gap-2 text-left type-row">
      <Icon aria-hidden="true" className="mt-[2px] h-3.5 w-3.5 flex-shrink-0" />
      <span data-testid="k5-first-note-text" className="text-[var(--color-text-primary)] [text-wrap:pretty]">
        {note.text}
      </span>
    </Callout>
  )
}

export default function K5FirstScreen({ unfinished = false }: { unfinished?: boolean }): React.JSX.Element {
  const os = desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator)
  const linux = os === 'linux'
  const [phase, setPhase] = useState<Phase>(unfinished ? 'unfinished' : 'choice')
  const [note, setNote] = useState<Note | null>(null)
  /** Linux's confirm answer on the password screen (Rust's own words). */
  const [passwordNote, setPasswordNote] = useState<string | null>(null)
  const [password, setPassword] = useState('')
  const since = useRef(0)
  /** K2 was already armed when the screen opened (Mac): Switch from K2
   *  takes over at once, with no bounce to K2. */
  const armedAtLoad = useRef(false)
  /** The person did something: the load's reads no longer set the note. */
  const touched = useRef(false)
  /** The running switch waits for K2 to hand over (a Mac). */
  const [handing, setHanding] = useState(false)
  /** Re-arms the watchdog after it asked for a restart, or while K2 hands
   *  over. */
  const [watch, setWatch] = useState(0)
  const freshTitleId = useId()

  // When the screen opens: the last failed switch's reason, and (a Mac)
  // whether K2 is armed already. Each once; either may be missing.
  useEffect(() => {
    if (unfinished) return
    let gone = false
    void switchFailed()
      .then((rec) => {
        const n = failedRecordNote(rec)
        if (!gone && n && !touched.current) setNote(n)
      })
      .catch(() => {})
    if (!linux) {
      void switchWait(Date.now() / 1000)
        .then((st) => {
          if (!gone && st.state === 'armed') armedAtLoad.current = true
        })
        .catch(() => {})
    }
    return () => {
      gone = true
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  /** The app starts again, now with its daemon. When that works this
   *  process exits and the call never answers; when it fails, `onFail`
   *  (the switch is done: k11-restart-failed), or the phase stays. */
  const reopen = async (onFail?: Phase): Promise<void> => {
    try {
      await invoke('restart_app')
    } catch {
      if (onFail) setPhase(onFail)
    }
  }

  /** Back to the choice, with one Callout (or none). */
  const back = (n: Note | null): void => {
    setNote(n)
    setPhase('choice')
  }

  /** The takeover, then the app starts again (or why not). */
  const takeOver = async (typed?: string): Promise<void> => {
    setPhase('working')
    setNote(null)
    setPasswordNote(null)
    let a: TakeoverAnswer
    try {
      a = await startK2Takeover(typed)
    } catch (e) {
      const text = typeof e === 'string' ? e.trim() : ''
      // Linux: a wrong or missing password changes nothing; ask again.
      if (linux && isPasswordAnswer(text)) {
        setPasswordNote(text)
        setPhase('password')
        return
      }
      back(refusedNote(text))
      return
    }
    if (a.outcome === 'done' || a.outcome === 'already') {
      await reopen('reopen')
      return
    }
    if (a.outcome === 'rollback-incomplete') {
      setPhase('unfinished')
      return
    }
    back(takeoverNote(a))
  }

  // The watchdog: "Switching from K2…" past WATCHDOG_MS. The takeover's
  // record finished: start again (the restart was lost or hung); not
  // finished: k11-still (the next launch finishes or undoes it).
  useEffect(() => {
    if (phase !== 'working') return
    let stopped = false
    const timer = setTimeout(() => {
      void (async () => {
        if (os === 'mac' && (await switchWaitingForK2())) {
          if (!stopped) setWatch((n) => n + 1)
          return
        }
        let finished = false
        try {
          finished = (await takeoverStatus()).finished === true
        } catch {
          finished = false
        }
        if (stopped) return
        if (finished) {
          setWatch((n) => n + 1)
          await reopen('reopen')
          return
        }
        setPhase('still')
      })()
    }, WATCHDOG_MS)
    return () => {
      stopped = true
      clearTimeout(timer)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase, watch])

  // A Mac: say so while the switch waits for K2 to hand over.
  useEffect(() => {
    if (phase !== 'working' || os !== 'mac') return
    let stopped = false
    const timer = setInterval(() => void switchWaitingForK2().then((w) => !stopped && setHanding(w)), HANDING_POLL_MS)
    return () => {
      stopped = true
      clearInterval(timer)
      setHanding(false)
    }
  }, [phase, os])

  const switchFromK2 = async (): Promise<void> => {
    touched.current = true
    setNote(null)
    if (linux) {
      setPasswordNote(null)
      setPhase('password')
      return
    }
    if (armedAtLoad.current) {
      armedAtLoad.current = false
      await takeOver()
      return
    }
    try {
      await chooseHome('switch')
    } catch {
      setNote({ tone: 'warn', text: F.k2NotOpened })
      return
    }
    since.current = Date.now() / 1000
    setPhase('waiting')
  }

  // A Mac: wait for K2's arm (K2's own confirm), then take over.
  useEffect(() => {
    if (phase !== 'waiting') return
    let stopped = false
    const tick = async (): Promise<void> => {
      if (stopped) return
      let st: Awaited<ReturnType<typeof switchWait>>
      try {
        st = await switchWait(since.current)
      } catch {
        st = { state: 'waiting' }
      }
      if (stopped) return
      if (st.state === 'armed') {
        stopped = true
        void takeOver()
        return
      }
      if (st.state !== 'waiting') {
        back(waitNote(st))
        return
      }
      timer = setTimeout(() => void tick(), WAIT_POLL_MS)
    }
    let timer = setTimeout(() => void tick(), WAIT_POLL_MS)
    return () => {
      stopped = true
      clearTimeout(timer)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase])

  const title =
    phase === 'waiting'
      ? F.confirmInK2Title
      : phase === 'working'
        ? F.switchingTitle
        : phase === 'reopen'
          ? F.doneTitle
          : phase === 'still'
            ? F.stillTitle
            : phase === 'unfinished'
              ? F.unfinishedTitle
              : os === 'mac'
                ? F.titleMac
                : F.titleOther
  const choosing = phase === 'choice' || phase === 'fresh-confirm'

  return (
    <div className="fixed inset-0 flex flex-col bg-[var(--color-bg)] text-[var(--color-text-primary)]" data-testid="k5-first-screen" data-phase={phase}>
      <Bar />
      <main className="flex flex-1 flex-col items-center justify-center px-6 text-center">
        <div className="flex w-full max-w-[24rem] flex-col items-center gap-4">
          <Marks />
          <h1 className="type-title text-[var(--color-text-primary)]" data-testid="k5-first-title">
            {title}
          </h1>
          {choosing && note && <NoteCallout note={note} />}
          {choosing && (
            <>
              <div className="flex flex-col gap-2" data-testid="k5-first-choice">
                <p className={BODY}>
                  <strong className="font-semibold text-[var(--color-text-primary)]">{F.switchLead}</strong> {linux ? F.switchBodyLinux : F.switchBodyMac}
                </p>
                <p className={BODY}>
                  <strong className="font-semibold text-[var(--color-text-primary)]">{F.freshLead}</strong> {F.freshBody}
                </p>
              </div>
              <div className="flex items-center gap-2">
                <Button
                  variant="quiet"
                  size="md"
                  onClick={() => {
                    touched.current = true
                    setPhase('fresh-confirm')
                  }}
                  data-testid="k5-first-fresh"
                >
                  {F.fresh}
                </Button>
                {/* K2 too old: the update leads, so the switch goes quiet (still there, still pressable). */}
                <Button variant={note?.k2TooOld ? 'quiet' : 'accent'} size="md" onClick={() => void switchFromK2()} data-testid="k5-first-switch">
                  {F.switchFromK2}
                </Button>
              </div>
            </>
          )}
          {phase === 'password' && (
            <form
              className="flex w-72 flex-col gap-2"
              data-testid="k5-first-password"
              onSubmit={(e) => {
                e.preventDefault()
                const typed = password
                setPassword('')
                if (typed) void takeOver(typed)
              }}
            >
              <p className={MUTED}>{F.passwordLine}</p>
              <label className="type-hint text-left text-[var(--color-text-secondary)]" htmlFor="k5-first-password-input">
                {F.loginPassword}
              </label>
              <Input
                id="k5-first-password-input"
                type="password"
                autoComplete="current-password"
                autoFocus
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              {passwordNote && (
                <p className={MUTED} role="status" data-testid="k5-first-password-note">
                  {passwordNote}
                </p>
              )}
              <div className="flex justify-end gap-2">
                <Button
                  variant="quiet"
                  onClick={() => {
                    setPassword('')
                    setPasswordNote(null)
                    back(null)
                  }}
                >
                  {F.cancel}
                </Button>
                <Button variant="accent" type="submit" disabled={!password} data-testid="k5-first-confirm">
                  {F.confirmWithPassword}
                </Button>
              </div>
            </form>
          )}
          {phase === 'waiting' && (
            <div className="flex flex-col items-center gap-4" data-testid="k5-first-waiting">
              <ol className="flex flex-col gap-2 text-left">
                <li className="flex items-start gap-3">
                  <StepNumber n={1} />
                  <span className="type-row text-[var(--color-text-primary)]">
                    {F.stepOneBefore}
                    <strong className="font-semibold">{F.stepOneBold}</strong>
                    {F.stepOneAfter}
                  </span>
                </li>
                <li className="flex items-start gap-3">
                  <StepNumber n={2} />
                  <span className="type-row text-[var(--color-text-primary)]">{F.stepTwo}</span>
                </li>
              </ol>
              <p className={BODY}>{F.carriesOn}</p>
              <div className="flex items-center gap-2" role="status">
                <Spinner className="h-4 w-4" />
                <span className={BODY}>{F.waitingForK2}</span>
              </div>
              <Button variant="quiet" size="md" onClick={() => back(null)} data-testid="k5-first-cancel">
                {F.cancel}
              </Button>
            </div>
          )}
          {phase === 'working' && (
            <div className="flex flex-col items-center gap-4" data-testid="k5-first-working">
              <p className={BODY} role="status">
                {handing ? F.handingOver : F.switchingBody}
              </p>
              <Spinner className="h-4 w-4" />
            </div>
          )}
          {phase === 'reopen' && (
            <div className="flex flex-col items-center gap-4" data-testid="k5-first-reopen">
              <p className={BODY}>{F.restartFailed}</p>
              <Button variant="accent" size="md" onClick={() => void reopen('reopen')} data-testid="k5-first-open">
                {F.restart}
              </Button>
            </div>
          )}
          {phase === 'still' && (
            <div className="flex flex-col items-center gap-4" data-testid="k5-first-still">
              <p className={BODY}>{F.stillBody}</p>
              <Spinner className="h-4 w-4" />
              <p className={MUTED}>{F.stillHint}</p>
              <Button variant="quiet" size="md" onClick={() => void reopen()} data-testid="k5-first-open">
                {F.restart}
              </Button>
            </div>
          )}
          {phase === 'unfinished' && (
            <div className="flex flex-col items-center gap-4" data-testid="k5-first-unfinished">
              <p className={BODY}>{F.unfinishedBody}</p>
              <p className={BODY} data-testid="k5-first-unfinished-safe">{F.unfinishedSafe}</p>
              <p className={MUTED} data-testid="k5-first-unfinished-help">{F.unfinishedHelp}</p>
              <Button variant="accent" size="md" onClick={() => void reopen()} data-testid="k5-first-open">
                {F.restart}
              </Button>
            </div>
          )}
        </div>
      </main>
      {phase === 'fresh-confirm' && (
        <>
          <DialogScrim />
          <DialogFrame
            onCancel={() => setPhase('choice')}
            role="dialog"
            aria-modal="true"
            aria-labelledby={freshTitleId}
            data-testid="k5-first-fresh-confirm"
            style={{ minWidth: 340, maxWidth: 420, padding: '20px 24px' }}
          >
            <div id={freshTitleId} className="mb-2 pr-6 text-[14px] font-semibold text-[var(--color-text-primary)]">
              {F.freshConfirmTitle}
            </div>
            <p className="mb-5 text-[12px] leading-normal text-[var(--color-text-secondary)]">{F.freshConfirmBody}</p>
            <div className="flex justify-end gap-2">
              <Button variant="quiet" size="md" onClick={() => setPhase('choice')} data-testid="k5-first-fresh-cancel">
                {F.cancel}
              </Button>
              <Button
                variant="accent"
                size="md"
                autoFocus
                onClick={() => {
                  void chooseHome('fresh').catch(() => setPhase('choice'))
                }}
                data-testid="k5-first-fresh-confirm-button"
              >
                {F.fresh}
              </Button>
            </div>
          </DialogFrame>
        </>
      )}
    </div>
  )
}
