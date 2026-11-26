// The evidence drawer: opens from any status or [Evidence], in the shared
// Settings sheet (AccessSheet: title, scrolling body, pinned footer, Esc to
// close). Always shows when the evidence was collected and where from; local
// time with the age in brackets.

import React, { useEffect, useState } from 'react'
import { Button } from '@/components/ui'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { AccessSheet, DIALOG_MUTED } from '../AccessDialogs'
import { localWhen } from '../../shared/local-time'
import type { ComplianceCheck, ComplianceClient, ComplianceEvidence, ComplianceItem, ComplianceViewerRole } from './compliance-api'
import {
  CLOSE,
  COLLECTOR_DOWN,
  DRAWER_COLLECTED,
  DRAWER_COLLECTOR,
  DRAWER_ERROR,
  DRAWER_FACTS,
  DRAWER_FROM,
  DRAWER_LABEL,
  DRAWER_LOADING,
  DRAWER_NONE,
  DRAWER_NOT_FOUND,
  DRAWER_QUERY,
  DRAWER_RAW,
  FACTS_NONE,
  SELF_REPORTED_WHY,
  DRAWER_TITLE,
  VIEW_RAW,
  staleLine,
} from './compliance-copy'
import { isStale, staleHours } from './compliance-model'
import { FixLine } from './FixLine'

export interface EvidenceTarget {
  evidenceId: string | null
  check: ComplianceCheck
  item: ComplianceItem | null
}

type Load =
  | { kind: 'loading' }
  | { kind: 'none' }
  | { kind: 'not-found' }
  | { kind: 'error' }
  | { kind: 'ok'; evidence: ComplianceEvidence }

/** A drawer line in the error ink: the read failed, or the collector did. */
const ERROR_LINE = 'type-hint text-[var(--color-status-error-soft)] leading-relaxed'

/** "26 Nov 03:12 (11h ago)": local time, age from formatRelativeTime. */
export function whenWithAge(iso: string, now: number): string {
  const t = Date.parse(iso)
  const age = formatRelativeTime(Number.isNaN(t) ? null : Math.floor(t / 1000), Math.floor(now / 1000))
  return `${localWhen(iso)} (${age})`
}

function shortHash(sha: string): string {
  return sha.length > 10 ? `${sha.slice(0, 4)}…${sha.slice(-4)}` : sha
}

function size(bytes: number | null): string {
  if (bytes === null) return ''
  if (bytes < 1024) return `${bytes} B`
  return `${(bytes / 1024).toFixed(1)} KB`
}

/** A JSON value that reads as one line of text. */
function isPlain(v: unknown): v is string | number | boolean | null {
  return v === null || typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean'
}

const FACT_PRE = 'font-mono whitespace-pre-wrap break-words'

/** The facts a collector recorded. An object reads as a label and value
 *  list, the drawer's own two columns; a value that is itself an object or
 *  a list keeps the pretty-printed block, in its row. Anything else (a
 *  list at the top, a bare value) is the block as before. */
export function Facts({ facts }: { facts: unknown }): React.JSX.Element {
  if (facts === null || facts === undefined) return <>{FACTS_NONE}</>
  if (typeof facts !== 'object' || Array.isArray(facts)) {
    return isPlain(facts) ? <>{String(facts)}</> : <pre className={FACT_PRE}>{JSON.stringify(facts, null, 2)}</pre>
  }
  const entries = Object.entries(facts as Record<string, unknown>)
  if (entries.length === 0) return <>{FACTS_NONE}</>
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5" data-testid="compliance-drawer-facts">
      {entries.map(([k, v]) => (
        <React.Fragment key={k}>
          <dt className={`${DIALOG_MUTED} font-mono`}>{k}</dt>
          <dd className="min-w-0 break-words" data-fact={k}>
            {isPlain(v) ? String(v) : <pre className={FACT_PRE}>{JSON.stringify(v, null, 2)}</pre>}
          </dd>
        </React.Fragment>
      ))}
    </dl>
  )
}

function Field({ label, children, testId }: { label: string; children: React.ReactNode; testId?: string }): React.JSX.Element {
  return (
    <>
      <dt className="type-hint text-[var(--color-text-secondary)]">{label}</dt>
      <dd className="type-hint text-[var(--color-text-primary)] break-words min-w-0" data-testid={testId}>
        {children}
      </dd>
    </>
  )
}

