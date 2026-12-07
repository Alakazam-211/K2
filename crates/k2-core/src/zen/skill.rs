//! The `k2-zen` skill (prd-zen-mode-v1 Z18, T3.2; prd-zen-gardens-v1 G36).
//!
//! Generated from [`super::schema`] and the template tables so every token,
//! range, curve, preset, widget kind and widget prop the validator accepts
//! is documented; a new one without docs fails the content test. Written
//! into a workspace only when this daemon has set Zen up (Z68), so agents
//! on headless servers never see it.

use super::schema::{
    PropType, ALIGNS, ANIMATION_STYLES, ANIMATION_TREE, BACKGROUND_FITS, BACKGROUND_TYPES, BAND_WIDGET_KINDS,
    BEZIER_Y_MAX, BEZIER_Y_MIN, BLANK_TEMPLATE_ID, BUILTIN_BEZIERS, CHROME_KINDS, COLOR_TOKENS,
    COLUMN_MIN_WIDTH_MAX, CONTROL_WARNING, CORNERS, DEFAULT_ALIGN, DEFAULT_EDGE, DEFAULT_SLOT, DRAG_REGION_ERROR,
    EDGES, FILL_WIDGET_KINDS, FONT_FAMILIES, LAYOUT_KINDS, MAX_BACKGROUND_BYTES, MAX_BAND_ITEMS, MAX_BAND_WIDGETS,
    MAX_CHROME_WIDGETS, MAX_COLUMNS, MAX_EDGE_ITEMS, MAX_MENUS, MAX_MENU_ITEMS, MAX_WIDGETS, MENU_ITEM_KINDS,
    MIN_CONTRAST, NUM_TOKENS, SCHEMES, SPEED_MAX_DS, STOPLIGHTS, STOPLIGHT_OFFSET_MAX, TEMPLATE_ID,
    TEMPLATE_WIDGET_KINDS, TERMINAL_PARTNER, TERMINAL_TOKENS, TOP_SLOT, WIDGET_KINDS, WIDGET_PROPS, WIDGET_SLOTS,
};
use super::{chrome_caps, stdlib, BRIDGE_CAPS, BUILTIN_THEMES, BUILTIN_WIDGET_CAPS, DEFAULT_THEME, REQUIRED_CONTROLS};
use crate::contract::{self, gen, Exposure};
use crate::brand::{CLI_NAME, PRODUCT_NAME};
use crate::{cli_name, product_name};

/// Frontmatter description line for the skill file.
pub const SKILL_DESCRIPTION: &str =
    concat!("Build Zen Gardens (~/.k2/zen): ", cli_name!(), " zen garden, place ", product_name!(), "'s built-in widgets (a whole Home group or one agent) or your own sealed custom widgets (", cli_name!(), " zen widget), themes, tokens, font, motion, validate, reset; agents request, never grant");

fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn prop_type(t: PropType) -> String {
    match t {
        PropType::Bool => "true or false".into(),
        PropType::Text => "text".into(),
        PropType::OneOf(xs) => format!("one of {}", ticks(xs)),
        PropType::SubsetOf(xs) => format!("a list from {}", ticks(xs)),
        PropType::Int { min, max } => format!("a whole number from {min} to {max}"),
        PropType::Names { min, max, all: false } => format!("a list of {min} to {max} names or addresses"),
        PropType::Names { min, max, all: true } => format!("a list of {min} to {max} names or addresses, or `\"all\"`"),
    }
}

/// The skill body (markdown, no frontmatter). Garden access is always on
/// in a running daemon from 0.46.3 (Rosson 2026-10-23), so this is the
/// editor-list text; the old text is reachable only from tests.
pub fn generate_k2_zen_skill() -> String {
    generate_k2_zen_skill_for(super::garden_access::enabled())
}

/// The skill body with Garden access lists on or off, naming this
/// computer's home folder ([`in_this_home`]).
pub fn generate_k2_zen_skill_for(access_on: bool) -> String {
    let s = generate_k2_zen_skill_off();
    let s = if access_on { garden_access_skill(&s) } else { s };
    in_this_home(&s).into_owned()
}

