// A one-shot "open the LLM sign-in sheet" request from outside Settings
// (the setup checklist). The sheet itself stays local state in
// `AgentAccountsColumn`; this store only carries the ask across: the
// opener sets `pending` and opens Settings on LLM tokens, and the column,
// once its list has loaded, takes the request and opens the sheet.
//
// A request says which tool, or that the person chooses. There is no
// default: a caller that says neither doesn't compile, so nobody is ever
// sent to one provider's sign-in because a caller left the tool out.

import { create } from 'zustand'
import { useSettingsStore } from '@/stores/settings'

/** Sign in to this tool. */
export interface LlmSignInTool {
  tool: string
  toolLabel: string
}

export type LlmSignInRequest =
  /** Every tool side by side, none picked (setup's sign-in row). */
  { choose: true } | LlmSignInTool

interface LlmSignInRequestState {
  pending: LlmSignInRequest | null
  request: (req: LlmSignInRequest) => void
  /** Take the request (the column calls it once it acts). */
  take: () => LlmSignInRequest | null
}

export const useLlmSignInRequestStore = create<LlmSignInRequestState>((set, get) => ({
  pending: null,
  request: (req) => set({ pending: req }),
  take: () => {
    const p = get().pending
    if (p) set({ pending: null })
    return p
  },
}))

/** Open Settings on LLM tokens with the sign-in sheet open, on the tool
 *  `req` names or on the choice of tools. */
export function requestLlmSignIn(req: LlmSignInRequest): void {
  useLlmSignInRequestStore.getState().request(req)
  useSettingsStore.getState().openSettings('llm-tokens')
}
