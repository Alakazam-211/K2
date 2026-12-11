import { useEffect, useRef, useCallback, useLayoutEffect, useState } from 'react'
import { FLOAT_CLEAR, floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { BetaTag, Tag } from '@/components/ui/Tag'
import { KeyCombo } from '@/components/KeySymbol'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { cssViewport } from '@/lib/app-zoom'
import {
  clientToCssPx,
  isSelectableItem,
  useContextMenuStore,
  type ContextMenuItemDef,
} from '../../stores/context-menu'
import { useTip } from '@/lib/tip'

/** Terminal's fill, edge and shadow, as classes so Frost can replace them
 *  (a style can't beat an inline style). The box is cut like K2's other
 *  menus in Terminal (`data-k2-chamfer="surface"`; its wrapper carries the
 *  drop shadow, `data-k2-chamfer-float`, since a box-shadow can't follow a
 *  cut) and Frost in Glass, as the shared row menu (OverflowMenu) is. Its
 *  rows sit --inset-menu in from the edge (MENU_LIST pads the box) and take
 *  the menu's shape when lit (MENU_ROW). */
const PANEL_CLASS =
  "bg-[var(--color-bg)] border border-[var(--color-border)] [box-shadow:0_4px_24px_rgba(0,0,0,0.5),0_1px_4px_rgba(0,0,0,0.3)] [font-family:var(--font-ui)]"

const PANEL_STYLE: React.CSSProperties = {
  minWidth: 180,
  maxWidth: 320,
  opacity: 1,
}

/** A flyout sits against the menu's edge, across the inset its parent row
 *  sits in from that edge, with its first row level with the parent row. */
const SUB_SIDE = 'calc(100% + var(--inset-menu))'
const SUB_EDGE = 'calc(-1 * var(--inset-menu))'

/** Keyboard can land on any pickable row and on a submenu parent. */
function isFocusable(item: ContextMenuItemDef): boolean {
  return isSelectableItem(item) || (Boolean(item.submenu) && item.enabled !== false)
}

/** A separator, heading or note: not a button. A style can restyle the
 *  separator line through --k2-menu-separator (Glass does). */
function StaticRow({ item, index }: { item: ContextMenuItemDef; index: number }): React.JSX.Element | null {
  if (item.type === 'separator') {
    return (
      <div
        key={item.id || `sep-${index}`}
        data-menu-separator=""
        style={{ height: 1, margin: '4px 6px', background: 'var(--k2-menu-separator, var(--color-border))' }}
      />
    )
  }
  if (item.type === 'heading') {
    return (
      <div
        role="presentation"
        data-context-menu-heading=""
        style={{
          padding: '6px 12px 2px',
          fontSize: '9px',
          letterSpacing: '0.06em',
          textTransform: 'uppercase',
          color: 'var(--color-text-muted)',
        }}
      >
        {item.label}
      </div>
    )
  }
  if (item.type === 'note') {
    return (
      <div
        role="note"
        style={{
          padding: '4px 12px',
          fontSize: '10px',
          lineHeight: 1.4,
          color: 'var(--color-text-muted)',
          whiteSpace: 'normal',
          maxWidth: 280,
        }}
      >
        {item.label}
      </div>
    )
  }
  return null
}

function RowButton({
  item,
  focused,
  open,
  onEnter,
  onLeave,
  onClick,
}: {
  item: ContextMenuItemDef
  focused: boolean
  open?: boolean
  onEnter: () => void
  onLeave: () => void
  onClick: () => void
}): React.JSX.Element {
  const tip = useTip()
  const isDisabled = item.enabled === false
  const looksDisabled = isDisabled || item.muted === true
  const hasSub = Boolean(item.submenu)
  return (
    <button
      type="button"
      title={tip(item.tooltip)}
      aria-disabled={isDisabled ? true : undefined}
      aria-haspopup={hasSub ? 'menu' : undefined}
      aria-expanded={hasSub ? Boolean(open) : undefined}
      aria-pressed={item.checked !== undefined ? item.checked : undefined}
      data-context-menu-item={item.id}
      {...MENU_ROW}
      // The lit row (pointer or arrow keys): its muted hint steps up to
      // secondary text on the band (globals.css, the hovered-row rule).
      data-highlighted={focused || open ? '' : undefined}
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 8,
        width: '100%',
        padding: '5px 12px',
        border: 'none',
        background: focused || open ? 'var(--color-overlay-soft-border)' : 'transparent',
        color: looksDisabled
          ? 'var(--color-text-muted)'
          : item.danger && (focused || open)
            ? 'var(--color-status-error-soft)'
            : 'var(--color-text-secondary)',
        fontSize: '12px',
        fontFamily: 'inherit',
        textAlign: 'left',
        cursor: isDisabled ? 'default' : 'pointer',
        opacity: looksDisabled ? 0.5 : 1,
        lineHeight: '1.4',
        whiteSpace: 'nowrap',
        overflow: 'hidden',
      }}
      onMouseEnter={() => {
        if (!isDisabled) onEnter()
      }}
      onMouseLeave={onLeave}
      onClick={(e) => {
        e.stopPropagation()
        if (!isDisabled) onClick()
      }}
      // A native-disabled button gets no hover in WebKit, so a row with a
      // tooltip stays enabled in the DOM (aria-disabled + the guards above).
      disabled={isDisabled && !item.tooltip}
    >
      {item.checked !== undefined && (
        <span
          aria-hidden
          style={{
            width: 12,
            height: 12,
            flexShrink: 0,
            display: 'inline-flex',
            alignItems: 'center',
            justifyContent: 'center',
            border: '1px solid var(--color-border)',
            background: item.checked ? 'var(--color-accent)' : 'transparent',
            color: item.checked ? 'var(--color-on-accent)' : 'transparent',
            fontSize: 9,
            lineHeight: 1,
          }}
        >
          {item.checked ? '✓' : ''}
        </span>
      )}
      {item.icon ? (
        <span
          aria-hidden
          style={{
            width: 14,
            height: 14,
            flexShrink: 0,
            display: 'inline-flex',
            alignItems: 'center',
            justifyContent: 'center',
          }}
        >
          {item.icon}
        </span>
      ) : null}
      <span style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>{item.label}</span>
      {item.hint ? (
        <span style={{ flexShrink: 0, marginLeft: 12, color: 'var(--color-text-muted)', fontSize: '10px' }}>
          {item.hint}
        </span>
      ) : item.shortcut ? (
        <span style={{ flexShrink: 0, marginLeft: 12, color: 'var(--color-text-muted)', fontSize: '10px' }}>
          <KeyCombo combo={item.shortcut} />
        </span>
      ) : null}
      {item.badge ? (
        /^beta$/i.test(item.badge) ? <BetaTag /> : <Tag tone="accent">{item.badge}</Tag>
      ) : null}
      {hasSub ? (
        <span aria-hidden style={{ flexShrink: 0, marginLeft: 8, color: 'var(--color-text-muted)', fontSize: '10px' }}>
          ▸
        </span>
      ) : null}
    </button>
  )
}

