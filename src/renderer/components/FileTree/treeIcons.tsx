// Files drawer glyphs: the folder chevron, the folder and the file icon.

import { useStyleStore } from '@/stores/style'
import { SetiFileIcon } from '@/lib/seti-file-icons'

export function ChevronIcon({ expanded }: { expanded: boolean }): React.JSX.Element {
  return (
    <svg
      className={`w-3 h-3 flex-shrink-0 text-[var(--color-text-muted)] transition-transform duration-100 ${
        expanded ? 'rotate-90' : ''
      }`}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M9 5l7 7-7 7" />
    </svg>
  )
}

export function FolderIcon({ open }: { open: boolean }): React.JSX.Element {
  // Slightly softer gold on light scheme so folders don't shout over Seti glyphs.
  const scheme = useStyleStore((s) => s.resolvedScheme)
  const fill = scheme === 'light' ? '#D4A017' : '#EAB308'
  const stroke = scheme === 'light' ? '#B45309' : '#CA8A04'
  if (open) {
    return (
      <svg
        className="w-4 h-4 flex-shrink-0"
        viewBox="0 0 24 24"
        fill={fill}
        stroke={stroke}
        strokeWidth={1}
      >
        <path d="M5 4h4l2 2h8a1 1 0 011 1v1H4V5a1 1 0 011-1z" />
        <path d="M3.5 9h17l-1.5 11H5L3.5 9z" />
      </svg>
    )
  }
  return (
    <svg
      className="w-4 h-4 flex-shrink-0"
      viewBox="0 0 24 24"
      fill={fill}
      stroke={stroke}
      strokeWidth={1}
    >
      <path d="M5 4h4l2 2h8a1 1 0 011 1v12a1 1 0 01-1 1H5a1 1 0 01-1-1V5a1 1 0 011-1z" />
    </svg>
  )
}

// File-type icons: Seti UI (MIT) — see `@/lib/seti-file-icons` + NOTICE.md
export function FileIcon({ name }: { name?: string }): React.JSX.Element {
  return <SetiFileIcon name={name} />
}
