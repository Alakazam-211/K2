// The call full screen, inside K2's window (never the OS's full screen, which
// is the call window's own): the call covers the whole window under the top
// bar, to the window's own inset, opaque, so nothing of the page shows round
// it or through it. Its top edge is the top bar's bottom edge; the top bar
// stays in view, dimmed by the scrim. With a screen
// share, the share is in the middle and the people in a column of smaller
// tiles on the left (CallStage); with none, the grid. The call's controls
// (mute, deafen, camera, share, leave) sit along its bottom.
//
// Exit full screen (top right), a click on the dimmed top bar, or Esc put it
// back as it was: the stage, or the slim bar (Esc on a zoomed-in share takes
// it back to fit first). Focus moves to Exit full screen on open, stays in
// the view while it's open, and goes back to the Full screen button on exit.
//
// Mounted while the call has video; it draws only while open, and its going
// (the video stopped, the call ended) closes it.

import { useEffect, useRef } from 'react'
import { createPortal } from 'react-dom'
import { Button } from '@/components/ui/Button'
import { DialogScrim } from '@/components/ui/Dialog'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { Surface } from '@/components/ui/Surface'
import { ExpandIcon } from '@/components/icons/K2Icons'
import { CALL_EXPANDED_Z } from '@/lib/overlay-layers'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { returnFocusAfterShrink, shrinkCall, useCallExpand } from '@/stores/call-expand'
import type { VideoController } from '@/stores/video-core'
import type { VoiceCall } from '@/stores/voice-core'
import CallControls, { type CallControlsProps } from './CallControls'
import CallStage from './CallStage'
import { CallRecordingBadge } from './RecordingBadge'
import { PopOutButton } from './CallViewButtons'
import { useCallDuration } from './callHooks'
import { ScreenPicker, VideoNoticeLine } from './VideoControls'
import { callTitle } from '@/lib/home-chat/call-names'

export interface CallExpandedProps {
  call: VoiceCall
  video: VideoController
  actions: CallControlsProps['actions']
  /** The wave button (CallControls), with the native engine. */
  noiseRemoval?: boolean | null
}

/** Where it draws: the window under the top bar, to the window's inset (0 in
 *  Terminal, the panes' edge in Glass). */
const FULL_SCREEN_AREA = {
  top: `calc(var(--inset-window) + ${TOPBAR_HEIGHT_CSS})`,
  left: 'var(--inset-window)',
  right: 'var(--inset-window)',
  bottom: 'var(--inset-window)',
} as const

const FOCUSABLE = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])'

/** Tab and Shift+Tab go round the view, never out to the page under it. */
function keepFocusIn(e: React.KeyboardEvent<HTMLElement>): void {
  if (e.key !== 'Tab') return
  const all = [...e.currentTarget.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((el) => !el.closest('[aria-hidden="true"]'))
  if (all.length === 0) return
  const first = all[0]
  const last = all[all.length - 1]
  const at = document.activeElement
  if (e.shiftKey && (at === first || !e.currentTarget.contains(at))) {
    e.preventDefault()
    last.focus()
  } else if (!e.shiftKey && at === last) {
    e.preventDefault()
    first.focus()
  }
}

function View({ call, video, actions, noiseRemoval }: CallExpandedProps): React.JSX.Element {
  const time = useCallDuration(call.connectedAt)
  const shrinkRef = useRef<HTMLButtonElement>(null)
  const viewRef = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: true, ref: viewRef, kind: 'modal' })
  useEffect(() => {
    shrinkRef.current?.focus()
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return
      // A zoomed-in share with focus takes this Esc back to fit (TileZoom);
      // the next one shrinks.
      if (e.target instanceof Element && e.target.closest('[data-testid="video-tile"][data-zoomed="true"]')) return
      // Only this: not a drawer or a dialog under the view too.
      e.preventDefault()
      e.stopPropagation()
      shrinkCall()
    }
    window.addEventListener('keydown', onKey, true)
    return () => {
      window.removeEventListener('keydown', onKey, true)
      // The stage or the slim bar is drawn again by now: its Full screen button
      // takes focus back.
      returnFocusAfterShrink()
    }
  }, [])
  return (
    <>
      <DialogScrim zIndex={CALL_EXPANDED_Z} data-testid="call-expanded-scrim" onClick={() => shrinkCall()} style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties} />
      <div
        ref={viewRef}
        role="dialog"
        aria-modal
        aria-label={`${callTitle(call)}, full screen`}
        data-testid="call-expanded"
        className="no-drag fixed flex flex-col overflow-hidden rounded-[var(--radius-box)] bg-[var(--color-bg)]"
        style={{ ...FULL_SCREEN_AREA, zIndex: CALL_EXPANDED_Z + 1, WebkitAppRegion: 'no-drag' } as React.CSSProperties}
        onKeyDown={keepFocusIn}
      >
        <header className="flex flex-shrink-0 items-center gap-2 border-b border-[var(--color-border)] px-3 py-2">
          <span data-testid="call-expanded-title" className="min-w-0 truncate text-[12px] text-[var(--color-text-primary)]">
            {callTitle(call)}
          </span>
          <CallRecordingBadge call={call} testId="call-expanded-recording" />
          <span className="flex-1" />
          {time ? (
            <span data-testid="call-expanded-duration" className="text-[11px] tabular-nums text-[var(--color-text-secondary)]">
              {time}
            </span>
          ) : null}
          <PopOutButton testId="call-expanded-popout" />
          <Button ref={shrinkRef} variant="quiet" data-testid="call-expanded-exit" title="Exit full screen (Esc)" className="flex items-center gap-1.5" onClick={() => shrinkCall()}>
            <ExpandIcon shrink size={13} />
            Exit full screen
          </Button>
        </header>
        <CallStage ctl={video} people={call.participants} callId={call.callId} className="flex-1" />
        <footer data-testid="call-expanded-controls" className="flex flex-shrink-0 flex-col items-center gap-1 px-3 pb-3 pt-1">
          <Surface role2="elevated" chamfer data-call-bar="full" data-material="frost" data-frost-shape="pill" data-frost-static="" className="flex items-center px-2 py-1.5">
            <CallControls variant="overlay" call={call} actions={actions} video={video} noiseRemoval={noiseRemoval} />
          </Surface>
          <ScreenPicker ctl={video} />
          <VideoNoticeLine ctl={video} noticeOnly />
        </footer>
      </div>
    </>
  )
}

/** Mounted while the call has video; draws only while full screen is open. */
export default function CallExpanded(props: CallExpandedProps): React.JSX.Element | null {
  const expanded = useCallExpand((s) => s.expanded)
  // The video stopped or the call ended: full screen closes with it.
  useEffect(() => () => shrinkCall(), [])
  if (!expanded || typeof document === 'undefined') return null
  return createPortal(<View {...props} />, document.body)
}
