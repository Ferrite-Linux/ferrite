# Ferrite design guide

Everything Ferrite draws (the shell, titlebars, Settings, the installer, the
login and lock screens) follows these rules. The values live in
`crates/ferrite-ui/src/theme.rs`; the components in `ui.rs`, icons in
`glyphs.rs`. **Don't type a number that a token already covers.** If a
screen needs something new, add a token or a component, then use it.

## Character

Warm, quiet, dark. Graphite surfaces with a hint of brown, one rust accent,
soft shadows. The accent is for the one thing that matters on a screen (the
primary button, the selected item, the current step), never decoration.
Hierarchy comes from size, weight and the three text colours, not from boxes
or colour.

## Colour

| Token | Use |
|---|---|
| `bg` `#161312` | Window content |
| `chrome` `#1c1917` | Sidebars, titlebars, the panel |
| `surface` `#221e1c` | Groups, cards, menus |
| `surface_hover` / `surface_active` | Hovered / pressed or selected-neutral |
| `field` | Inside text fields and segmented controls |
| `border` | Outlines of groups and controls |
| `separator` | Hairlines between rows and areas |
| `text` / `text_dim` / `text_faint` | Primary / secondary (details, labels) / placeholders, disabled |
| `accent` (+ `accent_hover`, `accent_subtle`) | Primary actions, selection, focus; `accent_subtle` is the selected-row background |
| `danger`, `success`, `warning` | Destructive actions and errors, status |

The accent follows Settings (`Theme::with_accent`); never hard-code the rust
orange. Windows get a 1 px white hairline (8 % opacity) outside their edge:
on dark wallpapers it, more than the shadow, shows where a window ends.

## Type

Inter (Inter Display from 20 px up); the system sans if Inter is missing.

| Token | Size | Weight | For |
|---|---|---|---|
| `DISPLAY` | 84 | Light | The lock and login clock |
| `TITLE1` | 28 | Semibold | Page titles (`ui.page_header`) |
| `TITLE2` | 22 | Semibold | Hero names (About) |
| `TITLE3` | 17 | Semibold | App names in sidebars, user names |
| `LARGE` | 15 | Medium | Empty-state titles |
| `BODY` | 14 | Regular; Medium for buttons and the current item | Everything else |
| `SMALL` | 13 | Regular; Semibold for section labels | Details, hints, section labels |
| `CAPTION` | 12 | Regular | Dates, tiny labels |

Sentence case everywhere ("Keyboard & mouse", not "Keyboard & Mouse"). No
all-caps.

## Space and size

Spacing scale: 2, 4, 8, 12, 16, 24, 32, 48 (`space::XXS` … `space::XXXL`).
Rows and groups pad their content by 16; a page title is followed by 24;
groups are 16 apart, and a section label sits 8 above its group.

| | |
|---|---|
| Controls (buttons, fields, segmented) | 36 high (`size::CONTROL`); 28 inside rows (`CONTROL_S`) |
| Rows | 48 (one line), 60 (title + detail) |
| Sidebar | 232 wide |
| Page content | at most 680 wide, centred |
| Icons | 16 in rows and menus, 18–20 in the panel and titlebars |

Radii: 6 inside controls, 8 controls, 12 groups, menus, notifications and
windows, 14 the launcher.

## Elevation

Shadows: `LOW` (buttons, switch knobs), `MID` (notifications, unfocused
windows), `HIGH` (the focused window, menus, the launcher). The compositor
draws them from a nine-slice texture (`shell::ShadowTex`); apps draw them with
`ui.shadow`.

## Components

- **Page**: `ui.page_header(title, subtitle)`, then `ui.section("Label")` +
  `ui.group(key, |ui| rows)` pairs, then `ui.hint(...)` for footnotes.
- **Rows** (inside a group): `row` (generic, with a trailing area),
  `switch_row`, `slider_row`, `segmented_row`, `info_row` (label + value),
  `list_row` (one-of-many, check mark on the right). Ids inside a group are
  scoped to the group, so two groups can both have a "Resolution" row.
- **Buttons**: `Primary` (one per screen), `Secondary`, `Danger`
  (destructive, named for what it does: "Erase disk and install"), `Ghost`
  (low emphasis, e.g. "Scan again"). Footer buttons are right-aligned with
  `buttons_at`, the main action last.
- **Fields**: `text_field` (label above), `text_field_at` (no label, e.g. in a
  row with a button); focus shows an accent outline and a soft ring.
- **Feedback**: `callout` (tinted box with a dot) for warnings and errors on
  a page; the floating status pill (Settings) for results of an action;
  `loading` / `spinner` while waiting; `empty_state` when a list is empty.
- **People**: `avatar` (round, initial); `password_entry` (field with the go
  button inside), shared by the lock and login screens.
- **Icons**: `ui.glyph(Glyph::…)`: one line-icon family on a 24-unit grid.
  App icons come from the icon theme; apps without one get a `letter_tile`.

## Words

Short, plain, second person. Say what happens ("Everything on /dev/sda will
be erased. This can't be undone."), not what the program is doing internally.
Errors say what to do next ("That password isn't right. Try again.").

## Checking your work

Every screen can be rendered without a display:

```sh
ferrite-settings --screenshot DIR      # every Settings page
ferrite-installer --screenshot DIR     # every installer page
ferrite-greeter --screenshot FILE.png  # the login screen
ferrite-comp --screenshot DIR          # desktop, launcher, power menu, lock screen
```

Look at them side by side: same paddings, same type, same radii.
