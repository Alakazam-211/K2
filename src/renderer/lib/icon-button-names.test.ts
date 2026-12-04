// Icon-only buttons need a name a screen reader can read. A ratchet on the
// renderer's source: the number of `<button>`s (and `role="button"`
// elements) that draw only an icon and carry no aria-label or
// aria-labelledby may only go down.
//
// Static, over every non-test .tsx under src/renderer, with TypeScript's
// parser: rendering every surface isn't practical. "Icon only" means the
// children are only SVG, wrapper elements, an <img> without alt, and
// components named *Icon, *Glyph or *Spinner, with no text and no
// expression that could be text. Anything it can't be sure of (a spread
// of props, a child component with another name, `{label}`) isn't counted,
// so the count is a floor.
//
// A title does not count as a name: with "Show hover tips" off it is left
// out (lib/tip.ts). Give the button an aria-label, even when it has a title.
//
// When you name one of these buttons, lower ICON_BUTTONS_WITHOUT_NAME to
// the count this test prints.
//
// The same for switches: a <Toggle> draws no text, so one given a title
// needs an aria-label, aria-labelledby or a visible label (a <label> around
// it, or an id a label can point at). TOGGLES_NAMED_ONLY_BY_TITLE may only
// go down.

import { describe, expect, it } from 'vitest'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

/** Today's count. It may only go down. */
const ICON_BUTTONS_WITHOUT_NAME = 0

/** Today's count of Toggles whose only name is a title. It may only go down. */
const TOGGLES_NAMED_ONLY_BY_TITLE = 0

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')

function walk(dir: string, out: string[]): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) {
      if (e.name !== 'node_modules' && e.name !== 'zen-lib' && e.name !== 'public') walk(p, out)
    } else if (e.name.endsWith('.tsx') && !/\.(test|mstest|wktest)\.tsx$/.test(e.name)) out.push(p)
  }
  return out
}

const SVG_TAGS = new Set([
  'svg', 'path', 'circle', 'line', 'rect', 'g', 'polyline', 'polygon', 'ellipse', 'use', 'defs',
  'clipPath', 'mask', 'linearGradient', 'radialGradient', 'stop', 'symbol',
])
const WRAPPERS = new Set(['span', 'div', 'i'])
const ICON_COMPONENT = /(Icon|Glyph|Spinner)$/

type Jsx = ts.JsxElement | ts.JsxSelfClosingElement

function tagOf(node: Jsx): string {
  const open = ts.isJsxElement(node) ? node.openingElement : node
  return open.tagName.getText()
}

function attrsOf(node: Jsx): ts.JsxAttributes {
  return (ts.isJsxElement(node) ? node.openingElement : node).attributes
}

function attr(node: Jsx, name: string): ts.JsxAttribute | undefined {
  return attrsOf(node).properties.find(
    (p): p is ts.JsxAttribute => ts.isJsxAttribute(p) && p.name.getText() === name,
  )
}

function hasSpread(node: Jsx): boolean {
  return attrsOf(node).properties.some((p) => ts.isJsxSpreadAttribute(p))
}

/** A JSX child that draws no text for sure. */
function iconOnlyChild(child: ts.Node): boolean {
  if (ts.isJsxText(child)) return child.getText().trim() === ''
  if (ts.isJsxExpression(child)) return !child.expression || iconOnlyExpr(child.expression)
  if (ts.isJsxElement(child) || ts.isJsxSelfClosingElement(child)) return iconOnlyElement(child)
  if (ts.isJsxFragment(child)) return child.children.every(iconOnlyChild)
  return false
}

function iconOnlyExpr(e: ts.Expression): boolean {
  if (ts.isParenthesizedExpression(e)) return iconOnlyExpr(e.expression)
  if (ts.isConditionalExpression(e)) return iconOnlyExpr(e.whenTrue) && iconOnlyExpr(e.whenFalse)
  if (ts.isBinaryExpression(e) && (e.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken)) return iconOnlyExpr(e.right)
  if (e.kind === ts.SyntaxKind.NullKeyword || e.kind === ts.SyntaxKind.FalseKeyword) return true
  if (ts.isIdentifier(e) && e.text === 'undefined') return true
  if (ts.isJsxElement(e) || ts.isJsxSelfClosingElement(e) || ts.isJsxFragment(e)) return iconOnlyChild(e)
  return false
}

