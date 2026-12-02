// The Files drawer's scrolling list: only the rows on screen are drawn, plus
// a few above and below, between two spacers that stand in for the rest
// (the outliner's pattern, with rows kept in the page's flow so they look
// exactly as before). An open node_modules is thousands of rows; a file
// batch, a click or a scroll now touches a screenful.
//
// Each kind of row is measured once as it first shows, so the spacers match
// the real rows in either style. The row that has focus stays drawn when it
// scrolls away, so the drawer's keys (copy, delete, rename) keep working.
// Up and Down move between rows, Left and Right close and open folders.

import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useFileSelectionStore } from '@/stores/file-selection'
import { isEditableTarget } from '@/lib/editable-target'
import { perfCount } from '@/lib/perf/perf-count'
import { rowElement } from './TreeRow'
import { useTreeActions } from './treeView'
import type { FlatRow } from './flatTree'

type Kind = FlatRow['t']

/** Row heights until a row of that kind has been measured. */
export const DEFAULT_ROW_HEIGHTS: Readonly<Record<Kind, number>> = { entry: 22.25, new: 22.25, loading: 24, empty: 24 }
const OVERSCAN = 8
/** Before the scroller has a height (the first frame), draw this much. */
const FALLBACK_VIEW = 800

/** Smallest i with o[i + 1] > y (the first row whose bottom is below y). */
function firstEndingAfter(o: Float64Array, n: number, y: number): number {
  let lo = 0
  let hi = n
  while (lo < hi) {
    const mid = (lo + hi) >> 1
    if (o[mid + 1] > y) hi = mid
    else lo = mid + 1
  }
  return lo
}

/** Smallest i with o[i] >= y (the first row starting at or below y). */
function firstStartingAt(o: Float64Array, n: number, y: number): number {
  let lo = 0
  let hi = n
  while (lo < hi) {
    const mid = (lo + hi) >> 1
    if (o[mid] >= y) hi = mid
    else lo = mid + 1
  }
  return lo
}

interface TreeRowsProps {
  rows: FlatRow[]
  rootPath: string
  rootName: string
  /** Scroll this row into view once per `n` (a Thread folder link). */
  reveal: { path: string; n: number } | null
}

