// K5's first screen beside an idle K2 home (ruling (a); Rosson 12-05): the
// app wrote nothing and started no daemon, so everything here is a Tauri
// command. Exactly two actions:
// - Start fresh: K5 starts on its own home; K2's stays K2's (the app
//   restarts, `k5_home_choose("fresh")`).
// - Switch from K2, with its ONE confirm:
//   - a Mac: K2's own switch (it opens; Touch ID or the login password
//     there), then this screen waits for K2's arm and runs the takeover;
//   - Linux: K5 takes over from its own app, so the one confirm is here:
//     the login password (never the vault password), handed to Rust once
//     and cleared, then the takeover.
//   When the switch is done the app starts again, now with its daemon.
import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Button, Input, Spinner, Surface } from '@/components/ui'
import { desktopOsFromNavigator } from '@/lib/desktop-chrome'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import DesktopChromeLeft from '@/components/TopBar/DesktopChromeLeft'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'
import { chooseHome, startK2Takeover, switchWait, type TakeoverAnswer } from '@/lib/k5-k2-import-apply'
import { F } from '@/lib/k5-first/words'

const MUTED = 'type-hint text-[var(--color-text-secondary)] leading-relaxed [text-wrap:pretty]'
/** How often the Mac wait asks whether K2 armed the switch. */
export const WAIT_POLL_MS = 3000

type Phase = 'choice' | 'password' | 'waiting' | 'working' | 'failed'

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

/** A finished switch's answer, or why not in plain words. */
function failWords(a: TakeoverAnswer): string {
  if (a.outcome === 'rolled-back') return F.rolledBack
  return a.detail.trim() || F.notDone
}

export default function K5FirstScreen(): React.JSX.Element {
  const os = desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator)
  const [phase, setPhase] = useState<Phase>('choice')
  const [note, setNote] = useState<string | null>(null)
  const [password, setPassword] = useState('')
  const since = useRef(0)

  /** The takeover, then the app starts again (or why not). */
  const takeOver = async (typed?: string): Promise<void> => {
    setPhase('working')
    setNote(null)
    try {
      const a = await startK2Takeover(typed)
      if (a.outcome === 'done' || a.outcome === 'already') {
        await invoke('restart_app')
        return
      }
      setNote(failWords(a))
      setPhase(a.outcome === 'nothing' ? 'choice' : 'failed')
    } catch (e) {
      // Linux: a wrong or missing password changes nothing; ask again.
      setNote(typeof e === 'string' && e.trim() ? e : F.notDone)
      setPhase(os === 'linux' ? 'password' : 'failed')
    }
  }

  const switchFromK2 = async (): Promise<void> => {
    setNote(null)
    if (os === 'linux') {
      setPhase('password')
      return
    }
    try {
      await chooseHome('switch')
    } catch (e) {
      setNote(typeof e === 'string' && e.trim() ? e : F.k2NotOpened)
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
      if (st.state === 'failed') {
        setNote(st.reason ? `${F.k2Failed} ${st.reason}` : F.k2Failed)
        setPhase('failed')
        return
      }
      if (st.state !== 'waiting') {
        setNote(F.k2Stopped)
        setPhase('choice')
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

  return (
    <div className="fixed inset-0 flex flex-col bg-[var(--color-bg)] text-[var(--color-text-primary)]" data-testid="k5-first-screen" data-phase={phase}>
      <Bar />
      <main className="flex flex-1 flex-col items-center justify-center gap-4 px-6 text-center">
        <h1 className="type-title text-[var(--color-text-primary)]">{F.title}</h1>
        {phase === 'choice' && (
          <>
            <p className="type-row max-w-md text-[var(--color-text-secondary)] [text-wrap:pretty]">{F.body}</p>
            <div className="flex items-center gap-2">
              <Button variant="quiet" size="md" onClick={() => void chooseHome('fresh')} data-testid="k5-first-fresh">
                {F.fresh}
              </Button>
              <Button variant="accent" size="md" onClick={() => void switchFromK2()} data-testid="k5-first-switch">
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
            <div className="flex justify-end gap-2">
              <Button
                variant="quiet"
                onClick={() => {
                  setPassword('')
                  setNote(null)
                  setPhase('choice')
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
          <div className="flex flex-col items-center gap-3" data-testid="k5-first-waiting">
            <p className="type-row max-w-md text-[var(--color-text-secondary)] [text-wrap:pretty]">{F.waitingInK2}</p>
            <Spinner className="h-4 w-4" />
            <Button variant="quiet" onClick={() => setPhase('choice')}>
              {F.cancel}
            </Button>
          </div>
        )}
        {phase === 'working' && (
          <div className="flex items-center gap-2" data-testid="k5-first-working">
            <Spinner className="h-4 w-4" />
            <span className={MUTED}>{F.working}</span>
          </div>
        )}
        {phase === 'failed' && (
          <Button variant="quiet" size="md" onClick={() => setPhase('choice')} data-testid="k5-first-back">
            {F.back}
          </Button>
        )}
        {note && (
          <p className={MUTED} role="status" data-testid="k5-first-note">
            {note}
          </p>
        )}
      </main>
    </div>
  )
}
