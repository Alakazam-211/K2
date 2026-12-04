// The "Grok Bot" tag on every Grok Bot row and chat header (0.45.7), so a
// Grok Bot is never mistaken for a K2 agent.

import { GROK_BOT_LABEL } from '@/lib/grokbots'
import { PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'

export function GrokBotTag({ className = '' }: { className?: string }): React.JSX.Element {
  const tip = useTip()
  return (
    <span
      data-testid="grokbot-tag"
      title={tip(`A Grok Bot agent on this server's computer (not a ${PRODUCT_NAME} workspace)`)}
      className={`inline-flex shrink-0 items-center rounded-[var(--radius-pill)] border border-[var(--color-border)] px-1 text-[9px] font-medium uppercase leading-[14px] tracking-wide text-[var(--color-text-muted)] ${className}`.trim()}
    >
      {GROK_BOT_LABEL}
    </span>
  )
}
