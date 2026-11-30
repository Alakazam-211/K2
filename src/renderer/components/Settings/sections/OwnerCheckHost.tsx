// 0.46.20: the one sheet that asks for this computer's own check on a server
// with no prompt of its own (a Linux server): an owner login's sign-in
// password, for the people changes that take it from the owner key (making
// an admin or an owner, turning one back on, setting a password, linking a
// login to the owner). Mount it beside any control that sends one;
// `userPostChecked` / `withOwnerCheck` ask through whichever is mounted.
import React, { useEffect, useState } from 'react'
import { Button, Input } from '@/components/ui'
import { AccessSheet } from './AccessDialogs'
import { registerOwnerCheckAsk } from './admin-access-api'

type Answer = { username?: string; password: string } | null

export function OwnerCheckHost(): React.JSX.Element | null {
  const [ask, setAsk] = useState<{ login: string | null; resolve: (a: Answer) => void } | null>(null)
  const [pw, setPw] = useState('')
  const [user, setUser] = useState('')
  useEffect(() => registerOwnerCheckAsk(({ login }) => new Promise<Answer>((resolve) => setAsk({ login, resolve }))), [])
  if (!ask) return null
  const answer = (a: Answer): void => {
    ask.resolve(a)
    setAsk(null)
    setPw('')
    setUser('')
  }
  return (
    <AccessSheet
      title="Confirm with an owner login"
      onClose={() => answer(null)}
      testId="owner-check-dialog"
      footer={
        <>
          <Button variant="ghost" size="md" onClick={() => answer(null)}>
            Cancel
          </Button>
          <Button
            variant="accent"
            size="md"
            disabled={pw === '' || (!ask.login && user.trim() === '')}
            onClick={() => answer({ password: pw, username: ask.login ? undefined : user.trim() })}
          >
            Confirm
          </Button>
        </>
      }
    >
      <p className="type-hint text-[var(--color-text-secondary)]">
        This server checks this change with an owner login&apos;s sign-in password{ask.login ? ` (${ask.login})` : ''}.
      </p>
      {!ask.login && <Input aria-label="Owner login" autoComplete="username" value={user} onChange={(e) => setUser(e.target.value)} />}
      <Input type="password" aria-label="Owner login password" autoComplete="current-password" value={pw} onChange={(e) => setPw(e.target.value)} />
    </AccessSheet>
  )
}
