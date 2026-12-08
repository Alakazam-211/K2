// The webview's own right-click menu (Reload, Inspect Element, ...) is a
// developer menu (0.47.1). Release builds ship the `devtools` feature so
// Settings can open the inspector, which also put Inspect Element on every
// right-click in the app. In a release build a right-click nothing in the
// app handled shows no menu; text fields keep the native menu (their Cut,
// Copy and Paste). Dev builds keep the native menu everywhere.

/** Whether `target` is a text field or inside one (input, textarea,
 *  contenteditable). */
export function isEditableTarget(target: EventTarget | null): boolean {
  const el = target as (Element & { isContentEditable?: boolean }) | null
  if (!el || typeof el.closest !== 'function') return false
  if (el.closest('textarea, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"]')) return true
  const input = el.closest('input') as HTMLInputElement | null
  if (!input) return false
  return !['button', 'checkbox', 'color', 'file', 'hidden', 'image', 'radio', 'range', 'reset', 'submit'].includes(input.type)
}

/** Whether a right-click should lose the webview's native menu. */
export function blocksNativeMenu(e: Pick<MouseEvent, 'defaultPrevented' | 'target'>, isDev: boolean): boolean {
  if (isDev || e.defaultPrevented) return false
  return !isEditableTarget(e.target)
}

/** Install the guard on `win` (bubble phase: the app's own menus, which
 *  call preventDefault, ran first). Returns the uninstall. */
export function installNativeContextMenuGuard(win: Window, isDev: boolean): () => void {
  const onContextMenu = (e: MouseEvent): void => {
    if (blocksNativeMenu(e, isDev)) e.preventDefault()
  }
  win.addEventListener('contextmenu', onContextMenu)
  return () => win.removeEventListener('contextmenu', onContextMenu)
}
