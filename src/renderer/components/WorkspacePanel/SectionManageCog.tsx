import { SettingsIcon } from '@/components/icons/K2Icons'
import { useTip } from '@/lib/tip'

/** Small settings cog used by workspace-drawer section headers. */
export function SectionManageCog({
  title,
  onClick,
}: {
  title: string
  onClick: () => void
}): React.JSX.Element {
  const tip = useTip()
  return (
    <span
      role="button"
      onClick={(e) => {
        e.stopPropagation()
        onClick()
      }}
      className="flex items-center justify-center p-0.5 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer"
      aria-label={title}
      title={tip(title)}
    >
      <SettingsIcon size={12} />
    </span>
  )
}
