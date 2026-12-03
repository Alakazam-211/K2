// The machines a `compute.join.approve` card names (0.47.1, compute join
// links): each with the node name the server made from its hostname, the
// hostname it reported and what it says about itself (unverified). The
// owner can rename a machine here before Allow: the rename is the same
// owner call Settings makes (`/cli/compute/nodes/rename`); the card pins
// the machines by id, so Allow approves the renamed machine.

import { useState, type JSX } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliPost } from '@/lib/daemon-cli'
import { computeErrorInfo } from '@/components/Settings/sections/compute-api'
import { CARD_MUTED, CARD_TEXT, CARD_TEXT2, CARD_DANGER_TEXT, CardButton, CardField } from './cardControls'
import type { PermissionItem } from './permissionCardView'

export const JOIN_APPROVE_ACTION = 'compute.join.approve'

/** The card's own values, not machines. */
const NOT_MACHINES = new Set(['workspace', 'nodes'])

/** A node name the server takes: 1–32 of a-z, 0-9 and -, not starting with -. */
function validNodeName(n: string): boolean {
  return /^[a-z0-9][a-z0-9-]{0,31}$/.test(n)
}

export function joinApproveMachines(item: PermissionItem): { name: string; line: string }[] {
  return item.values.filter((v) => !NOT_MACHINES.has(v.key)).map((v) => ({ name: v.key, line: v.value }))
}

/** The machine rows. `scope` set: the viewer may answer, so Rename shows. */
export function JoinApproveMachines({ item, scope }: { item: PermissionItem; scope: ServerScope | null }): JSX.Element {
  // Renamed here, until the card's next view carries the new name.
  const [renamed, setRenamed] = useState<Record<string, string>>({})
  return (
    <div data-testid="join-approve-machines" className="flex flex-col gap-1">
      {joinApproveMachines(item).map((m) => (
        <MachineRow
          key={m.name}
          name={renamed[m.name] ?? m.name}
          line={m.line}
          scope={scope}
          onRenamed={(to) => setRenamed((r) => ({ ...r, [m.name]: to }))}
        />
      ))}
    </div>
  )
}

function MachineRow({
  name,
  line,
  scope,
  onRenamed,
}: {
  name: string
  line: string
  scope: ServerScope | null
  onRenamed: (to: string) => void
}): JSX.Element {
  const [draft, setDraft] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = async (): Promise<void> => {
    if (!scope) return
    const want = (draft ?? '').trim()
    if (want === name) {
      setDraft(null)
      return
    }
    if (!validNodeName(want)) {
      setError('Use 1 to 32 of a–z, 0–9 and -, starting with a letter or digit.')
      return
    }
    setBusy(true)
    setError(null)
    try {
      await daemonCliPost(scope, 'compute/nodes/rename', { node: name, name: want })
      onRenamed(want)
      setDraft(null)
    } catch (err) {
      const info = computeErrorInfo(err)
      setError(info.code === 'name_taken' ? `${want} is taken by another machine.` : `Couldn’t rename ${name}${info.hint ? `: ${info.hint}` : '.'}`)
    } finally {
      setBusy(false)
    }
  }
  return (
    <div data-testid={`join-approve-machine-${name}`} className="flex flex-col gap-0.5">
      {draft === null ? (
        <div className="flex flex-wrap items-baseline gap-x-2">
          <span className="font-mono text-[11px]" style={{ color: CARD_TEXT }}>
            {name}
          </span>
          {scope && (
            <button
              type="button"
              data-testid="join-approve-rename"
              aria-label={`Rename ${name}`}
              className="text-[10px] underline underline-offset-2"
              style={{ color: CARD_TEXT2 }}
              onClick={() => {
                setDraft(name)
                setError(null)
              }}
            >
              Rename
            </button>
          )}
        </div>
      ) : (
        <div className="flex items-center gap-1.5">
          <CardField
            testId="join-approve-name"
            aria-label={`New name for ${name}`}
            value={draft}
            disabled={busy}
            maxLength={32}
            autoFocus
            onChange={(e) => setDraft(e.target.value.toLowerCase())}
            onKeyDown={(e) => {
              if (e.key === 'Enter') void save()
              if (e.key === 'Escape') setDraft(null)
            }}
          />
          <CardButton label="Save" testId="join-approve-save" disabled={busy} onClick={() => void save()} />
          <CardButton label="Cancel" testId="join-approve-cancel" disabled={busy} onClick={() => setDraft(null)} />
        </div>
      )}
      <span className="text-[10px] leading-relaxed" style={{ color: CARD_MUTED }}>
        {line}
      </span>
      {error && (
        <span role="alert" data-testid="join-approve-rename-error" className="text-[10px]" style={{ color: CARD_DANGER_TEXT }}>
          {error}
        </span>
      )}
    </div>
  )
}