function iconOnlyElement(node: Jsx): boolean {
  const tag = tagOf(node)
  if (tag === 'img') return !attr(node, 'alt')
  const isIcon = SVG_TAGS.has(tag) || ICON_COMPONENT.test(tag.split('.').pop() ?? '')
  if (!isIcon && !WRAPPERS.has(tag)) return false
  if (tag === 'svg' || isIcon) {
    // An SVG with a label of its own names the button.
    if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || attr(node, 'role')) return false
    return true
  }
  if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || hasSpread(node)) return false
  return ts.isJsxElement(node) ? node.children.every(iconOnlyChild) : false
}

function isButton(node: Jsx): boolean {
  if (tagOf(node) === 'button') return true
  const role = attr(node, 'role')?.initializer
  return !!role && ts.isStringLiteral(role) && role.text === 'button'
}

function scan(): string[] {
  const unnamed: string[] = []
  for (const file of walk(RENDERER, [])) {
    const text = readFileSync(file, 'utf8')
    if (!text.includes('<button') && !text.includes('role="button"')) continue
    const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    const rel = relative(RENDERER, file).split(sep).join('/')
    const visit = (node: ts.Node): void => {
      if ((ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) && isButton(node)) {
        const named = attr(node, 'aria-label') || attr(node, 'aria-labelledby') || hasSpread(node)
        const children = ts.isJsxElement(node) ? node.children : ts.factory.createNodeArray<ts.JsxChild>()
        const iconOnly = children.length > 0 && children.every(iconOnlyChild)
        if (!named && iconOnly) {
          unnamed.push(`${rel}:${src.getLineAndCharacterOfPosition(node.getStart()).line + 1}`)
        }
      }
      ts.forEachChild(node, visit)
    }
    visit(src)
  }
  return unnamed
}

/** A <Toggle> with a title and nothing else to name it. A spread or an id
 *  might name it, so they aren't counted (the count is a floor). */
function toggleNamedOnlyByTitle(node: Jsx): boolean {
  if (tagOf(node) !== 'Toggle' || !attr(node, 'title')) return false
  if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || attr(node, 'id') || hasSpread(node)) return false
  for (let p: ts.Node | undefined = node.parent; p; p = p.parent) {
    if (ts.isJsxElement(p) && tagOf(p) === 'label') return false
  }
  return true
}

function scanToggles(): string[] {
  const found: string[] = []
  for (const file of walk(RENDERER, [])) {
    const text = readFileSync(file, 'utf8')
    if (!text.includes('<Toggle')) continue
    const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    const rel = relative(RENDERER, file).split(sep).join('/')
    const visit = (node: ts.Node): void => {
      if ((ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) && toggleNamedOnlyByTitle(node)) {
        found.push(`${rel}:${src.getLineAndCharacterOfPosition(node.getStart()).line + 1}`)
      }
      ts.forEachChild(node, visit)
    }
    visit(src)
  }
  return found
}

describe('switches given a title have a name besides it', () => {
  it('the scan knows a named and a title-only Toggle apart', () => {
    const check = (code: string): boolean => {
      const src = ts.createSourceFile('x.tsx', code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
      let hit = false
      const visit = (n: ts.Node): void => {
        if ((ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n)) && toggleNamedOnlyByTitle(n)) hit = true
        ts.forEachChild(n, visit)
      }
      visit(src)
      return hit
    }
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" />')).toBe(true)
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" aria-label="Sync" />')).toBe(false)
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" aria-labelledby="sync-label" />')).toBe(false)
    expect(check('const a = <label>Sync <Toggle checked={on} onChange={f} title="Sync" /></label>')).toBe(false)
    expect(check('const a = <Toggle checked={on} onChange={f} aria-label="Sync" />')).toBe(false)
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" {...rest} />')).toBe(false)
  })

  it(`no more than ${TOGGLES_NAMED_ONLY_BY_TITLE} Toggles named only by a title, and the count only goes down`, () => {
    const found = scanToggles()
    expect(
      found.length > TOGGLES_NAMED_ONLY_BY_TITLE ? found : [],
      `Toggles with a title but no aria-label, aria-labelledby or label, over the ceiling of ${TOGGLES_NAMED_ONLY_BY_TITLE}`,
    ).toEqual([])
    expect(
      found.length,
      `fewer title-only Toggles than the ceiling: lower TOGGLES_NAMED_ONLY_BY_TITLE to ${found.length}`,
    ).toBe(TOGGLES_NAMED_ONLY_BY_TITLE)
  })
})

