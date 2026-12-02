// Settings → Themes → Glass: "Reduce glass". Draws Frost as solid tiles, for
// slower computers and for anyone who turned down transparency. Follow system
// (the default) leaves today's look unless the system asks for less
// transparency. Saved on this computer (lib/reduce-glass).

import React, { useEffect, useRef, useState } from 'react'
import { readReduceGlass, type ReduceGlassMode } from '@/lib/reduce-glass'
import { setReduceGlass } from '@/lib/frost-support'
import { SaveNote, SettingRow } from '../controls/SettingControls'
import { Segmented } from '@/components/ui'

export const REDUCE_GLASS_HINT = 'Draws glass as solid tiles. Smoother on slower computers.'

const OPTIONS: { value: ReduceGlassMode; label: string }[] = [
  { value: 'system', label: 'Follow system' },
  { value: 'on', label: 'On' },
  { value: 'off', label: 'Off' },
]

export function ReduceGlassRow({ notSaved }: { notSaved: string }): React.JSX.Element {
  const [mode, setMode] = useState<ReduceGlassMode>(readReduceGlass)
  const [note, setNote] = useState<'idle' | 'saved' | 'failed'>('idle')
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  useEffect(() => () => {
    if (timer.current) clearTimeout(timer.current)
  }, [])

  const choose = (next: ReduceGlassMode): void => {
    const saved = setReduceGlass(next)
    setMode(next)
    setNote(saved ? 'saved' : 'failed')
    if (timer.current) clearTimeout(timer.current)
    if (saved) timer.current = setTimeout(() => setNote('idle'), 2000)
  }

  return (
    <SettingRow
      settingId="styles.reduce-glass"
      label="Reduce glass"
      hint={REDUCE_GLASS_HINT}
      below={
        note === 'failed' ? (
          <p role="alert" className="type-hint text-[var(--color-status-error-text)] leading-relaxed">
            {notSaved}
          </p>
        ) : undefined
      }
    >
      <SaveNote state={note === 'saved' ? 'saved' : 'idle'} />
      <Segmented aria-label="Reduce glass" activation="manual" value={mode} onChange={choose} options={OPTIONS} />
    </SettingRow>
  )
}
