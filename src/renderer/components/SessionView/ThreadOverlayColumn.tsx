import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { measuredScale } from '@/lib/app-zoom'
import { SelectableRegion } from '@/components/common/SelectableText'
import { focusThreadComposeSlotTextarea } from '@/lib/workspace-switch-focus'
import { useSettingsStore } from '@/stores/settings'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { ThreadOverlayPane, threadZenScopeProps, type ThreadFill } from './ThreadOverlayPane'
import type { ThreadTurn } from './overlayThread'
import { ThreadComposeDrawerContext, type ThreadComposeDrawer } from './threadComposeDrawer'
import type { ThreadLead } from './threadReason'
import { ThreadEmptyStart, emptyStartPlace, sameEmptyStartPlace, type EmptyStartPlace } from './ThreadEmptyStart'
import { THREAD_FLOAT_INSET_VAR } from './threadFloats'
import { createThreadDockLine, measureThreadDock } from './threadDock'
import { threadDockOverlayPx, windowToCssPx } from './threadListFoot'
import { threadComposeCapWidth } from './threadTextWidth'
import { FOOTER_FADE_PX, FOOTER_FADE_TARGETS, ThreadFooterFade, threadFadeTop } from '@/components/Thread/ThreadZenKit'
import { ThreadDockContext } from '@/components/Thread/ThreadJumpPill'
import { ProgressiveHeaderBlur } from '@/components/ui'
import { useThreadComposeExtras } from './threadComposeExtras'
import {
  ThreadComposeDropContext,
  ThreadDropOverlay,
  useThreadComposeDropSlot,
  useThreadDropZone,
} from '@/components/Thread/threadDropZone'

/** The drift's length when the Style's `--motion-duration-slow` can't be read. */
export const EMPTY_START_DRIFT_FALLBACK_MS = 320
/** Past the drift's end before the column lets go of it (a frame or two). */
const EMPTY_START_DRIFT_SLACK_MS = 80

/** A CSS time (`320ms`, `0.3s`) in ms; null when it isn't one. */
export function cssTimeMs(raw: string): number | null {
  const m = /^\s*([\d.]+)\s*(ms|s)\s*$/.exec(raw)
  if (!m) return null
  const n = Number(m[1])
  if (!Number.isFinite(n)) return null
  return m[2] === 's' ? n * 1000 : n
}

/**
 * Thread list + Message-the-agent bar. The bar floats over the list's
 * bottom on a see-through fade (K2 Companion's footer fade): the list
 * fills the column and pads its bottom by the bar's measured height (in
 * CSS px, at any app zoom; threadListFoot), so messages scroll under the
 * bar and the newest rests right above it.
 *
 * The whole column takes a dropped file into the bar's attachments
 * (threadDropZone): the bar hands the column its own drop handler, and
 * `data-compose-drop-surface` is the hit region external-drop-router uses
 * for OS drops. No bar (or a bar that renders nothing): no drop.
 *
 * The column is a Zen Thread box (`data-k2-thread-zen` + the `--zen-*`
 * tokens from the app's Style), so the list and the bar share the Zen
 * Thread widget's look. While the bar shows, the activity drawer rides on
 * its top edge (the list hands the live turn up, the bar reads it from
 * `ThreadComposeDrawerContext`); without a bar the list draws it itself.
 *
 * `centreEmpty` (Thread view and split view's Thread column): a Thread that
 * has loaded and has nothing in it starts centred (ThreadEmptyStart), the
 * bar lifted by a transform under the agent's picture and name. On the
 * first message the transform goes back to none with a transition (the
 * Style's slow motion), so the bar slides down as one layer: nothing
 * re-mounts or re-lays out, and the field keeps its focus and caret.
 * Reduced motion: an instant switch.
 *
 * The Jump to bottom pill floats just above the bar's top: the root carries
 * the bar's dock (threadDock), re-measured as the bar resizes and as the
 * activity bar starts to slide out.
 */
