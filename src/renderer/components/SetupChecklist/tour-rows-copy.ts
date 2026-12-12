// The tours group's words (Get started → Learn your way around, and
// Settings → Getting started → Tours), beside the setup list's own copy and
// in its pattern: what each tour is for, never where or how it looks. Kept
// in a file of its own so Settings reads them without the list.

import type { TourEntryState } from '@/lib/tours/entries'
import type { TourId } from '@/lib/tours/registry'

/** The tours group's head (purpose only). */
export const TOURS_GROUP_TITLE = 'Learn your way around'

/** Each guided tour's row: what it's for, never where or how it looks. */
export const TOUR_ROW_COPY: Record<TourId, { label: string; line: string }> = {
  tour_hello: { label: 'Say hello to your agent', line: 'Write to it and get your first answer.' },
  tour_app: { label: 'Tour the app', line: 'What the top bar is for, by using it.' },
  tour_workspace: { label: 'Get around a workspace', line: 'Thread, terminal, tabs and drawers.' },
  tour_make_agent: { label: 'Make an agent', line: 'Where new agents come from.' },
}

/** Under "Say hello to your agent" while no AI tool can answer: the row
 *  then opens that step. */
export const TOUR_NEEDS_TOOL_LINE = 'Connect an AI tool first.'

/** A tour row's line now. */
export function tourRowLine(entry: { id: TourId; needsTool?: boolean }): string {
  return entry.needsTool ? TOUR_NEEDS_TOOL_LINE : TOUR_ROW_COPY[entry.id].line
}

/** What "Tell us" on a tour puts in the feedback message to start with; the
 *  person adds to it, changes it or clears it. Null: not one of the tours. */
export function tourFeedbackText(tourId: string, n: number, of: number): string | null {
  const row = (TOUR_ROW_COPY as Record<string, { label: string } | undefined>)[tourId]
  return row ? `Guided tour “${row.label}”, step ${n} of ${of}:\n` : null
}

/** A tour left partway: where it resumes. */
export function tourStepText(n: number, of: number): string {
  return `Step ${n} of ${of}`
}

/** A tour row's state, for screen readers (and "Step N of M" on screen). */
export function tourStateText(state: TourEntryState): string {
  if (state.kind === 'partway') return tourStepText(state.n, state.of)
  return state.kind === 'done' ? 'Done' : 'Not started'
}
