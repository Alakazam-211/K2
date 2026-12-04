// A wake-when heartbeat's extra lines (K2 Design, jobs-beside-heartbeats §4):
// "When `<command>` finds something" under the schedule, and a status line
// that speaks for the heartbeat and its check, in the design's words. Shared
// by the drawer's heartbeat row and Settings → Logs → Heartbeats. The When
// line opens the heartbeat's sheet (its Check block); "View log" opens it
// on the failed check's log. While the check runs, the status line shows
// the live heartbeat's spinner and "Checking now…".

import { JobGlyph } from '@/components/Jobs/JobGlyph'
import { useNow } from '@/components/Jobs/useNow'
import { checkJobName, isMissing, wakeWhenStatus, type HeartbeatWhen, type HeartbeatWhenMissing, type WhenTone } from '@/lib/heartbeat-when'
import { useTip } from '@/lib/tip'

const TONE: Record<WhenTone, string> = {
  ok: 'text-[var(--color-status-ok-soft)]',
  warn: 'text-[var(--color-status-warn-amber-soft)]',
  muted: 'text-[var(--color-text-muted)]',
  plain: 'text-[var(--color-text-secondary)]',
}

const LINK = 'relative underline underline-offset-2 text-[var(--color-accent-text)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer outline-none'

export function WakeWhenLines({
  when,
  heartbeat,
  enabled,
  size,
  onOpen,
  onEditInstructions,
}: {
  when: HeartbeatWhen | HeartbeatWhenMissing
  /** The heartbeat's name (the missing job's name). */
  heartbeat: string
  /** Off: the caller shows its own paused line, so no status here. */
  enabled: boolean
  /** The drawer's 9px rows or Settings' hint lines. */
  size: 'drawer' | 'settings'
  /** Open the heartbeat's sheet, on this check run's log when given. */
  onOpen?: (runId: string | null) => void
  /** Held for want of instructions: the existing Edit instructions. */
  onEditInstructions?: () => void
}): React.JSX.Element {
  const tip = useTip()
  const now = useNow(false)
  const text = size === 'drawer' ? 'text-[9px]' : 'type-hint'
  const stop = (e: React.SyntheticEvent): void => e.stopPropagation()

  if (isMissing(when)) {
    return (
      <div className={`${text} pt-0.5 flex items-start gap-1 min-w-0`} data-heartbeat-when-status="warn">
        <span className="flex-shrink-0 flex items-center h-[1lh]">
          <JobGlyph kind="fail" size={size === 'drawer' ? 11 : 13} />
        </span>
        <span className={`min-w-0 ${TONE.warn}`}>
          Its check job (<span className="font-mono">{checkJobName(heartbeat)}</span>) is missing.
        </span>
      </div>
    )
  }

  const st = enabled ? wakeWhenStatus(when, now) : null
  const command = <span className="font-mono text-[var(--color-text-primary)] break-all">{when.command}</span>
  return (
    <>
      <div className={`${text} pt-0.5 text-[var(--color-text-secondary)] min-w-0`} data-heartbeat-when="">
        {onOpen ? (
          <button
            type="button"
            data-k2-focus=""
            onClick={(e) => {
              stop(e)
              onOpen(null)
            }}
            onKeyDown={stop}
            aria-label={`Details for ${heartbeat}`}
            title={tip('Open its check')}
            className="relative text-left no-drag cursor-pointer outline-none underline-offset-2 hover:underline hover:text-[var(--color-text-primary)]"
          >
            When {command} finds something
          </button>
        ) : (
          <>When {command} finds something</>
        )}
      </div>
      {st && (
        <div className={`${text} pt-0.5 flex items-start gap-1 min-w-0`} data-heartbeat-when-status={st.tone}>
          {st.checking && (
            <span className="flex-shrink-0 flex items-center h-[1lh]">
              {/* The live heartbeat's spinner. */}
              <span aria-hidden="true" data-heartbeat-when-checking="" className="braille-spinner text-[10px] text-[var(--color-accent)]" />
            </span>
          )}
          {(st.tone === 'warn' || st.tone === 'ok') && (
            <span className="flex-shrink-0 flex items-center h-[1lh]">
              <JobGlyph kind={st.tone === 'warn' ? 'fail' : 'ok'} size={size === 'drawer' ? 11 : 13} />
            </span>
          )}
          <span className="min-w-0">
            <span className={TONE[st.tone]}>{st.lead}</span>
            {st.editInstructions && onEditInstructions && (
              <>
                {' '}
                <button
                  type="button"
                  data-k2-focus=""
                  className={LINK}
                  onClick={(e) => {
                    stop(e)
                    onEditInstructions()
                  }}
                  onKeyDown={stop}
                >
                  Edit its instructions
                </button>
                .
              </>
            )}
            {st.rest && <span className="text-[var(--color-text-muted)]"> · {st.rest}</span>}
            {st.viewLog && onOpen && (
              <>
                <span className="text-[var(--color-text-muted)]"> · </span>
                <button
                  type="button"
                  data-k2-focus=""
                  className={LINK}
                  onClick={(e) => {
                    stop(e)
                    onOpen(when.lastCheck?.runId ?? null)
                  }}
                  onKeyDown={stop}
                >
                  View log
                </button>
              </>
            )}
          </span>
        </div>
      )}
    </>
  )
}
