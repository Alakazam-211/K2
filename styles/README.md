# K2 Styles

A **Style** is a data package that defines K2's entire visual language — colors, corner radii, border/ring treatment, shadows, materials, spacing/gaps, motion, fonts, and terminal colors. The app's components read only the CSS custom properties these packages emit, so a new Style changes how K2 looks without touching a single component.

## Layout

```
styles/
  style.schema.json        # the contract (JSON Schema) — all packages validate against it
  <id>/
    style.json             # manifest: name, version, capabilities, default palette
    tokens.json            # non-color slots: radius, gap, ring, shadow, material, motion, font…
    palettes/
      <palette-id>.json    # color + terminal slots; a Style ships one or more palettes
```

## Build

```
bun run styles:build   # regenerates src/renderer/styles.generated.css — commit the result
bun run styles:check   # fails if the committed output is stale (CI)
```

The generated file defines `:root` fallbacks (the default Style) plus one block per
`[data-style]` / `[data-style][data-palette]` combination. `<html>` is stamped with
`data-style` / `data-palette` / `data-scheme` before first paint by an inline script
in `src/renderer/index.html`.

Every slot in the contract is **required** — the build fails loudly on a missing slot
so a Style can never silently inherit half of another Style's look.

### Token names

A slot `group.key` emits `--group-key`. Tailwind v4 owns `--text-*` and `--font-mono`, so a
slot must never emit those: the type scale is `type.*` (`--type-xs`), and the code font is
`font.code` (`--font-code`). `density.scale` multiplies Tailwind's `--spacing`, so every
spacing utility follows it. The `corner` group (`--corner-k`, `--corner-shape-*`) is
read only where the engine supports CSS `corner-shape` (`src/renderer/corners-squircle.css`,
inside `@supports (corner-shape: superellipse(2))`, the form the tokens use). They are Round
in every style; Glass's Squircle (Corner shape, below) writes the curve over them. Inside a Garden,
`ZEN_STYLE_SHIELD` must map every new slot (`zen-style-shield.test.ts` fails otherwise).

### The light on accent buttons

