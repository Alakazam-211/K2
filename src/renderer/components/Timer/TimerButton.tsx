import { useState, useEffect } from 'react'
import { useTimerStore, getElapsedMs, formatElapsed } from '@/stores/timer'
import { ClockIcon, TOP_BAR_ICON_ACTIVE_CLASS, TOP_BAR_ICON_REST_CLASS } from '@/components/icons/K2Icons'
import { useNavServerName } from '@/components/TopBar/nav-server-name'
import { useTip } from '@/lib/tip'

export default function TimerButton(): React.JSX.Element | null {
  const tip = useTip()
  const status = useTimerStore((s) => s.status)
  const visible = useTimerStore((s) => s.visible)
  const pausedElapsed = useTimerStore((s) => s.pausedElapsed)
  const resumeTime = useTimerStore((s) => s.resumeTime)
  const startTimer = useTimerStore((s) => s.startTimer)
  const pauseTimer = useTimerStore((s) => s.pauseTimer)
  const resumeTimer = useTimerStore((s) => s.resumeTimer)
  const stopTimer = useTimerStore((s) => s.stopTimer)
  const showMemoDialog = useTimerStore((s) => s.showMemoDialog)

  // Re-render every second when running
  const [, setTick] = useState(0)
  // The Home | Server bar (switch off by default) names the server the
  // timer's entries are kept on: always the window's.
  const keptOn = useNavServerName(null)
  const titled = (t: string): string => (keptOn ? `${t} (kept on ${keptOn})` : t)
  useEffect(() => {
    if (status !== 'running') return
    const interval = setInterval(() => setTick((t) => t + 1), 1000)
    return () => clearInterval(interval)
  }, [status])

  if (!visible) return null

  // Timer is stopped and waiting for memo — hide controls
  // (the MemoDialog handles the rest of the flow)
  if (showMemoDialog) return null

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const noDrag = { WebkitAppRegion: 'no-drag' } as any

  const btnClass =
    'flex h-6 items-center justify-center transition-colors'

  // Idle state: single start button (clock icon) — starts the stopwatch
  if (status === 'idle') {
    return (
      <div className="flex items-center no-drag">
        <button
          onClick={startTimer}
          className={`${btnClass} w-5 ${TOP_BAR_ICON_REST_CLASS}`}
          style={noDrag}
          aria-label={titled('Start stopwatch')}
          title={tip(titled('Start stopwatch'))}
        >
          {/* Icon style A3: Lucide `clock`, squared. */}
          <ClockIcon className="flex-shrink-0" />
        </button>
      </div>
    )
  }

  // Running or paused: show controls + elapsed readout
  const displayMs = getElapsedMs({ status, pausedElapsed, resumeTime })
  const displayText = formatElapsed(displayMs)

  return (
    <div className="flex items-center gap-0.5 no-drag">
      {/* Pause / Resume */}
      {status === 'running' ? (
        <button
          onClick={pauseTimer}
          data-timer-active="true"
          className={`${btnClass} w-5 ${TOP_BAR_ICON_ACTIVE_CLASS}`}
          style={noDrag}
          aria-label={titled('Pause timer')}
          title={tip(titled('Pause timer'))}
        >
          <svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" stroke="none">
            <rect x="5" y="3" width="4" height="18" rx="1" />
            <rect x="15" y="3" width="4" height="18" rx="1" />
          </svg>
        </button>
      ) : (
        <button
          onClick={resumeTimer}
          className={`${btnClass} w-5 ${TOP_BAR_ICON_REST_CLASS}`}
          style={noDrag}
          aria-label={titled('Resume timer')}
          title={tip(titled('Resume timer'))}
        >
          <svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" stroke="none">
            <polygon points="5,3 19,12 5,21" />
          </svg>
        </button>
      )}

      {/* Stop */}
      <button
        onClick={stopTimer}
        className={`${btnClass} w-5 text-[var(--color-status-error-soft)] hover:text-[var(--color-status-error-bright)]`}
        style={noDrag}
        aria-label={titled('Stop timer')}
        title={tip(titled('Stop timer'))}
      >
        <svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" stroke="none">
          <rect x="4" y="4" width="16" height="16" rx="2" />
        </svg>
      </button>

      {/* Elapsed display (running: the active icon colour) */}
      <span
        data-testid="timer-elapsed"
        className={`text-[11px] font-mono tabular-nums px-1 select-none ${
          status === 'paused'
            ? 'text-[var(--color-text-muted)] animate-pulse'
            : 'text-[var(--color-text-primary)]'
        }`}
      >
        {displayText}
      </span>
    </div>
  )
}