export function EvidenceDrawer({
  client,
  target,
  role,
  now,
  onClose,
}: {
  client: ComplianceClient
  target: EvidenceTarget
  role: ComplianceViewerRole | null
  now: number
  onClose: () => void
}): React.JSX.Element {
  const [load, setLoad] = useState<Load>(target.evidenceId ? { kind: 'loading' } : { kind: 'none' })
  const [raw, setRaw] = useState<string | null>(null)
  const elevated = role === 'owner' || role === 'admin'
  const id = target.evidenceId

  useEffect(() => {
    if (!id) return
    const ac = new AbortController()
    void (async () => {
      const res = await client.getEvidence(id, { signal: ac.signal }).catch(() => null)
      if (ac.signal.aborted) return
      if (!res) setLoad({ kind: 'error' })
      else if (res.kind === 'ok') setLoad({ kind: 'ok', evidence: res.value })
      else if (res.kind === 'not-found') setLoad({ kind: 'not-found' })
      else setLoad({ kind: 'error' })
    })()
    return () => ac.abort()
  }, [client, id])

  const viewRaw = async (): Promise<void> => {
    if (!id) return
    const res = await client.getEvidence(id, { raw: true })
    if (res.kind === 'ok') setRaw(res.value.raw ?? '')
  }

  const fix = target.item?.fix ?? target.check.fix
  const ev = load.kind === 'ok' ? load.evidence : null
  const stale = ev && isStale(ev.staleAfter, now) ? staleHours(ev.collectedAt, ev.staleAfter, now) : null

  return (
    <AccessSheet
      title={DRAWER_TITLE}
      intro={
        <>
          {/* The id is for matching a record, not for reading: small, muted, in the code face. */}
          {id ? (
            <span className="block font-mono text-[var(--color-text-muted)]" data-testid="compliance-drawer-id">
              {id}
            </span>
          ) : null}
          <span className="block">{target.item ? `${target.check.title} · ${target.item.subjectName}` : target.check.title}</span>
        </>
      }
      onClose={onClose}
      testId="compliance-evidence-drawer"
      footer={
        <Button variant="ghost" size="md" onClick={onClose}>
          {CLOSE}
        </Button>
      }
    >
      {load.kind === 'loading' ? <p className={DIALOG_MUTED}>{DRAWER_LOADING}</p> : null}
      {load.kind === 'none' ? <p className={DIALOG_MUTED}>{DRAWER_NONE}</p> : null}
      {load.kind === 'not-found' ? <p className={DIALOG_MUTED}>{DRAWER_NOT_FOUND}</p> : null}
      {load.kind === 'error' ? (
        <p className={ERROR_LINE} role="alert">
          {DRAWER_ERROR}
        </p>
      ) : null}
      {ev ? (
        <div className="space-y-3">
          {ev.outcome !== 'ok' ? (
            <p className={ERROR_LINE} data-testid="compliance-drawer-failed">
              {ev.error ?? ev.outcome}. {COLLECTOR_DOWN}
            </p>
          ) : null}
          {stale ? (
            <p className="type-hint text-[var(--color-text-primary)] leading-relaxed" data-testid="compliance-drawer-stale">
              {staleLine(stale.age, stale.limit)}
            </p>
          ) : null}
          <dl className="grid grid-cols-[6rem_minmax(0,1fr)] gap-x-4 gap-y-1">
            <Field label={DRAWER_COLLECTED} testId="compliance-drawer-collected">
              {whenWithAge(ev.collectedAt, now)}
            </Field>
            <Field label={DRAWER_FROM} testId="compliance-drawer-from">
              {ev.source.ref}
            </Field>
            <Field label={DRAWER_COLLECTOR}>{ev.collector}</Field>
            <Field label={DRAWER_QUERY}>
              <span className="font-mono">{ev.query}</span>
            </Field>
            <Field label={DRAWER_LABEL} testId="compliance-drawer-label">
              {ev.selfReported ? `${ev.label} · ${SELF_REPORTED_WHY}` : ev.label}
            </Field>
            <Field label={DRAWER_FACTS}>
              <Facts facts={ev.facts} />
            </Field>
            <Field label={DRAWER_RAW} testId="compliance-drawer-raw">
              {ev.rawSha256 ? `sha256 ${shortHash(ev.rawSha256)} · ${size(ev.rawSize)}` : null}
              {elevated && ev.rawSha256 ? (
                <>
                  {' '}
                  <Button variant="quiet" onClick={() => void viewRaw()} data-testid="compliance-view-raw">
                    {VIEW_RAW}
                  </Button>
                </>
              ) : null}
              {!elevated && ev.rawNote ? <span className="block text-[var(--color-text-secondary)] mt-0.5">{ev.rawNote}</span> : null}
              {raw !== null ? <pre className="mt-1 font-mono whitespace-pre-wrap break-words" data-testid="compliance-raw">{raw}</pre> : null}
            </Field>
          </dl>
        </div>
      ) : null}
      {fix ? <FixLine fix={fix} /> : null}
    </AccessSheet>
  )
}
