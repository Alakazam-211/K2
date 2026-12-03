# Zen Gardens: what the renderer reads from the daemon

This page records exactly what the daemon serves for Zen and what the
renderer sends, so the two halves can be built in parallel and checked
against each other. Source of truth: `.k2/prds/prd-zen-gardens-v1.md`
(G1–G39, Rosson's answers of 2026-10-04) with its vs-live amendments
G40–G66, over `.k2/prds/prd-zen-mode-v1.md` (Z9–Z16, Z58–Z62). Daemon side:
`crates/k2-daemon/src/zen_routes.rs` and `crates/k2-core/src/zen/`. Renderer
side: `src/renderer/lib/zen/`.

Every Zen request goes to **this computer's** daemon through
`scopeForHost('local')` with its owner token. None goes through
`primaryScope()`. Any other token (a Connect login of any role, an app pass,
an agent passport) gets 403 `{error: "zen_local_only"}`, except the Garden
writes a session passport may make (see "Garden Lock" below), and the
paired phone's own door (see "Remote Gardens" below). Bodies over 1,280 KiB
(one 1 MiB widget code file in JSON, plus a quarter for escaping) get 413;
the staged-folder routes take up to 6 MB and `agents/order/set` 160 KB. A
GET on a POST route is 405.

Feature key: `/boot-status` `features` carries **`zen-gardens-v1`** (G19).
The renderer requires it from the local scope; without it, Zen shows safe
mode with "K2 on this computer is older than this app. Update it to use
Gardens." `zen-v1` stays and means the theme routes exist.

**`zen-chrome-v1`** (prd-zen-freeform-chrome FC29) means the page answer
carries `page.chrome`, `page.bands`, `page.edges` and `page.menus`, and a
Garden file may place K2's controls (see "Zen controls" below). A renderer
talking to a daemon without it builds the template's chrome itself (FC32).

## The model

- **Zen is a window mode.** On/off lives in the renderer per window
  (`k2.zen.window.v1.<label>`, with the Garden and the nav rail's view).
  The daemon knows nothing about windows.
- **A Garden** is a personal page on this computer. The list lives in
  `~/.k2/zen/gardens.json` (daemon-written: ids, names, order, templates);
  each Garden's page is `~/.k2/zen/gardens/<id>.toml`.
- **Ids** are `g-` + 8 lowercase hex (`g-3f9a12c0`). They never change:
  rename and reorder keep them. Any request field or query named `garden`
  takes an **id or a name** (a name matches case-insensitively and exactly;
  an id wins).
- **Index** is **1-based** everywhere (the first Garden is `index: 1`;
  ⌘⌥1 is Garden 1).
- **Templates:** `k2.texting@1` (Garden 1: Agents beside Conversation)
  and `k2.blank@1` (Garden 2 and every new Garden: the empty-Garden widget).
- **First Gardens** (Rosson, 2026-10-04): `setup` on an empty list makes
  **Garden 1** (`k2.texting@1`) and **Garden 2** (`k2.blank@1`, nothing in
  it but the empty-Garden widget: ask your agents to build it). Only an
  empty list seeds, so running `setup` again makes nothing, and a deleted
  Garden 2 never comes back.
- **No migration.** Per-Home Zen never shipped (Rosson, 2026-10-04). A folder
  left from that era (`pages/`, `homes.json`) is ignored, and it counts as not
  set up until `setup` adds Garden 1 and Garden 2.

## Requests

| Call | When | Body or query | Answer |
|---|---|---|---|
| `GET /cli/zen/gardens` | Zen turns on in a window; every local `zen_changed` | none | `{ok, setUp, gardens: [Garden]}`. **Always 200**: `setUp: false, gardens: []` when Zen isn't set up, so "not set up" differs from "down" |
| `POST /cli/zen/setup` | Turning Zen on when `gardens` said `setUp: false` (once) | `{}` | `{ok, path, createdFolder, createdDefault, migrated: null, gardens: [Garden], changed}`. `createdDefault`: this call made Garden 1 and Garden 2. Idempotent. The only route that creates `~/.k2/zen` |
| `GET /cli/zen/get` | Showing a Garden; Try again; every `zen_changed` | `?garden=<id|name>` (omit for the first Garden) | the page answer below |
| `POST /cli/zen/garden/new` | **+ New Garden** in the switcher | `{name, template?: "blank"\|"texting", seedHome?, at?}` | `{ok, garden: Garden, file, path, changed}` |
| `POST /cli/zen/garden/rename` | CLI and agents (Q6) | `{garden, name}` | `{ok, garden: Garden, changed}`; the same name again is `changed: false` and emits nothing |
| `POST /cli/zen/garden/reorder` | CLI and agents | `{garden, to}` (`to` is 1-based) | `{ok, gardens: [Garden], changed}` |
| `POST /cli/zen/garden/template` | **Start with the default** on an empty Garden; `k2 zen garden template` | `{garden, template: "texting"\|"blank", force?}` | `{ok, garden: Garden, template, file, path, snapshot, replaced: [key], changed}`. Turns the Garden into that template's stub with the **same id, name and place**; the list entry names the template. The old file is kept in `.history/gardens/<id>.toml/` first (`snapshot`). A Garden already on the template with nothing of its own is `changed: false` (nothing written, no event). A file with its own top-level keys (layout, widgets, theme tables) is 409 `garden_has_changes` unless `force`; `replaced` lists what `force` replaced |
| `POST /cli/zen/garden/delete` | CLI and agents | `{garden}` | `{ok, deleted: <id>, name, snapshot, gardens: [Garden], changed}` |
| `POST /cli/zen/theme/set` · `next` · `prev` · `new`, `GET /cli/zen/theme/list` | theme picker and keys | see Themes | |
| `GET /cli/zen/status` | CLI | none | `{ok, setUp, path, gardens: [Garden], watching, message}` |
| `GET /cli/zen/validate`, `GET /cli/zen/history`, `POST /cli/zen/reset`, `POST /cli/zen/reload`, `GET /cli/zen/doctor` | CLI | `garden=` / `{garden}`, `file=`, `theme=` | for the CLI |

`Garden` (one entry of every list above):

```jsonc
{
  "id": "g-3f9a12c0",
  "name": "Launch room",            // 1–60 characters, unique without regard to case
  "index": 2,                       // 1-based position
  "template": "k2.blank@1",         // what it was made with; its file may name another
  "hasFile": true,                  // gardens/<id>.toml exists
  "createdAt": "2026-10-04T18:00:00Z",
  "theme": "paper",                 // its own theme pick, or null (follows the computer)
  "locked": false,                  // Garden Lock (zen-garden-lock-v1); absent on older daemons
  "seedHome": "<home id>"           // only when garden/new was given one (G27)
}
```

### Errors

| Status | `error` | When |
|---|---|---|
| 404 | `zen_not_set_up` | any route but `gardens`, `status`, `doctor` and `setup` before setup. `message`: "Zen isn't set up on this computer. Turn it on with the Zen toggle in the K2 app's top bar." `garden/new` never sets Zen up |
| 404 | `unknown_garden` | `{garden, gardens: [ids], message}`: no Garden with that id or name |
| 409 | `garden_exists` | `garden/new` or `garden/rename` onto a name in use (case aside). `message`: "You already have a Garden called “Notes”." |
| 409 | `last_garden` | `garden/delete` of the only Garden. `message`: "That's your last Garden." |
| 409 | `garden_has_changes` | `garden/template` without `force` onto a Garden whose file sets its own layout, widgets or theme tables (or doesn't parse). `{garden, keys: [top-level key], message}`. Nothing is written |
| 423 | `garden_locked` | a session passport's Garden write naming a locked Garden. `{garden, name, message}`; `message`: "“Diary” is locked. Agents can't change it. Ask the person to unlock it in Settings → Gardens." Nothing is written |
| 400 | `bad_request` | a name that is empty or over 60 characters, `at`/`to` outside the list, an unknown `template`, an unknown body field (bodies are strict), or the old `home` key/query |
| 404 / 409 | `unknown_theme` / `theme_exists` | as before (Themes) |

**Removed** (G13): `POST /cli/zen/page/ensure` and `POST /cli/zen/homes/sync`.
They have no policy rows. A POST to either is refused by the top-level
method guard (405, like any path that isn't a POST route); a GET is 404
`{error: "unknown zen route"}`. A `home=` query or `home` body field on any
Zen route is 400, never silently ignored.

**Delete** moves the page file into `.history/gardens/<id>.toml/` (the
`snapshot` name) with a `deleted.json` record of the list entry, and drops
the Garden's theme pick. Nothing is removed without a copy in history.
`GET /cli/zen/history?garden=<deleted id>` still lists it (`deleted: true`).
A restore verb is later (Q8).

## `GET /cli/zen/get` answer

```jsonc
{
  "ok": true,                      // not read; a page present is what counts
  "schema": 1,                     // any other value: "this K2 reads Zen schema 1" (safe mode)
  "version": "b3f…",               // changes whenever anything below changes (Garden name included)
  "garden": { "id": "g-3f9a12c0", "name": "Launch room", "index": 2 },   // replaces v1's `home`
  "page": {
    "template": "k2.texting@1",
    "layout": {
      "kind": "columns",
      "split": [34, 66],           // percent per column; adds up to 100
      "minWidths": [240, 360],     // px per column
      "columns": [{ "size": 34, "min-width": 240, "widget": "agents" }, …]   // `widget`: first widget in it
    },
    "widgets": [ Widget, … ],      // CONTENT widgets only: never a chrome kind (FC28)
    "controls": [                  // the template's list as is while the chrome is the template's
      { "kind": "garden-switcher", "placement": "top-left" },
      { "kind": "drag-region", "placement": "top" },
      { "kind": "zen-toggle", "placement": "top-right" },
      { "kind": "add-agent", "placement": "widget-bottom-left", "widget": "agents" }   // texting only
    ],
    "chrome": {                    // K2's controls (FC29); zen-chrome-v1
      "from": "template",          // "template" | "garden" (the Garden file placed its own)
      "items": [ ChromeItem, … ]
    },
    "bands": {                     // ids (content and chrome) in draw order; null = no such band
      "top":    { "start": ["garden-switcher"], "center": [], "end": ["usage", "theme-picker", "zen-toggle"] },
      "bottom": null
    },
    "edges": [                     // column edges that hold something, by column, top before bottom
      { "column": 1, "edge": "bottom", "start": [], "center": [], "end": ["zen-toggle"] }
    ],
    "menus": { "more": ["garden-switcher", "theme-picker", "zen-toggle"] }   // menu id → item ids, file order
  },
  "theme": { … }, "themes": [ … ], "chrome": { … }, "motion": { … },     // see Themes
  "errors":   [{ "file": "gardens/g-3f9a12c0.toml", "line": 7, "col": 1, "message": "…" }],
  "warnings": [ … same shape … ],
  "lastGoodAt": "2026-10-04T18:00:00Z",
  "sources": { "zen.toml": "file", "gardens/g-3f9a12c0.toml": "snapshot:…", "themes/basic/theme.toml": "default" }
}
```

**The daemon honours the page's template** (G40). The page is the Garden
file's `template` (else the template the Garden was made with), then the
file's `[layout]` and `[[widget]]` in place of the template's (G38). A file
with errors keeps its last good version: `get` answers **200** with the last
good `page` plus `errors`. A non-2xx status, or a body with no `page`, puts
the window into safe mode.

### Templates

| | `k2.texting@1` (Garden 1) | `k2.blank@1` (Garden 2, new Gardens) |
|---|---|---|
| layout | 2 columns, `[34, 66]`, min `[240, 360]` | 1 column, `[100]`, min `[320]` |
| widgets | `agents` (column 0, `home-picker: true`), `conversation` (column 1, `agents: "agents"`), `nav-rail` (id `nav`, column 0) | `garden-empty` (column 0; caps `agents:read`, `thread:read`, `thread:post`, `gardens:template`) |
| controls | `garden-switcher`, `drag-region`, `zen-toggle`, `add-agent` | `garden-switcher`, `drag-region`, `zen-toggle` |
| chrome (FC30) | top band: `garden-switcher` (start); `usage`, `theme-picker`, `zen-toggle` (end) | the same |

**Required controls** (G24; Rosson, 2026-10-04: exactly two):
`zen-toggle`, `garden-switcher`. Every template places both as chrome and
declares both in `controls`, plus `drag-region`, which K2 binds for window
drag but never checks. A Garden file that places any chrome must place
both (FC24), so no page can drop one. Safe mode always draws the
template's chrome without usage and theme (FC22).
`home-switcher` and `home-option` are gone from Zen. The renderer binds `garden-option` (with its Garden id) the way it
bound `home-option`. Template controls get the caps `agents:add` and
`gardens:manage` (G29); widgets never get `gardens:manage`. The built-in
`garden-empty` widget alone gets `gardens:template` (Start with the
default on its own Garden).

### `Widget`

```jsonc
{
  "id": "agents",                  // unique on the page
  "kind": "agents",                // agents | conversation | nav-rail | garden-empty
  "slot": "column",                // "column" (default) | "top" | "bottom" (the bands); a string, more values later
  "column": 0,                     // absent for a band widget
  "edge": "bottom",                // only when the file set it: a row item at that column edge
  "align": "end",                  // only when the file set it: start | center | end
  "weight": 3,                     // only when the file set it (0.46.1): 1–12, its share of the column's height
  "props": { … },                  // EVERY prop is present: the daemon fills K2's defaults
  "caps": ["agents:read", "agents:add", "presence:read"],   // K2's, by kind; a file can't name caps
  "source": "builtin"
}
```

Caps by kind: `agents` → `agents:read, agents:add, presence:read`;
`conversation` → `agents:read, presence:read, thread:read, thread:post`;
`garden-empty` → `agents:read, thread:read, thread:post`;
`nav-rail` → `app:navigate`.

Props (Rosson, answer 5: a widget shows **a whole Home group** or **one agent
filtered from a Home group**):

| kind | prop | type | default | meaning |
|---|---|---|---|---|
| `agents` | `mode` | `"home"` \| `"agent"` | `"agent"` when `agent` is set, else `"home"` (always sent) | whole Home group, or one agent |
| `agents` | `home` | string | unset | the Home group to show, by id **or name**; unset = the Garden's `seedHome`, else the window's selected group (G27) |
| `agents` | `agent` | string | unset | in `mode: "agent"`, the one agent's name or address in that group |
| `agents` | `home-picker` | bool | `false` (texting: `true`) | the widget's own Home picker; never moves the Home page |
| `agents` | `order` | `"home"` | `"home"` | row order |
| `agents` | `server-tag` | bool | `true` | tag rows from another server |
| `agents` | `preview` | bool | `true` | last message under each row |
| `agents` | `status` | list of `working`, `idle`, `needs-you` | all three | which live statuses show (`monitoring` shows with `working`, `unverifiable` with `idle`; a row's `activity` is one of `working`, `monitoring`, `needs-you`, `unverifiable`, `idle`, prd-daemon-activity-and-thread-working-v1 Q13) |
| `conversation` | `agents` | string (a widget id) | the page's first `agents` widget (column order) | follow that widget's picked agent; **always sent** unless `agent` is set |
| `conversation` | `agent` | string | unset | pin one agent's conversation (name or address), no list needed |
| `conversation` | `home` | string | unset | with `agent`: the Home group to look it up in (id or name) |
| `conversation` | `compose` | bool | `true` | the compose box |
| `conversation` | `attachments` | bool | `true` | attachments in the box |
| `conversation` | `load-older` | bool | `true` | load older on scroll |

`nav-rail` has one prop, `orientation` (`"row"` | `"column"`, always sent):
`"row"` when the rail is in the top band (the only orientation allowed
there), else `"column"` unless the file sets `"row"` (Rosson, 2026-10-06).
In a column it is a thin (44px), icon-only rail drawn at the **left edge of
its column, outside the column's box**; it takes no share of the box (a
`"row"` rail in a column runs across the top of the column instead). With
`slot = "top"` it is a **row of four icons in the top band, immediately
right of the Garden switcher**, 36px high with 30px buttons; the glass pill
slides sideways, and the current view and Tickets badge work the same. Top to bottom: **My Home** (current: the Garden
itself), **Agents**, **Projects**, **Tickets** (with the top bar's waiting
badge), each with the top bar's page name as its tooltip. Each switches the
Garden's **view** in this window, inside Zen (`app.open`; Rosson,
2026-10-04): Zen stays on and the app page under Zen never changes. The view
shown is the rail's current item, and it is remembered per window in
`k2.zen.window.v1.<label>` (`view`: `home`, `agents`, `projects` or
`tickets`; missing means `home`). The views are drawn by the renderer from
the Garden's own page (`lib/zen/zen-rail-views.ts`); the template's
controls never change, so a view switch can't fail the required-controls
check:

- **My Home**: the Garden's page.
- **Agents**: the same page, but every `agents` widget lists this server's
  workspaces the way the app's Agents page does (pinned first; with focus
  groups on, the active group's and the ungrouped ones), with the app's
  focus-group dropdown in place of the Home picker when focus groups are
  on, and no Add agent row.
- **Projects**: "Coming soon — or build a new one yourself!", where the
  link is the empty Garden's Ask my agent.
- **Tickets**: the Tickets page's board (list + item, HTML brief) in a
  liquid glass look, chat only (no terminal).

Only `k2.texting@1` places it (column 0, `"column"`); a Garden file may
place it like any built-in widget, in a column or in the top band. A Garden
without a rail ignores the view.

`garden-empty` has no props. It shows "This Garden is empty." / "Ask your
agents to add things to this Garden." and **Ask my agent** (G28) until the
Garden's file declares `[[widget]]`.

### What a Garden file may declare (G38)

```toml
schema = 1
template = "k2.blank@1"            # or "k2.texting@1"
[layout]
kind = "columns"
canvas = "framed"                  # or "full": the page is the whole window (the Diary)
[[layout.column]]
size = 40                          # percent; the sizes add up to 100
min-width = 240                    # px, 0–800 (default 0)
[[layout.column]]
size = 60
[[widget]]
id = "work"
kind = "agents"                    # agents | conversation | nav-rail (garden-empty only from the template)
column = 0
[widget.props]
home = "Work"
agent = "corvina"                  # one agent → mode "agent"
```

**Weight (0.46.1).** Widgets stacked in one column's body share its height
equally. `weight = 1..12` on a `[[widget]]` gives it that share instead
(`weight = 3` above `weight = 1`: three quarters and one quarter). Only a
widget in a column's body takes it; a band widget, a menu item, a Zen
control or a row at a column edge with `weight` is an error. A column whose
widgets set no weight draws exactly as before.

A widget may sit in the **top band** instead of a column (Rosson,
2026-10-06):

```toml
[[widget]]
kind = "nav-rail"
slot = "top"                       # "column" (default) | "top"
```

- `slot` is `"column"` (the default: needs `column = n`), `"top"` or
  `"bottom"` (the page's bands), or `"menu"` (a Zen control inside a menu;
  see below). It is a string so later slots are new values, not a new key;
  any other value is an error.
- Content kinds in the schema's one allowlist, `BAND_WIDGET_KINDS`
  (`nav-rail` today), and every chrome kind fit a band; any other kind in a
  band is an error naming both lists. At most 2 content widgets per band
  (`MAX_BAND_WIDGETS`) and 8 items in all (`MAX_BAND_ITEMS`).
- A band widget has no `column` (an error if set), and its `id` may be
  left out: it is then its kind (`"nav-rail"`).
- **One rail per page:** with a `nav-rail` in a band, any other `nav-rail`
  on the page (column or band) is an error at its line.
- A band widget is a content widget, so it is part of the file's content
  list, which replaces the template's: on the texting template, declare
  `agents` and `conversation` too. It does NOT replace the template's
  chrome: with the template's chrome, a band widget sits after the Garden
  switcher in `start` (or before the template's end group in `end`), so the
  toggle keeps its corner.

### Zen controls: chrome widgets (prd-zen-freeform-chrome, zen-chrome-v1)

K2's controls are widgets too. A Garden file places them with `[[widget]]`:

```toml
[[widget]]
id     = "x"            # optional outside a column's body (defaults to the kind)
kind   = "garden-switcher" | "zen-toggle" | "usage" | "theme-picker" | "menu"
slot   = "column" (default) | "top" | "bottom" | "menu"
column = 0              # slot = "column" only
edge   = "top" | "bottom"           # slot = "column" only (default "top")
align  = "start" | "center" | "end" # bands and edges (default "start")
menu   = "more"         # slot = "menu" only: the menu widget's id
[widget.props]          # menu only: icon = "dots" | "bars" | "zen", label = "…" (≤ 24)
```

- **Two groups, two replace rules (FC3).** Content (`agents`,
  `conversation`, `nav-rail`) and chrome are separate. Declaring any
  content widget replaces the template's content; declaring any chrome
  widget replaces **all** of the template's chrome (`chrome.from:
  "garden"`), and chrome you don't place is not shown. A file with only
  one group keeps the template's other group.
- **Required:** a file that places any chrome must place `zen-toggle` and
  `garden-switcher`, each exactly once, directly (a band or a column edge)
  or as a top-level item of a menu. Otherwise validate fails at the first
  chrome widget's line: "This file places Zen controls, so it replaces the
  template's. It must also place a zen-toggle (the way out): …".
- **Where:** a band item sits in `start`, `center` or `end` of its band.
  A chrome item with `slot = "column"` sits at that column's `edge`
  (a row; the column must exist). A `nav-rail` with an `edge` (or
  `orientation = "row"`) is a row at that edge. `agents` and
  `conversation` fill their column and take no `edge` or `align`.
- **Order** is file order inside each group; in `end` the **last** item
  sits in the corner. There is no `order` key.
- **Menus:** `kind = "menu"` sits in a band or at a column edge and holds
  the items whose `slot = "menu"` and `menu = "<its id>"`: only
  `zen-toggle`, `garden-switcher`, `theme-picker`, `usage`. No menu inside a
  menu, no content in a menu, 1–6 items each, at most 3 menus. `slot =
  "menu"` without `menu`, or a `menu` naming no menu, is an error; so is
  `menu` on any other slot.
- **Limits** (counted after each kind is known): 12 content widgets, 10
  chrome widgets, 8 items per band (2 content), 4 per column edge. Each
  chrome kind at most once, except `menu`.
- **Never placed:** `kind = "drag-region"` is an error ("K2 makes the empty
  space in every band drag the window; there is nothing to place.").
- **Caps:** a file never names them. `garden-switcher` gets
  `gardens:manage`; the others get none (FC31).
- **The user guide** (FC33–FC35): `k2 zen guide [topic] [--json]` teaches
  this grammar in static pages of at most 80 lines, with no daemon needed;
  `k2 zen guide example <name> --toml` prints whole Garden files to pipe
  into `gardens/<id>.toml`. `tests/cli/zen_guide.sh` validates every example
  against a headless daemon, and `it_zen/zen_core.rs` (`fc_t17_*`, `fc_t18_*`)
  checks the examples and the pages against these tables, so a grammar
  change the guide doesn't follow fails a test.

`ChromeItem` (every key K2 fills):

```jsonc
{ "id": "zen-toggle", "kind": "zen-toggle", "slot": "bottom", "align": "end", "props": {}, "caps": [] }
{ "id": "zen-toggle", "kind": "zen-toggle", "slot": "column", "column": 1, "edge": "bottom", "align": "end", "props": {}, "caps": [] }
{ "id": "zen-toggle", "kind": "zen-toggle", "slot": "menu", "menu": "more", "props": {}, "caps": [] }
{ "id": "more", "kind": "menu", "slot": "top", "align": "end", "props": { "icon": "dots", "label": "More" }, "caps": [] }
```

`bands`, `edges` and `menus` list ids in draw order, computed by the
daemon, so the renderer only draws. With the template's chrome,
`controls` is the template's list as is. With the Garden's, `controls`
lists `garden-switcher` and `zen-toggle` with placements `"<band>-<align>"`
(`"bottom-start"`), `"column-<n>-<edge>-<align>"` (`"column-1-bottom-end"`)
or `"menu:<id>"`, then `drag-region` (`"bands"`), and `add-agent` when the
page has an Agents widget. Older apps read only each control's `kind` and
ignore `chrome`, `bands`, `edges` and `menus`, so they keep drawing their
own top band with both required controls (FC32). A file whose `widget`
key holds only chrome still counts as the file's own changes, so `k2 zen
garden template` needs `--force` (FC49).

1–3 columns, at most 12 content widgets. A `caps` key anywhere is an error;
`[[control]]` is a warning and ignored ("[[control]] is ignored: place
controls with [[widget]] kind = \"zen-toggle\" (see k2 zen guide bands)");
an unknown kind or prop is an error
at its line; a widget's `column` must exist in the effective layout; a
`conversation`'s `agents` must name an `agents` widget on the page; a
`conversation` with neither `agents` nor `agent` needs an `agents` widget to
follow. Theme tables restyle that Garden only.

## Themes (Omarchy additions, 2026-10-04)

`theme` changed shape for theme bundles. It is no longer
`{scheme, colors, type, shape}`. `chrome` and `motion` stay top level.

```jsonc
"theme": {
  "name": "basic",              // the active theme for this Garden (its id, lower case)
  "label": "Basic",             // what people see (Rosson, 2026-10-04): a built-in's label, else the id with a capital
  "builtin": true,              // shipped inside K2 (read-only)
  "user": false,                // ~/.k2/zen/themes/<name>/theme.toml exists (for a built-in: an override)
  "scope": "global",            // "garden" when the Garden has its own pick
  "tokens": {
    "scheme": "auto",           // auto | light | dark
    "colors": { "light": { "canvas": "#…", …, "idle": "#…", … }, "dark": { … } },  // `idle`, no `unread` (decision 9)
    "shape": { "radius": 14, "bubble-radius": 18, "gap": 12, "list-width": 300 }
                                // + "drawer-radius" (the activity drawer's corners) only when a layer sets it (Glass: 17)
  },
  "font": {                     // one font for the whole Zen page AND its terminals
    "family": "system", "stack": "-apple-system, …", "monospace": false,
    "size": 14, "lineHeight": 1.45,
    "terminal": { "family": "meslo", "stack": "\"MesloLGM Nerd Font\", …", "monospace": true }
  },
  "terminal": { "palette": { "light": { "foreground", "background", "cursor", "cursor-text",
                "selection", "black" … "bright-white" }, "dark": { … } } },
  "background": {               // only when the theme names an image
    "dataUrl": "data:image/png;base64,…", "mime": "image/png", "bytes": 12345,
    "file": "background.png", "fit": "cover", "opacity": 1, "lastGood": false
  }
},
"themes": [ { "name": "basic", "label": "Basic", "builtin": true, "user": false, "summary": "…", "active": true }, … ]
```

- **Font.** `font.stack` is the CSS `font-family` for the Zen root.
  Terminals in Zen use `font.terminal.stack`. That is the same family when
  `font.monospace` is true. A proportional family (system, rounded, serif)
  pairs with `meslo` in terminals, because a terminal grid needs
  fixed-width glyphs. Families are system stacks or fonts the app already
  bundles: meslo, jetbrains-mono, fira-code and lilex. Nothing loads from
  the network.
- **Background: served as a `data:` URL.** The app CSP allows
  `img-src 'self' asset: data: blob:` and has no `http://127.0.0.1`. A
  daemon image route would therefore be blocked, and it would also need the
  owner token in the URL. The locked frame CSP (`lib/frame-csp.ts`) allows
  `img-src data: blob:`, so v2 widgets in a frame can use the same URL.
  Images are capped:
  - types: `.png`, `.jpg`/`.jpeg`, `.webp` and `.gif`. No SVG.
  - size: 2 MB (2 097 152 bytes).
  - content: the bytes must match the extension. Links are refused.

  A bad image is reported in `errors` with the file and line of
  `image =`. The theme's last good image is then served with
  `lastGood: true`. The renderer should paint `dataUrl` under the Zen root
  with `fit` (`cover|contain|tile|center`) and `opacity`.
- **Layering.** For one Garden the stack is, lowest first:
  1. K2's built-in `basic` theme;
  2. K2's built-in copy of the active theme;
  3. `themes/<active>/theme.toml`;
  4. `zen.toml`;
  5. `gardens/<id>.toml`.

  The built-ins are `basic`, `paper` and `midnight` (Rosson, 2026-10-04:
  `basic` was called `default`; a saved pick of `default` in an existing
  `active.json` reads as `basic`, quietly, unless the person has a theme of
  their own called `default`). They are embedded in
  the daemon and read-only. `~/.k2/zen` holds only the user's changes, and
  the `zen.toml` stub is empty. Page templates are the same: the built-in
  `k2.texting@1` and `k2.blank@1` are the defaults, and a Garden file holds
  only its changes (theme tables, and optionally its layout of built-in
  widgets).
- **Errors.** A theme file with errors keeps its last good version, the
  same way as `zen.toml`. The errors come back in `errors` with
  `file: "themes/<name>/theme.toml"`. If a theme pick points to a deleted
  theme, `basic` is shown and a warning is added for `active.json`.

| Call | Body | Answer |
|---|---|---|
| `GET /cli/zen/theme/list` | `?garden=<id|name>` | `{active, scope, global, garden, gardenTheme, missing, themes}` |
| `POST /cli/zen/theme/set` | `{name}`, or `{name, garden}` for one Garden, or `{garden, clear: true}` to drop the Garden's pick | `{ok, theme, scope, garden, changed}` |
| `POST /cli/zen/theme/next` and `/prev` | `{}` or `{garden}` | same as set; cycles `themes` in order and wraps |
| `POST /cli/zen/theme/new` | `{name, from?}` | `{ok, name, file, path, from, copiedImage, changed}`; 409 `theme_exists` when the theme is already there |
| `POST /cli/zen/reset` | `{theme}` (as well as `file` and `garden`) | removes an override of a built-in theme (`restored: "builtin"`) |

An unknown name gets 404 `{error: "unknown_theme", theme, themes, message}`
and changes nothing. Each switch emits one `zen_changed`, so the renderer
re-`get`s. Cycle order: built-ins first in K2's order, then the user's
themes by name. The renderer calls next and prev (Flag 7).

## `theme`, `chrome`, `motion`: what the S5 engine reads

Source: `src/renderer/lib/zen/zen-theme-engine.ts`, `zen-chrome.ts`,
`zen-motion.ts`, `zen-tokens.ts` and `zen-page.ts`. The renderer reads the
daemon's `theme` shape from the section above. Only the names below are
read. Any other key is ignored, logged once, and never reaches CSS. A value
that is present but doesn't parse keeps the last good value for that key. A
key left out gets K2's default, which is the built-in `themes/basic.toml`;
`zen-theme-engine.test.ts` checks that the two match.

```jsonc
"theme": {
  "name": "basic", "builtin": true, "user": false,
  "scope": "global",                   // "garden": a switch carries the Garden (Flag 7)
  "tokens": {
    "scheme": "auto",                  // auto | light | dark
    "colors": { "light": { "canvas": "#faf7f2", … }, "dark": { … } },   // 16 tokens each
    "shape":  { "radius": 14, "bubble-radius": 18, "gap": 12, "list-width": 300 }
  },
  "font": {
    "family": "system",                // a FONT_FAMILIES name; the CSS stack comes from K2's own table
    "size": 14, "lineHeight": 1.45,
    "terminal": { "family": "meslo" }  // used when it is a fixed-width family K2 knows
  },                                   // `stack` and `monospace` are accepted and not read
  "terminal": { "palette": { "light": { "foreground": "#…", "cursor-text": "#…", "bright-black": "#…", … },
                             "dark":  { … } } },
  "background": { "dataUrl": "data:image/png;base64,…", "fit": "cover", "opacity": 1 }  // optional
},
"themes": [{ "name": "basic", "label": "Basic", "builtin": true, "user": false, "active": true }, …],   // the picker shows `label` (else the id with a capital) and sends `name`
"chrome": { "corners": "system", "stoplights": "round", "stoplight-offset": [0, 0] },   // stoplights: round | square | hidden
"motion": { "animations": { "<name>": { "on": true, "speed": 3, "bezier": [0.22, 1, 0.36, 1], "style": "popin 92%" }, … } }
```

- **Font.** The renderer writes the stack for `font.family` from
  `ZEN_FONT_TABLE`, which is a byte-for-byte copy of the daemon's
  `FONT_FAMILIES`. The daemon's `stack` text is never used as CSS.
  Terminals use `font.terminal.family` when it names a fixed-width family.
  Otherwise they pair a proportional family with `meslo`.
- **Terminal palette.** The renderer reads the active scheme's table. The
  daemon's TOML-style keys map to xterm `ITheme` names: `cursor-text`
  becomes `cursorAccent`, and `bright-black` becomes `brightBlack`. Unknown
  keys in either scheme are rejected.
- **Older shapes**, still read because they cost nothing:
  - tokens flat on `theme`;
  - a `tokens.type` table, `{family, size, line-height}`;
  - `font` as a bare name, or `MesloLGM Nerd Font` / `JetBrains Mono`;
  - a flat palette, xterm-style keys, or 16 ANSI colours as an array;
  - `background` as a bare data URL string.
- **`themes`.** The renderer reads `name`, `builtin` and `user`. If
  `theme.name` is missing, the entry with `active: true` names the active
  theme.

**Flag 5, background.** Only a base64 `data:image/(png|jpeg|webp|gif|avif)`
`dataUrl` is drawn. The app CSP allows `data:` and `blob:` images only, and
Zen loads nothing remote. The image is painted under the page, over the
root's canvas colour:
- `fit` is one of `cover`, `contain`, `tile` and `center`. Any other value
  becomes `cover`.
- `opacity` is 0–1, default 1. The canvas shows through the rest.
- `lastGood` is not read, because the daemon already reports the error.
- Reduced transparency drops the image.

**Flag 6, `motion`.** The renderer rebuilds each curve from the four
`bezier` numbers and the duration from `speed` (tenths of a second). The
`ease`, `durationMs` and `curve` strings are not read.

**Flag 7, theme switch routes.** All three calls go to the local daemon:
- The picker calls `POST /cli/zen/theme/set {name}`.
- ⌃⌘. (Ctrl+Alt+.) calls `POST /cli/zen/theme/next {}`.
- ⌃⌘⇧. (Ctrl+Alt+Shift+.) calls `POST /cli/zen/theme/prev {}`.

When `theme.scope` is `"garden"`, each body also carries `garden: <Garden id>`,
so the switch changes what this Garden shows and its own pick stays its own. The
daemon owns the order and the wrap. The renderer then re-reads `get`, and
`zen_changed` follows the switch as well.

## Event

`zen_changed` is an app-class kind with **no payload** (`{"kind":"zen_changed"}`):
the app bus reaches every Connect login on this daemon, and Garden names are
personal (G15). The renderer re-reads `GET /cli/zen/gardens` and
`GET /cli/zen/get` on each event (two local requests).

Exactly **one** event per effective change, whoever made it:
- `garden/new`, `garden/rename` (a real rename), `garden/reorder` (a real
  move), `garden/delete`;
- a save of `gardens/<id>.toml`, `zen.toml` or a theme file (the watcher,
  250 ms debounce; a burst is one event);
- a theme switch, `reset`, `setup` when it changes anything.

A no-op (the same name, the same position, a save with the same bytes, a
write to `grants.json`) emits nothing. `gardens.json` is not watched:
only the `garden/*` routes write it, and they announce their own change. The fingerprint
covers the list (ids, names, order, templates), every live layer and its
diagnostics.

The renderer holds its own app socket to the local daemon
(`subscribeToActiveState(scopeForHost('local'))`) while Zen is on screen,
whichever server the window is on.

## Custom widgets (zen-widgets-v1)

Source of truth: `.k2/prds/prd-zen-user-widgets-v2.md` (UW1–UW72, UWA1–UWA15,
UWB1–UWB30, Rosson's answers in §12–§14.5, the day-0 interfaces in §15).
A custom widget is the agent's own HTML, CSS and JS in
`~/.k2/zen/widgets/<name>/`, placed with `[[widget]] kind = "custom"`, and run
in a sealed frame. `/boot-status` `features` carries **`zen-widgets-v1`** when
this daemon serves the routes below. An older local daemon answers 404
`unknown zen route` on `widget/bundle`; the renderer then draws "K2 on this
computer is older than this app. Update it to run custom widgets." in the
widget's box (UW36, UW63).

### Verbs, caps and errors: the verb catalog

The verbs a widget may call, their caps, `portable`/`local`, the feature key
that brought each one, their argument and answer shapes, and the shared error
codes live in **one** place: `crates/k2-core/src/contract/catalog.json`
(UWA1). Nothing here copies them. Read them as:

- `k2 zen guide api`: every widget helper with its cap, reach, feature, a
  one-line example and its errors (no daemon needed);
- `sdk/generated/k2.d.ts`: the frame's `k2` object as TypeScript types;
- `src/renderer/lib/zen/zen-verbs.generated.ts` (`ZEN_VERBS`,
  `ZEN_CUSTOM_VERBS`) and `src/renderer/lib/k2-caps.generated.ts` (`K2_CAPS`
  with each cap's Settings label and plain sentence).

All of them are written by `cargo run -p k2-core --bin contract-gen` and never
edited by hand; `cargo test -p k2-core --lib contract::` and the vitest twin
`lib/contract/contract-generated.test.ts` fail on drift. A widget verb's
answer is the **guest projection** (UWA6): closed shapes, and no field named in
the catalog's `bannedFields` (`path`, `sessionId`, `conversation_id`,
`hostKey`, `token`, …). The catalog test checks every `http` binding against
`ROUTES` (`crates/k2-daemon/tests/it_contract/contract_routes.rs`).

### Names

- A **user widget** is a folder name (the theme-name rule: lower-case letters,
  digits, `-`, `_`, up to 40).
- A **built-in widget** is `k2:<name>@<n>` (`k2:diary@1`), compiled into
  k2-core (`crates/k2-core/src/zen/builtin_widgets/`), never a folder, and
  immutable per version: better code ships as `@2`. A Garden file names the
  version; `k2 zen widget new my-diary --from k2:diary` copies the latest into
  a user folder to edit.
- A **catalog Garden** is a template `k2.<short>@<n>` from
  `crates/k2-core/src/zen/garden-catalog/<short>-<n>.toml`. The Diary
  (`k2.diary@1`, widget `k2:diary@1`) is the first. Catalog Gardens are only
  added when the person picks one in New Garden; never appended to an
  existing list (R5 as changed).
- **The Diary** (Rosson 2026-10-08) is a haunted journal: one page per
  agent on this computer (`<handle>::local` rows only), turned by dragging
  or clicking a page corner or with ←/→ and PageUp/PageDown. Writing on a
  page posts to that agent's Thread; the reply bleeds back in handwriting.
  Its page has no chrome but one ⋯ `menu` (top right) holding the Garden
  switcher and the Zen toggle, so the required-controls check reads the
  menu's button (FC25); ⌃⌘Z still leaves Zen. The widget is the journal
  only; the room is the theme (below).
- **The whole window** (Rosson 2026-10-08). `k2.diary@1`'s `[layout]` says
  `canvas = "full"`: the top band (the ⋯ menu) floats over the page at the
  window's top edge (still a drag area), the column has no margin and no
  glass box, and the widget's frame is transparent with the book centred
  and sized to the window. Its `[catalog]` says `theme = "haunted"`: a
  built-in theme (`themes/haunted.toml`) whose background
  (`haunted-background.webp`, ~17 KB, drawn by
  `scripts/zen-themes/haunted-background.py`, no outside art) covers the
  window behind everything, and whose `[chrome] stoplights = "hidden"`
  hides the window buttons (⌘W / ⌘M and the menu bar still close and
  minimize; ⌃⌘Z or the Zen toggle leaves Zen). A catalog `theme` is the
  Garden's default: its own pick wins, then the template's theme, then the
  global one (`active_theme`; scope `garden`, so a theme switch there
  becomes the Garden's own pick). The study is anyone's theme, and the
  journal sits on any theme.

### The widget in `GET /cli/zen/get`

A custom placement is a content widget in `page.widgets`
(`ZenCustomWidgetPayload` in `src/renderer/lib/zen/zen-custom-types.ts`):

```json
{ "id": "arcade", "kind": "custom", "widget": "agent-arcade", "column": 0,
  "props": { "home": "Work", "config": {} },
  "caps": ["agents:read"], "requested": ["agents:read", "thread:post"],
  "source": "user", "name": "Agent Arcade", "description": "…",
  "reasons": { "thread:post": "…" }, "libs": ["three@0.186"], "libKeys": ["three@0.186.0"],
  "hash": "<sha256 of the bundle without nonces>",
  "state": "ok", "errors": [], "warnings": [],
  "origin": "local", "paused": null }
```

- **No permissions** (Rosson's 0.45.1 smoke, 2026-10-08: "If the widget
  exists, it should be able to interact with agents"). `caps` = requested ∩
  widget caps: a widget in your own Garden gets every Garden-safe cap it
  asks for, with no review card, grant, scope picker or Sending switch. The
  renderer intersects again and forces `source: "user"`.
- **Sources widgets (0.46.1, Rosson 2026-10-17).** A widget that asks for
  `sources:read` keeps `thread:post` and `store:write` when it asks for them
  too (Garden v3's GV48 dropped them). `k2 zen validate` notes the reach
  (`sources_reach_thread`, `sources_reach_store`) and `k2 zen widget show`
  prints it (`reach`). A cap it didn't ask for is still `cap_not_granted`.
- **`reads` (0.46.1).** A manifest may list up to 8 other widgets
  (`"reads": ["fleet-ops-lists"]`, needs `store:read`) whose Garden data it
  reads with `{from}` on `store.get` / `store.list` / `store.changes` (and
  `k2.store.subscribe({prefix, from}, cb)`). Read-only; the other widget
  must be placed on the same Garden; otherwise `not_bound`. The reader's
  maker's rights apply on that widget's data.
- `origin`: `local` (a folder under `~/.k2/zen/widgets/` or a built-in
  `k2:`). The seam for v4's widgets imported from other people: any other
  origin gets no caps and never runs until a review exists
  (`zenWidgetMayRun`); the renderer reads an unknown origin as `other`.
- `paused`: `{at, reason: "runaway"}` while the runaway guard has posting
  paused (see Limits), else `null`.
- **Reach.** A widget's rows are the Garden's reach, resolved on this device
  (`zenWidgetReachRows`): this computer's agents plus every row on the
  person's Home groups (the rooms and servers they connected in Home), at most 8
  live servers. A saved server in no Home group is outside it (`not_bound`).
  Remote rows use the person's own Connect login, so every server's role
  floors still apply.
- `state`: `ok`, `errors` (a newer edit has errors; the last good bundle is
  served), `broken` (errors and no last good bundle).

### Routes

All on the local daemon under `/cli/zen/*`, owner token only, Member policy
rows, request bodies up to 1,280 KiB (6 MB for the staged-folder routes), a GET
on a POST route is 405.

| Route | Body / query | Answer |
|---|---|---|
| `GET widgets` | — | `{ok, widgets: [{name, title, description, caps, hash, state, errors, warnings, placements: [{garden, gardenName, placement, paused}]}]}` |
| `GET widget/bundle` | `?widget=<name or k2:…@n>&garden=<id>?` | `{ok, widget, hash, nonce, html, bytes}`; 404 `unknown_widget`; 409 `widget_broken`. With `garden=` naming a locked Garden, that Garden's frozen copy (zen-garden-lock-v1) |
| `POST widget/new` | `{name, from?}` (`hello`, `arcade`, `k2:diary`) | `{ok, name, path, files, changed}`; 409 `widget_exists`; 404 `zen_not_set_up` |
| `POST widget/pause` | `{garden, placement, reason: "runaway"}` | `{ok, paused, changed}`; the renderer's runaway guard tripped. Taking power away: anything Zen accepts |
| `POST widget/resume` | `{garden, placement}` | `{ok, paused: null, resumed, changed}`; the person's Resume click: the Garden's owner person only, i.e. the owner token or a Connect login the owner linked (`ownerAccounts`), whatever its role (a passport, any other login even an Owner-role one, an API key or an app pass gets 403 `owner_only`). Keep as mine, proposal approve and Sign follow the same person rule (0.46.6, GP-B1) |
| `GET templates` | — | `[{id, short, label, description, section, newUsers}]` |

**No grants** (2026-10-08). The first Zen v2 build's grant routes
(`widget/grant`, `widget/revoke`, `widget/sending`, `GET widget/grants`) are
gone (404), and `garden/new` takes no `grant` (400 on the field). Table
`zen_widget_grants` (migration 0138) stays in the schema so existing
databases keep their migration list, but nothing reads or writes it, and
`~/.k2/zen-grant.key` is no longer made or read. The runaway pause is held
in the daemon's memory (a daemon restart clears it, like the renderer's
post counters). `grants.json` stays refused as a `reset`/`validate` target.
`k2 zen widget grant` and `revoke` only print that widgets need no
permissions. Each widget post writes one `zen.widget.post` audit line
(widget, Garden, to, length; never the text), and pause/resume write
`zen.widget.pause` / `zen.widget.resume`.

`validate`, `history` and `reset` take `widget=` (GET) / `{widget}` (POST).
`doctor` gains a `widgets` check.

### The frame protocol

One `MessageChannel` per placement (UW15). On the frame's `load` the host
posts, with one port:

```json
{ "k2": "hello", "v": 1, "caps": ["agents:read"], "features": ["zen-v1", "…"],
  "widget": { "id": "arcade", "name": "Agent Arcade", "garden": "g-test0001" },
  "config": {}, "motion": { "reduced": false } }
```

Then, over the port only:

| Frame → host | Host → frame |
|---|---|
| `{id, verb, args}` | `{id, ok: true, value}` or `{id, ok: false, error: {code, message, cap?, room?, feature?}}` |
| `{sub, verb, args}` | `{sub, value}` per push, or `{sub, error: {code, message, …}}` once when K2 refuses it (the subscription is over; the runtime calls the widget's `onError`, the function after `cb`, or reports it to K2 as an uncaught error) |
| `{unsub}` | — |
| `{ready: true}` (once drawn) | `{ping}` every 5 s after ready |
| `{pong}` | — |
| `{error: {message, stack?}}` | — |
| `{chord}` (forwarded keys) | — |
| `{pointer: "down" \| "up"}` (a trusted primary-button press, for `window.startDrag`) | — |

The frame's first script is `sdk/generated/k2-frame.js` (the shared runtime
`sdk/k2-runtime.js` joined with the catalog's widget verb table as
`K2_CONTRACT`), nonced with the bundle's nonce and outside the widget's code
budget; at most 28 KB (16 KB at first, 24 KB with Garden data, 28 KB with the
0.46.1 SDK below).

**The hello comes after the widget's script.** The host posts it on the
frame's `load`, so a widget's top-level code always runs before it. Calls
and subscriptions made earlier wait for it. `k2.can()`, `k2.config`,
`k2.widget` and `k2.motion` don't: until the hello they read `false` /
empty. A widget awaits `k2.connected` (a Promise that resolves with the
hello's `{caps, features, widget, config, motion}`, or rejects with K2Error
`failed` "not connected" when no hello comes in 10 s) before it reads them:

```js
k2.connected.then(() => {
  if (k2.can('agents.subscribe')) k2.agents.subscribe(draw)
  k2.ready()
}, () => showNote('K2 didn’t start this widget.'))
```

### The widget SDK: typed errors, resilient subscriptions, guards (0.46.1, catalog 11)

All of this lives in the frame runtime (`sdk/k2-runtime.js`); K2's own checks
are unchanged and still run on every call. Types: `sdk/generated/k2.d.ts`.

**Typed errors.** Every refusal is a `K2Error` (`err instanceof k2.K2Error`)
with `name: "K2Error"`, a `code` from the closed list in the catalog's
`errors` (the `K2ErrorCode` type), the `verb`, and `retryable`: true for
the codes the catalog marks retryable (`k2.retryable`, the `K2_RETRYABLE`
type): `not_bound`, `rate_limited`, `unreachable`, `busy`. `cap`, `room`,
`feature` and `last` (the last view on `unreachable`) are carried as before.
Two codes are new in catalog 11:

| Code | When |
|---|---|
| `bad_args` | An argument isn't plain data (a function, a DOM node, a class instance, a cycle, `NaN`). The runtime refuses it in the frame before anything is sent (a call rejects, a subscribe throws); K2 also refuses a message whose `args` isn't a list. |
| `bad_shape` | A handler-object subscription got a value that isn't the verb's shape (a sources card view without `display`/`health`, a store delivery that is neither a list nor `{resync, items}`). It reaches `error`; `data` isn't called, so the widget keeps its last good data. |

**Two ways to subscribe.** Every subscribe helper (and `k2.subscribe`,
`k2.store.subscribe`) takes either form:

```js
// 1. As before: one refusal ends it and reaches onError once. Widgets that
//    retry on their own (the Fleet Ops cards) keep working unchanged.
const off = k2.sources.subscribe(address, draw, (err) => drawGreyed(err.last, err.code))

// 2. A handler object (0.46.1): the runtime re-subscribes on its own.
const stop = k2.sources.subscribe(address, {
  data(view) { draw(view) },                 // a normalised card view
  error(err) { if (err.retrying) drawGreyed(err.last) else showNote(err.code) },
  state(s) { badge(s) },                     // 'live' | 'retrying' | 'ended'
})
```

With a handler object:

- After a retryable refusal (`not_bound` while the placement isn't bound
  yet, `unreachable`, `rate_limited`, `busy`) the runtime calls `error(err)`
  with `err.retrying === true` and `err.attempt` (1, 2, …), and subscribes
  again after 1, 2, 4, 8, 16, then every 30 s; the first value resets the
  backoff. Any other code calls `error` with `retrying === false` and the
  subscription ends (`state('ended')`).
- Values go through the verb's shape guard first: `sources.subscribe`
  values arrive as `k2.shape.view(...)` (always `items` (list), `fields`
  (object), `counts`, `soft {count, of, level}`, `health`, `phase`,
  `display`); the `last` on an `unreachable` is normalised the same way.
  `store.changes` deliveries are checked too.
- The returned function stops it: no `data`, `error` or `state` call ever
  runs after it, including a retry that was waiting and values already in
  flight. Calling it twice is fine.
- K2's host-side hold for `not_bound` (30 s for a placement rebind, 0.46.1
  S3) still applies; past it, the runtime's retry takes over, so a widget
  never has to re-subscribe itself.

**Guards** (`k2.shape`, frozen, never throw): `view(v)` (a normalised card
view, or null), `list(v)` (`v` or `[]`), `obj(v)` (a plain object or `{}`),
`num(v, fallback = 0)` (finite numbers only), `str(v, fallback = "", max?)`.

### Charts and visualisation libraries

Widgets name pinned libraries in the manifest's `requires.libs`
(`"<id>@<version>"`, a version prefix ending at a dot works). K2 vendors
them (`scripts/vendor-zen-lib.sh`: exact npm versions, tarball integrity in
`scripts/zen-lib/vendor-package-lock.json`, per-file size + sha256 in
`src/shared/zen-lib.json`, licences in `NOTICE.md` and next to each copy)
and inlines them as nonced classic scripts after `k2-frame.js`. The frame's
CSP is unchanged: no network, no `unsafe-eval`, no import maps. Chart
libraries in the set: `uplot@1` (new in 0.46.1, about 50 KB: time
series, sparklines, source history), `chart.js@4`, `echarts@6`,
`d3@7`, and `plotly.js-dist-min@4` (a download library, fetched
through the daemon and checked against its pin). The k2-zen skill's
"What's available" section lists every library with its global and notes;
`k2 zen guide libs` says which to pick.

Since 0.46.5 a widget asks for a library's **line**: the major (`uplot@1`), or
`0.minor` below 1.0 (`three@0.186`). K2 updates patches inside a line, so a
patch never breaks a widget; an exact pin still loads (the newest row of its
line, at least that version) with a warning to write the line. A library may
need others (`k2-markdown@1` needs `marked@18` and `dompurify@3`): K2 loads
them first, once. Two lines of one library in one widget is an error. The
daemon resolves the list once (`libKeys` in the page payload, exact keys in
load order) and the frame loads exactly those. A retired line is never
deleted: it becomes a download (fetched on first use, refused under
air-gap) and asking for it warns. `requires.libs` as written is part of the
widget's signed version; a K2 patch inside a line isn't.

### Using the whole canvas (0.45.3)

On a full canvas (`[layout] canvas = "full"`) the top band (about 52 px,
the window's drag strip with K2's controls) floats over the widget's frame.
Two frame rows (renderer impl `frame`, no cap, `zen-widgets-v1`) give that
strip back to the widget (`src/renderer/lib/zen/zen-canvas.ts`):

- `k2.canvas.setHitRegions(rects)`: `rects` are `{x, y, width, height}` in
  CSS px of the frame's viewport; each call replaces the last, `[]` clears;
  at most 32 (`too_large`), finite numbers, width/height ≥ 0 (`failed`),
  clamped to the frame. The runtime sends at most one list every 100 ms
  (the latest; an unchanged list isn't sent), and the band re-plans at most
  every 50 ms. The band then takes no clicks itself: its control groups do
  (above everything: **K2's chrome always wins**, and K2's Linux/Windows
  window cluster is above the whole page), the drag pieces left between the
  holes do (they still drag the window), and a hole lets the click through
  to the frame. When the holes leave no free piece of at least the drag
  minimum (`frame.toml` `controls.drag-min-*`, 120 × 12) outside K2's
  controls, K2 keeps the gaps between its control groups (or, with no
  controls, a centred minimum) as drag area. Column Gardens ignore regions.
- `k2.window.startDrag()`: from the widget's `mousedown`, K2 starts the
  native window drag (`startDragging`, like the band). Honoured only while
  the runtime has reported a trusted primary-button press in that frame
  (`{pointer: "down"}`, sent in the capture phase before the widget's own
  handlers), once per press, within 10 s of it, and only when the frame
  has focus or the pointer. Otherwise `failed`.

### Limits (UW8, UW29, UWB8, UWB9, UWB13)

Code (HTML + JS + CSS after inlining) 1 MB, with one warning above 512 KB
("this widget is large", never an error; 512 KB before 0.46.5, 256 KB before
0.46.4); each asset 1 MB, all assets 2 MB; the bundled page 3.5 MB (3 MB
before 0.46.5); libraries (`requires.libs`, inlined after `k2.js`) up to 8 MB
per widget, outside those (`k2 zen guide libs`). 10 custom widgets per page (6 before
0.46.1). Per widget: 60
calls a second (burst 120), 16 live subscriptions, 64 KB per message, 8 live
servers. Posts are text only, up to 4,000 characters, never files or
secrets; the runaway guard (more than 120 posts in 10 minutes, or 20
identical texts to one agent in 10 minutes) pauses posting (`sending_off`;
the frame keeps running) with a small "Paused: too many posts. Resume"
notice on the widget, in every window, until the person clicks Resume.

### Files, pick and drop, history (garden-blobs-v1, zen-files-v1, garden-history-v1)

prd-garden-board-needs-v1: blobs and `k2.download` (0.46.5, catalog v30);
`k2.pick`, `k2.onDrop` and full history (0.46.6, catalog v32).

**Bytes on the port.** A frame message may carry one transferred
`ArrayBuffer` as `bytes`, only on `blobs.put` (16 MiB) and `downloads.save`
(50 MiB); anywhere else, or anything but an `ArrayBuffer`, is `bad_args`.
The 64 KB message check can't see transferred bytes, so the custom layer
checks them itself. A `blobs.get` reply moves its buffer back the same way
(`{id, ok: true, value, bytes}`). Replies into the frame are not size
capped; a `store.history` page is up to 128 KiB.

**Files.** A value names a file as the exact string
`k2blob:sha256-<64 lowercase hex>`; a write naming a file this widget's data
doesn't hold is `blob_missing`. Files are pending until a key names them
(dropped after 24 h) and kept 35 days after the last key lets go. Quota:
256 MiB per widget, 2 GiB in all.

**Pick and drop (`uploads:pick`).** `k2.pick({accept, multiple, max})` opens
K2's own picker after a press in the frame (within 5 s, once every 2 s,
10 a minute, one at a time) and answers `{files: [{ref, name, size, mime}]}`
(`[]` on cancel; `accept` is up to 20 of `.ext`, `type/*`, `type/subtype`;
the daemon checks each file again). `k2.onDrop(cb)` gets
`{files, x, y}` (frame CSS pixels) for files dropped on the widget, already
in its data: on the desktop K2's drop router hands them to a frame that
listens (and draws a drop ring while a drag is over it); in the web client
the frame sees the drop itself and the SDK keeps the files with
`blobs.put`. A phone never drops: always offer a pick button too. Reading a
picked file back needs `store:read`; the web client's drop also needs
`store:write`.

**History.** Every change keeps its value before (7 days, up to 32 MiB per
widget, oldest trimmed first). `store.history({key | prefix, before, after,
limit})` answers newest first with `value`, `prev`, `prevKind`
(`value` | `none` | `unknown`), `by`, `at`, and `restore` when a restore
wrote it; `oldest` is the oldest rev a restore can go back to.
`store.restore({toRev | at | snapshot, prefixes, except, dryRun})` writes the
chosen keys back as one new rev you can undo (answer `{id, rev, written,
deleted, families, keys}`; `no_history` past the kept changes). A
`store.snapshot({prefixes, except, label})` is a JSON file in the widget's
data (keep its ref under a key); restoring it always uses the keys it saved.
The manifest's `restoreSkips` (key prefixes, at most 16) are left alone by a
restore unless its `prefixes` name them. An agent's restore always names
`prefixes` (the whole widget is the person's: `k2 zen data restore`, or
their settings (the avatar → Settings…) → Gardens → Local Data → Restore…).

**Following changes (`store.subscribe`, `store.changes`; 0.46.12).** A
cursor (`since`) is a store revision, never a time.
- `since: 0`, or a subscribe with no `since`, is "I hold nothing": the
  answer is the whole current state under the prefix, however long ago it
  last changed. It is never `resync`.
- An older cursor is `resync` (409, `reapedRev`) only when a delete under
  the prefix (and inside the reader's grants) may have been dropped after
  it: K2 keeps deletes 7 days, then notes which keys it dropped and at which
  rev for 90 days. A quiet prefix is never a gap, so a cursor taken from a
  list (the newest `rev` under the prefix) keeps working for months. Past
  the notes, or for deletes an older K2 dropped, any cursor below them is
  `resync`.
- `k2.store.subscribe` handles `resync` itself: it lists the prefix again
  and hands `{resync: true, items}` (redraw from `items`), then follows on
  from `reapedRev`. Its first delivery is the current state as a list. A
  widget never needs its own list-then-subscribe fallback.

**Echoes after a restore (GH13).** Restored values are the old values byte
for byte, including bookkeeping fields a widget keeps inside them
(`updatedBy`, `updatedAt`, a batch id). So: match your own echoes by the rev
your write answered; take who and when from the change's `by` and `at`;
treat a change with `restore` as a restore by `by`, and don't re-sync or
re-broadcast it as a fresh edit without checking (a widget that mirrors
keys into access should hold one that widens access and ask the person).

**What a widget can draw to a canvas (U0).** Draw images into a canvas you
export from `data:` URLs (`k2.blobs.get(ref)` then `FileReader`), not
`blob:` URLs. Measured 2026-10-27 in K2's sealed frame
(`tests/frame/canvas-taint.spec.ts`, Playwright 1.61 on macOS): a `data:`
SVG with `foreignObject` does **not** taint the canvas in Chromium or WebKit
(`getImageData` works). But **WebKit encodes no canvas at all in the
sandboxed (opaque-origin) frame**: `toDataURL` answers an empty `data:` URL
and `toBlob` answers `null`, even for a canvas with nothing foreign on it.
So in K2's macOS and Linux webviews (WebKit), make the PNG from
`getImageData` with a small encoder in the widget, then
`k2.download(name, bytes)`; `toBlob` works in Chromium (the web client in
Chrome, WebView2). Still to measure by hand: WKWebView in a signed build,
WebKitGTK, WebView2.

### Thread files, secret cards, ending agents (catalog v50, 0.46.9)

Three additions a client asked for while building a chat Garden.

**`thread.download(address, docId, n)`** (`downloads:save` + `thread:read`).
K2 saves a message's attachment from the agent's server into Downloads,
through the desktop Thread's own save (transfer card, Cancel, toast). No
bytes pass through the frame, so it keeps the original name and type, has
no size cap and takes audio. It always saves quarantined (macOS asks before
it opens). The `downloads.*` rules apply: a press in the frame within 5 s,
once every 2 s, 10 a minute, one at a time, K2's first-time card and the
hourly budget. The daemon still decides who may save. Its refusals come
back by name: `not_granted` (the agent's server says no, an App guest
without `files:download`), `attachment_secret` (the file looks like a
secret now), `not_found` (it's gone). Answers `{saved, name?}`. The
widget's `ThreadFile` now carries `canDownload`: hide the button when it
isn't `true`.

**Secret cards.** A widget sees a secret card as `doc.kind: "secret"` with
`doc.secret = {status, expiresAt}` (`pending`, `answered` or `expired`).
Never the value, name, prompt, sites or how K2 sends it.
`thread.answer(address, cardId)` on a pending one opens K2's own sheet
outside the frame (the permission-card pattern): the compact SecretCard,
saved through the window's own answer path with no widget origin. Only
just after a press in the widget (focus isn't enough), one sheet at a time.
The widget hears `null`; the new status arrives with the Thread's next
view. A choice or value passed along is `bad_args`. The old refusals stay:
a widget never answers with a secret (UW50), and the daemon refuses a
widget-origin answer that carries one. Handoff cards stay refused.

**`agents.end({address})` and `agents.archive({address})`** (garden-local,
`agents:start`, Workbench rows through `/cli/zen/call`, as the person on
this computer). End is `k2 sidecar stop`: K2's sheet first (it stops a
running process mid-turn), an asleep agent answers `{ended: false}` at once,
and someone with it open in a tab is `sidecar_attached`. Archive is
`k2 sidecar archive`: a press is enough, since `k2 sidecar new <name>`
brings it back. A running agent is `sidecar_live`, one in its own worktree
is `worktree_sidecar` (retire it with `agents.settle`). Both take only
sidecars: a workspace's main agent and a heartbeat session are `bad_args`.

### Events

No new event kind: a widget save, a pause and a resume each emit exactly
one payload-free `zen_changed` (UW12, UW37).

## Garden sync with K2's defaults (zen-sync-v1)

prd-zen-garden-sync-defaults-v1. A Garden file still holds only its
changes; what it sits on is now per Garden. Each Garden's **page** (the
template, the widget prop defaults, the frame) and **theme** (the built-in
layers under its theme) is either **synced** (follows K2's improvements) or
its **own copy** (resolves on an archived set of K2's defaults, so no K2
update changes it). The Garden file is never rewritten. A daemon without
`zen-sync-v1` in `/boot-status` has none of this: no switches, no card.

| Call | Who | Body or query | Answer |
|---|---|---|---|
| `GET /cli/zen/sync` | your settings (the avatar → Settings…) → Gardens; `k2 zen sync` | none | `{ok, liveDefaults, k2Version, previousDefaults, migratedAt, gardens: [SyncRow]}` |
| `POST /cli/zen/garden/sync` | the person only (Settings, CLI) | `{garden, part: "page"\|"theme"\|"both", sync: bool}` · `{garden, undo: true}` · `{garden, keep: "previous", part?}` | `{ok, garden: SyncRow, changed, announced}`. A change emits ONE `zen_changed`. GET → 405 |
| `GET /cli/zen/news` | the What's new side card; `k2 zen news` | none | `{ok, items: [NewsItem], copiesWithNewerDefault, liveDefaults, previousDefaults}`, unseen only, newest first |
| `POST /cli/zen/news/seen` | closing What's new; the card's button | `{ids: [id]}` or `{all: true}` | `{ok, seen: [id]}`. GET → 405 |
| `GET /cli/zen/get?garden=<id>&preview=page\|theme\|both` | Settings' Preview in Zen | as `get` | the Garden resolved as if those parts were synced; `sync.preview` names them. Writes nothing |

Every route is owner-token only, like all of `/cli/zen/*`: an agent
passport, a Connect login or an app pass gets 403 `zen_local_only`. Agents
edit Garden files and suggest the switch to the person.

`SyncRow`: `{id, name, index, page: Part, theme: Part, ownChanges: [key] |
null (file doesn't parse), ownChangesError, undo: {parts, at} | null,
keepPrevious: {page, theme}, themeName, themeLabel, themeBuiltin,
themeBase: {name, label}, gardenTheme, damaged: [{defaults, message}]}`.
`Part`: `{mode: "synced"|"copy", defaults?: "d-<16 hex>", since?, reason?,
newerDefault, k2Version?}`; `newerDefault` is true for a copy whose synced
look would differ.

`NewsItem`: `{kind: "catalog", id: "catalog:<short>", short, label,
description, template, version}` or `{kind: "update", id:
"update:<liveFp>:<garden>", garden, gardenName, part, previous, at,
keepPrevious}`. Skip kinds you don't know.

`GET /cli/zen/get` adds two top-level fields:

- `sync`: `{page: {mode, defaults?, since?, newerDefault}, theme: {…},
  preview?}`;
- `frame`: the frame values (GF1, `crates/k2-core/src/zen/frame.toml`) of
  the page's defaults, with the control-check thresholds clamped to K2's
  floor. The renderer reads it from 0.45.2 (S7); until then its constants
  are pinned to frame.toml by `zen-frame-parity.test.ts`.

`version` covers both. A synced page whose file names `k2.<short>@<n>`
shows that family's newest shipped version; an own copy shows exactly the
id it names, from its set. Anything a set doesn't have resolves live.

Files (daemon-written; never edit, never watched): `sync.json`,
`news.json`, `.defaults/<fp>.json` (one archived set per K2 release that
changed a default; never pruned) and a per-Garden mirror
`.history/gardens/<id>.toml/sync.json` that travels with delete. The
one-time upgrade pass (the first Zen read after the first boot of 0.45.1)
makes every Garden whose file sets anything its own copy, page and theme,
and leaves every untouched Garden synced; it writes no Garden file.

Your settings (the avatar → Settings…) → Gardens shows this as ONE
checkbox, "Keep in sync with future template updates"
(prd-garden-lock-and-sync-v1 §4): checked = page and
theme synced, unchecked = both own copies, a dash when they differ; a click
posts `garden/sync` with `part: "both"`.

## The person's order and pins in the Agents widget (0.46.4)

Bixby via Appa 2026-10-22; prd-garden-column-collapse-and-agent-list-v1 §3,
Q3. The person drags rows in a Garden's Agents widget (or moves them with
⌥↑ / ⌥↓) and pins or unpins an agent there (the row's menu: right-click,
Shift+F10 or the context-menu key). That is the person's view state, per
Garden, on this computer: `agents-order.json` under `~/.k2/zen/`
(daemon-written; never in a Garden file, Garden sync, the refresh
fingerprint or `zen_changed`). Agents may read it and never set it.

| Call | Who | Body or query | Answer |
|---|---|---|---|
| `GET /cli/zen/agents/order[?garden=<id or name>]` | the app; agents (`k2 zen agents-order`): the owner token or a local session passport | none | `{ok, gardens: [{id, name, order: [address] \| null, pins: [address] \| null, updatedAt \| null}]}`, every Garden in list order (or the one named) |
| `POST /cli/zen/agents/order/set` | the person only: the owner token (the app). A passport (agent or K2 terminal), a Connect login or an app pass gets 403 `owner_only` (audited) | `{garden, order?: [address] \| null, pins?: [address] \| null}`: an absent key is kept, `null` clears it | `{ok, garden: Row, changed}`. A change emits ONE payload-free `zen_agents_order_changed` (app event); every window re-reads. GET → 405 |

- Addresses are full row addresses exactly as `agents.list()` gives them
  (`handle::local`, `host:port`). Each list holds at most 200, each one
  line and at most 256 bytes (400 `bad_request` otherwise); duplicates
  (case aside) are dropped. Bodies are capped like every Zen body.
- `order` sits on top of the widget's own order (the Home's, the Agents
  view's, or a `list-from` list's): listed rows first, in that order, then
  the rest in the widget's order. ⌘1–9 and ⌘↑ / ⌘↓ follow it.
- `pins: null` (never pinned or unpinned in this Garden) = each agent's
  workspace pin, as before. Once the person pins or unpins in a Garden, the
  Garden's own list alone decides its pin grid (`[]` = no pins there).
- Neither list widens reach: an address the widget doesn't draw is ignored.
- A deleted Garden's entry goes with it. An older daemon answers 404
  `unknown zen route`: the app then shows no drag or pin controls.

## Garden Lock (zen-garden-lock-v1)

prd-garden-lock-and-sync-v1 with Rosson's rulings of 2026-10-13. A locked
Garden can't be changed by agents. The person still renames, rethemes,
resets, starts over and deletes it in the app, and K2's template updates
still reach it while it keeps in sync.

| Call | Who | Body | Answer |
|---|---|---|---|
| `POST /cli/zen/garden/lock` | the person only (Settings, `k2 zen garden lock\|unlock` outside K2) | `{garden, locked: bool}` | `{ok, garden: SyncRow, locked, changed, widgets: [name], announced}`. Owner token only: a passport, a Connect login or an app pass gets 403 `owner_only`. GET → 405 |

- `SyncRow` and `Garden` carry `locked` (and `SyncRow` `lockedAt`).
- **State**: `locked` on the Garden's `sync.json` entry and its mirror.
  Missing means unlocked, so every Garden from before Lock is unlocked.
- **Frozen copy**: `.locks/<id>/garden.toml` (the Garden's live text when
  locked) and `.locks/<id>/widgets/<name>/` (the live bundle of each widget
  folder its page places). Themes and `zen.toml` are not frozen: a theme
  change reaches a locked Garden.
- **File edits**: a locked Garden's live text is always its frozen copy.
  On the next refresh an edited file moves to
  `.history/gardens/<id>.toml/refused/<utc>.toml`, the locked text is
  written back, and the daemon writes the audit line
  `zen.garden.lock_refused` (actor `file_edit`).
- **Agent writes**: inside a K2 terminal `k2 zen garden
  rename|delete|template|reorder`, `k2 zen reset` and `k2 zen theme
  set|next|prev` carry the session passport. The daemon lets them through
  on an unlocked Garden and answers 423 `garden_locked` on a locked one
  (CLI exit 3). Every other Zen route still answers a passport 403
  `zen_local_only`.
- `GET /cli/zen/validate?garden=<locked>` adds `locked: {garden, name,
  message}`; `k2 zen validate --garden` exits 3.

## Remote Gardens: the phone's door (gardens-remote-v1, 0.46.6)

Source: `.k2/prds/prd-gardens-on-phone-v1.md` (+ `-vs-live.md`); the
Companion's document is `contract-gardens-phone-v1.md`; samples the daemon
writes are in `crates/k2-daemon/tests/golden/gardens_remote/` (where text
and a sample disagree, the sample is right). Daemon side:
`crates/k2-daemon/src/zen_remote_routes.rs`.

Every other `/cli/zen/*` route stays this computer's owner token. A paired
phone (K2 Companion) reaches the Gardens only through `/cli/zen/remote/*`:

- **Who:** the owner token, or a live **device session** (from `POST
  /cli/auth/device/pair`) whose login is the **owner person** (a login the
  owner linked, `ownerAccounts`; the same rule as Home sync and the
  Garden-owner routes, GP-B1). The owner person on a password login gets
  403 `garden_device_only`; anyone else (another login of any role, an
  agent or K2 terminal passport, an App pass, an API key) gets 403
  `garden_person_only`. An ended device session gets 403
  `device_session_ended` before any route.
- **One envelope:** every refusal is `{ok: false, error: {code, hint, …}}`.
  On `remote/call` a refusal's `code` is always a catalog error code (the
  runner's own code, when different, rides as `cause`).
- **Audit:** one `zen.remote.*` line per request with `client=phone` (or
  `owner-token`), the login and the device id; never args or values.

| Route | Answer |
|---|---|
| `GET remote/gardens[?since=<cursor>]` | `{ok, serverId, person: "owner", setUp, cursor, full, gardens: [{id, name, index, template, theme, locked, version}]}`. `since` equal to the current cursor answers `full: false, gardens: []`; anything else the whole list |
| `GET remote/page?garden=[&scheme=]` | `GET /cli/zen/get`'s answer without `sources`, plus `remote: {widgets: [{id, run: frame \| native \| placeholder, reason?, frameVersion?}], features}`. `page.phone` is there when the Garden has a mobile layout (below). A `frame` row with a good version has `frameVersion` |
| `GET remote/frame?garden=&placement=[&scheme=]` | `{ok, garden, placement, widget, hash, frameVersion, nonce, scheme, srcdoc, libs: [{slot, key, source, id?, version?, files?, url?, integrity?}], hello}`. `hello` has `view: "phone"`, the merged `config` and `height` (below). `srcdoc` is the desktop wrapper (`frameSrcDoc` + `zenFramePrelude`, the shared golden) with one `__K2_LIB_<n>__` slot per library; 404 `unknown_placement`, 409 `not_a_frame` / `widget_broken` / `stale_widget` |
| `GET remote/lib?id=&version=&file=` (or `?integrity=`), `POST remote/lib/fetch` | Every library a widget loads: bundled ones from the bytes K2's release carries (`zen_lib_bundled`, checked against `src/shared/zen-lib.json`), download and CDN ones from the daemon's checked cache (`/cli/zen/lib/*`). The phone carries no copy and checks each file's sha256 again |
| `POST remote/call {garden, placement, hash, verb, args}` | The catalog's `phone` column first (`door` runs; `later` → 501 `verb_unavailable` + `feature`; `host` / `never` / non-widget → `not_exposed`; unknown → `unknown_verb`), then the same runner as `/cli/zen/call` (placement, live hash, caps, signer gate, pause, budgets): `{ok: true, result}` |
| `GET remote/sources-changes?garden=&placement=&hash=&since=` | `{ok, rev, full, changed: [SourceView], removed: [address]}`: this placement's bound sources only, same gate as `remote/call`. `full: true` for any `since` the daemon can't honour: at or below 0, not a number, older than the last reaped removal, or ahead of `rev` (`/cli/sources/changes` takes the same rule). Not a verb, so a widget can't call it |
| `POST remote/blob/put`, `GET remote/blob/get` | The widget door's blob routes (same bodies and answers) |
| `POST remote/report {garden, placement, hash, event: ready \| error \| refusal, …}` | Logged like `widget/run` (`k2 zen widget errors`) |
| `POST remote/pause`, `POST remote/resume {garden, placement}` | `widget/pause` (anyone the door takes) and the person's Resume |
| `GET remote/agents-order?garden=` | The Agents widget's order and pins, read-only |

The catalog's `phone` column (`host`, `door`, `later`, `never`) is on every
`widget` / `garden-local` row and generated into
`sdk/generated/phone-verbs.json`; the phone hello's `features` are the
desktop frame's minus every feature whose rows are all `later`/`never`
there. No new event: the phone re-reads on `zen_changed`,
`zen_agents_order_changed` and `garden_data_changed`. The headless smoke is
`scripts/test/gardens_remote_smoke.sh`.

### Live sources on a phone (0.46.8)

`sources.list`, `read`, `history` and `refresh` are `door` rows answered by
`garden_data/phone_rows.rs`: `widget` exposure, so `/cli/zen/call` still refuses
them. `sources.subscribe` is `host`: on `sources_changed` the phone calls
`remote/sources-changes` and pushes each changed view.

- **Bound:** only what the placement binds on a phone, from its merged `config`
  or the manifest's fixed list: else 403 `not_bound`. An address with another
  server's host: 409 `server_not_saved` (this daemon holds no logins there).
- **Gate:** the door's own (the owner person's paired phone), then placement and
  live hash (`stale_widget`), `sources:read` (`cap_not_granted`), the signer
  gate (`needs_editor`), the placement's read budget (`rate_limited`), and a
  source's `viewers` floor for the phone's login (`cap_not_granted`). `refresh`
  is once per 15 s per source and 20 an hour per placement and source (429
  `rate_limited`, `retryAfterSecs`), and refused while the placement is paused
  (423 `paused`).
- **What a phone gets:** the stored card view (`sources::view::build`), `address`
  and `reach` added, `fields` as scalars. Never `/cli/sources/show`, `list` or
  `export`: no token, secret name, fetch URL or header reaches a phone. K2 can't
  vet what a source's own extract keeps: that's its author's rule, on the desktop
  too. The person's view: a `shape` source's values are shown and audited
  (`unmasked_read`), as on the desktop, once an hour per person, source and
  placement, with `{via, garden, placement}` in its detail. `sources.history`
  writes one too, for any field but `health`, on the desktop's route as well.
- **Audit:** a read through the door writes one line per device, placement and
  verb per minute, its `n=` the requests it stands for; writes always log, and
  so does a refresh that queues. A verb the catalog doesn't know is `<unknown>`
  on the line and in the key, and a call refused before any placement pays
  spends the device's read budget.

### A Garden's mobile layout (`page.phone`, 0.46.8)

Source: `contract-gardens-phone-v2` (rev 2). **One Garden, two versions:**
every device lists the same Gardens. A Garden is never left off a phone's
list; one with no mobile version uses the default layout. There is no
per-device visibility field. A widget may be left out of `page.phone`.

```jsonc
"page": { "phone": { "screens": [
  { "label": "Fleet", "canvas": "full", "widgets": [{ "id": "fleet", "height": "fill", "config": { "bubble": false } }] },
  { "label": "Talk", "widgets": [{ "id": "agents", "height": "auto" }, { "id": "talk", "height": 420 }] }
] } }
```

- From `[[phone.screen]]` / `[[phone.screen.widget]]` in the Garden file
  (`k2 zen guide phone`), through `garden/put` like any edit, so it needs
  `garden.access`. Sent only when set; the page's `version` covers it; the
  desktop never reads it. `zen_changed` and the feed's `version` announce it.
- **Against a template's widgets** (a file with no content `[[widget]]` of its
  own) what the template decides is a warning on a live file and is left out
  at resolve (no screens left: no `page.phone`), so a K2 update never makes a
  good file an error. `garden/put` still refuses that text
  (`Checked.authoring`). Against the file's own widgets each is an error.
- **`hello`:** `view: "phone"` always; `config` is the desktop's with the
  row's `config` merged over it, key by key; `height` is the row's, else
  `fill` alone on its screen and `auto` in a stack. With no `page.phone`,
  `fill` alone in its column's body and `auto` otherwise (native and
  placeholder widgets count; controls and band items don't). A placement the
  layout leaves out has no `height`. The phone adds only `viewport`.
- **`frameVersion`** covers the bundle `hash`, the hello's `config`, `caps` and
  `height`, and K2's frame runtime. A phone reloads a frame on it, not `hash`:
  a `config` edit moves the page's `version` but not `hash`. With an older
  daemon that doesn't send it, the phone falls back to `hash`.
- **Sources:** `sourceAddresses` stays the desktop frame's bound list.
  `phoneSourceAddresses` (only when there are any) is what a phone's merged
  `config` binds beyond it. A lock and Settings count both.
- **`save.*` through `remote/call`** uses `save:phone~<widget>`, shared by the
  person's phones. A read of a key the phone hasn't set falls back to
  `save:<widget>`; writes and removes never touch it; `save.keys` lists both.
  `~` can't be in a widget's name, so no widget reaches it by name. Deleting or
  moving a widget's data takes it too. `store.*` stays shared.
- **Runtime (`k2-frame.js`):** `k2.view`, `k2.viewport`, `k2.setHeight(px)`
  (posts `{size: {height}}`, at most 4 a second), `k2.onVisible(fn)`; hears
  `{visible}` and `{viewport}` on the port. With `hello.height == "auto"` it
  reports the larger of the body's box and each top-level `scrollHeight`. A
  desktop's hello has neither `view` nor `height`, and none of this posts there.

## Contract changes from the PRD text (flagged for the renderer)

The PRD's route contract is followed; these points were open in it or are
additions, decided here:
1. `index` is **1-based** in every answer.
2. Each `Garden` carries `theme` (its own pick or `null`), for the CLI's
   `*` and a switcher that wants it.
3. `setup` also answers `createdDefault`, `path` and `changed`; `migrated`
   is always `null` (no migration, Rosson).
4. `garden/new` also answers `file`, `path`, `changed`; `garden/delete` also
   answers `name`, `gardens`, `changed`; `garden/rename` answers
   `{ok, garden, changed}`; `garden/reorder` answers `{ok, gardens, changed}`.
5. The removed POST routes are 405 (method guard), not 404; a GET is 404.
6. Widget props for answer 5 (not in the PRD's G38 list): `agents.mode`,
   `agents.agent`, `conversation.agent`, `conversation.home`. The daemon
   sends **every** prop with K2's defaults filled, `agents.mode` derived,
   and `conversation.agents` linked to the first Agents widget.
7. `theme/list` answers `garden`/`gardenTheme` (was `home`/`homeTheme`); a
   theme switch answers `garden` (was `home`); `theme.scope` is
   `"garden"`/`"global"`.
8. `history` entries for Garden files carry `garden` and `deleted`.
9. `unknown_garden` also carries `garden` (what was asked for).

## Renderer notes (2026-10-04)

What the renderer (`src/renderer/lib/zen/`, `components/Zen/`) does with
this contract, where it reads more loosely or decides something:

1. **Feature key.** `scopeForHost('local').serverSupports` reports every
   feature as supported, so it can't tell an older daemon. The renderer
   treats `{error: "unknown zen route"}` (404) on `GET /cli/zen/gardens` as
   "K2 on this computer is older than this app. Update it to use Gardens."
   Keep that 404 for unknown Zen GET routes.
2. **Setup.** After `POST /cli/zen/setup` the renderer re-reads
   `GET /cli/zen/gardens` instead of using `setup`'s `gardens`.
3. **New Garden** (Rosson, 2026-10-04; one modal since 2026-10-08). "+ New
   Garden" in the switcher (or a `menu` holding it) closes the menu and
   opens the New Garden modal (`ZenNewGardenModal`): a name field and the
   templates as cards with a small sketch, the catalog first (the Diary
   leads), then **Start with the default** (`template: "texting"`, Garden
   1's layout) and **Start empty and ask my agent** (`template: "blank"`;
   the new Garden's empty-Garden widget then opens Ask my agent by itself,
   once). Pick a card, name it, Create: one step. The name follows the pick
   until typed ("Diary", "Garden 4"). There is nothing to agree to: a
   catalog Garden's widgets work the moment it's created (no permissions).
   It sends `{name, template}` and reads `garden` from the answer; the window switches to it at
   once and the list is re-read on the `zen_changed` that follows. Names are
   checked case-insensitively before the create, and a 409 `garden_exists`
   stays in the modal with "You already have a Garden called “<name>”.".
   Your settings (the avatar → Settings…) → Gardens' "+ New Garden" and its
   Garden catalog cards open the same modal.
3a. **Start with the default** (Rosson, 2026-10-04). The empty-Garden widget
   shows it next to Ask my agent only while the Garden is empty (the blank
   template with only its `garden-empty` widget). It sends
   `garden/template {garden: <this Garden>, template: "texting"}` with no
   confirmation (nothing is lost); on 409 `garden_has_changes` it asks once
   and resends with `force: true`. The page switches on the `zen_changed`
   that follows, like any other change.
4. **`unknown_garden`** on `get` re-reads the list; the window moves to the
   first Garden. A window's stored Garden that the list lacks is replaced by
   the first one.
5. **Layout.** `split` / `minWidths` are read; when `split` is missing the
   `columns` tables are read instead (`size`, `min-width`).
6. **Props.** `agents`: `mode`, `home`, `agent`, `home-picker`,
   `server-tag`, `preview`, `status`. `conversation`: `agents`, `agent` +
   `home` (pinned, opens itself), `compose`, `attachments`, `load-older`.
   `order` is not read (rows are always in Home order). Props are read
   loosely: a missing one gets the default in the table above.
7. **The Agents widget's Home** is per Garden and widget in localStorage
   `k2.zen.gardenHomes.v1` (`{version:1, picks:{"<gardenId>/<widgetId>":
   "<homeId>"}}`): its pick, else `home`, else the Garden's `seedHome`, else
   the window's selected Home at first show (then kept). It never moves the
   Home page.
8. **Bridge verbs** `gardens.list/current/switch` (no cap),
   `gardens.create(name, template?, {ask})`/`rename`/`delete`
   (`gardens:manage`, template controls only), `gardens.empty()` and
   `gardens.useTemplate(template, {force})` (`gardens:template`, the
   `garden-empty` widget only; it acts on the Garden on screen, never
   another), `homes.list`/`agents.home`/`agents.setHome`/`agents.local`
   (`agents:read`), `focusGroups.get/set/subscribe` (`agents:read`, the
   Agents view's dropdown; `set` never switches workspaces),
   `compose.draft` (`thread:post`), `app.open(page)` / `app.current()` /
   `app.subscribeCurrent(fn)` / `app.badges()` / `app.subscribe(fn)`
   (`app:navigate`: `page` is `home`, `agents`, `projects` or `tickets`,
   the rail's view in this window); `homes.select` is gone.
9. **Placement** (Rosson, 2026-10-04; prd-zen-freeform-chrome). The
   template's chrome (and safe mode's) is one top band: the Garden switcher
   top left, the drag strip, then the top-right cluster — K2's usage tool
   (the top bar's subscription usage chip and menu), then its theme
   control, immediately left of the Zen toggle, which sits in the window's
   top-right corner (clear of Windows' controls via
   `--zen-stoplight-safe-right`). A Garden file may move every one of them
   (`page.chrome`, `page.bands`, `page.edges`, `page.menus`; see "Zen
   controls"). The renderer draws all of it from those fields
   (`components/Zen/ZenBands.tsx`; chrome by kind in `zen-registry.tsx`);
   a daemon that sends no `page.chrome` gets the template's chrome built
   from the renderer's own built-in page (FC32). Safe mode always draws
   the template's chrome without usage and theme (FC22).
   - **Bands.** The top band (drawn only when it holds something) keeps
     the window buttons' insets; with nothing in it the renderer draws
     the **title strip**, an empty drag strip as tall as the window
     buttons (`--zen-stoplight-safe-top`). The bottom band is drawn only
     when it holds something. K2 binds `drag-region` on each band's (and
     the title strip's) own element; each band keeps at least 120 px of
     empty space between its `start`, `center` and `end` groups
     (`ZEN_DRAG_MIN_WIDTH_PX`). A run of content widgets in a row sits in
     one `ZenBandSlot` (`components/Zen/ZenBand.tsx`), which shrinks and
     clips first.
   - **Column edges** are rows above and below a column's box (where a
     row rail always sat); not drag areas. In a one-column rail view
     (Projects, Tickets) every column-edge item moves to column 0's same
     edge and alignment (FC48).
   - **Menus** (`kind = "menu"`, `components/Zen/widgets/ZenMenu.tsx`): a
     button (bound `zen-menu` with its id) that opens a K2 menu toward the
     page; Gardens are listed inline with + New Garden, Exit Zen Mode is a
     bound `zen-toggle` row, Theme › and Usage › swap to a sub-panel.
     Keyboard per FC19.
   - **Dropdowns** (the switcher's, the theme list, menus) open toward the
     page through `useAnchoredMenu` (down from the top, up from the
     bottom), portalled into the Zen root as K2 overlays. The usage menu
     is the app's `UsageButton`, flipped by Zen's CSS only (FC51).
   - **Narrow windows** (FC27): column min widths scale down to fit; a
     crowded row hides usage, then the theme control, then truncates the
     switcher's name; required controls and menu buttons never shrink.
   No footer under any column. **Add agent**
   is the Agents widget's last row (its bottom-left corner), shown in
   whole-Home mode when the widget holds `agents:add`; it opens the picker
   for that widget's own Home.
10. **The required-controls check** (Z27/Z28) checks the two required
    controls only. The switcher's wiring rule: after the trigger is
    activated, every Garden must get a bound `garden-option` within 1 s. It
    passes the moment that happens (closing the menu inside the second is
    fine), and an activation while the options are already bound (the click
    that closes the menu) passes at once. K2 never cancels Enter/Space on the
    trigger. A resize runs the check once, 300 ms after resizing stops.
    It reads where the page put each control first (`page.chrome`, FC25):
    a control inside menu M is checked through M's button (visible, can
    take focus, not `[inert]` / `aria-hidden`), never itself, so a closed
    menu is not a missing control. After M's button is activated, every
    required control M holds must bind within 1 s (each menu has its own
    timer); an activation while they are bound passes at once. Problems:
    `undeclared`, `missing`, `not-wired`, `invisible`, `no-keyboard`; the
    cause names the menu ("The Zen toggle’s menu (More) isn’t visible.").
    An open K2 menu is a K2 overlay, never "covering" a control.
11. **Focus after a pick** (Rosson, 2026-10-04). A click on an Agents row,
    or adding an agent through Add agent (which closes the picker and opens
    that agent), puts the caret in the conversation's "Message <agent>" box
    once it can be typed in. Nothing else moves focus (first render, a
    remote update, ⌘1–9, a Garden switch); a pick waits at most 15 s and
    never takes focus from another field the person started typing in.
12. **macOS stoplights in Zen** (Rosson, 2026-10-04) sit 8px further right
    and 8px further down than the Style's (before the theme's
    `stoplight-offset`); `--zen-stoplight-safe-*` include it, so the Garden
    switcher starts at 91px and the top band (at least 52px) stays below
    them. Leaving Zen restores the Style's position. Linux and Windows are
    unchanged. With `stoplights = "hidden"` (2026-10-08) the native buttons
    hide (`set_traffic_light_inset {hidden: true}`, kept on every re-apply),
    Linux/Windows draw no cluster, and every `--zen-stoplight-safe-*` is 0.