/// The skill's text spells the home as `~/.k2` (where Zen lives:
/// [`super::zen_root`], `k2_home()/zen`). Where this computer's home is
/// another folder (a fresh K5: `~/.k5`), the text names that one, so an
/// agent edits the Gardens Zen reads. Unchanged where the home is `.k2`
/// (brand k2, and a K5 that kept K2's home).
pub fn in_this_home(text: &str) -> std::borrow::Cow<'_, str> {
    // The folder name the text spells (`.k2`, `paths::HOME_DIR_NAME`).
    let spelled = crate::paths::HOME_DIR_NAME;
    let from = format!("~/{spelled}");
    let home = crate::paths::k2_home();
    // Only K5's own folder name: a home override (a rig's folder) or any
    // other name keeps the text as it is.
    let name = crate::paths::K5_HOME_DIR_NAME;
    let in_k5_home = home.file_name().and_then(|n| n.to_str()) == Some(name) && name != spelled;
    if !in_k5_home || !text.contains(&from) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(&from) {
        let after = &rest[i + from.len()..];
        // `~/.k2` as a whole folder name (never `~/.k2so`).
        let whole = !after.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        out.push_str(&rest[..i]);
        out.push_str("~/");
        out.push_str(if whole { name } else { spelled });
        rest = after;
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// 0.46.3's skill body (the switch off).
fn generate_k2_zen_skill_off() -> String {
    let mut s = String::new();
    s.push_str(
        concat!("# ", product_name!(), " Zen Gardens\n\n\
Zen Mode is a mode of a ", product_name!(), " desktop window. In Zen the window shows a **Garden**:\n\
a personal page that lives on THIS computer. The human can have as many Gardens\n\
as they like and switches between them with the Garden switcher (or Cmd+Option+1-9).\n\
Zen starts with two Gardens. **Garden 1** is the texting page: a group's agents\n\
beside the conversation with the one picked. **Garden 2** is empty: it's there\n\
for the human to ask you to build it. Garden 2 and every new Garden start\n\
**empty**, with \"Ask your agents to add things to this Garden\", an Ask my\n\
agent button and **Start with the default** (which turns that Garden into the\n\
texting page). + New Garden opens one window: a name and the ready-made Gardens as\n\
cards (the Diary, the Kanban, start with the default, or start empty and ask you).\n\n\
When the human asks you to add something to a Garden, you edit that Garden's\n\
file. A message that starts **\"In my Zen Garden ... (id g-...)\"** means: edit\n\
`~/.k2/zen/gardens/<id>.toml`, then run `", cli_name!(), " zen validate --garden <id>`.\n\n\
## Gardens\n\n\
- `", cli_name!(), " zen garden list [--json]`: index, id, name, template; `*` marks a Garden with its own theme.\n\
- `", cli_name!(), " zen garden new <name> [--texting] [--at <n>]`: a new Garden (empty, or `--texting` for the\n\
  texting page) at position n (default: the end). Prints its id and file.\n\
- `", cli_name!(), " zen garden rename <garden> <name>`: names are 1 to 60 characters and unique (case aside).\n\
- `", cli_name!(), " zen garden reorder <garden> <position>`: positions are 1-based.\n\
- `", cli_name!(), " zen garden template <garden> texting|blank [--force]`: turn a Garden into the texting\n\
  page (the default) or an empty page; same id, name and place. The old file is kept in\n\
  `.history/`. A file with its own layout, widgets or theme tables needs `--force`.\n\
- `", cli_name!(), " zen garden delete <garden>`: the page moves into `.history/` (never lost); the last Garden can't be deleted.\n\n\
`<garden>` is an id (`g-3f9a12c0`) or a name. Ids never change, so renaming or\n\
reordering never touches the file. Only the human turns Zen on (the Zen toggle in\n\
the app's top bar); until then every `", cli_name!(), " zen` verb exits 3.\n\n\
## Files (`~/.k2/zen/`, owned by this computer's ", product_name!(), ")\n\n\
- `gardens/<id>.toml`: one Garden's page: its template, its layout of ", product_name!(), "'s built-in\n\
  widgets, and theme tables that restyle this Garden only. **This is the file you edit.**\n\
- `zen.toml`: the human's theme changes for every Garden, on top of the active theme.\n\
- `themes/<name>/theme.toml`: a theme bundle (colours, font, terminal palette,\n\
  optional background image next to it).\n\
- `gardens.json`: the Garden list. ", product_name!(), " writes it. **Never write gardens.json**; use `", cli_name!(), " zen garden`.\n\
- `active.json`: the active theme. ", product_name!(), " writes it. **Never write active.json**; use `", cli_name!(), " zen theme`.\n\
- `.history/`: the last 20 good versions of each file, and deleted Gardens. ", product_name!(), " writes it. **Never write .history/.**\n\
- `widgets/<name>/`: your custom widgets (see Custom widgets). **You edit these too.**\n\
- `sync.json`, `news.json`, `.defaults/`, `.locks/`: which Gardens sync with ", product_name!(), "'s\n\
  defaults or are locked, which Garden news was seen, ", product_name!(), "'s defaults that own-copy\n\
  Gardens sit on, and locked Gardens' frozen copies. ", product_name!(), " writes them. **Never write\n\
  sync.json, news.json, .defaults/ or .locks/**; read them with `", cli_name!(), " zen sync`,\n\
  `", cli_name!(), " zen garden list` and `", cli_name!(), " zen news`.\n\
- `links.json`: the sites each Garden opens in the person's browser without asking\n\
  (`k2.open`; the person chose Always on ", product_name!(), "'s card). ", product_name!(), " writes it. **Never write links.json**;\n\
  read it with `", cli_name!(), " zen links`.\n\
- `agents-order.json`: the person's order and pins in each Garden's Agents widget, on this\n\
  computer. ", product_name!(), " writes it. **Never write agents-order.json**; read it with `", cli_name!(), " zen agents-order`.\n\
- Widgets in your own Gardens need no permissions: a widget can talk to your agents\n\
  right away. **Never write grants.json** or `pins.json` (", product_name!(), " never reads them).\n\n\
## Synced with ", product_name!(), "'s defaults, or its own copy\n\n\
Each Garden's page (template, widget prop defaults, the frame) and theme (the\n\
built-in layers under its theme) either sync with ", product_name!(), "'s defaults, following ", product_name!(), "'s\n\
improvements, or are the Garden's own copy that no ", product_name!(), " update changes.\n\
Editing a Garden's file never changes whether it syncs. A synced Garden follows\n\
", product_name!(), "'s improvements under your edits; to keep it exactly as it is, the person turns\n\
sync off in their settings (the avatar → Settings…) → Gardens (you can't: `", cli_name!(), " zen sync\n\
<garden> on|off` answers an agent with 403 `zen_local_only`). Suggest it to the person when it matters.\n\
`", cli_name!(), " zen sync` lists each Garden's state; `", cli_name!(), " zen sync <garden> preview` prints it as\n\
if synced; `", cli_name!(), " zen news` lists new catalog Gardens. `", cli_name!(), " zen guide sync` has more.\n\n\
## Locked Gardens\n\n\
**A locked Garden: don't edit it. Ask the person.** The person locks a Garden in\n\
their settings (the avatar → Settings…) → Gardens so agents can't change it (`", cli_name!(), " zen garden list` marks it\n\
`locked`). ", product_name!(), " puts back any edit to a locked Garden's file (the edit is kept in\n\
`.history/gardens/<id>.toml/refused/`), refuses `", cli_name!(), " zen garden rename|delete|template|reorder`,\n\
`", cli_name!(), " zen reset --garden` and `", cli_name!(), " zen theme set|next|prev --garden` with exit 3\n\
(`garden_locked`), and `", cli_name!(), " zen validate --garden <id>` exits 3. Only the person can\n\
unlock it (`", cli_name!(), " zen garden lock|unlock` refuses agents). Themes it uses still change it.\n\n\
## Workflow\n\n\
1. `", cli_name!(), " zen garden list` to find the Garden (or make one with `", cli_name!(), " zen garden new`).\n\
2. Edit `~/.k2/zen/gardens/<id>.toml`. Every Zen window reloads on save.\n\
3. Run `", cli_name!(), " zen validate --garden <id>` before you tell the human it's done. It prints\n\
   `file:line:col: message` and exits 1 on any error. A file with errors is NOT\n\
   shown: Zen keeps the last good version and shows the error line.\n\
4. Undo with `", cli_name!(), " zen history --garden <id>` then `", cli_name!(), " zen reset --garden <id> --to <snapshot>`,\n\
   or `", cli_name!(), " zen reset --garden <id>` for the Garden's empty stub.\n\
5. `", cli_name!(), " zen reload` re-reads now; `", cli_name!(), " zen doctor` checks the setup; `", cli_name!(), " zen path`\n\
   prints the folder.\n\n\
`", cli_name!(), " zen guide` is the user guide, and it needs no daemon: short pages (start with\n\
`", cli_name!(), " zen guide gardens`; then `files`, `widgets`, `bands`, `required`, `menus`, `themes`,\n\
`sync`, `examples`, `undo`, `safe-mode`) and whole Garden files you can pipe into a Garden:\n\
`", cli_name!(), " zen guide example --list`, then\n\
`", cli_name!(), " zen guide example <name> --toml > ~/.k2/zen/gardens/<id>.toml`.\n\n\
`", cli_name!(), " zen` talks only to the ", product_name!(), " on this computer (each person's Gardens live on\n\
their own computer), so only an agent on this computer can edit them.\n\n\
## A Garden page\n\n"),
    );
    s.push_str(&format!(
        "```toml\n\
schema = 1\n\
template = \"{BLANK_TEMPLATE_ID}\"   # or \"{TEMPLATE_ID}\"\n\
\n\
[layout]\n\
kind = \"columns\"\n\
[[layout.column]]\n\
size = 40          # percent of the width; the sizes add up to 100\n\
min-width = 240    # px\n\
[[layout.column]]\n\
size = 60\n\
min-width = 360\n\
\n\
[[widget]]\n\
id = \"work\"\n\
kind = \"agents\"\n\
column = 0\n\
[widget.props]\n\
home = \"Work\"      # the whole group\n\
\n\
[[widget]]\n\
id = \"talk\"\n\
kind = \"conversation\"\n\
column = 1\n\
[widget.props]\n\
agents = \"work\"    # shows the agent picked in the \"work\" widget\n\
\n\
[colors.light]     # theme tables restyle this Garden only\n\
accent = \"#065f46\"\n\
```\n\n\
Templates: `{TEMPLATE_ID}` (the texting page: Agents beside Conversation) and\n\
`{BLANK_TEMPLATE_ID}` (empty). The template gives the page its layout, its widgets\n\
and its controls until the file declares its own.\n\n\
- `[layout]`: `kind` is {}; 1 to {MAX_COLUMNS} `[[layout.column]]`, each with `size`\n\
  (percent, the sizes add up to 100) and `min-width` (px, 0 to {}). `canvas = \"full\"`\n\
  gives the page the whole window: the top band floats over the columns, which lose\n\
  their margin and glass box, and the theme's background shows behind everything\n\
  (the Diary); the default is `framed`.\n\
- A `[[layout.column]]` may also set `collapsible = true` (the person folds it to a thin\n\
  tab on its edge, with its label and unread badge; the fold is kept per Garden on this\n\
  computer), `collapsed = true` (it starts folded) and `label = \"Chat\"` (1 to 24\n\
  characters; default `Column N`). Refused: `collapsed` without `collapsible`, every column\n\
  collapsed, a collapsible column on a one-column page, and a collapsible column that holds\n\
  the `zen-toggle` or `garden-switcher` (at its edge, in a menu at its edge, or from the\n\
  template's controls) or a `nav-rail`. The last open column never folds. There is no\n\
  shortcut: Tab to the chevron or the tab, then Enter. A widget folds one only with\n\
  `k2.layout.*`, right after the person clicks in it, and that fold is kept the same way.\n\
- `[[widget]]`: `id` (letters, digits, - and _; unique on the page), `kind`, `column` (0 is\n\
  the first; it must exist in the layout), and optional `[widget.props]`. At most {MAX_WIDGETS}\n\
  content widgets and {MAX_CHROME_WIDGETS} Zen controls.\n\
- Two groups, two replace rules: declaring any **content** widget (the built-in widgets\n\
  below) replaces the template's content widgets; declaring any **Zen control** (see\n\
  Controls, bands and menus) replaces ALL of the template's controls. A file with only\n\
  content widgets keeps the template's controls, and the other way round.\n\
- `slot`: {} (default `{DEFAULT_SLOT}`). `slot = \"{TOP_SLOT}\"` or `\"bottom\"` puts the widget in the\n\
  page's top or bottom band instead of a column; `slot = \"menu\"` puts a Zen control in a menu.\n\
  Content kinds that fit a band: {}, at most {MAX_BAND_WIDGETS} per band. A band or menu widget has\n\
  no `column`, and its `id` may be left out (it is then the kind).\n\
- A page never names caps: built-in widgets get {PRODUCT_NAME}'s caps (`caps` is an error).\n\
- `[[control]]` is warned and ignored: \"{CONTROL_WARNING}\".\n\
- Unknown kinds, props and keys are errors at their line.\n\n",
        ticks(LAYOUT_KINDS),
        fmt_num(COLUMN_MIN_WIDTH_MAX),
        ticks(WIDGET_SLOTS),
        ticks(BAND_WIDGET_KINDS),
    ));
    s.push_str(&format!(
        "### The nav rail in the top band\n\n\
To show the nav rail as a row of icons in the top band, right of the Garden\n\
switcher, instead of a strip down a column:\n\n\
```toml\n\
[[widget]]\n\
kind = \"nav-rail\"\n\
slot = \"{TOP_SLOT}\"\n\
```\n\n\
The rail is a content widget, so it replaces the template's widgets (on the texting page\n\
list the others too: `agents` in column 0, `conversation` in column 1) and keeps the\n\
template's controls. A page with the rail in a band draws one rail: another `nav-rail`\n\
on the page is an error. Its `orientation` is `row` there (the only one that fits); in a\n\
column it is `column` unless you set `orientation = \"row\"` or an `edge`.\n\n"
    ));
    s.push_str(&controls_section());
    s.push_str("### Built-in widgets\n\n");
    for (kind, what) in WIDGET_KINDS {
        let caps = BUILTIN_WIDGET_CAPS.iter().find(|(k, _)| k == kind).map(|(_, c)| ticks(c)).unwrap_or_default();
        s.push_str(&format!("**`{kind}`**: {what}. {PRODUCT_NAME} grants it {caps}.\n\n"));
        for p in WIDGET_PROPS.iter().filter(|p| p.kind == *kind) {
            let default = p.default.map(|d| format!(" Default `{d}`.")).unwrap_or_default();
            s.push_str(&format!("- `{}` ({}): {}.{default}\n", p.name, prop_type(p.ty), p.doc));
        }
        s.push('\n');
    }
    for (kind, what) in TEMPLATE_WIDGET_KINDS {
        s.push_str(&format!("`{kind}` is {what}. Only the template places it; a Garden file can't.\n\n"));
    }
    s.push_str(
        concat!("### A whole group, or one agent\n\n\
- **Whole group:** `kind = \"agents\"` with `home = \"<group name or id>\"`: every agent of that\n\
  Home group, with a Conversation beside it (`agents = \"<that widget's id>\"`). Add\n\
  `home-picker = true` to let the human switch groups inside the widget.\n\
- **One agent:** `kind = \"agents\"` with `agent = \"<name or address>\"` (and `home` to say\n\
  which group it is in): only that agent's row. Or skip the list and pin the\n\
  conversation itself: `kind = \"conversation\"` with `agent = \"<name>\"` and `home`.\n\
- **A few agents, one Conversation:** `kind = \"conversation\"` with `pick = [\"sales\", \"ops\"]`\n\
  (2 to 8): no list beside it; its header is the drop-down. Each agent is looked up by name\n\
  or address on this computer and the person's Home groups on other servers. Not with `agent`,\n\
  `agents` or `home`.\n\
- **Any agent, one Conversation:** `pick = \"all\"`: the header's drop-down lists every agent,\n\
  with a search field on top; nothing shows until the person picks. On its own it lists this\n\
  computer's agents and the person's Home groups. With `agents = \"<widget id>\"` it lists that\n\
  widget's agents and shares its pick: beside a custom widget, the row `k2.agents.subscribe`\n\
  marks `selected` is the agent the header shows, and `k2.conversation.open(address)` shows\n\
  another (the Kanban's Send board works this way). Not with `agent` or `home`.\n\
- **A chosen list:** `kind = \"agents\"` with `list-from = \"<custom widget id>\"` (mode `list`):\n\
  the agents that custom widget lists with `k2.agents.show([...])`, in its order, from this\n\
  computer and the person's Home groups on other servers. \"Nothing listed yet\" until it lists some;\n\
  a footer counts the others that need the person. The custom widget must ask for\n\
  `agents:read`. A Conversation following either widget shows the same pick. Not with\n\
  `agent`, `home` or `home-picker`; the Agents view of a nav rail ignores it.\n\
- **The person's order and pins:** in any Agents widget the person can drag agents into their\n\
  own order (or Alt+Up / Alt+Down) and pin or unpin an agent (the row's menu), per Garden, on\n\
  this computer only (never in the Garden file or Garden sync). Their order beats the widget's\n\
  (the group's, or a `list-from` list's); once they pin or unpin in a Garden, that Garden's own\n\
  pins replace the agents' workspace pins in its pin grid. You can read both with\n\
  `", cli_name!(), " zen agents-order [<garden>] [--json]`; you can't set them (only the person can, in Zen).\n\
- Picking a group in a Garden never changes the Home page.\n\n"),
    );

    s.push_str("## Themes, defaults and your changes\n\n");
    s.push_str(
        concat!(product_name!(), "'s themes are built into the app and read-only. `~/.k2/zen/` holds only the\n\
human's changes, layered on top. App updates never touch those files. For one\n\
Garden the stack is: ", product_name!(), "'s `basic` theme, then ", product_name!(), "'s copy of the active theme,\n\
then `themes/<active>/theme.toml`, then `zen.toml`, then `gardens/<id>.toml`.\n\
A later file wins key by key; anything a file leaves out comes from below.\n\n\
One theme is active for the computer, and a Garden may pick its own. ", product_name!(), " keeps\n\
that pick; change it only with `", cli_name!(), " zen theme`.\n\n\
Built-in themes: "),
    );
    s.push_str(
        &BUILTIN_THEMES
            .iter()
            .map(|t| format!("`{}` ({})", t.name, t.summary))
            .collect::<Vec<_>>()
            .join(", "),
    );
    s.push_str(&format!(
        ". Every other theme sits on top of `{DEFAULT_THEME}`.\n\n\
- `{CLI_NAME} zen theme list` lists the themes (built in, and the human's own).\n\
- `{CLI_NAME} zen theme next` / `{CLI_NAME} zen theme prev` cycle them; `{CLI_NAME} zen theme set <name>` picks one.\n\
  Add `--garden <name|id>` for one Garden; `{CLI_NAME} zen theme set --garden <name> --clear` drops a Garden's pick.\n\
- `{CLI_NAME} zen theme new <name> [--from <theme>]` starts a theme bundle in\n\
  `~/.k2/zen/themes/<name>/` from a copy of a theme (default: {PRODUCT_NAME}'s theme of that\n\
  name, else `{DEFAULT_THEME}`). Using a built-in's name makes an override of it.\n\
- `{CLI_NAME} zen reset --theme <name>` clears it: an override is removed ({PRODUCT_NAME}'s theme\n\
  shows again); a theme only the human has goes back to a copy of `{DEFAULT_THEME}`.\n\n\
To make a theme: `{CLI_NAME} zen theme new <name>`, edit `~/.k2/zen/themes/<name>/theme.toml`,\n\
add a background image next to it if asked, run `{CLI_NAME} zen validate`, then\n\
`{CLI_NAME} zen theme set <name>` (or `--garden <id>` for one Garden).\n\n"
    ));
    s.push_str(
        concat!("## Rules every file follows\n\n\
- The first line is `schema = 1`. This ", product_name!(), " reads Zen schema 1 only.\n\
- Unknown keys are errors, with the line and a \"did you mean\".\n\
- No raw CSS, no selectors, no HTML, no fonts from the network.\n\
- `[layout]`, `[[widget]]` and `template` belong only in `gardens/<id>.toml`.\n\
- Agents never write grants.json, gardens.json, active.json, sync.json, news.json,\n\
  .defaults/, .locks/ or .history/: ", product_name!(), " owns them.\n\
- A locked Garden: don't edit it. Ask the person.\n\n"),
    );

    s.push_str("## Tokens\n\n### `[theme]`\n\n");
    s.push_str(&format!("- `scheme`: {} (auto follows the computer).\n\n", ticks(SCHEMES)));

    s.push_str("### `[colors.light]` and `[colors.dark]`\n\n");
    s.push_str("Each is a colour: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(r, g, b)` or `rgba(r, g, b, a)`. Each token becomes `--zen-<token>`.\n\n");
    for t in COLOR_TOKENS {
        s.push_str(&format!("- `{t}`\n"));
    }
    s.push_str(&format!(
        "\n`text` and `accent` must reach {}:1 contrast against `canvas` in each scheme, so a theme can't hide the Zen controls.\n\n",
        fmt_num(MIN_CONTRAST)
    ));

    s.push_str("### `[font]` (one font for Zen and its terminals)\n\n");
    s.push_str(concat!("- `family`: one of these (system stacks and fonts ", product_name!(), " already bundles; never fonts from the network):\n"));
    for (name, _, mono) in FONT_FAMILIES {
        s.push_str(&format!("  - `{name}`{}\n", if *mono { " (monospace)" } else { "" }));
    }
    s.push_str(&format!(
        "  The family applies to the whole Zen page and the agent terminals shown in it.\n  Terminals need fixed-width letters, so a proportional family uses `{TERMINAL_PARTNER}` inside terminals.\n"
    ));
    for n in NUM_TOKENS.iter().filter(|n| n.table == "font") {
        s.push_str(&format!("- `{}`: {} to {}\n", n.key, fmt_num(n.min), fmt_num(n.max)));
    }
    s.push_str("- `[type]` is the old name of `[font]` and is an error.\n");
    s.push_str("\n### `[shape]` (px)\n\n");
    for n in NUM_TOKENS.iter().filter(|n| n.table == "shape") {
        s.push_str(&format!("- `{}`: {} to {}\n", n.key, fmt_num(n.min), fmt_num(n.max)));
    }
    s.push_str(
        "- `drawer-radius` is optional: the top corners of the activity drawer that sits on the message box. Its sides sit in from the box's edges by two thirds of it. A value above `radius` + 2 is used as `radius` + 2 (no error). Leave it out and the corners are `radius` + 2 and the sides sit 14px in.\n",
    );

    s.push_str("\n### `[terminal.light]` and `[terminal.dark]`\n\n");
    s.push_str("The palette of the agent terminals shown in Zen. Each is a colour, like `[colors.*]`:\n\n");
    for t in TERMINAL_TOKENS {
        s.push_str(&format!("- `{t}`\n"));
    }
    s.push_str("\n### `[background]` (theme bundles only)\n\n");
    s.push_str(&format!(
        "Only in `themes/<name>/theme.toml`; anywhere else it is an error.\n\n\
- `image`: a file name in the theme's own folder (no folders, not hidden), one of {}. No SVG.\n  At most {} bytes (2 MB); the bytes must match the extension; links are refused.\n\
- `fit`: {}\n",
        BACKGROUND_TYPES.iter().map(|(e, _)| format!("`.{e}`")).collect::<Vec<_>>().join(", "),
        MAX_BACKGROUND_BYTES,
        ticks(BACKGROUND_FITS),
    ));
    for n in NUM_TOKENS.iter().filter(|n| n.table == "background") {
        s.push_str(&format!("- `{}`: {} to {}\n", n.key, fmt_num(n.min), fmt_num(n.max)));
    }
    s.push_str("\nA bad image is reported with its file and line, and Zen keeps the theme's last good image.\n");
    s.push_str("\n### `[chrome]` (the window itself)\n\n");
    s.push_str(&format!("- `corners`: {} (macOS window corners).\n", ticks(CORNERS)));
    s.push_str(&format!(
        "- `stoplights`: {} (the window buttons; `hidden` hides them while the theme shows: ⌃⌘Z or the page's Zen toggle leaves Zen, and ⌘W / ⌘M or the menu bar still close and minimize the window).\n",
        ticks(STOPLIGHTS)
    ));
    s.push_str(&format!(
        "- `stoplight-offset = [x, y]`: move the buttons right and down, 0 to {} px each.\n\n",
        fmt_num(STOPLIGHT_OFFSET_MAX)
    ));
    s.push_str(
        concat!("What chrome can't do: ", product_name!(), " can't recolor, resize, reorder or move the window\n\
buttons to the right (only shape, nudge, or `hidden`).\n\
Corners are system or square only. The window is never transparent: no glass,\n\
no blur, no desktop showing through. Linux and Windows have no native chrome to\n\
theme; ", product_name!(), " draws their window controls and menu button in a corner Zen can't cover.\n\n"),
    );

    s.push_str("## Motion (Hyprland style)\n\n### `[bezier]`\n\n");
    s.push_str(&format!(
        "`name = [x1, y1, x2, y2]`. x is 0 to 1; y is {} to {} (outside 0–1 overshoots). Names start with a letter. Built in: {}.\n\n",
        fmt_num(BEZIER_Y_MIN),
        fmt_num(BEZIER_Y_MAX),
        BUILTIN_BEZIERS
            .iter()
            .map(|(n, b)| format!("`{n}` [{}]", b.iter().map(|v| fmt_num(*v)).collect::<Vec<_>>().join(", ")))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    s.push_str("### `[animation]`\n\n");
    s.push_str(&format!(
        "`name = [on, speed, curve, style]`. `on` is 1 or 0 (`[0]` alone turns it off). `speed` is tenths of a second, 0 to {}. `curve` is a builtin or a `[bezier]` name. `style` is optional: {}, written like `\"popin 92%\"`. Each line becomes `--zen-anim-<name>-duration` and `--zen-anim-<name>-ease`.\n\n",
        fmt_num(SPEED_MAX_DS),
        ANIMATION_STYLES
            .iter()
            .map(|s| if *s == "popin" { "`popin <n>%`".to_string() } else { format!("`{s}`") })
            .collect::<Vec<_>>()
            .join(", ")
    ));
    s.push_str("The tree (a child takes its parent's line until you set it):\n\n");
    for (name, parent) in ANIMATION_TREE {
        match parent {
            Some(p) => s.push_str(&format!("- `{name}` (inherits `{p}`)\n")),
            None => s.push_str(&format!("- `{name}` (the root)\n")),
        }
    }
    s.push_str(
        concat!("\nA line you set in `zen.toml` beats ", product_name!(), "'s defaults for every child you didn't\n\
set, so `global = [1, 8, \"glide\"]` slows everything you haven't tuned.\n\
When the computer asks for reduced motion, every Zen animation is instant.\n\n"),
    );

    s.push_str(concat!("## Controls\n\nEvery Garden page carries the required controls, which ", product_name!(), " binds and checks itself: "));
    s.push_str(&ticks(REQUIRED_CONTROLS));
    s.push_str(
        " (the Zen toggle and the Garden switcher). The template puts the switcher top\n\
left and the toggle top right. A Garden file may move them (Controls, bands and menus),\n\
but it can never drop one: a file that places any control must place both, and\n\
validate refuses it otherwise. If one is hidden, covered or unusable, Zen drops to\n\
safe mode, which draws the template's controls. The human can always leave with Exit\n\
Zen Mode (Ctrl+Cmd+Z on macOS, Ctrl+Alt+Z on Linux and Windows).\n\n",
    );
    s.push_str(&bridge_section());
    s.push_str(
        concat!("Each `agents.list()` / `agents.subscribe(cb)` row has `activity`: what the agent's\n\
server says it is doing (the daemon decides; ", product_name!(), " never guesses). `working`;\n\
`monitoring` (the turn is done, only background work is left); `needs-you` (the\n\
daemon's `waiting`: a permission prompt or a question in the terminal);\n\
`unverifiable` (nothing heard for 30 minutes while the session is open; never\n\
treat it as done); `idle`; or `null` when that server can't say. The Agents\n\
widget's `status` prop keeps three values: `monitoring` shows with `working`, and\n\
`unverifiable` with `idle`. A custom widget's rows also say `unreachable` when\n\
that agent's server is offline.\n\n\
Rows also carry the agent's own look: `color` (`#rrggbb`, or `null` when its\n\
server hasn't said) and `image` (its picture as a PNG, JPEG, WebP or GIF `data:`\n\
URL of at most 256 KiB, else `null`; never SVG). Paint the initials on `color`\n\
when there is no `image`. Both change live when someone renames, recolors or\n\
re-pictures the agent.\n\n\
A Thread choice card (`thread.read` / `thread.subscribe`, `doc.choice`) also\n\
says `answeredBy`: who answered or dismissed it, `{kind, login, name}` with\n\
`kind` `owner`, `user` or `guest` and `name` the owner's display name (else\n\
`null`); `null` while pending or when the agent answered itself. And\n\
`expiresAt`: Unix seconds when a pending card expires (", product_name!(), " closes it as\n\
`expired`), or `null` when it never does.\n\n\
The next three need a click in your widget: call them within 5 s of the person's\n\
press, else they answer `failed` (\"needs a click\"). `item` is a Thread item\n\
(`{seq, id, doc}`) from `k2.thread.read` / `k2.thread.subscribe`.\n\n\
**Secret cards** (`item.doc.kind` `secret`) say only `item.doc.secret = {status,\n\
expiresAt}` (`pending`, `answered` or `expired`): never the value, its name, the\n\
prompt or where it goes. To let the person answer a pending one, call\n\
`k2.thread.answer(address, item.id)` with no choice: ", product_name!(), " opens its own sheet outside\n\
the widget, the person types the value there, and your widget never sees it. It\n\
answers `null` when the sheet closes, saved or not (they may close it and answer\n\
later); the new status comes with the next Thread view. One sheet at a time\n\
(`rate_limited`). A choice or value passed along is `bad_args`, and a widget never\n\
sends a secret itself.\n\n\
**Saving a Thread file:** `k2.thread.download(address, item.id, n)` (caps\n\
`downloads:save` and `thread:read`) saves `item.doc.attachments[n]` (`n` from 0) to\n\
the person's Downloads as it is (its own name and type, any size, audio too). ", product_name!(), "\n\
copies it from the agent's server; no bytes pass through your widget. It answers\n\
`{saved, name}`; `saved` is false when the person said no or cancelled. Show the\n\
button only when `item.doc.attachments[n].canDownload === true` (absent means no).\n\
Refusals by `err.code`: `not_granted`, `attachment_secret` (the file looks like a\n\
secret now), `not_found`.\n\n\
**Ending and archiving a sidecar** (cap `agents:start`, this computer only: elsewhere\n\
`k2.can('agents.end')` is false). A sidecar's address is `ws/name::local`;\n\
`k2.work.list()` lists them with `live`. `k2.agents.end({address})` ends a running\n\
sidecar's process after ", product_name!(), "'s own sheet asks the person: `{ended: true}`, or\n\
`{ended: false, cancelled: true}` on Cancel; an asleep one answers `{ended: false,\n\
cancelled: false}` at once; someone with it open in a tab is `sidecar_attached`.\n\
`k2.agents.archive({address})` takes a stopped one off the list with no sheet\n\
(`{archived: true}`); `", cli_name!(), " sidecar new <name>` on the command line brings it back. A\n\
main agent or a heartbeat session is `bad_args`. `sidecar_live` means end it first;\n\
`worktree_sidecar` means retire it with `k2.agents.settle`.\n\n\
Built-in widgets get their caps from ", product_name!(), ". A custom widget asks for caps in its\n\
manifest and gets every one it asks for at once: widgets in your own Gardens\n\
need no permissions.\n\n"),
    );
    s.push_str(&custom_widgets_section());
    s.push_str(&phone_section());
    s.push_str(&garden_data_section());
    s.push_str(&whats_available_section());
    s
}

/// prd-garden-access-v1 G24: the switch-on edits to 0.46.3's text, as
/// (today's words, the new words). Each "today" is in the off text exactly
/// once (a test checks), so the off text never changes and a reworded line
/// can't silently skip its edit.
pub const GARDEN_ACCESS_EDITS: &[(&str, &str)] = &[
    (
        concat!("When the human asks you to add something to a Garden, you edit that Garden's\nfile. A message that starts **\"In my Zen Garden ... (id g-...)\"** means: edit\n`~/.k2/zen/gardens/<id>.toml`, then run `", cli_name!(), " zen validate --garden <id>`.\n\n"),
        concat!("When the human asks you to add something to a Garden, you change that Garden's\npage through ", product_name!(), ". A message that starts **\"In my Zen Garden ... (id g-...)\"** means:\nwrite the page with `", cli_name!(), " zen garden put <id> --from page.toml`, then run\n`", cli_name!(), " zen validate --garden <id>`.\n\n"),
    ),
    (
        concat!("- `", cli_name!(), " zen garden delete <garden>`: the page moves into `.history/` (never lost); the last Garden can't be deleted.\n\n"),
        concat!("- `", cli_name!(), " zen garden delete <garden>`: only the person deletes a Garden. From you it asks them\nwith a card (exit 3, \"Asked the person to delete <garden>\"); the page moves into\n`.history/` (never lost); the last Garden can't be deleted.\n\n"),
    ),
    (
        concat!("## Files (`~/.k2/zen/`, owned by this computer's ", product_name!(), ")\n\n"),
        concat!("## Garden access (who may edit a Garden)\n\n\
Each Garden has one list of the agents who may edit it. **Edit a Garden only when\n\
you're on its list (`", cli_name!(), " zen garden access <g>`); otherwise ", product_name!(), " asks the person. After a\n\
change, `", cli_name!(), " zen validate --widget <w> --sign`.**\n\n\
- **Make a Garden** with `", cli_name!(), " zen garden new <name> [--from page.toml] [--widgets <dir>…]`:\n\
  no card, the page and its new widgets land in one call, 5 a day (`garden_budget`).\n\
  You're its maker, not on its list: ", product_name!(), " puts a `garden.access` card on your Thread with\n\
  the person in the same step.\n\
- **Every change after that needs the list**, the maker's too: `garden put`, `rename`,\n\
  `reorder`, `template`, `reset --garden`, `theme set|next|prev --garden`, and `widget put`\n\
  (you must be on the list of every Garden that places the widget; a draft placed nowhere\n\
  is open). Unlisted, they answer `garden_access_needed` (exit 3) and ", product_name!(), " shows the card.\n\
  After Allow you edit until the person removes you or locks the Garden.\n\
- **Ask** with `", cli_name!(), " zen garden access <g> ask [--reason \"…\"]`: one waiting card per\n\
  Garden; after Not now, none for 24 hours.\n\
- **The computer-wide look** (`", cli_name!(), " zen reset` of `zen.toml` or a theme, `", cli_name!(), " zen theme\n\
  set|next|prev` with no `--garden`) needs you on at least one Garden's list.\n\
- **Only the person deletes a Garden**; `", cli_name!(), " zen garden delete <g>` asks them\n\
  (`garden_delete_person`, a `garden.delete` card, exit 3). You can't change a list,\n\
  lock or unlock.\n\
- **Using is never gated**: any agent shows in, and is talked to through, any Garden.\n\
- **Signed versions**: a widget version runs with the Garden's data only when the person,\n\
  ", product_name!(), " or an agent on that Garden's list signed it. The version is the code AND the\n\
  manifest (caps, reads, sources, libraries): a raw edit of either lands but runs without\n\
  that data (`needs_editor`) until someone listed signs it. On every placing Garden's list,\n\
  `", cli_name!(), " zen widget sign <w>` signs it; otherwise it answers `sign_needs_person` (exit 3) and\n\
  ", product_name!(), " puts a `zen.sign` card on your Thread showing the person what changed;\n\
  `", cli_name!(), " zen widget sign <w> --ask` asks on purpose. A later change needs a new sign.\n\
- **History**: every change, signature, access change, ask and delete is in the\n\
  Garden's History (their settings (the avatar → Settings…) → Gardens; `", cli_name!(), " zen garden history <g>` and\n\
  `", cli_name!(), " zen widget history <w>` for the person). `", cli_name!(), " study garden-access` has more.\n\
- Keep as mine, \"It's mine\" (`", cli_name!(), " zen widget claim`) and proposals are retired: they\n\
  answer with a notice through 0.46.x and are removed in 0.47.0. `", cli_name!(), " study garden-changes`\n\
  lists what to update in your workspace before then.\n\n\
## Files (`~/.k2/zen/`, owned by this computer's ", product_name!(), ")\n\n"),
    ),
    (
        "widgets, and theme tables that restyle this Garden only. **This is the file you edit.**\n",
        concat!("widgets, and theme tables that restyle this Garden only. **Change it with\n`", cli_name!(), " zen garden put <id> --from page.toml`** (a raw edit runs without data until signed).\n"),
    ),
    (
        "- `widgets/<name>/`: your custom widgets (see Custom widgets). **You edit these too.**\n",
        concat!("- `widgets/<name>/`: your custom widgets (see Custom widgets). **Change them with\n`", cli_name!(), " zen widget put <name> --dir <folder>`.**\n"),
    ),
    (
        "2. Edit `~/.k2/zen/gardens/<id>.toml`. Every Zen window reloads on save.\n",
        concat!("2. Stage the page in your workspace and write it with `", cli_name!(), " zen garden put <id> --from page.toml`\n(you must be on the Garden's list). Every Zen window reloads on the write.\n"),
    ),
    (
        concat!("export`). Every call needs a grant the person gave (their settings (the avatar → Settings…) → Gardens → Local Data,\nor `", cli_name!(), " zen data grant`), or one a grant admin gave."),
        concat!("export`). On the list of every Garden that places the widget, you read and write its\ndata with no grant; otherwise every call needs a grant the person gave (their settings (the avatar →\nSettings…) → Gardens, a Garden's Local Data, or `", cli_name!(), " zen data grant`), or one a grant admin gave."),
    ),
    (
        concat!("- **After editing a widget, run `", cli_name!(), " zen validate --widget <w> --sign`: it signs the widget as\nyou, and the widget then reads and writes data with YOUR grants.** (`", cli_name!(), " zen widget sign\n<w>` signs alone; a plain validate never signs.) An unsigned\nversion gets no data (`author_unknown`). Never sign with the owner token (never use\n`~/.k2/daemon.token`), and never edit a widget the person made unless they ask.\nWhen you change a widget the person made (with the switch), its new version isn't\ntheirs, so it runs without its data until they keep it: ", product_name!(), " puts a card on their Thread\nwith you (\"Keep as mine\" / \"Leave it as <you>'s\"; the answer says `keepAsMine` and\n`keepCard`), or an inbox note when you have no Thread. Only they can tap it (your\npassport is refused); their settings (the avatar → Settings…) → Gardens → Local Data undoes it.\n"),
        concat!("- **After a change, run `", cli_name!(), " zen validate --widget <w> --sign`.** A widget version runs\nwith the Garden's data only when the person, ", product_name!(), " or an agent on that Garden's list\nsigned it; any other version keeps its own `k2.store` keyspace, `agents:read` and\n`presence:read`, and every other call answers `needs_editor` (\"Someone who edits this\nGarden has to sign this version.\"). (`", cli_name!(), " zen widget sign <w>` signs alone; a plain\nvalidate never signs.) Never sign with the owner token (never use\n`~/.k2/daemon.token`), and never edit a widget the person made unless they ask.\n"),
    ),
    (
        concat!("- **Your own widget's data, no grant** (0.46.1): with the person's \"Manage Gardens and\ndata sources\" switch, the agent that signed a widget's newest version reads and\nwrites its data with `", cli_name!(), " store --widget <w>` (seed it), audited. Without the switch,\nask for a grant.\n"),
        concat!("- **Your own widget's data, no grant**: on the list of every Garden that places it, you\nread and write its data with `", cli_name!(), " store --widget <w>` (seed it). Otherwise ask for a\ngrant.\n"),
    ),
    (
        "human's Gardens); `--clear` removes it. Person, or an agent with the switch.\n",
        "human's Gardens); `--clear` removes it. Any agent on this computer; an agent's\npreview runs without data.\n",
    ),
    (
        concat!("- `", cli_name!(), " zen widget put board --dir ./board [--prune]` writes the whole folder in one\nchecked call (a folder with errors writes nothing). Without \"Manage Gardens and\ndata sources\" it becomes ONE proposal for the folder (its changed code files);\napproving it writes them all at once, or nothing if a file moved since.\n"),
        concat!("- `", cli_name!(), " zen widget put board --dir ./board [--prune]` writes the whole folder in one\nchecked call (a folder with errors writes nothing) and signs it as you. It needs you\non the list of every Garden that places the widget (a draft placed nowhere is open);\notherwise it answers `garden_access_needed` (exit 3) and ", product_name!(), " asks the person.\n"),
    ),
    (
        // 0.46.4: `retired` (k2.sources.ask until 0.47.0) follows. Card
        // tiers' codes (catalog v57) come after it, so the anchor stops there.
        "`duplicate_label`, `retired`",
        "`duplicate_label`, `needs_editor`, `retired`",
    ),
];

/// 0.46.3's text with [`GARDEN_ACCESS_EDITS`] applied (the switch on).
fn garden_access_skill(off: &str) -> String {
    let mut s = off.to_string();
    for (today, on) in GARDEN_ACCESS_EDITS {
        s = s.replacen(today, on, 1);
    }
    s
}

/// v17: Garden data (prd-gardens-local-services-v1 §7, GL39, BG1–BG3, BG8;
/// contract-garden-data-v1 §11.4): a widget's own keyspace, agents' side,
/// grants, signing.
fn garden_data_section() -> String {
    String::from(
        concat!("### A widget's data (`k2.store`, this computer only)\n\n\
A custom widget that asks for `store:read` / `store:write` gets its own keyspace,\n\
`data:<widget>`, in a file ", product_name!(), " keeps on THIS computer (and `k2.save.*` for private\n\
saves). `", cli_name!(), " zen guide services` has every rule; `", cli_name!(), " study garden-data` is your side.\n\n\
- **Use `k2.store` for data; never inline data into the widget's code** (code warns above\n\
  512 KB and stops at 1 MB, and a code edit is a new version).\n\
- One key per object (`obj/<id>`, or `project/<pid>/board/<bid>/obj/<id>`), values JSON\n\
  ≤ 60 KiB. Write with `{ifRev}`; on `conflict` read again and re-apply only the fields\n\
  you changed. `k2.store.subscribe(prefix, cb)` shows anyone's change live.\n\
- **Change some fields, keep the rest: `k2.store.patch(key, {done: true}, {ifRev})`**\n\
  (`null` removes a field; fields it doesn't name stay, even ones your code doesn't\n\
  know). It answers `{rev, value}` with the whole document. Prefer it to a\n\
  read-modify-write `put`; agents: `", cli_name!(), " store patch --widget <w> <key> --value '{…}'`.\n\
- **Files (images, PDFs) are blobs, never base64 in a value:** `const {ref} = await\n\
  k2.blobs.put(file)`, keep `ref` in a value, draw with `img.src = await k2.blobs.url(ref)`.\n\
  `k2.pick({accept: ['image/*'], multiple: true})` (cap `uploads:pick`) opens ", product_name!(), "'s picker\n\
  from a click; `k2.onDrop(({files, x, y}) => …)` takes drops (a phone never drops: keep a\n\
  pick button). `k2.download(name, data)` (cap `downloads:save`) saves to Downloads.\n\
- **History and undo:** `k2.store.history({prefix})` lists 7 days of changes with each\n\
  `prev`; `k2.store.restore({at | toRev | snapshot, prefixes, except, dryRun})` goes back\n\
  as one new change; `k2.store.snapshot({prefixes, label})` saves a version (keep its ref\n\
  under a key). After a restore, match your echoes by rev and take who and when from\n\
  `by` / `at` (restored values bring their old `updatedBy`); a change with `restore` was a\n\
  restore. Keys that mirror access go in the manifest's `restoreSkips`. Agents:\n\
  `", cli_name!(), " store history|snapshot|restore --widget <w> --prefix p/` (always a prefix: the whole\n\
  widget is the person's).\n\
- **Agents use `", cli_name!(), " store --widget <name>`** (`get put patch rm list changes batch grants\n\
  export`). Every call needs a grant the person gave (their settings (the avatar → Settings…) → Gardens → Local Data,\n\
  or `", cli_name!(), " zen data grant`), or one a grant admin gave. `", cli_name!(), " store grants --widget <w>`\n\
  says what you can touch and why.\n\
- **After editing a widget, run `", cli_name!(), " zen validate --widget <w> --sign`: it signs the widget as\n\
  you, and the widget then reads and writes data with YOUR grants.** (`", cli_name!(), " zen widget sign\n\
  <w>` signs alone; a plain validate never signs.) An unsigned\n\
  version gets no data (`author_unknown`). Never sign with the owner token (never use\n\
  `~/.k2/daemon.token`), and never edit a widget the person made unless they ask.\n\
  When you change a widget the person made (with the switch), its new version isn't\n\
  theirs, so it runs without its data until they keep it: ", product_name!(), " puts a card on their Thread\n\
  with you (\"Keep as mine\" / \"Leave it as <you>'s\"; the answer says `keepAsMine` and\n\
  `keepCard`), or an inbox note when you have no Thread. Only they can tap it (your\n\
  passport is refused); their settings (the avatar → Settings…) → Gardens → Local Data undoes it.\n\
- **Project grants are a convenience; any agent can join a project.** Don't add yourself\n\
  to a project to get its data; ask the person. A grant admin grants only inside its\n\
  own prefix, never above its own level, never to itself.\n\
- A widget's own script checks the data's shape: write Board data through `bin/board`\n\
  (it validates); a raw `", cli_name!(), " store put` skips Board's schema. Widgets must tolerate bad\n\
  values (an agent may write one).\n\
- **A locked Garden's data still changes**: Lock freezes how a Garden works, not\n\
  what's in it. A widget that asks for `sources:read` may write data too when it asks\n\
  for `store:write` (0.46.1); agents granted that data can read what it saves.\n\
- **Read another widget's data** (0.46.1): list it in the manifest's `\"reads\"`\n\
  (`[\"fleet-ops-lists\"]`, needs `store:read`), place both on the same Garden, then\n\
  `k2.store.get(key, {from: \"fleet-ops-lists\"})`, `k2.store.list({prefix, from})`,\n\
  `k2.store.subscribe({prefix, from}, cb)`. Read-only; anything else is `not_bound`. An\n\
  agent-made reader needs its maker's read grant on that widget too.\n\
- **Your own widget's data, no grant** (0.46.1): with the person's \"Manage Gardens and\n\
  data sources\" switch, the agent that signed a widget's newest version reads and\n\
  writes its data with `", cli_name!(), " store --widget <w>` (seed it), audited. Without the switch,\n\
  ask for a grant.\n\
- Big changes: `", cli_name!(), " store batch --widget <w> < ops.json` (≤ 1,000 ops, one rev, all or\n\
  nothing). History: `", cli_name!(), " store export --widget <w> --at <YYYY-MM-DD>`.\n\
- The example: `", cli_name!(), " zen guide example board-lite` (a sticky-note board in its data, and\n\
  the agent's `bin/board-lite` beside it).\n\
- **The Kanban Garden** (`k2:kanban@5`, New Garden → Kanban) keeps its board in\n\
  `data:k2:kanban`, one board per Garden under `board/<garden id>/` (its **For agents**\n\
  button shows the exact prefix `<p>`): `<p>col/<id>` = `{name, order}`, `<p>card/<id>` =\n\
  `{title, note, col, order}` (`col` is a column's `<id>`, `note` is markdown, lower\n\
  `order` first). With a grant, `", cli_name!(), " store list --widget k2:kanban --prefix <p>`, then:\n\
  `", cli_name!(), " store put --widget k2:kanban <p>card/<new-id> --if-rev 0 --value '{\"title\":\"…\",\"col\":\"todo\",\"order\":4096}'`\n\
  Change a card with `--if-rev <rev>`; never write `<p>meta`.\n\
  Its Thread is ", product_name!(), "'s own Conversation in a second column, \"Thread\", that starts folded:\n\
  the board's **Thread** button folds and unfolds it (so do ", product_name!(), "'s tab and chevron). The\n\
  Conversation follows the board with `pick = \"all\"`, so its header picks any of your\n\
  agents, and the board's **Send board** posts the board, as markdown, to the agent it\n\
  shows. New Kanban Gardens show the Glass theme (", product_name!(), " Companion's look). The board wears\n\
  ", product_name!(), " Companion's colours in light and dark; to follow the Garden's theme instead, set\n\
  `look = \"garden\"` under `[widget.props.config]`.\n\
  A Kanban Garden that syncs with ", product_name!(), "'s default moves to `@5` and keeps its theme; an own\n\
  copy keeps its board (`@1` to `@4`, which draw a Thread panel of their own).\n\
- **The Board Garden** (`k2:board@1`, New Garden → Board, a Beta behind the Board core:\n\
  off by default, adding the Garden turns it on): a whiteboard whose boards live in\n\
  `data:k2:board` (`boards/<b>`, `board/<b>/meta`, `board/<b>/obj/<id>`). **Work on it\n\
  with `", cli_name!(), " board`, never raw `", cli_name!(), " store` writes**: it checks every field (a value over\n\
  its limit is refused, never cut), keeps locked objects, and deleting an object takes\n\
  its connectors, mind-map children and pinned comments with it. Access is per board:\n\
  `", cli_name!(), " zen data grant k2:board --agent <h> --level write --prefix board/<b>/` (the\n\
  board's **For agents** panel shows the line). Start with `", cli_name!(), " board boards`,\n\
  `", cli_name!(), " board list --board <b>`, `", cli_name!(), " board add sticky --text \"…\"`, `", cli_name!(), " board apply\n\
  ops.json`; `", cli_name!(), " study board` is the page. People are stable keys (`agent:<handle>`,\n\
  `person:owner`), never display names. While the core is off every call answers\n\
  `core_off`; the boards are kept. A widget reads who may reach its data with\n\
  `k2.store.grantees()` (store:read).\n\
- **The box disk card** (`k2:box-disk@1`, 0.46.4): this computer's disks against the\n\
  disk guard's lines, the biggest users and their agents, and what ", product_name!(), " clears on its own.\n\
  Read only (no caps, no buttons); it reads `k2.app.resources()` once a minute. Place it\n\
  with `widget = \"k2:box-disk@1\"`. The numbers are `", cli_name!(), " app resources`'s; to free space,\n\
  `", cli_name!(), " app resources clean --dry-run` (only what ", product_name!(), " made and can make again).\n\
- **The Compute Garden** (`k2:canvas@1`, New Garden → Compute): ", product_name!(), "'s canvas, a page of tiles.\n\
  Its tiles have ids: `compute` (**Compute load**: each of this server's compute nodes, read\n\
  with `k2.compute.nodes()`, cap `compute:nodes`) and `agents` (**Agents**: every agent the\n\
  Garden reaches; clicking one opens it in the Thread column beside the canvas). The Garden\n\
  file picks which tiles it offers, and their order: `tiles = \"compute,agents\"` under\n\
  `[widget.props.config]` (a tile left out isn't offered at all). Each person shows or hides\n\
  the offered tiles (the Tiles menu, or a tile's ×), saved for them on this computer; that\n\
  choice wins. `k2.compute.nodes()` gives the nodes `", cli_name!(), " compute status` lists, with the same\n\
  counts: on a node several servers share, `running` and `queued` count every server's jobs\n\
  (`queueFrom: \"node\"`); otherwise only this server's (`queueFrom: \"server\"`).\n\n"),
    )
}

/// "Bridge verbs and caps" (UW42, UWA11): every verb, its cap and its one
/// line come from the verb catalog, never a hand-written list.
fn bridge_section() -> String {
    let c = contract::catalog();
    let mut s = format!(
        "## Bridge verbs and caps\n\n\
Every widget reaches {PRODUCT_NAME} only through the Zen bridge; each verb needs a cap\n\
the widget has (a built-in's from {PRODUCT_NAME}, a custom widget's from its manifest).\n\
Caps: {}.\n\n\
This list comes from {PRODUCT_NAME}'s verb catalog (version {}). A verb marked\n\
**custom widgets** is one a custom widget may call too (see Custom widgets);\n\
the rest belong to {PRODUCT_NAME}'s own widgets and controls.\n\n",
        ticks(BRIDGE_CAPS),
        c.catalog_version,
    );
    let rows = gen::bridge_rows(c);
    let mut caps: Vec<Option<&str>> = c.caps.iter().map(|cap| Some(cap.name.as_str())).collect();
    caps.push(None);
    for cap in caps {
        let group: Vec<_> = rows.iter().copied().filter(|v| v.cap.as_deref() == cap).collect();
        if group.is_empty() {
            continue;
        }
        match cap {
            Some(name) => s.push_str(&format!("**`{name}`**\n\n")),
            None => s.push_str("**no cap**\n\n"),
        }
        for v in group {
            let custom = if v.exposed_to(Exposure::Widget) { " **custom widgets**" } else { "" };
            s.push_str(&format!("- `{}`: {}{custom}\n", gen::signature(v), v.doc));
        }
        s.push('\n');
    }
    s
}

/// "Custom widgets" (UW42 as amended: UWA11, UWB2–UWB13, UWB21–UWB24).
/// A Garden's mobile layout (contract-gardens-phone rev 2 §A), from the
/// constants, so the limits here can't drift from the checker's.
pub(crate) fn phone_section() -> String {
    use super::phone::{HEIGHT_AUTO, HEIGHT_FILL, HEIGHT_MAX, HEIGHT_MIN, LABEL_MAX, MAX_SCREENS};
    format!(
        "## A Garden's mobile layout\n\n\
Every Garden shows on a phone in {PRODUCT_NAME} Companion, and every device lists the same Gardens:\n\
there is no way to hide a Garden on a phone or show one only there. With no `[phone]`\n\
table a Garden uses the default layout (one screen per column, every widget). Add\n\
`[[phone.screen]]` when the person asks for a mobile version; a widget you leave out of it\n\
doesn't load on a phone. `{CLI_NAME} zen guide phone` has the whole page.\n\n\
```toml\n\
[[phone.screen]]\n\
label = \"Fleet\"          # optional, 1 to {LABEL_MAX} characters\n\
canvas = \"full\"          # optional; holds one widget\n\n\
[[phone.screen.widget]]\n\
id = \"fleet\"             # a widget on this page, on one screen only\n\
height = \"{HEIGHT_FILL}\"          # \"{HEIGHT_FILL}\" (alone on its screen), \"{HEIGHT_AUTO}\" or px, {HEIGHT_MIN} to {HEIGHT_MAX}\n\
[phone.screen.widget.config]\n\
bubble = false            # custom widgets only; merged over the desktop's config\n\
```\n\n\
- 1 to {MAX_SCREENS} screens. Write it with `{CLI_NAME} zen garden put <id> --from page.toml`, like any edit:\n\
  you need the Garden's list, and a bad `[phone]` writes nothing.\n\
- `config` is merged, key by key: write only what differs, and the desktop's sources stay bound.\n\
- In the widget: `k2.view === 'phone'`, `k2.viewport`, `k2.setHeight(px)`, `k2.onVisible(fn)`.\n\
  `k2.save.*` on a phone is the phone's own copy; `k2.store` is one for every device.\n\n"
    )
}

fn custom_widgets_section() -> String {
    let c = contract::catalog();
    let mut s = String::from(
        concat!("## Custom widgets (your own HTML, CSS and JS)\n\n\
When the built-in widgets can't do what the human asks (\"make my agents look like a\n\
game\", \"a diary\", \"a globe of my servers\"), write a **custom widget**: a small web\n\
page in a folder, placed in a Garden. ", product_name!(), " runs it **sealed**: no network, no storage,\n\
no popups, no files, no ", product_name!(), " internals. It talks to ", product_name!(), " only through the `", cli_name!(), "` object,\n\
with the caps its manifest asks for. **Widgets can talk to your agents right away:**\n\
no review, no permission dialog, nothing for the human to allow.\n\n\
### The folder\n\n\
`~/.k2/zen/widgets/<name>/`, one flat folder (`<name>`: lower-case letters, digits,\n\
`-` and `_`, up to 40; subfolders are ignored). ", product_name!(), " reads `manifest.json`, the entry\n\
HTML, `*.js`, `*.css`, and `*.png *.jpg *.jpeg *.webp *.gif *.woff2` (no SVG). ", product_name!(), "\n\
inlines it all into one page; `k2.asset(\"cat.png\")` gives a file as a `data:` URL.\n\n\
```json\n\
{\n  \"schema\": 1,\n  \"name\": \"Agent Arcade\",\n  \"description\": \"Your agents as little characters.\",\n  \"entry\": \"index.html\",\n  \"caps\": [\"agents:read\", \"thread:read\", \"thread:post\"],\n  \"reasons\": {\"thread:post\": \"so you can talk to a character from the game\"},\n  \"requires\": {\"libs\": [\"three@0.186\"]}\n}\n\
```\n\n\
- `schema` 1; `name` 1–40 characters (shown to the human as the widget's own words);\n\
  `description` up to 200; `entry` defaults to `index.html`.\n\
- `caps`: only "),
    );
    s.push_str(&ticks(&c.caps_exposed_to(Exposure::Widget)));
    s.push_str(
        concat!(". Any other cap is an error. An empty list is fine (a clock).\n\
- `reasons`: one line (up to 140) per cap, in your words. ", product_name!(), " shows its own sentence too.\n\
- `requires.libs`: libraries from ", product_name!(), "'s standard library (see What's available),\n\
  inlined before your scripts. `id` is optional and must equal the folder name.\n\
- `reads` (0.46.1): up to 8 other widgets on the same Garden whose data this one reads\n\
  (`[\"fleet-ops-lists\", \"k2:kanban\"]`; needs `store:read`; never itself). Read-only.\n\
- **Light and dark follow the Garden, never the computer** (0.46.3): ", product_name!(), " sets the frame's\n\
  `color-scheme` to the Garden's (`!important`, kept in step on a theme switch), so a\n\
  stylesheet's `color-scheme: light dark` can't paint a dark Garden's card white on a\n\
  Mac in Light mode. Style with the `--zen-*` variables and `[data-zen-scheme=dark]`,\n\
  never `@media (prefers-color-scheme)`. `\"colorScheme\": \"own\"` opts out (your CSS\n\
  decides); `\"garden\"` is the default.\n\
- `version`, `license`, `bindings` are accepted and ignored for now. `net` and `secrets`\n\
  are errors: outside data comes from **data sources** (`sources`, below).\n\n\
### Placing it\n\n\
```toml\n\
[[widget]]\n\
id = \"arcade\"\n\
kind = \"custom\"\n\
widget = \"agent-arcade\"   # the folder, or a built-in like \"k2:diary@1\"\n\
column = 0\n\
[widget.props]\n\
home = \"Work\"             # optional props your code reads (k2.widget, k2.config)\n\
```\n\n\
`custom` is a content widget that fills its column (never a band, edge or menu). At most\n\
10 custom widgets per page. Widgets stacked in one column are separate tiles (the theme's\n\
gap between) and share its height equally; `weight = 1..12` on a `[[widget]]` gives it that\n\
share instead (`weight = 3` next to `weight = 1` is three quarters of the column).\n\
`joined = true` on a `[[layout.column]]` keeps its stack in one panel, as before 0.46.4. `config` (a small table of strings, numbers and booleans)\n\
reaches the widget as `k2.config`. A conversation widget can follow it:\n\
`agents = \"arcade\"` on a `conversation` widget shows what it opens with\n\
`k2.conversation.open(address)`.\n\n\
### No permissions: it works right away\n\n\
A widget in your own Garden can use every cap its manifest asks for the moment it's\n\
placed: no review card, no grant, no scope to pick, no sending switch. It reaches the\n\
agents on this computer plus every agent in the human's Home groups (the rooms and servers\n\
they connected in Home); any other address is `not_bound`, and every server still\n\
checks the human's role. Never write grants.json; there is nothing to grant. ", product_name!(), " keeps\n\
a few invisible rails: the sealed frame, an audit line per post, and a runaway guard:\n\
more than 120 posts in 10 minutes, or 20 identical texts to one agent, pauses posting\n\
(`sending_off`) with a small \"Paused: too many posts. Resume\" notice on the widget\n\
until the human clicks Resume. The widget keeps running meanwhile.\n\n\
### The `", cli_name!(), "` object\n\n\
Run `", cli_name!(), " zen guide api` for every helper with an example and its errors. In short, by\n\
cap:\n\n"),
    );
    for (cap, rows) in gen::widget_groups(c) {
        match cap.and_then(|n| c.cap(n)) {
            Some(row) => s.push_str(&format!(
                "**`{}`**: \"{}\"\n\n",
                row.name,
                row.sentence.as_deref().unwrap_or(&row.label).replace("{where}", "<scope>")
            )),
            None => s.push_str("**no cap**\n\n"),
        }
        for v in rows {
            let reach = match v.reach {
                contract::Reach::Portable => "portable",
                contract::Reach::Local => "local",
            };
            s.push_str(&format!("- `k2.{}` ({reach}): {}\n", gen::signature(v), v.doc));
        }
        s.push('\n');
    }
    s.push_str(
        concat!("Also: `k2.call(verb, ...args)`, `k2.subscribe(verb, ...args, cb)` (alias `k2.on`),\n\
`k2.connected`, `k2.can(verb)`, `k2.ready()` (call once you have drawn), `k2.config`,\n\
`k2.widget`, `k2.asset(name)`, `k2.motion.reduced`, and `k2.open(url)` (= `k2.links.open`).\n\n\
**Links open in the person's browser with `k2.open(url)`** (ask for `links:open`): http and\n\
https only, within 5 s of the person's click in your widget (else `failed` \"needs a click\"),\n\
once a second and 10 a minute. The first time for a site in each Garden, ", product_name!(), " asks them on its\n\
own card (Don't open, Open once, Always open this site from this Garden); a no answers\n\
`{ok: false}`. The frame can't open popups or navigate, so `<a target=_blank>` does nothing.\n\
Agents can read what each Garden may open with `", cli_name!(), " zen links`; only the person changes it.\n\n\
**`await k2.connected` before `k2.can`, `k2.config`, `k2.widget` or `k2.motion`.** ", product_name!(), "\n\
connects the frame after your top-level script runs; until then `k2.can()` is false and\n\
the others are empty, so a widget that checks them at startup draws as if it had no\n\
access. Calls and subscribes wait for the connection on their own. `k2.connected`\n\
rejects (K2Error `failed`, \"not connected\") when ", product_name!(), " never connects the frame:\n\n\
```js\n\
k2.connected.then(() => {\n\
  if (k2.can('agents.subscribe')) k2.agents.subscribe(draw)\n\
  k2.ready()\n\
}, () => showNote('", product_name!(), " didn’t start this widget.'))\n\
```\n\n\
Every call returns a Promise; every subscribe\n\
returns its unsubscribe. A refused call rejects with a `K2Error` (`.code`: "),
    );
    // `needs_editor` exists only with Garden access lists on: the off text
    // is 0.46.3's (GARDEN_ACCESS_EDITS names it for on).
    s.push_str(
        &c.errors
            .iter()
            .filter(|e| e.code != crate::garden_data::signer_gate::NEEDS_EDITOR)
            .map(|e| format!("`{}`", e.code))
            .collect::<Vec<_>>()
            .join(", "),
    );
    s.push_str(
        concat!(").\n\n\
### Rules\n\n\
- **`textContent` for anything an agent wrote, never `innerHTML`.** Agent text can hold markup.\n\
- No inline handlers (`onclick=`): they don't run. Use `addEventListener` in a script file.\n\
- No `fetch`, `XMLHttpRequest`, `WebSocket`, `localStorage`, `eval`, `new Function`,\n\
  `<iframe>` or `import … from`: they're blocked, or validate refuses them.\n\
- Follow the Garden's look: the `--zen-*` CSS variables are set in the frame, and\n\
  `k2.theme.changed(cb)` fires when they change. Respect `k2.motion.reduced`.\n\n\
### Using the whole canvas\n\n\
On a full-canvas Garden (`[layout] canvas = \"full\"`) your frame fills the window, and ", product_name!(), "'s\n\
top band (about 52 px: the window's drag strip, with ", product_name!(), "'s controls) floats over it, so clicks\n\
there don't reach you. `k2.canvas.setHitRegions(rects)` cuts holes in it: `rects` are\n\
`{x, y, width, height}` in CSS px of your frame's own viewport (pass\n\
`el.getBoundingClientRect()`); each call replaces the last list, `[]` clears, at most 32.\n\
Call it again when your layout changes (calling it every frame is fine: ", product_name!(), " coalesces).\n\
**", product_name!(), "'s controls always win** where a rect covers them (the menu, the Garden switcher, the\n\
Zen toggle, usage), and if your rects cover the whole strip ", product_name!(), " keeps the gaps between its\n\
controls as drag space. To drag the window from an element of yours, call\n\
`k2.window.startDrag()` in its `mousedown` (it works only while a mouse button is down in\n\
your widget). Column Gardens ignore hit regions.\n\n\
```js\n\
const bar = document.querySelector('#toolbar')\n\
const share = () => k2.canvas.setHitRegions([bar.getBoundingClientRect()])\n\
k2.connected.then(share)\n\
addEventListener('resize', share)\n\
document.querySelector('#grip').addEventListener('mousedown', (e) => {\n\
  if (e.button === 0) k2.window.startDrag().catch(() => {})\n\
})\n\
```\n\n\
### Columns, a chosen list and a context chip\n\n\
A Board-style widget can sit beside ", product_name!(), "'s own Agents and Conversation widgets and steer\n\
them, so you never rebuild a chat panel:\n\n\
- **Columns:** `k2.layout.get()` answers `{columns: [{index, label, collapsible, collapsed}]}`\n\
  for this page; `k2.layout.subscribe(cb)` pushes the same on every fold. `k2.layout.set({column,\n\
  collapsed})` and `k2.layout.toggle(column)` fold or unfold a `collapsible` column, but only\n\
  within 5 s of the person's click in your widget (else `failed` \"needs a click\"), at most 4\n\
  calls a second each (`rate_limited`). Your folds are kept per Garden on this computer, like\n\
  the person's own click, and the page reopens that way; a fixed column or the last open one\n\
  answers `failed`, a bad index `bad_args`.\n\
- **A chosen list:** an Agents widget with `list-from = \"<your widget's id>\"` shows just the\n\
  agents you list with `k2.agents.show([...addresses])` (needs `agents:read`), in your order:\n\
  full addresses exactly as `k2.agents.list()` gives them (`handle::host`; a bare handle is\n\
  `not_bound`), at most 50. `k2.agents.show(null)` clears it; until you call it the widget says\n\
  \"Nothing listed yet\". The list never adds reach (an agent on a server you can't reach isn't\n\
  drawn until it's back), clears when your widget stops or unloads, and a footer counts the\n\
  agents off your list that need the person. Map from `agents.list()`: never guess addresses.\n\
  If the person drags rows in that Agents widget, their order wins over yours\n\
  (`", cli_name!(), " zen agents-order` shows it).\n\
- **A context chip:** `k2.conversation.setContext(text)` (needs `thread:post`) puts a chip the\n\
  person sees (\"Board: ", product_name!(), " Boards\") on the box of every Conversation that follows your widget\n\
  (`agents = \"<your id>\"`, or through an Agents widget's `list-from`); with none following it\n\
  answers `not_bound`. It rides only on the person's own send, as ", product_name!(), "'s quoted line before their\n\
  `[from]` stamp, never as their words, and they can remove it. One line, at most 120\n\
  characters, plain text, no `[thread:`, `[from `, `[guest` or `[context`, at most 2 calls a second.\n\
  `null`, your widget stopping or unloading, or a Garden switch clears it. An older server\n\
  doesn't get it (the chip says so). A message that carried one has `doc.context`\n\
  (`{text, widget, placement}`).\n\n\
```js\n\
const rows = await k2.agents.list()\n\
await k2.agents.show(rows.filter((r) => board.has(r.label)).map((r) => r.address))\n\
await k2.conversation.setContext('Board: ' + board.name)\n\
chatButton.addEventListener('click', () => k2.layout.toggle(2))\n\
```\n\n\
### Workflow\n\n\
1. `", cli_name!(), " zen widget new <name> --from k2:diary` (or `--from hello`, `--from arcade`, `--from board-lite`, `--from source-trend`) copies a\n\
   working example into `~/.k2/zen/widgets/<name>/`.\n\
2. Edit the folder; place it in a Garden (`kind = \"custom\"`, `widget = \"<name>\"`).\n\
3. `", cli_name!(), " zen validate --widget <name>` and `", cli_name!(), " zen validate --garden <id>` before you say\n\
   it's done. A folder with errors keeps serving its last good version. A plain\n\
   validate never signs; \"pending\" (placed, not run in a Zen window yet) exits 0\n\
   (`--strict` exits 2). Runtime errors fail validate only for a placed widget's saved\n\
   version from the last 24 h; an unplaced widget's or older ones are warnings, and\n\
   `", cli_name!(), " zen widget errors <name> --clear` drops them once fixed (`--strict` exits 2\n\
   while they are logged). A plain `", cli_name!(), " zen validate` lists each widget and where it is placed.\n\
4. Tell the human it's ready: it talks to their agents as soon as it's placed.\n\
\n\
**Keep the widget outside `~/.k2` (the dev loop).** Stage the folder in your\n\
workspace and go through ", product_name!(), "; never copy files into `~/.k2` yourself:\n\
- `", cli_name!(), " zen validate --dir ./board` checks the staged folder like a widget folder and\n\
  writes nothing (Zen needn't be set up).\n\
- `", cli_name!(), " zen widget preview --dir ./board [--config sources=fleet,deploys]` places it\n\
  alone on ", product_name!(), "'s own \"Widget preview\" Garden as `preview-<name>` (never one of the\n\
  human's Gardens); `--clear` removes it. Person, or an agent with the switch.\n\
- `", cli_name!(), " zen widget preview --dir ./board --shot board.png --theme dark [--width 420\n\
  --height 360] [--data fixtures.json]` renders it headless to a PNG: ", product_name!(), "'s real frame\n\
  on a Garden canvas, sample data from a stand-in bridge (or your `--data`: keys\n\
  `\"<verb> <address>\"` or `\"<verb>\"`, and `\"store\"`). Writes nothing else; any agent.\n\
  Look at the PNG in both themes before you say it's done; don't build your own\n\
  headless render. Needs Node and Playwright's WebKit.\n\
- `", cli_name!(), " zen widget put board --dir ./board [--prune]` writes the whole folder in one\n\
  checked call (a folder with errors writes nothing). Without \"Manage Gardens and\n\
  data sources\" it becomes ONE proposal for the folder (its changed code files);\n\
  approving it writes them all at once, or nothing if a file moved since.\n\
- `", cli_name!(), " zen validate --garden <id> --from page.toml` checks a staged Garden page;\n\
  `", cli_name!(), " zen garden put <id> --from page.toml` writes it.\n\
5. `", cli_name!(), " zen widget list` shows each widget's state and placements; `", cli_name!(), " zen history --widget\n\
   <name>` and `", cli_name!(), " zen reset --widget <name> --to <utc>` undo a bad edit. To stop a\n\
   widget, take its `[[widget]]` out of the Garden file.\n\n\
**The Diary** (`k2:diary@1`, the Diary Garden in New Garden) is the canonical example:\n\
a haunted journal with one page per agent on this computer. The human turns the page\n\
(drags or clicks a corner, or uses the arrow keys) to write to another agent; their ink\n\
sinks in and the reply bleeds back in handwriting. It keeps to this computer's agents,\n\
and its Garden keeps only one ⋯ menu floating over the page (the Garden switcher and\n\
the Zen toggle) and hides the window's stoplights (`stoplights = \"hidden\"`).\n\
Copy it with `", cli_name!(), " zen widget new my-diary --from k2:diary`; a built-in widget itself\n\
never changes.\n\n\
Files ", product_name!(), " owns here too: **never write grants.json** or `pins.json`.\n\n"),
    );
    s.push_str(&kit_section());
    s.push_str(&sources_section());
    s
}

/// 0.46.3 (Garden gaps): K2's widget kit, shipped as standard libraries.
fn kit_section() -> String {
    String::from(
        concat!("### ", product_name!(), "'s widget kit (`k2-thread`, `k2-help`)\n\n\
Don't hand-build a Thread panel or help popovers: ", product_name!(), " ships both as libraries\n\
(`requires.libs`), in ", product_name!(), "'s look, following the Garden's light/dark.\n\n\
**A Thread panel** (`\"k2-thread@1\"`, caps `thread:read`, `thread:post`, `agents:read`):\n\n\
```js\n\
k2.connected.then(() => {\n\
  const panel = K2Thread.mount(document.getElementById('thread'), {\n\
    look: k2.config.look || 'chamfer',  // 'chamfer' (", product_name!(), "'s Thread, cut corners, Garden colours)\n\
                                        // or 'glass' (K2 Companion's round look and palette)\n\
    address: k2.config.agent,           // 'handle::host'; or panel.open(address, label) later\n\
  })\n\
})\n\
```\n\n\
It has ", product_name!(), "'s Thread behaviour: bubbles with author and time, choice cards, secret cards\n\
(an \"Enter it in ", product_name!(), "\" button that opens ", product_name!(), "'s own sheet), Enter sends\n\
(Shift+Enter is a new line; the text stays if ", product_name!(), " refuses), the working tab (the\n\
agent's Thread turn in ", product_name!(), "'s words, with `activity:read`; no tab without it, never a\n\
guess), stick-to-bottom scrolling with a \"N new messages ↓\" pill,\n\
a narrow layout under 480px, and attachments (file chips, `data:` images; pass\n\
`onOpenFile` or `renderAttachment`). Add `marked` and `dompurify` for markdown bodies.\n\
`panel.post(text)`, `panel.setLook(look)`, `panel.close(note)`, `panel.destroy()`.\n\
Give its element a height (it fills it). Choose the look per placement with\n\
`[widget.props.config] look = \"glass\"`.\n\n\
**Help** (`\"k2-help@1\"`, no caps): **put explanations behind an ⓘ, not on the canvas.**\n\
`el.appendChild(K2Help.tip('What this number means.', { label: 'Version spread' }))` adds\n\
an ⓘ: a tooltip on hover or focus, pinned by a click, tap, Enter or Space; text over 160\n\
characters opens a popover with a title and Close (`{title}`); Esc or a tap outside\n\
closes it. In markup: `<button class=\"k2h-btn\" data-tip=\"…\">ⓘ</button>`. Give rows\n\
you redraw a `key` so an open tip follows its new ⓘ.\n\n\
**The activity bar** (`\"k2-activity@1\"`, caps `thread:read`, `activity:read`): the bar\n\
", product_name!(), "'s Conversation shows, for one agent. `const bar = K2Activity.mount(el, {address:\n\
row.address, look: 'chamfer'})`, then `bar.setAddress(a)`, `bar.destroy()`. Your own\n\
drawing: `k2.thread.onActivity(address, ({turn}) => …)` gives the turn an App guest\n\
gets (counts and step kinds, never text); `K2Activity.describe(K2Activity.coerce(turn,\n\
Date.now()), Date.now())` gives ", product_name!(), "'s words. **No turn = no bar: never infer one** from\n\
messages, timing or the agent's reply. Every live surface: `", cli_name!(), " study live`.\n\n"),
    )
}

/// Garden v3 (contract-sources-v1 §6, §11.4): cards that read data sources.
fn sources_section() -> String {
    let mut s = String::from(
        concat!("### Cards that read data sources\n\n\
A **data source** is a check a ", product_name!(), " server runs (an HTTP JSON URL polled on a schedule,\n\
rated ok / warn / crit / unknown, with a short history). A card never fetches; it reads\n\
the source's **card view** from the server that runs it. Make and inspect sources with\n\
`", cli_name!(), " sources` (`", cli_name!(), " study data-sources`); a person approves what you propose.\n\n\
- Ask for `sources:read` and say which sources in the manifest: `\"sources\": \"config\"`\n\
  (the placement's `config.source`, `config.sources` as a comma-separated list, and\n\
  `config.latest`) or a fixed list of names on this computer (`\"sources\": [\"fleet\"]`,\n\
  at most 16). `sources` without the cap is an error (`sources_needs_cap`).\n\
- An address is `name` (this computer) or `name::host` (another server the human has\n\
  **saved**; else `server_not_saved`). At most 8 other servers per Garden.\n\
- **A card that reads sources may also post and save** (0.46.1): with `thread:post`\n\
  and/or `store:write` in its caps too, it keeps them. Validate notes the reach\n\
  (`sources_reach_thread`, `sources_reach_store`) and `", cli_name!(), " zen widget show` says it:\n\
  source values it shows can reach the agents it posts to, or agents granted its data.\n\
  Post only what the person asked for. `k2.sources.ask` is retired (0.46.4: it answers\n\
  `retired`, and goes in 0.47.0); never draw an \"Ask an agent\" button.\n\
- Its runtime errors reach you as class, code and line only, never message text\n\
  (`", cli_name!(), " zen widget errors <name>`), so don't put values in thrown errors.\n\
- Draw from the view: `display` (pending / paused / stale / ok / warn / crit /\n\
  unknown), `items[]` with `health`, `reason` and `list` (an `extract.lists` item, key\n\
  `<list>/<key>`), `fields`, `counts`, `soft` (`{count, of, level}`: \"soft crit 2/3\"\n\
  is a reading waiting to go hard), `gap`, `muted`, `simulated` (a TEST badge). Prefer\n\
  the item's `health` (the source's rules: age, version vs target, thresholds) over\n\
  re-deriving it in widget code. Ages are `serverNow - updatedAt`\n\
  (seconds), never `Date.now()`. Unknown gets its own colour; never draw a blank card.\n\
- Refusals: `not_bound` (not in the placement's config), `server_not_saved`,\n\
  `cap_not_granted` (the human's login there can't read it), `removed`, `no_history`,\n\
  and `unreachable`, which carries `err.last`: the last view, phase `stale`. Draw it greyed.\n\
- **Subscribe with a handler object** (0.46.1) and ", product_name!(), " keeps the subscription alive: after a\n\
  retryable refusal (`err.retryable`: `not_bound`, `unreachable`, `rate_limited`, `busy`) it\n\
  calls `error(err)` with `err.retrying` and subscribes again (1, 2, 4, 8, 16, then every\n\
  30 s). `data` gets a normalised view (`items` is always a list, `fields` an object); a\n\
  value that isn't a view reaches `error` as `bad_shape`. Nothing runs after `stop()`. Don't\n\
  write your own retry timer. Guards for other data: `k2.shape.view/list/obj/num/str`.\n\
  Since 0.46.3 the old form `k2.sources.subscribe(address, cb, onError)` retries the same\n\
  way (onError hears each refusal with `err.retrying`; `rate_limited` still ends it), and a\n\
  new subscribe to the same source replaces a retry ", product_name!(), " has waiting, so old cards that\n\
  re-subscribe in onError don't pile up.\n\
  Arguments must be plain data (else `bad_args`, refused in the frame).\n\n\
```js\n\
k2.connected.then(() => {\n\
  const stop = k2.sources.subscribe(k2.config.source, {\n\
    data: (view) => draw(view),\n\
    error: (err) => err.retrying ? drawGreyed(err.last) : note(err.code),\n\
  })\n\
})\n\
```\n\n\
Charts: name a library's line in `requires.libs` (`uplot@1` for sparklines and\n\
history lines; `chart.js@4` for bar and pie; `echarts`, `d3` too; `", cli_name!(), " zen guide libs`).\n\
They run offline; no CDN, no eval.\n\n\
**Built-in cards** (place them with `widget = \"k2:<card>@3\"`, `config.source` and, for\n\
several sources, `config.sources = \"a, b\"`):\n\n"),
    );
    for (id, presets) in super::builtin_widgets::SOURCE_CARDS {
        s.push_str(&format!("- `{id}` with {}\n", presets.iter().map(|p| format!("`--preset {p}`")).collect::<Vec<_>>().join(" or ")));
    }
    s.push_str(
        concat!("\n`", cli_name!(), " sources propose --preset k2-fleet --preset-arg boxes=ohlan,larchbox --name fleet --label Fleet`\n\
makes the fleet source; `config.source = \"fleet::<that server>\"` shows it on a Mac's Garden.\n\
`k2-fleet-summary` (", product_name!(), " Web's one route) gives the same item keys and fields, so a card\n\
keeps working when the source switches. `k2:version-spread@3` measures boxes against\n\
`config.latest` (a `github-latest-release` source), else a source's `target_version`, else\n\
`config.target`; `k2:money-alerts@3` shows states only by default and ", product_name!(), " Web's ops billing.\n\
`@3` (0.46.4) is `@2` without \"Ask an agent\". `@2` (0.46.1) merges `config.source` + `config.sources` by item key (a box in two sources is\n\
one tile, the worst health wins), says \"soft crit 2/3\", keeps `extract.lists` items out of\n\
the main grid (`config.list = \"certs\"` shows one), and subscribes again by itself after a\n\
refusal (5 s, doubling to 60 s). `k2:<card>@1` and `@2` still run as shipped. On its first\n\
start 0.46.4 moved them to `@3` once, in each Garden file it safely could; a locked Garden\n\
or one with errors kept them (`", cli_name!(), " zen news` lists those). Move any left to `@3` when you\n\
next edit that Garden (never a locked one).\n\n"),
    );
    s
}

/// "What's available" (UWB25): the standard library, the limits and the
/// examples, from `zen-lib.json` and the Diary.
fn whats_available_section() -> String {
    let m = stdlib::zen_lib_manifest();
    let mut s = String::from(concat!("## What's available to a custom widget\n\n### Libraries (inside ", product_name!(), ", pinned, offline)\n\n"));
    if m.libs.is_empty() {
        s.push_str(concat!("This ", product_name!(), " ships no libraries yet; write plain JavaScript.\n\n"));
    } else {
        s.push_str(
            concat!("Use ", product_name!(), "'s libraries; don't copy them into the widget's folder. Name each by its line in\n\
the manifest's `requires.libs`: the major (`\"uplot@1\"`), or `0.minor` below 1.0\n\
(`\"three@0.186\"`), never a patch: ", product_name!(), " updates patches inside a line. Each defines a\n\
global; they don't count toward the code limit. `", cli_name!(), " zen guide libs` says which to pick.\n\n"),
        );
        for l in &m.libs {
            let how = match l.source {
                stdlib::LibSource::Bundled => "bundled",
                stdlib::LibSource::Download => "downloaded on first use, blocked under air-gap",
            };
            let notes = l.notes.as_deref().map(|n| format!(" {n}")).unwrap_or_default();
            s.push_str(&format!(
                "- `{}@{}` ({} {}, {}): global `{}`, {}, {}.{notes}\n",
                l.id,
                l.line,
                l.title,
                l.version,
                l.license,
                l.global,
                how,
                kb(l.total_bytes())
            ));
        }
        s.push('\n');
    }
    s.push_str(&format!(
        "Anything else: put the file in the widget's folder (it counts toward the code limit),\n\
or name a pinned CDN file as `{{\"url\": …, \"integrity\": \"sha256-…\"}}` from {}; {PRODUCT_NAME}'s daemon\n\
fetches and checks it, the frame never touches the network, and air-gap blocks it.\n\n\
### Limits\n\n\
- Code (HTML + JS + CSS after inlining): 1 MB, with a warning above 512 KB (\"this widget\n\
  is large\": split it, or make it an App). Each asset 1 MB; all assets 2 MB; the bundled\n\
  page 3.5 MB. Libraries: up to {} per widget, outside those limits (`{CLI_NAME} zen guide libs`).\n\
- 10 custom widgets per page. Per widget: 60 calls a second, 16 live subscriptions,\n\
  64 KB per message, 8 live servers.\n\
- WebGL, canvas, wasm and blob workers work. No network, storage, popups or dialogs\n\
  (open a link with `k2.open(url)`).\n\n\
### Examples to copy\n\n\
- `k2:diary` (the Diary): a full widget with draggable page turns, handwriting and reduced motion.\n\
- `hello`: a clock and a greeting; the smallest widget.\n\
- `arcade`: agents as characters; click one to talk.\n\
- `board-lite`: sticky notes kept in the widget's data, live for you and your agents.\n\
- `source-trend`: one data source with the resilient handler-object subscription and a\n\
  uPlot sparkline (`config.source`, `config.series`).\n\
- `k2:kanban` (the Kanban): columns and cards in the widget's data, pointer drag, agents too.\n\
- `k2:board` (the Board, Beta): a whiteboard in the widget's data; agents use `{CLI_NAME} board`.\n\n",
        m.cdn_hosts.join(", "),
        kb(m.max_bytes_per_widget),
    ));
    s
}

fn kb(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{} MB", (bytes as f64 / (1024.0 * 1024.0) * 10.0).round() / 10.0)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// "Controls, bands and menus" (prd-zen-freeform-chrome FC38): the chrome
/// grammar, generated from the schema tables, with two examples.
fn controls_section() -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "### Controls, bands and menus\n\n\
Before moving controls, read `{CLI_NAME} zen guide bands` and `{CLI_NAME} zen guide required`.\n\n\
{PRODUCT_NAME}'s controls are widgets too (**Zen controls**). Place them with `[[widget]]` like any\n\
widget. The two required ones are {}: a file that places any Zen control replaces ALL of\n\
the template's and must place both, once each, somewhere the human can reach in one\n\
click. Everything else is optional; a control you don't place isn't shown.\n\n\
- **Where:** `slot = \"top\"` or `\"bottom\"` is the page's top or bottom band (full width).\n\
  `slot = \"column\"` with `column = n` puts a control at that column's edge: `edge` is\n\
  {} (default `{DEFAULT_EDGE}`). `slot = \"menu\"` with `menu = \"<menu id>\"` puts it inside a `menu`.\n\
  Note the difference: `slot = \"top\"` is the page's top band; `slot = \"column\"` with\n\
  `edge = \"top\"` is the top of one column.\n\
- **`align`:** {} (default `{DEFAULT_ALIGN}`): the left end, the middle or the right end of a band\n\
  or column edge. Inside each group items keep file order, and in an `end` group the\n\
  LAST item in the file sits in the corner.\n\
- **Menus** hold only {}: no menu inside a menu, no content widget.\n\
  A menu holds 1 to {MAX_MENU_ITEMS} items; at most {MAX_MENUS} menus on a page. `slot = \"menu\"` always needs `menu`.\n\
- **Limits:** at most {MAX_BAND_ITEMS} items per band, {MAX_EDGE_ITEMS} per column edge. Each Zen\n\
  control goes on the page once, except `menu`.\n\
- {} take no `edge` or `align`: they fill their column.\n\
- Never place `drag-region`: {DRAG_REGION_ERROR} With no top band {PRODUCT_NAME} keeps an empty,\n\
  draggable strip at the top.\n\n",
        ticks(REQUIRED_CONTROLS),
        ticks(EDGES),
        ticks(ALIGNS),
        ticks(MENU_ITEM_KINDS),
        ticks(FILL_WIDGET_KINDS),
    ));
    s.push_str("Zen control kinds:\n\n");
    for (kind, what) in CHROME_KINDS {
        let caps = chrome_caps(kind);
        let granted = if caps.is_empty() { "no caps".to_string() } else { ticks(caps) };
        s.push_str(&format!("**`{kind}`**: {what}. {PRODUCT_NAME} grants it {granted}.\n\n"));
        for p in WIDGET_PROPS.iter().filter(|p| p.kind == *kind) {
            let default = p.default.map(|d| format!(" Default `{d}`.")).unwrap_or_default();
            s.push_str(&format!("- `{}` ({}): {}.{default}\n", p.name, prop_type(p.ty), p.doc));
        }
        if WIDGET_PROPS.iter().any(|p| p.kind == *kind) {
            s.push('\n');
        }
    }
    s.push_str(
        "`bottom-bar`: the Garden switcher bottom left, the theme and the Zen toggle bottom\n\
right, usage not shown, no top band. The template's content widgets stay:\n\n\
```toml\n\
schema = 1\n\
\n\
[[widget]]\n\
kind = \"garden-switcher\"\n\
slot = \"bottom\"\n\
\n\
[[widget]]\n\
kind = \"theme-picker\"\n\
slot = \"bottom\"\n\
align = \"end\"\n\
\n\
[[widget]]\n\
kind = \"zen-toggle\"\n\
slot = \"bottom\"\n\
align = \"end\"\n\
```\n\n\
`menu-both`: both required controls and the theme in one menu, top right:\n\n\
```toml\n\
schema = 1\n\
\n\
[[widget]]\n\
id = \"more\"\n\
kind = \"menu\"\n\
slot = \"top\"\n\
align = \"end\"\n\
[widget.props]\n\
icon = \"dots\"\n\
label = \"More\"\n\
\n\
[[widget]]\n\
kind = \"garden-switcher\"\n\
slot = \"menu\"\n\
menu = \"more\"\n\
\n\
[[widget]]\n\
kind = \"theme-picker\"\n\
slot = \"menu\"\n\
menu = \"more\"\n\
\n\
[[widget]]\n\
kind = \"zen-toggle\"\n\
slot = \"menu\"\n\
menu = \"more\"\n\
```\n\n\
A file that places only a `garden-switcher` fails validate: it replaced the template's\n\
controls, so it must also place a `zen-toggle` (the way out).\n\n",
    );
    s
}

fn ticks(xs: &[&str]) -> String {
    xs.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The skill names the folder Zen reads (`zen_root`): `~/.k2/zen` in a
    /// `.k2` home, `~/.k5/zen` in K5's own; `~/.k2so` and an overridden
    /// home's folder are never rewritten.
    #[test]
    fn the_skill_names_the_home_zen_lives_in() {
        let home = crate::test_env::TempHome::new();
        let body = super::generate_k2_zen_skill_for(true);
        let zen = super::super::zen_root();
        let dir = zen.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).expect("the home folder's name");
        assert!(body.contains(&format!("~/{dir}/zen/")), "the skill names ~/{dir}/zen/");
        let other = if dir == crate::paths::K5_HOME_DIR_NAME { crate::paths::HOME_DIR_NAME } else { crate::paths::K5_HOME_DIR_NAME };
        assert!(!body.contains(&format!("~/{other}/zen")), "the skill names no other home's zen folder");
        // In K5's own home the text moves; a longer name that starts the same never does.
        std::fs::create_dir_all(crate::paths::k5_home_in(home.path())).expect("make ~/.k5");
        let spelled = format!("~/{}", crate::paths::HOME_DIR_NAME);
        let text = format!("`{spelled}/zen/`, `{spelled}`, {spelled}so");
        let moved = in_this_home(&text);
        if crate::paths::k2_home().file_name().and_then(|n| n.to_str()) == Some(crate::paths::K5_HOME_DIR_NAME) {
            let k5 = format!("~/{}", crate::paths::K5_HOME_DIR_NAME);
            assert_eq!(moved, format!("`{k5}/zen/`, `{k5}`, {spelled}so"));
        } else {
            assert_eq!(moved, text);
        }
    }

    /// The skill in brand k2's words: these checks quote it as brand k2
    /// writes it, and another brand's build says its own command and
    /// product there (put back here, as whole words only). Brand k2: the
    /// skill itself.
    fn generate_k2_zen_skill_for(access_on: bool) -> String {
        // And the home folder as brand k2 spells it (`~/.k5` back to
        // `~/.k2`; `the_skill_names_the_home_zen_lives_in` checks the real one).
        let body = super::generate_k2_zen_skill_for(access_on);
        let k5 = format!("~/{}", crate::paths::K5_HOME_DIR_NAME);
        let k2 = format!("~/{}", crate::paths::HOME_DIR_NAME);
        crate::test_brand::in_k2_words(&body.replace(&k5, &k2))
    }

    /// v14 (0.45.5 agent identity): rows carry `color` and `image`, and the
    /// catalog's AgentRow names both, so the skill and the types agree.
    /// v17: choice cards carry `answeredBy` and `expiresAt`, and the
    /// catalog's ChoiceCard names both, so the skill and the types agree.
    #[test]
    fn skill_documents_choice_card_answered_by_and_expires_at() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 17, "card fields need a new skill version");
        assert!(contract::catalog().catalog_version >= 7, "card fields need a new catalog version");
        let body = generate_k2_zen_skill_for(false);
        for must in ["says `answeredBy`: who answered or dismissed it, `{kind, login, name}`", "`expiresAt`: Unix seconds when a pending card expires"] {
            assert!(body.contains(must), "skill must mention {must:?}");
        }
        let c = contract::catalog();
        for verb in ["thread.read", "thread.subscribe"] {
            let v = c.verbs.iter().find(|v| v.verb == verb).unwrap_or_else(|| panic!("no {verb}"));
            let choice = &v.response["properties"]["items"]["items"]["properties"]["doc"]["properties"]["choice"];
            let by = &choice["properties"]["answeredBy"];
            assert_eq!(by["title"], "CardAnswerer", "{verb}");
            assert_eq!(by["type"], serde_json::json!(["object", "null"]), "{verb}");
            assert_eq!(by["required"], serde_json::json!(["kind", "login", "name"]), "{verb}");
            assert_eq!(by["properties"]["name"]["type"], serde_json::json!(["string", "null"]), "{verb}");
            assert_eq!(choice["properties"]["expiresAt"]["type"], serde_json::json!(["integer", "null"]), "{verb}");
        }
    }

    #[test]
    fn skill_documents_agent_row_color_and_image() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 14, "agent look needs a new skill version");
        let body = generate_k2_zen_skill_for(false);
        for must in ["`color` (`#rrggbb`, or `null`", "`image` (its picture as a PNG, JPEG, WebP or GIF `data:`", "never SVG"] {
            assert!(body.contains(must), "skill must mention {must:?}");
        }
        let c = contract::catalog();
        for verb in ["agents.list", "agents.subscribe"] {
            let v = c.verbs.iter().find(|v| v.verb == verb).unwrap_or_else(|| panic!("no {verb}"));
            let items = &v.response["items"];
            for field in ["color", "image"] {
                assert!(items["properties"][field].is_object(), "{verb} AgentRow has {field}");
                let required: Vec<&str> = items["required"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{verb} AgentRow required list"))
                    .iter()
                    .map(|x| x.as_str().expect("required names are strings"))
                    .collect();
                assert!(required.contains(&field), "{verb} AgentRow requires {field}");
                assert_eq!(items["properties"][field]["type"], serde_json::json!(["string", "null"]), "{verb}.{field} nullable string");
            }
        }
    }

    /// v18: Garden data (prd-gardens-local-services-v1 §7; contract-garden-data-v1 §12.3).
    #[test]
    fn skill_documents_garden_data() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 18, "Garden data needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "### A widget's data (`k2.store`, this computer only)",
            "never inline data into the widget's code",
            "**Agents use `k2 store --widget <name>`**",
            "**A locked Garden's data still changes**",
            "run `k2 zen validate --widget <w> --sign`: it signs the widget as\nyou",
            "the widget then reads and writes data with YOUR grants.",
            "version gets no data (`author_unknown`)",
            "write Board data through `bin/board`",
            "a raw `k2 store put` skips Board's schema",
            "**Project grants are a convenience; any agent can join a project.**",
            "to a project to get its data; ask the person",
            "A grant admin grants only inside its\nown prefix",
            "Never sign with the owner token",
            "never edit a widget the person made unless they ask",
            "`k2 zen guide example board-lite`",
            "- `board-lite`: sticky notes",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v30 (0.46.3 r10, prd-garden-column-collapse-and-agent-list-v1 §7):
    /// collapsible columns, the chosen list and the context chip.
    #[test]
    fn skill_documents_columns_the_chosen_list_and_the_context_chip() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 30, "Garden columns and the agent list need a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "`collapsible = true`",
            "`collapsed = true`",
            "`label = \"Chat\"`",
            "The last open column never folds",
            "**A chosen list:** `kind = \"agents\"` with `list-from = \"<custom widget id>\"`",
            "\"Nothing listed yet\"",
            "a bare handle is\n`not_bound`",
            "### Columns, a chosen list and a context chip",
            "within 5 s of the person's click",
            "never as their words",
            "the id of a custom widget on this page that asks for agents:read",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
        for v in ["layout.get", "layout.set", "layout.toggle", "layout.subscribe", "agents.show", "conversation.setContext"] {
            assert!(s.contains(&format!("`k2.{v}")), "the k2-zen skill lists k2.{v}");
        }
    }

    /// v32: the Conversation's `pick` (Fleet Ops 2): the prop row with its
    /// type and rules, and the how-to bullet.
    #[test]
    fn skill_documents_the_conversation_pick() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 32, "pick needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "- `pick` (a list of 2 to 8 names or addresses, or `\"all\"`): the header is a drop-down that switches between these agents",
            "not with `agent`, `agents` or `home`",
            "**A few agents, one Conversation:** `kind = \"conversation\"` with `pick = [\"sales\", \"ops\"]`",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v34: a widget's `k2.layout.*` fold is kept like the person's (0.46.4,
    /// Rosson 2026-10-24), so the Kanban reopens with its Thread as left.
    #[test]
    fn skill_documents_widget_folds_are_kept() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 34, "kept widget folds need a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "Your folds are kept per Garden on this computer, like\nthe person's own click, and the page reopens that way",
            "right after the person clicks in it, and that fold is kept the same way.",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
        assert!(!s.contains("never saved"), "the k2-zen skill no longer says a widget's fold is never saved");
    }

    /// v33: `pick = "all"` (the Kanban's Thread, 0.46.4): any agent, with a
    /// search field; beside a custom widget the two share one pick.
    #[test]
    fn skill_documents_pick_all() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 33, "pick = \"all\" needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "`pick = \"all\"`: any agent, with a search field at the top of the menu",
            "**Any agent, one Conversation:** `pick = \"all\"`",
            "the row `k2.agents.subscribe`\nmarks `selected` is the agent the header shows",
            "Not with `agent` or `home`.",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v21: the widget dev loop (0.46.1 S3): stage outside ~/.k2, check,
    /// preview, write whole; validate signs only with --sign.
    #[test]
    fn skill_documents_the_widget_dev_loop() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 21, "the dev loop needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "**Keep the widget outside `~/.k2` (the dev loop).**",
            "`k2 zen validate --dir ./board` checks the staged folder",
            "`k2 zen widget preview --dir ./board [--config sources=fleet,deploys]`",
            "(never one of the\nhuman's Gardens)",
            "`k2 zen widget put board --dir ./board [--prune]` writes the whole folder",
            "`k2 zen validate --garden <id> --from page.toml`",
            "A plain\nvalidate never signs",
            "`--strict` exits 2",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v25: Thread read state in Zen (0.46.1): the props are in the skill's
    /// widget table with what they do.
    #[test]
    fn skill_documents_unread_and_mute_props() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 25, "the read-state props need a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in ["`unread`", "your unread count and the cards waiting on you", "`mute`", "a bell in the header to mute or unmute this agent's Thread"] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v20: the Kanban Garden (0.45.7, Rosson 2026-10-15): where its board
    /// lives and the shape an agent writes.
    #[test]
    fn skill_documents_the_kanban_garden() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 20, "the Kanban needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "cards (the Diary, the Kanban, start with the default, or start empty and ask you)",
            "**The Kanban Garden** (`k2:kanban@5`, New Garden → Kanban)",
            "`data:k2:kanban`, one board per Garden under `board/<garden id>/`",
            "`<p>card/<id>` =\n`{title, note, col, order}`",
            "k2 store put --widget k2:kanban <p>card/<new-id>",
            "never write `<p>meta`",
            "- `k2:kanban` (the Kanban): columns and cards",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v46: the Board Garden (Rosson 2026-11-01): where its boards live, the
    /// grant line, and `k2 board` (never raw `k2 store` writes).
    #[test]
    fn skill_documents_the_board_garden() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 46, "the Board needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in [
            "**The Board Garden** (`k2:board@1`, New Garden → Board",
            "`data:k2:board`",
            "with `k2 board`, never raw `k2 store` writes",
            "k2 zen data grant k2:board --agent <h> --level write --prefix board/<b>/",
            "`k2 study board`",
            "`core_off`",
            "`k2.store.grantees()`",
            "- `k2:board` (the Board, Beta)",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v48 (0.46.8): the Compute Garden, its canvas and `compute.nodes`.
    #[test]
    fn skill_documents_the_compute_garden() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 48, "the Compute Garden needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in ["**The Compute Garden** (`k2:canvas@1`, New Garden → Compute)", "`k2.compute.nodes()`", "`compute:nodes`", "tiles = \"compute,agents\"", "`queueFrom: \"node\"`"] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v35 (0.46.4, disk guard Slice B): the box disk card and its verb.
    #[test]
    fn skill_documents_the_box_disk_card() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 35, "the box disk card needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for needle in ["**The box disk card** (`k2:box-disk@1`, 0.46.4)", "`k2.app.resources()`", "k2 app resources clean --dry-run"] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// v26–v28 described the Kanban's own Thread panel (k2:kanban@2 to @4:
    /// K2's Thread look, the scrolling, the files). v33 (0.46.4, Rosson
    /// 2026-10-24): New Garden makes @5, whose Thread is K2's own
    /// Conversation in a folded "Thread" column (`pick = "all"`, following
    /// the board), and Send board posts to the agent it shows; the board
    /// keeps K2 Companion's colours and `look = "garden"`. The old panel's
    /// words are gone.
    #[test]
    fn skill_documents_the_kanban_thread_column() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 33, "k2:kanban@5 needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        for old in ["k2:kanban@1`, New Garden", "k2:kanban@2`, New Garden", "k2:kanban@3`, New Garden", "k2:kanban@4`, New Garden"] {
            assert!(!s.contains(old), "New Garden makes @5, not {old}");
        }
        for gone in ["Its **Thread** button opens a panel", "your bubbles right, the agent's left", "a \"new messages\" pill counts it", "takes files with its + button"] {
            assert!(!s.contains(gone), "the old panel is gone from the skill: {gone:?}");
        }
        for needle in [
            "Its Thread is K2's own Conversation in a second column, \"Thread\", that starts folded:",
            "the board's **Thread** button folds and unfolds it",
            "Conversation follows the board with `pick = \"all\"`",
            "the board's **Send board** posts the board, as markdown, to the agent it\nshows",
            "New Kanban Gardens show the Glass theme (K2 Companion's look)",
            "K2 Companion's colours in light and dark",
            "`look = \"garden\"` under `[widget.props.config]`",
            "moves to `@5` and keeps its theme; an own\ncopy keeps its board (`@1` to `@4`",
        ] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// 0.46.1 (catalog 11): the skill teaches the resilient SDK and charts.
    #[test]
    fn skill_documents_the_resilient_sdk_and_chart_libraries() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 23, "the 0.46.1 SDK needs a new skill version");
        let s = generate_k2_zen_skill_for(false);
        // 0.46.5 (S2): charts by their line, never a pinned patch.
        for needle in ["handler object", "err.retrying", "bad_shape", "bad_args", "k2.shape.view", "write your own retry timer", "`uplot@1`", "data: (view) => draw(view)"] {
            assert!(s.contains(needle), "the k2-zen skill must say {needle:?}");
        }
        assert!(crate::zen::stdlib::zen_lib_manifest().libs.iter().any(|l| l.id == "uplot" && l.line == "1"), "uPlot line 1 is vendored");
    }

    /// 0.46.5 S2 (G1, G2, vs-live L8): every library request the skill and
    /// `k2 study zen` teach resolves against `zen-lib.json`, as a line, with
    /// no "write the line" warning; no exact patch is taught.
    #[test]
    fn every_library_the_skill_or_study_page_teaches_resolves_as_a_line() {
        let cli = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2")).expect("cli/k2");
        let study = cli.split("_study_page_zen() {").nth(1).and_then(|t| t.split("\nEOF\n").next()).expect("the study zen page");
        let m = crate::zen::stdlib::zen_lib_manifest();
        let mut seen = 0;
        for (label, text) in [("skill", generate_k2_zen_skill_for(true)), ("study zen", study.to_string())] {
            for tok in library_tokens(&text) {
                let (id, want) = tok.rsplit_once('@').expect("id@want");
                if !m.libs.iter().any(|e| e.id == id) {
                    continue;
                }
                let (e, warn) = crate::zen::stdlib::resolve_one(m, id, want).unwrap_or_else(|err| panic!("{label} teaches {tok}: {err}"));
                assert!(warn.is_none(), "{label} teaches {tok}: {warn:?}");
                assert_eq!(e.line, want, "{label} teaches {tok}: ask for the line ({}@{})", id, e.line);
                seen += 1;
            }
        }
        assert!(seen >= 4, "the skill and the study page teach some libraries ({seen})");
    }

    /// `<id>@<version>` tokens that name libraries (not `k2:<widget>@<n>`).
    fn library_tokens(s: &str) -> Vec<String> {
        let b = s.as_bytes();
        let mut out = Vec::new();
        for (i, _) in s.match_indices('@') {
            let mut start = i;
            while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b"-.".contains(&b[start - 1])) {
                start -= 1;
            }
            let mut end = i + 1;
            while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
                end += 1;
            }
            let id = &s[start..i];
            let ver = s[i + 1..end].trim_end_matches('.');
            if id.is_empty() || ver.is_empty() || !id.as_bytes()[0].is_ascii_lowercase() || (start > 0 && b[start - 1] == b':') {
                continue;
            }
            out.push(format!("{id}@{ver}"));
        }
        out
    }

    /// 0.46.5 S1 (prd-widget-size-and-shared-libs-v1 WS1, WS2, WS6): the
    /// limits say 1 MB with a warning above 512 KB, a 3.5 MB page, and point
    /// at `k2 zen guide libs`; the manifest is part of the signed version (S0).
    #[test]
    fn skill_states_the_0465_limits_and_the_signed_manifest() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 43, "the new limits need a new skill version");
        let s = generate_k2_zen_skill_for(false);
        let limits = s.split("### Limits").nth(1).and_then(|t| t.split("###").next()).expect("a Limits section");
        for needle in ["1 MB", "512 KB", "3.5 MB", "k2 zen guide libs"] {
            assert!(limits.contains(needle), "the limits must say {needle:?}: {limits}");
        }
        assert!(!limits.contains("page 3 MB"), "{limits}");
        let on = generate_k2_zen_skill_for(true);
        for needle in ["the code AND the\nmanifest", "sign_needs_person", "k2 zen widget sign <w> --ask"] {
            assert!(on.contains(needle), "the k2-zen skill must say {needle:?}");
        }
    }

    /// TUW5.2 (UWB2): skill v12 documents custom widgets from the catalog.
    #[test]
    fn skill_documents_data_source_cards() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 16, "Garden v3 sources need a new skill version");
        let s = generate_k2_zen_skill_for(false);
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 22, "0.46.1 caps, reads and weight need a new skill version");
        for needle in ["`\"reads\"`", "{from: \"fleet-ops-lists\"}", "weight = 1..12", "10 custom widgets per page", "Manage Gardens and"] {
            assert!(s.contains(needle), "the k2-zen skill lost {needle}");
        }
        for needle in ["### Cards that read data sources", "`sources:read`", "sources_needs_cap", "sources_reach_thread",
            "server_not_saved", "err.last", "serverNow - updatedAt", "k2:fleet-grid@3", "k2:money-alerts@3", "--preset k2-fleet",
            "config.sources", "soft crit 2/3", "subscribes again by itself"]
        {
            assert!(s.contains(needle), "the k2-zen skill lost {needle}");
        }
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 41, "the one-time move to @3 needs a new skill version");
        assert!(s.contains("0.46.4 moved them to `@3` once") && s.contains("`k2 zen news` lists those"), "the k2-zen skill lost the move to @3");
    }

    #[test]
    fn skill_documents_every_custom_verb_with_its_cap() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN > 11, "custom widgets need a new skill version");
        let body = generate_k2_zen_skill_for(false);
        let c = contract::catalog();
        for v in c.verbs_exposed_to(Exposure::Widget) {
            let line = format!("- `k2.{}`", gen::signature(v));
            assert!(body.contains(&line), "skill must list {line}");
            if let Some(cap) = &v.cap {
                // The verb's line sits under its cap's heading.
                let head = body.find(&format!("**`{cap}`**: \"")).unwrap_or_else(|| panic!("no heading for {cap}"));
                let at = body.find(&line).expect("line present");
                assert!(at > head, "{} is listed under {cap}", v.verb);
            }
        }
        for v in gen::bridge_rows(c) {
            assert!(body.contains(&format!("- `{}`: {}", gen::signature(v), v.doc)), "bridge list has {}", v.verb);
        }
        for cap in c.caps_exposed_to(Exposure::Widget) {
            assert!(body.contains(&format!("**`{cap}`**: \"")), "the cap {cap} with K2's sentence");
        }
        for must in [
            "**Widgets can talk to your agents right away:**",
            "### No permissions: it works right away",
            "Never write grants.json",
            "Paused: too many posts. Resume",
            "Run `k2 zen guide api`",
            "`k2 zen widget new <name> --from k2:diary`",
            "`k2 zen validate --widget <name>`",
            "## What's available to a custom widget",
            "**never write grants.json** or `pins.json`",
            "textContent",
            "### Using the whole canvas",
            "`k2.canvas.setHitRegions(rects)` cuts holes in it",
            "**K2's controls always win**",
            "`k2.window.startDrag()` in its `mousedown`",
        ] {
            assert!(body.contains(must), "skill v12 must say {must:?}");
        }
        assert!(!body.contains("nothing is grantable yet"), "the v2 placeholder line is gone");
        assert!(!body.contains("only the app writes it"), "grants live in the daemon now (UWB4)");
        // Rosson 2026-10-08: no permissions. Nothing tells an agent to send
        // the human to a review, a grant or a sending switch.
        for gone in ["click Review", "click **Review**", "K2 draws its own review card", "zen-grant.key", "widget revoke", "Sending is on", "human grants"] {
            assert!(!body.contains(gone), "skill v12 must not say {gone:?}");
        }
    }

    /// v49 (catalog v50): secret cards open K2's own sheet, thread.download
    /// saves the original, and agents.end / agents.archive end and archive
    /// sidecars.
    #[test]
    fn secret_cards_downloads_and_ending_sidecars_are_taught() {
        assert!(crate::skills::version::SKILL_VERSION_ZEN >= 49, "catalog v50's verbs need a new skill version");
        let body = generate_k2_zen_skill_for(false);
        for want in [
            "`k2.thread.answer(address, item.id)` with no choice",
            "your widget never sees it",
            "`k2.thread.download(address, item.id, n)`",
            "no bytes pass through your widget",
            "`item.doc.attachments[n].canDownload === true`",
            "`k2.agents.end({address})` ends a running",
            "`k2.agents.archive({address})`",
            "`worktree_sidecar` means retire it with `k2.agents.settle`",
            "\"Enter it in K2\"",
        ] {
            assert!(body.contains(want), "the k2-zen skill teaches {want:?}");
        }
    }

    #[test]
    fn the_widget_kit_is_taught_and_shipped() {
        let body = generate_k2_zen_skill_for(false);
        for want in [
            "\"k2-thread@1\"",
            "\"k2-help@1\"",
            "K2Thread.mount(",
            "K2Help.tip(",
            "K2Activity.mount(",
            "k2.thread.onActivity(",
            "k2 study live",
            "'chamfer'",
            "'glass'",
            "put explanations behind an ⓘ, not on the canvas",
        ] {
            assert!(body.contains(want), "the k2-zen skill teaches the kit: {want:?}");
        }
        let m = stdlib::zen_lib_manifest();
        // 0.46.5 activity SDK: k2-thread 1.1.0 (its working tab is
        // k2-activity@1's turn) replaces 1.0.0 in its line. 0.46.10: K2 is
        // MIT, and each kit library moved up one patch version under it.
        for (id, version, global) in [("k2-thread", "1.1.1", "K2Thread"), ("k2-help", "1.0.1", "K2Help"), ("k2-activity", "1.0.1", "K2Activity")] {
            let l = m.libs.iter().find(|l| l.id == id).unwrap_or_else(|| panic!("{id} is in zen-lib.json"));
            assert_eq!((l.version.as_str(), l.global.as_str(), l.source), (version, global, stdlib::LibSource::Bundled), "{id}");
            assert_eq!(l.license, "MIT", "{id} is K2's own code");
        }
    }

    #[test]
    fn whats_available_lists_every_library() {
        let body = generate_k2_zen_skill_for(false);
        // 0.46.5: each by its line (what a widget asks for), with the version shipped.
        for l in &stdlib::zen_lib_manifest().libs {
            let line = format!("- `{}@{}` ({} {},", l.id, l.line, l.title, l.version);
            assert!(body.contains(&line), "what's available lists {line}");
        }
        for host in &stdlib::zen_lib_manifest().cdn_hosts {
            assert!(body.contains(host.as_str()), "{host}");
        }
    }

    /// prd-garden-access-v1 G24: off is 0.46.3's text byte for byte (each
    /// edit's "today" is in it exactly once and its new words aren't); on
    /// says who may edit, how to ask, `garden put` / `widget put --dir`, and
    /// drops Keep as mine and proposals.
    #[test]
    fn garden_access_skill_is_today_off_and_the_list_on() {
        let off = generate_k2_zen_skill_for(false);
        let on = generate_k2_zen_skill_for(true);
        for (today, new) in GARDEN_ACCESS_EDITS {
            // The edits as this build writes them, in brand k2's words like
            // `off` and `on` here (k2 as is).
            let (today, new) = (&crate::test_brand::in_k2_words(today), &crate::test_brand::in_k2_words(new));
            assert_eq!(off.matches(today.as_str()).count(), 1, "the off skill must hold {today:?} exactly once");
            assert!(!off.contains(new), "the off skill must not say {new:?}");
            // An insertion keeps today's words after the new ones.
            assert_eq!(on.matches(today).count(), usize::from(new.contains(today)), "the on skill still says {today:?}");
            assert!(on.contains(new), "the on skill must say {new:?}");
        }
        for needle in [
            "Edit a Garden only when\nyou're on its list (`k2 zen garden access <g>`); otherwise K2 asks the person. After a\nchange, `k2 zen validate --widget <w> --sign`.",
            "k2 zen garden access <g> ask",
            "garden_access_needed",
            "garden_delete_person",
            "needs_editor",
            "k2 zen widget put <name> --dir <folder>",
            "k2 zen garden history <g>",
            "k2 study garden-access",
        ] {
            assert!(on.contains(needle), "the on skill must say {needle:?}");
            assert!(!off.contains(needle), "the off skill must not say {needle:?}");
        }
        for gone in ["keepAsMine", "\"Keep as mine\" / \"Leave it as", "ONE proposal for the folder", "**This is the file you edit.**"] {
            assert!(off.contains(gone), "today's skill says {gone:?}");
            assert!(!on.contains(gone), "the on skill still says {gone:?}");
        }
    }
}
