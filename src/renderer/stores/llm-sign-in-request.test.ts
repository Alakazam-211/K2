// A sign-in always says which tool, or that the person chooses: the types
// refuse a caller that says neither, so none can send a person to one
// provider's sign-in by leaving the tool out. `tsc` checks the lines marked
// `@ts-expect-error`: were one of them to compile, the type check fails.
import { describe, expect, it, vi } from 'vitest'

const openSettings = vi.hoisted(() => vi.fn())
vi.mock('@/stores/settings', () => ({ useSettingsStore: { getState: () => ({ openSettings }) } }))

import { requestLlmSignIn, useLlmSignInRequestStore, type LlmSignInRequest } from './llm-sign-in-request'
import type { LoginSheetStart } from '@/components/Settings/shared/LlmLoginSheet'

describe('a sign-in request', () => {
  it('names its tool or asks for the choice', () => {
    // @ts-expect-error a request says which tool, or that the person chooses
    const bare = (): void => requestLlmSignIn()
    // @ts-expect-error the same for one that names nothing
    const empty: LlmSignInRequest = {}
    // @ts-expect-error a tool alone has no name to show
    const unnamed: LlmSignInRequest = { tool: 'codex' }
    // @ts-expect-error the sheet's own Sign in names its tool too
    const add: LoginSheetStart = { kind: 'add' }
    // @ts-expect-error and the choice says where it was opened from
    const choose: LoginSheetStart = { kind: 'choose' }
    expect([typeof bare, empty, unnamed, add, choose]).toHaveLength(5)
  })

  it('is carried as asked, once, to the tokens page', () => {
    requestLlmSignIn({ choose: true })
    expect(openSettings).toHaveBeenCalledWith('llm-tokens')
    expect(useLlmSignInRequestStore.getState().take()).toEqual({ choose: true })
    expect(useLlmSignInRequestStore.getState().take()).toBeNull()
    requestLlmSignIn({ tool: 'grok', toolLabel: 'Grok' })
    expect(useLlmSignInRequestStore.getState().take()).toEqual({ tool: 'grok', toolLabel: 'Grok' })
  })
})
