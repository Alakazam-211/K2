// The handover's host in the app window: the sheet, and when it opens by
// itself (handover v2 §4.1; K2 Design §A).
//
// The sheet opens by itself at most once per launch, only while the feed
// offers K5 here and Remind me later isn't hiding it, and never over typing
// or a busy terminal: only on Home, with no text field focused. Otherwise
// the pill and the Settings row wait for the person.
import { useEffect } from 'react'
import { useUpdateStore } from '@/stores/update'
import { usePageViewStore } from '@/stores/page-view'
import { remindActive, useK5BridgeStore } from '@/stores/k5-bridge'
import { SS_K5_RESTORED } from '@/stores/k5-bridge-screen'
import { useToastStore } from '@/stores/toast'
import { W } from '@/lib/k5-bridge/words'
import K5BridgeSheet from './K5BridgeSheet'

/** A text field, an editor or a terminal has the keyboard. */
export function typingNow(el: Element | null = typeof document === 'undefined' ? null : document.activeElement): boolean {
  if (!el || el === document.body) return false
  const tag = el.tagName
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true
  if ((el as HTMLElement).isContentEditable) return true
  return el.closest('.xterm, [data-terminal], .cm-editor') !== null
}

/** Whether the sheet may open by itself now. */
export function mayAutoOpen(facts: { offered: boolean; page: string; typing: boolean; reminded: boolean; already: boolean; open: boolean }): boolean {
  return facts.offered && facts.page === 'home' && !facts.typing && !facts.reminded && !facts.already && !facts.open
}

export default function K5BridgeHost(): React.JSX.Element {
  const offered = useUpdateStore((s) => s.successor !== null)
  const page = usePageViewStore((s) => s.page)
  const view = useK5BridgeStore((s) => s.view)
  const autoOpened = useK5BridgeStore((s) => s.autoOpened)

  useEffect(() => {
    void useK5BridgeStore.getState().loadPlatformFacts()
    // Restore K2 just ran (5′): say so once.
    try {
      if (sessionStorage.getItem(SS_K5_RESTORED) === '1') {
        sessionStorage.removeItem(SS_K5_RESTORED)
        useToastStore.getState().addToast(W.restoredToast, 'info', 8000)
      }
    } catch {
      /* no storage: no toast */
    }
  }, [])

  useEffect(() => {
    if (
      mayAutoOpen({ offered, page, typing: typingNow(), reminded: remindActive(), already: autoOpened, open: view !== 'closed' })
    ) {
      useK5BridgeStore.getState().noteAutoOpened()
      useK5BridgeStore.getState().openSheet()
    }
  }, [offered, page, view, autoOpened])

  return <K5BridgeSheet />
}
