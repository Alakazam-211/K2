// The lead agent's empty conversation (0.47.5): what the lead agent is for,
// that its hello is on the way (only while it really is: the Thread read's
// `helloPending`), and three messages to try. Pressing one puts it in the
// message box, unsent. Under the empty start's picture and name, or under
// the plain empty line where the start doesn't show.

import type { JSX } from 'react'
import { Button } from '@/components/ui/Button'
import { LEAD_EMPTY_EXAMPLES, LEAD_EMPTY_HELLO, fillThreadCompose, leadEmptyWhat, type ThreadLead } from './threadReason'

/** `name`: the agent's name in this view (it may have been renamed). */
export function LeadEmptyIntro({ lead, name }: { lead: ThreadLead; name?: string }): JSX.Element {
  return (
    <div data-testid="lead-empty-intro" className="pointer-events-auto mt-3 flex max-w-[44ch] flex-col items-center gap-2 text-center">
      <p data-testid="lead-empty-what" className="text-[var(--color-text-secondary)]">
        {leadEmptyWhat(name ?? '')}
      </p>
      {lead.helloPending ? (
        <p data-testid="lead-empty-hello" className="text-[var(--color-text-muted)]">
          {LEAD_EMPTY_HELLO}
        </p>
      ) : null}
      <div className="flex flex-wrap justify-center gap-2" role="group" aria-label="Messages to try">
        {LEAD_EMPTY_EXAMPLES.map((text) => (
          <Button key={text} variant="quiet" data-testid="lead-empty-example" onClick={(e) => fillThreadCompose(e.currentTarget, text)}>
            {text}
          </Button>
        ))}
      </div>
    </div>
  )
}
