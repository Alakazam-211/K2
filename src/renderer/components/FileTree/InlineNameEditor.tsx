// Files drawer: the name box for rename in place and for a new file or folder.

import { useEffect, useRef } from 'react'

export function InlineNameEditor({
  initialValue,
  depth,
  icon,
  onConfirm,
  onCancel,
  selectStem
}: {
  initialValue: string
  depth: number
  icon: React.ReactNode
  onConfirm: (name: string) => void
  onCancel: () => void
  selectStem?: boolean
}): React.JSX.Element {
  const inputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    const el = inputRef.current
    if (!el) return
    el.focus()
    if (selectStem && initialValue.includes('.')) {
      el.setSelectionRange(0, initialValue.lastIndexOf('.'))
    } else {
      el.select()
    }
  }, [initialValue, selectStem])

  const handleKeyDown = (e: React.KeyboardEvent): void => {
    if (e.key === 'Enter') {
      e.preventDefault()
      const value = inputRef.current?.value.trim() || ''
      if (value) onConfirm(value)
      else onCancel()
    } else if (e.key === 'Escape') {
      e.preventDefault()
      onCancel()
    }
  }

  return (
    <div
      className="w-full flex items-center gap-1 py-[2px]"
      style={{ paddingLeft: depth * 16 + 8 }}
    >
      <span className="w-3 flex-shrink-0" />
      {icon}
      <input
        ref={inputRef}
        type="text"
        defaultValue={initialValue}
        onKeyDown={handleKeyDown}
        onBlur={() => {
          const value = inputRef.current?.value.trim() || ''
          if (value && value !== initialValue) onConfirm(value)
          else onCancel()
        }}
        className="flex-1 min-w-0 px-1 py-0 text-[13px] leading-tight bg-transparent border border-[var(--color-accent)] text-[var(--color-text-primary)] outline-none"
      />
    </div>
  )
}
