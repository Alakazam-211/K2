import type { JSX } from 'react'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { usePageViewStore } from '@/stores/page-view'
import {
  EMPTY_NAV_TAGS,
  navTagsTooltip,
  packNavTags,
  type ProjectNavTag,
} from '@/lib/nav-project-tags'
import { useTip } from '@/lib/tip'

// Corners read `--radius-pill`: a pill in Glass, square in Terminal (which
// chamfers the chip in globals.css).
const tagBox =
  'box-border inline-flex h-3.5 max-w-[6.5rem] items-center truncate px-1 py-0 text-[9px] font-medium leading-none border border-[var(--color-accent)] text-[var(--color-text-primary)] bg-transparent rounded-[var(--radius-pill)]'

function TagChip({
  tag,
  onOpen,
}: {
  tag: ProjectNavTag
  onOpen: (id: string) => void
}): JSX.Element {
  const tip = useTip()
  // Span, not button: the chip sits inside the workspace row <button>.
  // Hovering it hovers the row, which turns its chips black (globals.css).
  return (
    <span
      role="button"
      tabIndex={0}
      data-nav-chip="tag"
      className={`${tagBox} no-drag cursor-pointer`}
      title={tip(tag.name)}
      onClick={(e) => {
        e.stopPropagation()
        onOpen(tag.id)
      }}
      onKeyDown={(e) => {
        if (e.key !== 'Enter' && e.key !== ' ') return
        e.preventDefault()
        e.stopPropagation()
        onOpen(tag.id)
      }}
    >
      {tag.name}
    </span>
  )
}

/** Second-line chips: project groups this agent belongs to. Overflow is +N.
 *  Always occupies flex-1 so shortcut numbers stay on the far right
 *  even when the agent has no memberships. */
export function NavProjectTags({ workspaceId }: { workspaceId: string }): JSX.Element {
  const tip = useTip()
  const tags = useProjectGroupsStore((s) => s.tagsByWorkspaceId[workspaceId] ?? EMPTY_NAV_TAGS)
  if (tags.length === 0) {
    return <div className="min-w-0 flex-1" />
  }

  const { visible, overflow } = packNavTags(tags)
  const openGroup = (id: string): void => {
    usePageViewStore.getState().setPage('projects')
    useProjectGroupsStore.getState().selectGroup(id)
  }

  return (
    <div
      className="flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden"
      title={tip(navTagsTooltip(tags))}
    >
      {visible.map((tag) => (
        <TagChip key={tag.id} tag={tag} onOpen={openGroup} />
      ))}
      {overflow.length > 0 && (
        <span
          data-nav-chip="tag"
          className={`flex-shrink-0 ${tagBox}`}
          title={tip(navTagsTooltip(overflow))}
        >
          +{overflow.length}
        </span>
      )}
    </div>
  )
}