export function ThreadOverlayColumn({
  addr,
  conversationId,
  active,
  composeBar,
  split,
  agentName,
  onStop,
  textCapPx = null,
  centreEmpty = false,
}: {
  addr: string
  conversationId: string | null
  active: boolean
  composeBar: ReactNode | null
  split?: boolean
  /** Shown in the empty state ("Message <name>. It reads this like a text."). */
  agentName?: string
  /** The working strip's Stop: Esc to this session's PTY. */
  onStop?: () => void
  /** Thread view's text limit (px); Split and Design leave it off. Caps the
   *  messages and the bar, centred. The fade stays full width. */
  textCapPx?: number | null
  /** An empty Thread starts centred, picture and name over the bar. */
  centreEmpty?: boolean
}): React.JSX.Element {
  const rootRef = useRef<HTMLDivElement>(null)
  const composeRef = useRef<HTMLDivElement>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const startRef = useRef<HTMLDivElement>(null)
  const [dock] = useState(createThreadDockLine)
  const [bottom, setBottom] = useState(0)
  /** The fade's top: just above the drawer's tab when it is out, else the
   *  field (measured with the bar, so it moves when they do). */
  const [fadeTop, setFadeTop] = useState<number | null>(null)
  const [turn, setTurn] = useState<ThreadTurn | null>(null)
  const hasCompose = composeBar != null
  // A bar that renders nothing (a view-only room, remote instruct off)
  // measures 0: the list keeps the drawer then.
  const composeShown = hasCompose && bottom > 0
  const editorFontSize = useSettingsStore((s) => s.editor.fontSize) || 13
  // A ticket's replies reach the agent's own session: its strip, not the
  // Thread's (threadComposeExtras).
  const composeExtras = useThreadComposeExtras()
  const turnOverride = composeExtras?.turn
  const headerBlur = composeExtras?.headerBlur
  const footInFlow = composeExtras?.footInFlow === true
  const drawerTurn = turnOverride !== undefined ? turnOverride : turn
  // thread-reasons-v1: the box is off while the Thread can't be read.
  const [unreadable, setUnreadable] = useState(false)
  const onReadFailed = useCallback((reason: string | null) => setUnreadable(reason !== null), [])
  // The lead agent's empty conversation: its intro rides the empty start.
  const [lead, setLead] = useState<ThreadLead | null>(null)
  const drawer = useMemo<ThreadComposeDrawer>(() => ({ turn: drawerTurn, onStop, unreadable }), [drawerTurn, onStop, unreadable])
  const reducedMotion = useReducedMotion()
  const { handler: dropHandler, slot: dropSlot } = useThreadComposeDropSlot()
  const drop = useThreadDropZone(rootRef, hasCompose ? dropHandler : null)

  // The empty start. `fill` from the list (before paint); `place` measured
  // here; `centred` only once it fits, so a loading or tiny column never
  // shows it.
  const [fill, setFill] = useState<ThreadFill>('loading')
  const onFill = useCallback((next: ThreadFill) => setFill(next), [])
  const startWanted = centreEmpty && composeShown && fill === 'empty'
  const [place, setPlace] = useState<EmptyStartPlace | null>(null)
  const centred = startWanted && place != null && place.fits
  // The drift is decided in render, in the same commit that drops the lift:
  // the transition and the new transform land in one style change.
  const [drawnCentred, setDrawnCentred] = useState(false)
  const [drifting, setDrifting] = useState(false)
  if (drawnCentred !== centred) {
    setDrawnCentred(centred)
    setDrifting(!centred && fill === 'some' && !reducedMotion)
  }
  const startDrawn = startWanted || drifting

  useLayoutEffect(() => {
    const el = composeRef.current
    if (!el || !hasCompose) {
      setBottom(0)
      dock.write(null)
      return
    }
    const measure = (): void => {
      // getBoundingClientRect is window px; the list pads in CSS px. Under
      // the app zoom they differ (threadListFoot): convert first.
      const scale = measuredScale()
      const slot = el.getBoundingClientRect()
      // A foot below the list: the pill rides the list's own foot.
      const nextDock = footInFlow ? null : measureThreadDock(el)
      // Everything that can sit on the box is in the bar's flow, so its
      // coming and going (and the drawer growing) resizes the slot: this
      // one observer re-measures it. Every read first, then the writes: a
      // write between two reads would lay the page out again in between.
      const tops = FOOTER_FADE_TARGETS.flatMap((sel) => {
        const node = el.querySelector(sel)
        return node ? [node.getBoundingClientRect().top] : []
      })
      const top = threadFadeTop(slot.top, tops)
      dock.write(nextDock)
      // The whole dock over the list's foot: the slot, and the band where
      // it reaches above the slot (threadDockOverlayPx).
      setBottom(windowToCssPx(threadDockOverlayPx(slot.height, top ?? -FOOTER_FADE_PX * scale, !footInFlow), scale))
      setFadeTop(top == null ? null : Math.round(top / scale))
    }
    measure()
    // A resize lands in the same frame: the list's new padding and its
    // re-pin (when it follows the newest message) paint with the bigger
    // box, so a growing draft never covers the last line for a frame.
    const remeasure = (): void => flushSync(measure)
    // The activity bar keeps its room while it slides out: its phase
    // turning to "out" is when the pill starts down with it.
    const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver(remeasure)
    mo?.observe(el, { subtree: true, attributes: true, attributeFilter: ['data-phase'] })
    if (typeof ResizeObserver === 'undefined') return () => mo?.disconnect()
    const ro = new ResizeObserver(remeasure)
    ro.observe(el)
    return () => {
      ro.disconnect()
      mo?.disconnect()
    }
  }, [hasCompose, footInFlow, dock])

  // Place the group: the column, the bar and the picture-and-name, each
  // by its layout size (a transform doesn't change it), so lifting the bar
  // can't feed back into the measure.
  useLayoutEffect(() => {
    if (!startWanted) return
    const root = rootRef.current
    const box = boxRef.current
    const start = startRef.current
    if (!root || !box || !start) return
    const measure = (): void => {
      const inset = Number.parseFloat(getComputedStyle(root).getPropertyValue(THREAD_FLOAT_INSET_VAR)) || 0
      const next = emptyStartPlace({
        width: root.clientWidth,
        height: root.clientHeight,
        inset,
        box: box.offsetHeight,
        hero: start.offsetHeight,
      })
      setPlace((prev) => (sameEmptyStartPlace(prev, next) ? prev : next))
    }
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(measure)
    ro.observe(root)
    ro.observe(box)
    ro.observe(start)
    return () => ro.disconnect()
  }, [startWanted, bottom])

  // The drift ends with the Style's slow motion (the bar's transition).
  useEffect(() => {
    if (!drifting) return
    const root = rootRef.current
    const ms = (root && cssTimeMs(getComputedStyle(root).getPropertyValue('--motion-duration-slow'))) ?? EMPTY_START_DRIFT_FALLBACK_MS
    const id = setTimeout(() => setDrifting(false), ms + EMPTY_START_DRIFT_SLACK_MS)
    return () => clearTimeout(id)
  }, [drifting])

  const lift = centred && place ? place.lift : 0
  const capWidth = threadComposeCapWidth(textCapPx)
  const scope = threadZenScopeProps(editorFontSize)
  return (
    <div
      ref={rootRef}
      className={
        split
          ? 'relative flex-1 min-w-0 min-h-0 overflow-hidden border-l border-[var(--color-border)]'
          : 'relative flex-1 min-w-0 min-h-0 overflow-hidden'
      }
      data-testid="agent-session-thread"
      data-band-ground=""
      data-compose-drop-surface="thread"
      data-thread-centred={centred ? '' : undefined}
      data-thread-drift={drifting ? '' : undefined}
      data-thread-drop-over={drop.over ? '' : undefined}
      {...scope}
      {...drop.handlers}
    >
      <div
        className="absolute inset-0 overflow-hidden flex flex-col"
        data-testid="agent-session-thread-list-slot"
        // A foot below the list: the list ends where the foot starts.
        style={footInFlow && composeShown ? { bottom } : undefined}
      >
        <ProgressiveHeaderBlur variant={headerBlur} />
        <SelectableRegion className="h-full min-h-0 flex flex-col overflow-hidden">
          <ThreadDockContext.Provider value={dock}>
            <ThreadOverlayPane
              addr={addr}
              conversationId={conversationId}
              active={active}
              agentName={agentName}
              onStop={onStop}
              onTurn={composeShown ? setTurn : undefined}
              bottomInset={composeShown && !footInFlow ? bottom : 0}
              textCapPx={textCapPx}
              onFill={centreEmpty ? onFill : undefined}
              emptyLine={!centred}
              onReadFailed={onReadFailed}
              onLead={setLead}
            />
          </ThreadDockContext.Provider>
        </SelectableRegion>
      </div>
      {startDrawn ? (
        <ThreadEmptyStart
          ref={startRef}
          name={agentName?.trim() || addr}
          addr={addr}
          top={place?.fits ? place.top : 0}
          small={place?.small ?? false}
          shown={centred}
          maxWidth={capWidth}
          lead={lead}
        />
      ) : null}
      {hasCompose ? (
        <div
          ref={composeRef}
          className="absolute left-0 right-0 bottom-0"
          data-testid="agent-session-thread-compose-slot"
          data-thread-compose-slot=""
          data-thread-foot-in-flow={footInFlow ? '' : undefined}
          style={lift > 0 ? { transform: `translateY(${-lift}px)` } : undefined}
          onMouseDown={(e) => {
            focusThreadComposeSlotTextarea(e.currentTarget, e.target)
          }}
        >
          {composeShown && !footInFlow ? <ThreadFooterFade top={fadeTop} /> : null}
          <div
            ref={boxRef}
            className="relative"
            data-testid="agent-session-thread-compose-box"
            style={
              capWidth != null
                ? {
                    zIndex: 1,
                    width: '100%',
                    // The bar pads by --zen-gap, as the list does: its field
                    // lines up with the messages at the same limit.
                    maxWidth: capWidth,
                    marginInline: 'auto',
                  }
                : { zIndex: 1 }
            }
          >
            <ThreadComposeDrawerContext.Provider value={drawer}>
              <ThreadComposeDropContext.Provider value={dropSlot}>{composeBar}</ThreadComposeDropContext.Provider>
            </ThreadComposeDrawerContext.Provider>
          </div>
        </div>
      ) : null}
      <ThreadDropOverlay shown={drop.over} />
    </div>
  )
}