/** The rows beside a "▸" parent. Opens to the right, or to the left when
 *  the right edge would cut it off. Its lit row (`focused`) is the menu's:
 *  the pointer or the arrow keys move it. */
function Submenu({
  items,
  focused,
  setFocused,
  onPick,
}: {
  items: ContextMenuItemDef[]
  focused: number
  setFocused: React.Dispatch<React.SetStateAction<number>>
  onPick: (id: string) => void
}): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  // Its own box: a submenu that swings over the Browser page freezes it.
  useBrowserOverlay({ active: true, ref, kind: 'menu' })
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    // Both window px (rect and innerWidth/innerHeight), at any app zoom.
    const rect = el.getBoundingClientRect()
    if (rect.right > window.innerWidth) {
      el.style.left = 'auto'
      el.style.right = SUB_SIDE
    }
    if (rect.bottom > window.innerHeight) {
      el.style.top = 'auto'
      el.style.bottom = SUB_EDGE
    }
  }, [items])
  return (
    <div
      ref={ref}
      data-k2-chamfer-float="menu"
      style={{ position: 'absolute', left: SUB_SIDE, top: SUB_EDGE, zIndex: 1 }}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <div role="menu" data-context-submenu="" data-k2-chamfer="surface" {...floatMaterial('menu', 'frost')} {...MENU_LIST} className={PANEL_CLASS} style={PANEL_STYLE}>
      {items.map((item, i) =>
        item.type === 'separator' || item.type === 'heading' || item.type === 'note' ? (
          <StaticRow key={item.id || `sub-${i}`} item={item} index={i} />
        ) : (
          <RowButton
            key={item.id}
            item={item}
            focused={focused === i}
            onEnter={() => setFocused(i)}
            onLeave={() => setFocused((f) => (f === i ? -1 : f))}
            onClick={() => {
              if (isSelectableItem(item)) onPick(item.id)
            }}
          />
        ),
      )}
      </div>
    </div>
  )
}