describe('icon-only buttons have a name', () => {
  it('the scan knows a named and an unnamed icon button apart', () => {
    const check = (code: string): boolean => {
      const src = ts.createSourceFile('x.tsx', code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
      let hit = false
      const visit = (n: ts.Node): void => {
        if ((ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n)) && isButton(n)) {
          const named = attr(n, 'aria-label') || attr(n, 'aria-labelledby') || hasSpread(n)
          hit = !named && ts.isJsxElement(n) && n.children.length > 0 && n.children.every(iconOnlyChild)
        }
        ts.forEachChild(n, visit)
      }
      visit(src)
      return hit
    }
    expect(check('const a = <button onClick={f}><svg><path d="M0" /></svg></button>')).toBe(true)
    expect(check('const a = <button>{open ? <ChevronIcon /> : <CloseGlyph />}</button>')).toBe(true)
    expect(check('const a = <button aria-label="Close"><svg /></button>')).toBe(false)
    expect(check('const a = <button title={tip("Close")}><svg /></button>')).toBe(true)
    expect(check('const a = <button>Close</button>')).toBe(false)
    expect(check('const a = <button><svg />{label}</button>')).toBe(false)
    expect(check('const a = <button {...props}><svg /></button>')).toBe(false)
    expect(check('const a = <div role="button"><XIcon /></div>')).toBe(true)
  })

  it(`no more than ${ICON_BUTTONS_WITHOUT_NAME} icon-only buttons without a name, and the count only goes down`, () => {
    const unnamed = scan()
    // Over the ceiling: list them all, so the new one is easy to find.
    expect(
      unnamed.length > ICON_BUTTONS_WITHOUT_NAME ? unnamed : [],
      `icon-only buttons without aria-label, over the ceiling of ${ICON_BUTTONS_WITHOUT_NAME}`,
    ).toEqual([])
    expect(
      unnamed.length,
      `fewer icon-only buttons without a name than the ceiling: lower ICON_BUTTONS_WITHOUT_NAME to ${unnamed.length}`,
    ).toBe(ICON_BUTTONS_WITHOUT_NAME)
  })
})

// ── Controls that leaned on their hover tip for a name ──────────────────
// Stricter than the icon-only count above: a control (a <button>, a link,
// an element with a button-like role or an onClick) whose title goes
// through tip() and which has no aria-label or aria-labelledby must show
// text a reader can be sure of: words or digits in its JSX, or a value
// that is text. A glyph (+, ✕, ▸), an avatar, an aria-hidden chip or a
// value this scan can't follow ({children}, {closeGlyph}, {rest}) is not
// sure text, so the control is counted and needs an aria-label. Local
// consts are followed; a prop or field counts as text when its name says
// so (label, name, title, text...). Reviewed exceptions go in
// TIP_NAMED_ALLOWED with a reason. TIP_NAMED_CONTROLS may only go down.

/** Today's count. It may only go down. */
const TIP_NAMED_CONTROLS = 0

/** `file:tag:title source` of a reviewed control, with the reason its
 *  visible content names it. */