In Glass every button filled with the accent has a light along its edge, fading out on
the way down, as on the phone. Three tokens draw it: `accent.light-width` (the band, from
the outer edge in), `accent.light-top` (its colour at the top) and `accent.light-end` (how
far down the button it is gone, a share of the height). The other styles turn it off with
0px, transparent and 0%. The shared `Button` has it, and so does a button written with the
accent's class (`bg-[var(--color-accent)]`, `bg-[var(--color-accent-fill)]`). A button
that wears the accent to show a choice, such as a picked day, isn't lit: give it
`data-accent-picked`. A button filled with red (`bg-[var(--color-danger)]`,
`bg-[var(--color-status-error)]`, a card's Delete) has the same light from the same three
tokens, the muted red of `danger-muted` too. `accent-light.test.ts` fails on a button
that isn't sorted.

### Corners

`radius.base` is the one knob. Every corner role is `calc(var(--radius-base) * factor)`:
`box`, `panel`, `dialog`, `menu`, `field`, `field-multiline`, `control`, `selector`, `tab`,
`cell`, `bubble` (chat bubbles) and `thread` (the Thread's own shape). The containers
(`box`, `panel`, `dialog`, `field-multiline`) also multiply by `corner.comp`, which the
`@supports` block sets to `corner.comp-squircle` (1, or 1.5 with Squircle picked), so a
continuous corner reads the same size. `pill`, `badge`, `status` and `avatar` are shapes, constants, so a
circle stays a circle at any base.

- **Change every corner:** edit `radius.base` (Glass: 16px; Terminal: 0px, square). With
  `bun run styles:watch` and the dev app, every corner follows at once.
- **Change one role:** edit its factor. The defaults reproduce the shipped sizes exactly.
- **The Corners setting** (Settings → Themes, Glass) writes `--radius-base` inline on
  `<html>`, only once the user moves it; Reset takes it away, so the token shows again.
- **In code**, read a role: `rounded-box` (Tailwind knows every role by name),
  `rounded-[var(--radius-box)]`, or `var(--radius-box)` in CSS. A fraction of a role is
  fine: `calc(var(--radius-base) * 0.625)`. `corner.radius-box` and
  `corner.radius-field-multiline` are the old names, kept for one release.

### Choices

A manifest's optional `choices` list adds rows to Settings → Themes where the user picks
one of a few named options, the way `dials` add sliders. Glass's **Corner shape**
(Round | Squircle, Round by default) is one. Each choice has:

- `id` (kebab-case) and `label` (the row's name);
- `options`: two or more `{ id, label, tokens? }`, shown in that order. `tokens` maps CSS
  custom properties to the values the option writes inline on `<html>` when chosen;
- `default`: the id of the option in use when nothing is saved. The default stamps nothing,
  so the token file shows through and an edit to `tokens.json` shows at once;
- `requires` (optional): a CSS `@supports` condition, such as
  `corner-shape: superellipse(2)`. The row shows only where `CSS.supports(requires)` is
  true, so nobody picks something their engine can't draw. A pick saved where it can't be
  drawn stays saved: the default is drawn until the engine can. An engine that draws the
  squircle wrong can be held back from Corner shape (`HELD_ENGINES`,
  `src/shared/shape-calc.mjs`); WebKit is, for now.

Corner shape also stamps `<html data-squircle>`: `native` where Squircle is drawn, `off` for
Round and for every engine that can't draw it. `data-plain-corners` beside it marks WebKit with
`corner-shape` on Round: `corners-squircle.css` stands aside there, so a system update changes
nothing for someone who never picked Squircle.

**Matched corners (switched off: `SQUIRCLE_FALLBACK_READY`).** With them on, an engine without `corner-shape` draws ordinary round corners at 0.723
of the squircle's radius (`SQUIRCLE_MATCH` in `scripts/squircle-svg.mjs`): the circle nearest
the curve, within a quarter of a pixel on a container. The build writes the corner roles at
that share, so an edit to a role or to `radius.base`, and the Corners setting, move them too.
A fully round shape can't take a role, so `src/renderer/corners-squircle-match.css` gives
each one half its height times the same share, `--corner-match`. A round shape whose height
isn't known stays round.

The pick is saved per user in `localStorage` (`k2.choice.<styleId>.<choiceId>`). Only a
saved option other than the default is stamped; an unknown value, or storage that can't be
read, leaves the default. Switching styles clears every token any choice declares, and
Reset to defaults clears the saved picks. The build fails when ids repeat, when `default`
names no option, or when an option writes a token one of the style's dials writes.

## Lint ratchet

`bun run styles:lint` counts colors and shapes (raw `shadow-*`, `backdrop-blur*`, inline
shadow, blur and clip-path literals) that bypass the tokens, per file, against the two maps in
`lint-baseline.json`. Comments and `components/Zen/` aren't counted. A file may only go down;
after a cleanup, run `node scripts/check-style-lint.mjs --update-baseline`.

Its `radius` category (`scripts/radius-lint.mjs`) counts corner sizes written as numbers
anywhere in the renderer and in each style's `overrides.css`: `rounded`, `rounded-lg`,
`rounded-[12px]`, `border-radius: 12px` (in CSS or a TS string), `borderRadius: 6` (a ternary's
numbers included), `clip-path: inset(… round 8px)`, and a `--*-radius` or `--*-r` property set
to a size. Reading any `var()` is fine, and so are 0, a full round (50%, 999px and up) and
`inherit`. `radius-allowlist.json` lists the files that still have some, each with a count
and a reason (`mark`, `art`, `debug`, or `later`); a count may only go down, and
`--update-baseline` lowers it. A new file there is a hand edit with its reason.

## Contributing a Style or palette

Community contributions arrive as PRs adding a folder here (or a single palette file
inside an existing Style). Full policy, CI screenshot pipeline, and review criteria
land with the community pipeline phase — see `.k2/prds/prd-style-system-v1.md` (P7).
Until then, the contract may still change without notice.
