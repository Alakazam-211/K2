// The vault's reveal panel (Settings → Vault → Show value), shared by every
// place that shows a secret it was handed: the value is masked until Show,
// Show and Hide flip the mask, and `remaskAfterMs` masks it again on its
// own after that long. The value lives in the caller's state only.
// `actions` sits beside Show (the vault's Copy); a recovery key gets none:
// it is written down, and the clipboard is the leak.

import React, { useEffect, useState } from 'react'
import { Button, Surface } from '@/components/ui'

export function RevealPanel({
  value,
  label,
  remaskAfterMs,
  actions,
  testId = 'vault-reveal-panel',
  valueTestId = 'vault-reveal-value',
}: {
  value: string
  /** A small label over the value. */
  label?: string
  /** Mask again this long after Show. */
  remaskAfterMs?: number
  actions?: React.ReactNode
  testId?: string
  valueTestId?: string
}): React.JSX.Element {
  const [visible, setVisible] = useState(false)
  useEffect(() => {
    if (!visible || !remaskAfterMs) return
    const t = setTimeout(() => setVisible(false), remaskAfterMs)
    return () => clearTimeout(t)
  }, [visible, remaskAfterMs])
  return (
    <Surface chamfer material="tile" className="px-4 py-3 space-y-3" data-testid={testId}>
      <div>
        {label ? <p className="type-hint text-[var(--color-text-secondary)]">{label}</p> : null}
        <p className="font-mono type-row text-[var(--color-text-primary)] break-all select-all" data-testid={valueTestId}>
          {visible ? value : '•'.repeat(Math.min(24, Math.max(8, value.length)))}
        </p>
      </div>
      <div className="flex items-center gap-2">
        <Button aria-pressed={visible} onClick={() => setVisible((v) => !v)}>
          {visible ? 'Hide' : 'Show'}
        </Button>
        {actions}
      </div>
    </Surface>
  )
}
