import { useEffect, useState, useRef, useCallback, useLayoutEffect } from 'react'
import { createPortal } from 'react-dom'
import { menuLayerForTrigger } from '@/components/Settings/controls/SettingControls'
import { usePresetsStore } from '@/stores/presets'
import { showContextMenu } from '@/lib/context-menu'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { useRoom } from '@/components/Room/RoomContext'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { useTip } from '@/lib/tip'
import { NO_AUTO_TEXT } from '@/lib/no-auto-text'

interface PresetsBarProps {
  cwd: string
}

interface InlineFormState {
  visible: boolean
  editingId: string | null
  label: string
  command: string
  icon: string
}

export function PresetsBar({ cwd }: PresetsBarProps): React.JSX.Element | null {
  const tip = useTip()
  // Launches open in THIS room (its tab strip, its server).
  const room = useRoom()
  const {
    presets,
    showPresetsBar,
    fetchPresets,
    launchPreset,
    createPreset,
    updatePreset,
    reorderPresets,
  } = usePresetsStore()

  const [form, setForm] = useState<InlineFormState>({
    visible: false,
    editingId: null,
    label: '',
    command: '',
    icon: ''
  })

  const [hoveredId, setHoveredId] = useState<string | null>(null)

  // ── Reorder state ──
  const [reorderDragIdx, setReorderDragIdx] = useState<number | null>(null)
  const [reorderDropIdx, setReorderDropIdx] = useState<number | null>(null)
  const reorderFromRef = useRef<number | null>(null)
  const reorderDropRef = useRef<number | null>(null)
  const presetsBarRef = useRef<HTMLDivElement>(null)
  const addButtonRef = useRef<HTMLButtonElement>(null)
  const [formBox, setFormBox] = useState<{ top: number; left: number; zIndex: number } | null>(null)
  const formRef = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: form.visible && formBox !== null, ref: formRef, kind: 'popover', watch: formBox })

  const handleReorderMouseDown = useCallback((e: React.MouseEvent, idx: number) => {
    if (e.button !== 0) return
    const startX = e.clientX
    let started = false

    const handleMouseMove = (ev: MouseEvent): void => {
      if (!started && Math.abs(ev.clientX - startX) > 5) {
        started = true
        reorderFromRef.current = idx
        setReorderDragIdx(idx)
        document.body.style.cursor = 'grabbing'
        document.body.style.userSelect = 'none'
      }
      if (!started) return

      if (!presetsBarRef.current) return
      const items = presetsBarRef.current.querySelectorAll<HTMLElement>('[data-preset-bar-index]')
      let dropIdx = 0
      for (let i = 0; i < items.length; i++) {
        const rect = items[i].getBoundingClientRect()
        if (ev.clientX > rect.left + rect.width / 2) dropIdx = i + 1
      }
      reorderDropRef.current = dropIdx
      setReorderDropIdx(dropIdx)
    }

    const handleMouseUp = async (): Promise<void> => {
      document.removeEventListener('mousemove', handleMouseMove)
      document.removeEventListener('mouseup', handleMouseUp)
      document.body.style.cursor = ''
      document.body.style.userSelect = ''

      if (started) {
        const fromIdx = reorderFromRef.current
        const dropI = reorderDropRef.current
        if (fromIdx !== null && dropI !== null && fromIdx !== dropI && fromIdx !== dropI - 1) {
          const currentPresets = usePresetsStore.getState().presets
          const sorted = [...currentPresets]
          const [moved] = sorted.splice(fromIdx, 1)
          const insertAt = dropI > fromIdx ? dropI - 1 : dropI
          sorted.splice(insertAt, 0, moved)
          await reorderPresets(sorted.map((p) => p.id))
        }
      }

      setReorderDragIdx(null)
      setReorderDropIdx(null)
      reorderFromRef.current = null
      reorderDropRef.current = null
    }

    document.addEventListener('mousemove', handleMouseMove)
    document.addEventListener('mouseup', handleMouseUp)
  }, [reorderPresets])

  const formLabelRef = useRef<HTMLInputElement>(null)

  // Fetch presets on mount
  useEffect(() => {
    fetchPresets()
  }, [fetchPresets])

  // Focus label input when form opens
  useEffect(() => {
    if (form.visible) {
      requestAnimationFrame(() => formLabelRef.current?.focus())
    }
  }, [form.visible])

  useLayoutEffect(() => {
    if (!form.visible) {
      setFormBox(null)
      return
    }
    const place = (): void => {
      const trigger = addButtonRef.current
      if (!trigger) return
      const rect = trigger.getBoundingClientRect()
      setFormBox({
        top: rect.bottom,
        left: rect.left,
        zIndex: menuLayerForTrigger(trigger),
      })
    }
    place()
    window.addEventListener('resize', place)
    window.addEventListener('scroll', place, true)
    return () => {
      window.removeEventListener('resize', place)
      window.removeEventListener('scroll', place, true)
    }
  }, [form.visible])

  const enabledPresets = presets.filter((p) => p.enabled)

  const handleClick = useCallback(
    (presetId: string) => {
      launchPreset(room.tabs, presetId, cwd, 'tab')
    },
    [launchPreset, room, cwd]
  )

  const handleContextMenu = useCallback(
    async (e: React.MouseEvent, presetId: string) => {
      e.preventDefault()

      const menuItems = [
        { id: 'tab', label: 'Open in New Tab' },
        { id: 'split', label: 'Split Pane' },
        { id: 'separator', label: '', type: 'separator' as const },
        { id: 'edit', label: 'Edit' },
        { id: 'disable', label: 'Disable' }
      ]

      const clickedId = await showContextMenu(menuItems)
      if (!clickedId) return

      switch (clickedId) {
        case 'tab':
          launchPreset(room.tabs, presetId, cwd, 'tab')
          break
        case 'split':
          launchPreset(room.tabs, presetId, cwd, 'split')
          break
        case 'edit': {
          const preset = presets.find((p) => p.id === presetId)
          if (preset) {
            setForm({
              visible: true,
              editingId: presetId,
              label: preset.label,
              command: preset.command,
              icon: preset.icon ?? ''
            })
          }
          break
        }
        case 'disable': {
          await updatePreset({ id: presetId, enabled: 0 })
          break
        }
      }
    },
    [presets, launchPreset, room, cwd, updatePreset]
  )

  const openNewForm = useCallback(() => {
    setForm({ visible: true, editingId: null, label: '', command: '', icon: '' })
  }, [])

  const cancelForm = useCallback(() => {
    setForm({ visible: false, editingId: null, label: '', command: '', icon: '' })
  }, [])

  const submitForm = useCallback(async () => {
    if (!form.label.trim() || !form.command.trim()) return

    try {
      if (form.editingId) {
        await updatePreset({
          id: form.editingId,
          label: form.label.trim(),
          command: form.command.trim(),
          icon: form.icon.trim() || ''
        })
      } else {
        await createPreset({
          label: form.label.trim(),
          command: form.command.trim(),
          icon: form.icon.trim() || undefined
        })
      }
      cancelForm()
    } catch (err) {
      console.error('Failed to save preset:', err)
    }
  }, [form, cancelForm, createPreset, updatePreset])

  const handleFormKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (e.key === 'Enter') {
        e.preventDefault()
        submitForm()
      } else if (e.key === 'Escape') {
        e.preventDefault()
        cancelForm()
      }
    },
    [submitForm, cancelForm]
  )

  if (!showPresetsBar) return null

  return (
    <div
      ref={presetsBarRef}
      style={{
        position: 'relative',
        display: 'flex',
        alignItems: 'center',
        gap: '1px',
        borderBottom: '1px solid var(--color-border, #1e1e1e)',
        backgroundColor: 'var(--color-bg)',
        paddingLeft: '4px',
        paddingRight: '4px',
        height: '32px',
        fontFamily: 'var(--font-mono, ui-monospace, monospace)',
        flexShrink: 0,
        overflowX: 'auto',
        overflowY: 'hidden',
        scrollbarWidth: 'none',        // Firefox
        msOverflowStyle: 'none',       // IE/Edge
      }}
      className="hide-scrollbar"
    >
      {/* Preset buttons */}
      {enabledPresets.map((preset, idx) => {
        const isHovered = hoveredId === preset.id
        const isDragged = reorderDragIdx === idx
        const showDropBefore = reorderDropIdx === idx
        const showDropAfter = reorderDropIdx === enabledPresets.length && idx === enabledPresets.length - 1

        return (
          <button
            key={preset.id}
            data-preset-bar-index={idx}
            onClick={() => { if (reorderDragIdx === null) handleClick(preset.id) }}
            onContextMenu={(e) => handleContextMenu(e, preset.id)}
            onMouseEnter={() => setHoveredId(preset.id)}
            onMouseLeave={() => setHoveredId(null)}
            onMouseDown={(e) => handleReorderMouseDown(e, idx)}
            title={tip(preset.command)}
            style={{
              position: 'relative',
              display: 'flex',
              alignItems: 'center',
              gap: '6px',
              height: '26px',
              paddingLeft: '8px',
              paddingRight: '10px',
              border: 'none',
              outline: 'none',
              cursor: 'pointer',
              fontSize: '11px',
              fontFamily: 'inherit',
              letterSpacing: '0.02em',
              whiteSpace: 'nowrap',
              flexShrink: 0,
              transition: 'background-color 120ms ease, color 120ms ease',
              opacity: isDragged ? 0.3 : 1,
              backgroundColor: isHovered ? 'var(--color-bg-inset)' : 'transparent',
              color: isHovered ? 'var(--color-text-primary)' : 'var(--color-text-muted)',
            }}
          >
            {showDropBefore && (
              <div style={{ position: 'absolute', left: 0, top: 2, bottom: 2, width: 2, backgroundColor: 'var(--color-accent, #3b82f6)', zIndex: 10 }} />
            )}
            {showDropAfter && (
              <div style={{ position: 'absolute', right: 0, top: 2, bottom: 2, width: 2, backgroundColor: 'var(--color-accent, #3b82f6)', zIndex: 10 }} />
            )}
            {preset.icon ? (
              <span style={{ fontSize: 14, lineHeight: 1, flexShrink: 0 }}>{preset.icon}</span>
            ) : (
              <AgentIcon agent={preset.label} size={14} />
            )}
            <span style={{ lineHeight: 1 }}>{preset.label}</span>
          </button>
        )
      })}

      {/* Add button */}
      <button
        ref={addButtonRef}
        onClick={openNewForm}
        onMouseEnter={(e) => {
          ;(e.currentTarget as HTMLButtonElement).style.color = 'var(--color-text-primary)'
          ;(e.currentTarget as HTMLButtonElement).style.backgroundColor = 'var(--color-bg-inset)'
        }}
        onMouseLeave={(e) => {
          ;(e.currentTarget as HTMLButtonElement).style.color = 'var(--color-text-muted)'
          ;(e.currentTarget as HTMLButtonElement).style.backgroundColor = 'transparent'
        }}
        aria-label="Add agent preset"
        title={tip('Add agent preset')}
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          width: '26px',
          height: '26px',
          border: 'none',
          outline: 'none',
          cursor: 'pointer',
          fontSize: '14px',
          fontFamily: 'inherit',
          color: 'var(--color-text-muted)',
          backgroundColor: 'transparent',
          transition: 'background-color 120ms ease, color 120ms ease',
          marginLeft: '2px',
        }}
      >
        +
      </button>

      {/* Inline form — portaled so the bar's overflow-y clip cannot hide it. */}
      {form.visible && formBox && createPortal(
        <div
          ref={formRef}
          data-testid="presets-bar-form"
          onKeyDown={handleFormKeyDown}
          className="bg-[var(--color-bg)]"
          style={{
            position: 'fixed',
            top: formBox.top,
            left: formBox.left,
            zIndex: formBox.zIndex,
            display: 'flex',
            alignItems: 'center',
            gap: '4px',
            borderBottom: '1px solid var(--color-border, #1e1e1e)',
            backgroundColor: 'var(--color-bg)',
            padding: '6px 8px',
            boxShadow: '0 4px 12px rgba(0,0,0,0.5)',
            fontFamily: 'inherit',
          }}
        >
          <input
            ref={formLabelRef}
            type="text"
            value={form.icon}
            onChange={(e) => setForm((s) => ({ ...s, icon: e.target.value }))}
            placeholder="Icon"
            style={{
              height: '26px',
              width: '40px',
              border: '1px solid var(--color-border)',
              backgroundColor: 'var(--color-bg)',
              padding: '0 4px',
              textAlign: 'center',
              fontSize: '11px',
              fontFamily: 'inherit',
              color: 'var(--color-text-primary)',
              outline: 'none',
            }}
          />
          <input
            type="text"
            value={form.label}
            onChange={(e) => setForm((s) => ({ ...s, label: e.target.value }))}
            placeholder="Label"
            style={{
              height: '26px',
              width: '80px',
              border: '1px solid var(--color-border)',
              backgroundColor: 'var(--color-bg)',
              padding: '0 6px',
              fontSize: '11px',
              fontFamily: 'inherit',
              color: 'var(--color-text-primary)',
              outline: 'none',
            }}
          />
          <input
            type="text"
            value={form.command}
            onChange={(e) => setForm((s) => ({ ...s, command: e.target.value }))}
            placeholder="Command (e.g. aider --model gpt-4)"
            aria-label="Command"
            {...NO_AUTO_TEXT}
            style={{
              height: '26px',
              width: '220px',
              border: '1px solid var(--color-border)',
              backgroundColor: 'var(--color-bg)',
              padding: '0 6px',
              fontSize: '11px',
              fontFamily: 'inherit',
              color: 'var(--color-text-primary)',
              outline: 'none',
            }}
          />
          <button
            onClick={submitForm}
            data-dialog-action="main"
            className="bg-[var(--color-accent)] text-[var(--color-on-accent)]"
            style={{
              height: '26px',
              padding: '0 8px',
              fontSize: '11px',
              fontFamily: 'inherit',
              border: 'none',
              cursor: 'pointer',
            }}
          >
            {form.editingId ? 'Save' : 'Add'}
          </button>
          <button
            onClick={cancelForm}
            data-dialog-action="cancel"
            className="bg-transparent text-[var(--color-text-muted)]"
            style={{
              height: '26px',
              padding: '0 8px',
              fontSize: '11px',
              fontFamily: 'inherit',
              border: 'none',
              cursor: 'pointer',
            }}
          >
            Cancel
          </button>
        </div>,
        document.body,
      )}
    </div>
  )
}