export const TreeRows = memo(function TreeRows({ rows, rootPath, rootName, reveal }: TreeRowsProps): React.JSX.Element {
  const actions = useTreeActions()
  const scroller = useRef<HTMLDivElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const [top, setTop] = useState(0)
  const [viewH, setViewH] = useState(0)
  const [heights, setHeights] = useState<Record<Kind, number>>(DEFAULT_ROW_HEIGHTS)
  const measured = useRef(new Set<Kind>())
  // The row holding focus, kept drawn; and one to focus after the next commit.
  const [focusKey, setFocusKey] = useState<string | null>(null)
  const focusNext = useRef<string | null>(null)

  const offsets = useMemo(() => {
    const o = new Float64Array(rows.length + 1)
    for (let i = 0; i < rows.length; i++) o[i + 1] = o[i] + heights[rows[i].t]
    return o
  }, [rows, heights])

  // Follow the scroll (at most once a frame) and the scroller's height.
  useEffect(() => {
    const el = scroller.current
    if (!el) return
    let raf = 0
    const onScroll = (): void => {
      if (raf) return
      raf = requestAnimationFrame(() => {
        raf = 0
        setTop(el.scrollTop)
      })
    }
    const onResize = (): void => {
      measured.current.clear()
      setViewH(el.clientHeight)
    }
    onResize()
    el.addEventListener('scroll', onScroll, { passive: true })
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(onResize)
    ro?.observe(el)
    void document.fonts?.ready.then(() => measured.current.clear())
    return () => {
      el.removeEventListener('scroll', onScroll)
      cancelAnimationFrame(raf)
      ro?.disconnect()
    }
  }, [])

  // After each commit: measure any kind of row not measured yet, and move
  // focus to the row the keys just moved to.
  useLayoutEffect(() => {
    perfCount('filetree.commit')
    const box = list.current
    if (!box) return
    let next: Record<Kind, number> | null = null
    const want = focusNext.current
    for (const el of Array.from(box.children) as HTMLElement[]) {
      const kind = el.dataset.rowKind as Kind | undefined
      if (kind && !measured.current.has(kind)) {
        const h = el.getBoundingClientRect().height
        if (h > 0) {
          measured.current.add(kind)
          if (Math.abs(h - heights[kind]) > 0.01) next = { ...(next ?? heights), [kind]: h }
        }
      }
      if (want && el.dataset.rowKey === want) {
        focusNext.current = null
        el.focus({ preventScroll: true })
      }
    }
    if (next) setHeights(next)
  })

  /** Scroll row `i` just into view (the nearest edge), like scrollIntoView. */
  const bringIntoView = (i: number): void => {
    const el = scroller.current
    if (!el) return
    const h = el.clientHeight || FALLBACK_VIEW
    if (offsets[i] < el.scrollTop) el.scrollTop = offsets[i]
    else if (offsets[i + 1] > el.scrollTop + h) el.scrollTop = offsets[i + 1] - h
    setTop(el.scrollTop)
  }

  // A Thread folder link: once its row exists, scroll it into view.
  const revealed = useRef(0)
  useLayoutEffect(() => {
    if (!reveal || revealed.current === reveal.n) return
    const i = rows.findIndex((r) => r.t === 'entry' && r.key === reveal.path)
    if (i < 0) return
    revealed.current = reveal.n
    bringIntoView(i)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reveal, rows, offsets])

  const go = (i: number): void => {
    const r = rows[i]
    if (!r || r.t !== 'entry') return
    useFileSelectionStore.getState().select(r.key)
    bringIntoView(i)
    focusNext.current = r.key
    setFocusKey(r.key)
  }

  const onKeyDown = (e: React.KeyboardEvent): void => {
    if (!['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight'].includes(e.key)) return
    if (e.metaKey || e.altKey || e.ctrlKey || e.shiftKey || isEditableTarget(e.target)) return
    const key = (e.target as HTMLElement).closest?.('[data-row-key]')?.getAttribute('data-row-key')
    const i = rows.findIndex((r) => r.t === 'entry' && r.key === key)
    if (i < 0) return
    e.preventDefault()
    const r = rows[i] as Extract<FlatRow, { t: 'entry' }>
    const open = r.entry.isDirectory && (rows[i + 1]?.depth ?? -1) > r.depth
    const step = (from: number, d: 1 | -1, ok: (x: FlatRow) => boolean = () => true): number => {
      for (let j = from + d; j >= 0 && j < rows.length; j += d) if (rows[j].t === 'entry' && ok(rows[j])) return j
      return -1
    }
    if (e.key === 'ArrowDown') go(step(i, 1))
    else if (e.key === 'ArrowUp') go(step(i, -1))
    else if (e.key === 'ArrowRight') {
      if (r.entry.isDirectory && !open) actions.onToggleDir(r.key)
      else if (open) go(step(i, 1))
    } else if (open) actions.onToggleDir(r.key)
    else go(step(i, -1, (x) => x.depth < r.depth))
  }

  const onFocus = (e: React.FocusEvent): void => {
    const key = (e.target as HTMLElement).closest?.('[data-row-key]')?.getAttribute('data-row-key') ?? null
    if (key && key !== focusKey) setFocusKey(key)
  }
  const onBlur = (e: React.FocusEvent): void => {
    // Focus left the list for something else (not the window losing focus).
    const to = e.relatedTarget as Node | null
    if (to && !list.current?.contains(to)) setFocusKey(null)
  }

  // The window: rows on screen plus overscan, and the focused row if apart.
  const n = rows.length
  const vh = viewH || FALLBACK_VIEW
  const a = Math.max(0, firstEndingAfter(offsets, n, top) - OVERSCAN)
  const b = Math.min(n, firstStartingAt(offsets, n, top + vh) + OVERSCAN)
  const f = focusKey == null ? -1 : rows.findIndex((r) => r.key === focusKey)
  const gap = (key: string, from: number, to: number): React.JSX.Element => (
    <div key={key} aria-hidden="true" style={{ height: offsets[to] - offsets[from] }} />
  )
  const parts: React.JSX.Element[] = []
  if (f >= 0 && f < a) {
    parts.push(gap('gap-top', 0, f), rowElement(rows[f]), gap('gap-mid', f + 1, a))
    for (let i = a; i < b; i++) parts.push(rowElement(rows[i]))
    parts.push(gap('gap-end', b, n))
  } else if (f >= b) {
    parts.push(gap('gap-top', 0, a))
    for (let i = a; i < b; i++) parts.push(rowElement(rows[i]))
    parts.push(gap('gap-mid', b, f), rowElement(rows[f]), gap('gap-end', f + 1, n))
  } else {
    parts.push(gap('gap-top', 0, a))
    for (let i = a; i < b; i++) parts.push(rowElement(rows[i]))
    parts.push(gap('gap-end', b, n))
  }

  return (
    <div
      ref={scroller}
      className="flex-1 overflow-y-auto overflow-x-hidden px-1 pb-2"
      data-path={rootPath}
      data-is-directory="true"
      data-file-tree-scroll=""
      onContextMenu={(e) => {
        // Right-click on empty space → context menu for root
        if ((e.target as HTMLElement).closest('[data-path]') === e.currentTarget) {
          actions.onContextMenu(e, { name: rootName, path: rootPath, isDirectory: true, size: 0, modifiedAt: 0 })
        }
      }}
    >
      <div ref={list} data-rows={n} onKeyDown={onKeyDown} onFocus={onFocus} onBlur={onBlur}>
        {parts}
      </div>
    </div>
  )
})