const TIP_NAMED_ALLOWED: Record<string, string> = {
  "components/Changes/ChangesNotesList.tsx:button:title={tip(`Show${note.path}`)}": "its text is the note's place, where(note)",
  "components/Editor/EditorFrame.tsx:button:title={tip('Gotoline(⌃G)')}": "its text is the status item's own words (the line and column)",
  "components/Feedback/FeedbackItemView.tsx:button:title={tip('Changestatus')}": "StatusMark draws the status word",
  "components/Feedback/TicketCard.tsx:button:title={tip('Changestatus')}": "StatusMark draws the status word",
  "components/K5Bridge/K5ReadyPill.tsx:button:title={tip(W.pillTitle)}": "its text is W.pill, a word",
  "components/LiveView/timeline/Monitor.tsx:button:title={tip('Showthemonthelanes')}": "its text is cantLine(n), words",
  "components/Settings/sections/DataSourceTryTree.tsx:button:title={tip('Copythispointer')}": "its text is the pointer itself",
  "components/Zen/widgets/ZenConversationWidget.tsx:button:title={tip('Switchagent')}": "ZenConversationHead draws the agent's name",
  "components/common/thread-refs.tsx:span:title={tip(`Show#${seq}inthisThread`)}": "its text is the reference, #seq",
  "components/HeartbeatsPanel/HeartbeatEntry.tsx:button:title={tip(launchTooltip(entry))}": "Launch; only a lone ellipsis while busy (optional, left as is)",
  "components/Settings/sections/HeartbeatsSection.tsx:button:title={tip(r.enabled?'Firethisheartbeatnow':'Firenowtotest—staysoffthescheduleuntilyouenableit')}": "Launch; only a lone ellipsis while busy (optional, left as is)",
  "components/Wiki/WikiPage.tsx:button:title={tip(serve?.enabled?`Stoplocalserver(${serve.url??'on'})`:'Serveread-onlysiteonlocalhost')}": "Serve: ON or OFF; only a lone ellipsis while busy (optional, left as is)",
  "components/Wiki/WikiPage.tsx:button:title={tip(serve?.publicChatEnabled?serve.publicChatReady?'Publicchaton—visitorswiththewikiURLcanaskthisworkspaceagent.Clicktodisable.':`Publicchatenabledbutnotready:${serve.publicChatError??'checkAPIison'}`:'Allowpublicchat:visitorswiththeserved/publishedwikiURLcanaskthisworkspaceagent(defaultoff)')}": "Public chat: ON or OFF; only a lone ellipsis while busy (optional, left as is)",
  "components/LiveView/timeline/Ruler.tsx:i:title={tip(`${b.line}.Clicktoloopit.`)}": "a mouse-only mark on the timeline with no role: neither keyboard nor screen reader reaches it, tips or not",
  "components/WorkspacePanel/WorkspacePanel.tsx:span:title={tip('Newworktree')}": "sits inside the Worktrees header button, so a reader meets it only as part of that button; making it its own button needs a layout change (listed for K2)",
}

const TEXTY_NAME = /^(label|name|text|title|caption|heading|message|words|count|value|number|displayName|fileName|filePath|path|address|email|url|host|branch|version|summary|description|status|subject)$|(Label|Name|Text|Title|Count|Path|Words|Caption)$/
const CONTROL_ROLES = new Set(['button', 'link', 'tab', 'menuitem', 'menuitemradio', 'menuitemcheckbox', 'switch', 'checkbox', 'radio', 'option', 'treeitem'])
const NOT_TEXT_COMPONENT = /(Icon|Glyph|Spinner|Avatar|Chip|Dot|Mark|Badge|Rest|Svg)$/

function hasWord(s: string): boolean {
  return /[\p{L}\p{N}]/u.test(s)
}

/** The initializer of a local const named `name` in a function around `from`. */
function localConst(from: ts.Node, name: string): ts.Expression | undefined {
  for (let p: ts.Node | undefined = from.parent; p; p = p.parent) {
    if (!(ts.isBlock(p) || ts.isSourceFile(p))) continue
    for (const st of p.statements) {
      if (!ts.isVariableStatement(st)) continue
      for (const d of st.declarationList.declarations) {
        if (ts.isIdentifier(d.name) && d.name.text === name && d.initializer) return d.initializer
      }
    }
  }
  return undefined
}

