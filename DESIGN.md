# SendIt design record

Recorded from the built UI in `web/` (style.css, index.html, app.js).

## Themes
One semantic token set (`--sheet-a/b`, `--fg`, `--band`, `--btn-*`, `--alert`, `--ok`, type and radius tokens) re-pointed per `[data-theme]` and `[data-mode]` on `<html>` (`web/theme.js` sets both before first paint). Two themes, each in light and dark: **waybill** (light tokens below; dark = the same note at night, canary becomes the action colour) and **plain** (white cards, one blue, system UI font, pill stamps; dark is near-black with a softer blue). Mode is System / Light / Dark, cycled by the button beside the theme control. Stored in `localStorage` `sendit-theme` and `sendit-mode`; the earlier carbon theme migrates to waybill + dark, gate to waybill.

## World
A two-copy consignment note lying on a cool grey desk. You write on the top sheet (SEND, paper white); the carbon lands on the second sheet (ARRIVALS, full-strength canary). One ultramarine ink does all type, rules and the link block. Vermilion appears only when the person is needed (join requests, failures, NEW). Green only confirms (COLLECTED, SENT).

## Colour (OKLCH, all text pairs ≥ 4.5:1, measured)
| Token | Value | Use |
|---|---|---|
| `--desk` | 0.905 0.018 258 | page ground |
| `--paper` | 0.987 0.005 258 | SEND sheet, fields |
| `--canary` | 0.915 0.155 97 | ARRIVALS sheet, primary action on ink |
| `--ink` | 0.36 0.17 266 | all type, rules, link block |
| `--stamp` | 0.50 0.20 29 | needs-you states only |
| `--ok` | 0.42 0.12 158 | confirmed states only |

## Type
- Display: Barlow Condensed 700, uppercase (sheet titles, drop box headline, wordmark).
- UI: Barlow Semi Condensed 500/600 (labels are 12px caps, +0.09em).
- Data: Courier Prime (file names, link, notes, paths). Tabular numerals everywhere.
- All fonts self-hosted in `web/fonts` (the app works with no internet).

## Components
- **Link block**: full-width ink slab, link in canary Courier, canary primary button, ghost secondary buttons.
- **Drop box**: 1.5px ink rule with 3px crop marks at the corners. Drag-over inverts to ink and pulls the marks inward.
- **Field**: 1.5px ink box, small caps label inside; focus adds a canary + ink double ring.
- **Row**: hairline-ruled manifest line; name in Courier bold, meta in Barlow, stamp states, 6px progress strip.
- **Stamp**: condensed caps, 2px border, rotated -3°, multiply-blended. Never decorative.
- **Join slip**: the only element with a vermilion border.
- Radius 2–3px everywhere. Shadows are offset + blurred (sheet lift only).

## Motion
One authored moment: a new arrival drops onto the sheet (260ms, ease-out-expo) and its NEW stamp thumps in. It stays lit until noticed (hover, focus, or 2.5s visible while the window has focus). Reduced-motion collapses all animation.

## Layout
Desktop: link block, then SEND (5fr) beside ARRIVALS (6fr). Under 860px: a two-tab switch, one sheet at a time, unread badge on Arrivals.


## Nearby devices

A panel between the link band and the sheets: radar rings (three staggered pings) while searching, then a card per device (icon by device type, name, address, Send files / Folder). Hovering a drag over a card lifts and tints it (`is-target`). Offers are loud slips in the same place as join requests, with a draining timer bar for the 60 s window. Send state on the card: spinner, determinate bar, check pop, or a shake with a vermilion note. The visibility switch uses a spring knob. Motion is transform and opacity only and falls back to near-instant under `prefers-reduced-motion`.
