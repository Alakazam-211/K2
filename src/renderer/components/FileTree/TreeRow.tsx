// Files drawer rows: a file or folder, a folder's note ("Loading...",
// "Empty"), and the name box for a new entry. Each row is memoised on its
// own props and reads only its own slice of the tree view (useTreeRow), so a
// change in one folder repaints that folder's rows only.

import { memo } from 'react'
import { useFileSelectionStore } from '@/stores/file-selection'
import { perfCount } from '@/lib/perf/perf-count'
import { MiddleEllipsisName } from './MiddleEllipsisName'
import { treeNameSlotWidth } from './middleEllipsis'
import { InlineNameEditor } from './InlineNameEditor'
import { ChevronIcon, FileIcon, FolderIcon } from './treeIcons'
import { useTreeActions, useTreeRow, type FileEntry } from './treeView'
import type { FlatRow } from './flatTree'

export const EntryRow = memo(function EntryRow({ entry, depth }: { entry: FileEntry; depth: number }): React.JSX.Element {
  perfCount('filetree.render')
  const isSelected = useFileSelectionStore((s) => !!s.selectedPaths[entry.path])
  const { isExpanded, isDropTarget, isRenaming, isCut, panelClientWidth, measureName, actions } = useTreeRow(entry.path)

  if (isRenaming) {
    return (
      <div data-row-kind="entry" data-row-key={entry.path}>
        <InlineNameEditor
          initialValue={entry.name}
          depth={depth}
          icon={entry.isDirectory ? <FolderIcon open={isExpanded} /> : <FileIcon name={entry.name} />}
          onConfirm={(newName) => actions.onRenameConfirm(entry.path, newName)}
          onCancel={actions.onRenameCancel}
          selectStem={!entry.isDirectory}
        />
      </div>
    )
  }

  const handleClick = (e: React.MouseEvent): void => {
    if (entry.isDirectory && !e.metaKey && !e.shiftKey) {
      actions.onToggleDir(entry.path)
    }
    actions.onItemClick(entry, e)
  }

  const handleMouseDown = (e: React.MouseEvent): void => {
    if (e.button !== 0) return
    if ((e.target as HTMLElement).closest('button[data-close]')) return
    if (e.metaKey || e.shiftKey) return // Don't start drag on selection clicks
    actions.onDragOutStart(entry, e)
  }

  const selectionClass = isSelected
    ? 'bg-[var(--color-accent)]/15 ring-1 ring-inset ring-[var(--color-accent)]/40'
    : isDropTarget
      ? 'bg-[var(--color-accent)]/10 ring-1 ring-inset ring-[var(--color-accent)]'
      : ''

  return (
    <button
      className={`w-full flex items-center gap-1 py-[3px] text-left text-[13px] leading-tight transition-colors hover:bg-white/[0.06] group ${selectionClass}`}
      style={{ paddingLeft: depth * 16 + 8, opacity: isCut ? 0.5 : 1 }}
      data-path={entry.path}
      data-is-directory={entry.isDirectory ? 'true' : 'false'}
      data-row-kind="entry"
      data-row-key={entry.path}
      onClick={handleClick}
      onContextMenu={(e) => actions.onContextMenu(e, entry)}
      onMouseDown={handleMouseDown}
    >
      <span className="w-3 flex-shrink-0 flex items-center justify-center">
        {entry.isDirectory ? <ChevronIcon expanded={isExpanded} /> : null}
      </span>
      {entry.isDirectory ? <FolderIcon open={isExpanded} /> : <FileIcon name={entry.name} />}
      <MiddleEllipsisName
        name={entry.name}
        maxWidthPx={treeNameSlotWidth(panelClientWidth, depth)}
        measure={measureName}
        directory={entry.isDirectory}
        title={entry.name}
        className="text-[var(--color-text-secondary)] group-hover:text-[var(--color-text-primary)]"
      />
    </button>
  )
})

/** "Loading..." or "Empty" / "No matches". The workspace's own sit at pl-4. */
export const NoteRow = memo(function NoteRow({ kind, depth, root, search }: {
  kind: 'loading' | 'empty'
  depth: number
  root: boolean
  search: boolean
}): React.JSX.Element {
  const text = kind === 'loading' ? 'Loading...' : search ? 'No matches' : 'Empty'
  return root ? (
    <div className="py-1 pl-4 text-[11px] text-[var(--color-text-muted)] italic" data-row-kind={kind}>{text}</div>
  ) : (
    <div className="py-1 text-[11px] text-[var(--color-text-muted)] italic" style={{ paddingLeft: depth * 16 + 8 }} data-row-kind={kind}>
      {text}
    </div>
  )
})

export const NewEntryRow = memo(function NewEntryRow({ parent, depth, isDirectory }: {
  parent: string
  depth: number
  isDirectory: boolean
}): React.JSX.Element {
  const actions = useTreeActions()
  return (
    <div data-row-kind="new" data-row-key={`new:${parent}`}>
      <InlineNameEditor
        initialValue=""
        depth={depth}
        icon={isDirectory ? <FolderIcon open={false} /> : <FileIcon />}
        onConfirm={(name) => actions.onNewEntryConfirm(parent, name, isDirectory)}
        onCancel={actions.onNewEntryCancel}
      />
    </div>
  )
})

/** One flat row as its element (props are the row's own primitives). */
export function rowElement(r: FlatRow): React.JSX.Element {
  switch (r.t) {
    case 'entry':
      return <EntryRow key={r.key} entry={r.entry} depth={r.depth} />
    case 'new':
      return <NewEntryRow key={r.key} parent={r.parent} depth={r.depth} isDirectory={r.isDirectory} />
    case 'loading':
      return <NoteRow key={r.key} kind="loading" depth={r.depth} root={r.root} search={false} />
    case 'empty':
      return <NoteRow key={r.key} kind="empty" depth={r.depth} root={r.root} search={r.search} />
  }
}