function sureTextExpr(e: ts.Expression, depth = 0): boolean {
  if (depth > 10) return false
  if (ts.isParenthesizedExpression(e) || ts.isAsExpression(e) || ts.isNonNullExpression(e)) return sureTextExpr(e.expression, depth)
  if (ts.isStringLiteral(e) || ts.isNoSubstitutionTemplateLiteral(e)) return hasWord(e.text)
  if (ts.isTemplateExpression(e)) return hasWord(e.getText()) || e.templateSpans.some((s) => sureTextExpr(s.expression, depth + 1))
  if (ts.isNumericLiteral(e)) return true
  if (ts.isConditionalExpression(e)) return sureTextExpr(e.whenTrue, depth + 1) && sureTextExpr(e.whenFalse, depth + 1)
  if (ts.isBinaryExpression(e) && (e.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken || e.operatorToken.kind === ts.SyntaxKind.BarBarToken)) {
    return sureTextExpr(e.left, depth + 1) || sureTextExpr(e.right, depth + 1)
  }
  if (ts.isBinaryExpression(e) && e.operatorToken.kind === ts.SyntaxKind.PlusToken) return sureTextExpr(e.left, depth + 1) || sureTextExpr(e.right, depth + 1)
  if (ts.isJsxElement(e) || ts.isJsxSelfClosingElement(e) || ts.isJsxFragment(e)) return sureTextChild(e, depth + 1)
  if (ts.isIdentifier(e)) {
    const init = localConst(e, e.text)
    if (init) return sureTextExpr(init, depth + 1)
    return TEXTY_NAME.test(e.text)
  }
  if (ts.isPropertyAccessExpression(e)) return TEXTY_NAME.test(e.name.text)
  if (ts.isCallExpression(e)) {
    const callee = ts.isPropertyAccessExpression(e.expression) ? e.expression.name.text : e.expression.getText()
    return /(label|name|text|title|format|string|count|words|caption|toFixed|toLocaleString|join|round|floor|ceil|^min$|^max$|^abs$|^Number$|slice|substring|trim|replace|toUpperCase|toLowerCase)/i.test(callee)
  }
  return false
}

function sureTextChild(c: ts.Node, depth = 0): boolean {
  if (ts.isJsxText(c)) return hasWord(c.getText())
  if (ts.isJsxExpression(c)) return !!c.expression && sureTextExpr(c.expression, depth)
  if (ts.isJsxFragment(c)) return c.children.some((x) => sureTextChild(x, depth))
  if (ts.isJsxElement(c) || ts.isJsxSelfClosingElement(c)) {
    const tag = tagOf(c)
    const hidden = attr(c, 'aria-hidden')?.initializer
    if (hidden && !(ts.isJsxExpression(hidden) && hidden.expression?.getText() === 'false')) return false
    if (attr(c, 'aria-label')) return true
    if (/^[A-Z]/.test(tag) || tag.includes('.')) {
      if (NOT_TEXT_COMPONENT.test(tag.split('.').pop() ?? '')) return false
      // Another component: its own label/children props say what it shows.
      const label = attr(c, 'label') ?? attr(c, 'name') ?? attr(c, 'text')
      if (label?.initializer) {
        const v = ts.isJsxExpression(label.initializer) ? label.initializer.expression : label.initializer
        if (v && sureTextExpr(v as ts.Expression, depth + 1)) return true
      }
      return ts.isJsxElement(c) && c.children.some((x) => sureTextChild(x, depth + 1))
    }
    if (SVG_TAGS.has(tag) || tag === 'img') return tag === 'img' && hasWord(String((attr(c, 'alt')?.initializer as ts.StringLiteral | undefined)?.text ?? ''))
    return ts.isJsxElement(c) && c.children.some((x) => sureTextChild(x, depth + 1))
  }
  return false
}

function isTipTitled(node: Jsx): boolean {
  const init = attr(node, 'title')?.initializer
  const e = init && ts.isJsxExpression(init) ? init.expression : undefined
  return !!e && ts.isCallExpression(e) && e.expression.getText() === 'tip'
}

