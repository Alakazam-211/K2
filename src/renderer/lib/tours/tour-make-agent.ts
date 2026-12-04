// Guided tour `tour_make_agent`. Make an agent: Add, then Create an agent; the sheet takes over.
// Steps are filled in by the tour-content slice; until then the tour is empty
// and the registry treats an empty tour as not ready.

import type { Tour } from './types'

export function tourMakeAgent(): Tour {
  return { id: 'tour_make_agent', steps: [] }
}
