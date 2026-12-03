// A short, non-reversible tag for a token held in memory, so a fact learned
// with one token (Home: "this server's whoami said this is a login, not its
// owner key") is never applied to another. Not a security hash: it only
// tells two tokens apart in this window's memory, and is never stored or
// sent anywhere.

/** FNV-1a (two 32-bit lanes) of the token, plus its length. Empty for "". */
export function tokenFingerprint(token: string): string {
  if (!token) return ''
  let a = 0x811c9dc5
  let b = 0x01000193 ^ token.length
  for (let i = 0; i < token.length; i++) {
    const c = token.charCodeAt(i)
    a = Math.imul(a ^ c, 0x01000193) >>> 0
    b = Math.imul(b ^ c ^ (i & 0xff), 0x01000193) >>> 0
  }
  return `${a.toString(16)}${b.toString(16)}:${token.length}`
}