function isControl(node: Jsx): boolean {
  const tag = tagOf(node)
  if (!/^[a-z]/.test(tag)) return false
  if (tag === 'button' || (tag === 'a' && attr(node, 'href'))) return true
  const role = attr(node, 'role')?.initializer
  if (role && ts.isStringLiteral(role) && CONTROL_ROLES.has(role.text)) return true
  return !!attr(node, 'onClick')
}

function tipNamedKey(rel: string, node: Jsx): string {
  return `${rel}:${tagOf(node)}:${attr(node, 'title')!.getText().replace(/\s+/g, '')}`
}

function tipNamedOnly(node: Jsx): boolean {
  if (!isControl(node) || !isTipTitled(node)) return false
  if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || hasSpread(node)) return false
  if (attr(node, 'aria-hidden')) return false
  // A field's placeholder names it.
  if (attr(node, 'placeholder')) return false
  const children = ts.isJsxElement(node) ? node.children : ts.factory.createNodeArray<ts.JsxChild>()
  return !children.some((c) => sureTextChild(c))
}

function scanTipNamed(): { found: string[]; allowedUsed: Set<string> } {
  const found: string[] = []
  const allowedUsed = new Set<string>()
  for (const file of walk(RENDERER, [])) {
    const text = readFileSync(file, 'utf8')
    if (!text.includes('tip(')) continue
    const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    const rel = relative(RENDERER, file).split(sep).join('/')
    const visit = (node: ts.Node): void => {
      if ((ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) && tipNamedOnly(node)) {
        const key = tipNamedKey(rel, node)
        if (key in TIP_NAMED_ALLOWED) allowedUsed.add(key)
        else found.push(`${rel}:${src.getLineAndCharacterOfPosition(node.getStart()).line + 1} ${key}`)
      }
      ts.forEachChild(node, visit)
    }
    visit(src)
  }
  return { found, allowedUsed }
}

describe('controls whose tip was their name still have one', () => {
  it('the scan knows sure text from a glyph or a value it cannot follow', () => {
    const check = (code: string): boolean => {
      const src = ts.createSourceFile('x.tsx', code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
      let hit = false
      const visit = (n: ts.Node): void => {
        if ((ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n)) && tipNamedOnly(n)) hit = true
        ts.forEachChild(n, visit)
      }
      visit(src)
      return hit
    }
    expect(check('const a = <button title={tip("Zoom in")}>+</button>')).toBe(true)
    expect(check('const a = <button title={tip("Close tab")}>{closeGlyph}</button>')).toBe(true)
    expect(check('function M({ children }) { return <button title={tip(t)}>{children}</button> }')).toBe(true)
    expect(check('const a = <button title={tip(t)}><ProjectAvatar name={n} /></button>')).toBe(true)
    expect(check('const a = <span onClick={f} title={tip("New")}><svg /></span>')).toBe(true)
    expect(check('const a = <button title={tip("Zoom in")} aria-label="Zoom in">+</button>')).toBe(false)
    expect(check('const a = <button title={tip("Save the file")}>Save</button>')).toBe(false)
    expect(check('const a = <button title={tip(t)}>{label}</button>')).toBe(false)
    expect(check('const a = <button title={tip(t)}>{row.name}</button>')).toBe(false)
    expect(check('function F() { const word = "Open"; return <button title={tip(t)}>{word}</button> }')).toBe(false)
    expect(check('const a = <button title={tip(t)}>{Math.round(z * 100)}%</button>')).toBe(false)
  })

  it(`no more than ${TIP_NAMED_CONTROLS} controls named only by their tip, and the count only goes down`, () => {
    const { found, allowedUsed } = scanTipNamed()
    expect(
      found.length > TIP_NAMED_CONTROLS ? found : [],
      `controls with title={tip(...)}, no aria-label and no sure text, over the ceiling of ${TIP_NAMED_CONTROLS}`,
    ).toEqual([])
    expect(found.length, `fewer than the ceiling: lower TIP_NAMED_CONTROLS to ${found.length}`).toBe(TIP_NAMED_CONTROLS)
    expect(Object.keys(TIP_NAMED_ALLOWED).filter((k) => !allowedUsed.has(k)), 'allow list entries with nothing left to allow').toEqual([])
  })
})