export default function ContextMenu(): React.JSX.Element | null {
  const isOpen = useContextMenuStore((s) => s.isOpen)
  const x = useContextMenuStore((s) => s.x)
  const y = useContextMenuStore((s) => s.y)
  const items = useContextMenuStore((s) => s.items)
  const look = useContextMenuStore((s) => s.look)
  const bounds = useContextMenuStore((s) => s.bounds)
  const focusedIndex = useContextMenuStore((s) => s.focusedIndex)
  const close = useContextMenuStore((s) => s.close)
  const selectItem = useContextMenuStore((s) => s.selectItem)
  const setFocusedIndex = useContextMenuStore((s) => s.setFocusedIndex)
  const [openSub, setOpenSub] = useState<number | null>(null)
  /** The lit row in the open submenu (-1: none; the keys stay in the menu). */
  const [subFocus, setSubFocus] = useState(-1)

  const menuRef = useRef<HTMLDivElement>(null)

  // Only the menu's own box covers the Browser page (the backdrop is
  // invisible), so a menu on the far side leaves the page live.
  useBrowserOverlay({ active: isOpen, ref: menuRef, kind: 'menu' })

  useEffect(() => {
    setOpenSub(null)
    setSubFocus(-1)
  }, [isOpen, items])

  // Focusable (pickable or submenu parent) item indices
  const selectableIndices = items
    .map((item, i) => (isFocusable(item) ? i : -1))
    .filter((i) => i !== -1)

  // Position adjustment to keep menu within viewport.
  // Stored x/y are CSS px; gBCR and innerWidth are window px, so the
  // menu's size and the window are converted to CSS px (app zoom).
  const adjustedPosition = useCallback(() => {
    if (!menuRef.current) return { left: x, top: y }
    const rect = menuRef.current.getBoundingClientRect()
    const { width: vw, height: vh } = cssViewport()
    const width = clientToCssPx(rect.width)
    const height = clientToCssPx(rect.height)

    let left = x
    let top = y

    // A menu opened in a pane keeps inside it, where the pane is wide enough.
    if (bounds && bounds.right - bounds.left >= width) {
      if (left + width > bounds.right) left = bounds.right - width
      if (left < bounds.left) left = bounds.left
    }
    if (left + width > vw) {
      left = vw - width - 4
    }
    if (top + height > vh) {
      top = vh - height - 4
    }
    if (left < 0) left = 4
    if (top < 0) top = 4

    return { left, top }
  }, [x, y, bounds])

  // Keyboard navigation. A submenu: → or Enter on its row opens it and
  // lights its first row; ↑/↓ move inside it and Enter picks; ← or Esc close
  // only the submenu and light its row again.
  useEffect(() => {
    if (!isOpen) return

    const sub = openSub !== null ? (items[openSub]?.submenu ?? null) : null
    const subIndices = sub ? sub.map((item, i) => (isSelectableItem(item) ? i : -1)).filter((i) => i !== -1) : []

    const handleKeyDown = (e: KeyboardEvent): void => {
      const take = (): void => {
        e.preventDefault()
        e.stopPropagation()
      }
      if ((e.key === 'Escape' || e.key === 'ArrowLeft') && openSub !== null) {
        take()
        setFocusedIndex(openSub)
        setOpenSub(null)
        setSubFocus(-1)
        return
      }
      if (e.key === 'Escape') {
        take()
        close()
        return
      }

      if (sub && subFocus >= 0) {
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          take()
          if (subIndices.length === 0) return
          const at = subIndices.indexOf(subFocus)
          const next =
            e.key === 'ArrowDown'
              ? at < 0 || at >= subIndices.length - 1
                ? 0
                : at + 1
              : at <= 0
                ? subIndices.length - 1
                : at - 1
          setSubFocus(subIndices[next])
          return
        }
        if (e.key === 'Enter') {
          take()
          const item = sub[subFocus]
          if (item && isSelectableItem(item)) selectItem(item.id)
          return
        }
        if (e.key === 'ArrowRight') {
          take()
          return
        }
      }

      if (e.key === 'ArrowDown') {
        e.preventDefault()
        e.stopPropagation()
        const currentPos = selectableIndices.indexOf(focusedIndex)
        const nextPos =
          currentPos < 0 || currentPos >= selectableIndices.length - 1
            ? 0
            : currentPos + 1
        setFocusedIndex(selectableIndices[nextPos])
        return
      }

      if (e.key === 'ArrowUp') {
        e.preventDefault()
        e.stopPropagation()
        const currentPos = selectableIndices.indexOf(focusedIndex)
        const nextPos =
          currentPos <= 0
            ? selectableIndices.length - 1
            : currentPos - 1
        setFocusedIndex(selectableIndices[nextPos])
        return
      }

      if (e.key === 'Enter' || e.key === 'ArrowRight') {
        if (focusedIndex >= 0 && focusedIndex < items.length) {
          const item = items[focusedIndex]
          if (item.submenu && item.enabled !== false) {
            e.preventDefault()
            e.stopPropagation()
            setOpenSub(focusedIndex)
            setSubFocus(item.submenu.findIndex((s) => isSelectableItem(s)))
            return
          }
          if (e.key === 'Enter' && isSelectableItem(item)) {
            e.preventDefault()
            e.stopPropagation()
            selectItem(item.id)
          }
        }
        return
      }
    }

    window.addEventListener('keydown', handleKeyDown, true)
    return () => window.removeEventListener('keydown', handleKeyDown, true)
  }, [isOpen, focusedIndex, items, selectableIndices, close, selectItem, setFocusedIndex, openSub, subFocus])

  // Backup: window-level mousedown to catch clicks in drag regions
  // that the backdrop div might not receive
  useEffect(() => {
    if (!isOpen) return

    const handler = (e: MouseEvent): void => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        close()
      }
    }

    // Use a small delay so the opening right-click doesn't immediately close it
    const timer = setTimeout(() => {
      window.addEventListener('mousedown', handler, true)
    }, 50)

    return () => {
      clearTimeout(timer)
      window.removeEventListener('mousedown', handler, true)
    }
  }, [isOpen, close])

  // Reposition when menu mounts or items change
  useEffect(() => {
    if (!isOpen || !menuRef.current) return
    const { left, top } = adjustedPosition()
    menuRef.current.style.left = `${left}px`
    menuRef.current.style.top = `${top}px`
  }, [isOpen, items, adjustedPosition])

  if (!isOpen) return null

  return (
    <>
      {/* Invisible backdrop — click anywhere to dismiss */}
      <div
        data-context-backdrop=""
        style={{
          position: 'fixed',
          inset: 0,
          zIndex: 99998
        }}
        onMouseDown={(e) => {
          e.stopPropagation()
          close()
        }}
        onContextMenu={(e) => {
          e.preventDefault()
          e.stopPropagation()
          close()
        }}
      />
      <div
        ref={menuRef}
        data-k2-chamfer-float="menu"
        className="no-drag"
        style={{
          position: 'fixed',
          left: x,
          top: y,
          zIndex: 99999,
          animation: 'context-menu-fade-in 50ms ease-out',
        }}
      >
      <div data-context-menu="" data-k2-chamfer="surface" {...floatMaterial('menu', 'frost')} {...(look === 'clear' ? FLOAT_CLEAR : null)} {...MENU_LIST} className={PANEL_CLASS} style={PANEL_STYLE}>
        {items.map((item, index) => {
          if (item.type === 'separator' || item.type === 'heading' || item.type === 'note') {
            return <StaticRow key={item.id || `sep-${index}`} item={item} index={index} />
          }
          const row = (
            <RowButton
              key={item.submenu ? undefined : item.id}
              item={item}
              focused={focusedIndex === index}
              open={openSub === index}
              onEnter={() => {
                setFocusedIndex(index)
                if (openSub !== index) setSubFocus(-1)
                setOpenSub(item.submenu ? index : null)
              }}
              onLeave={() => {
                if (focusedIndex === index) setFocusedIndex(-1)
              }}
              onClick={() => {
                if (item.submenu) setOpenSub((cur) => (cur === index ? null : index))
                else selectItem(item.id)
              }}
            />
          )
          if (!item.submenu) return row
          return (
            <div key={item.id} style={{ position: 'relative' }}>
              {row}
              {openSub === index && <Submenu items={item.submenu} focused={subFocus} setFocused={setSubFocus} onPick={selectItem} />}
            </div>
          )
        })}
      </div>
      </div>
    </>
  )
}
