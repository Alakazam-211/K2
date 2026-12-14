import { describe, expect, it } from 'vitest'

import { declinedWords } from './live-notices'

describe('declinedWords', () => {
  it('says a damaged history in the server’s own words, with nothing before them', () => {
    const words =
      "This document's saved history is damaged, so it can't be opened here. Your file is safe and unchanged. You can go on in a copy of it. Its history stays here until somebody has looked at it."
    expect(declinedWords({ code: 'doc_damaged', message: words })).toBe(words)
  })

  it('still leads any other refusal’s words with what it means for the file', () => {
    expect(declinedWords({ code: 'some_rule', message: 'a rule says no' })).toBe('This file can’t be edited live: a rule says no.')
  })
})
