# Vahikosha design tokens

One source for colours, type, spacing, sizes and icons, used by the Windows app and the Android app.

- `tokens.json`: the only file to edit.
- `icons.json`: product icon names mapped to Lucide glyphs (one icon family).
- `dist/vahikosha.css`: CSS variables for the Windows app (light, dark, reduced motion).
- `dist/tokens.ts`: the same values for TypeScript.
- `dist/VkTokens.kt`: Compose colours, type styles and sizes for Android.
- `assets/brand/`: master logo SVGs, copied unchanged from the logo pack. Never redraw, stretch or recolour them.

```
node scripts/build.mjs          # regenerate dist/
node scripts/build.mjs --check  # CI: dist/ up to date and every text colour pair meets WCAG 2.2 AA (4.5:1)
```

## Built on the design asset library starter

These tokens start from `vahikosha-design-asset-library/tokens/design-tokens.json` (v0.1.0). Kept from the starter:
the four brand colours, text `#172033`, muted text `#64708A`, border `#DCE2EC`, danger `#C43D3D`, info `#2766B2`,
the 4 px spacing scale, the motion timings, Inter as the main font, and Lucide as the single icon family.

Changed, and why:

| Token | Starter | Now | Reason |
| --- | --- | --- | --- |
| success | #16845B | #067647 | Starter value is 4.3:1 on Page Cream and 4.4:1 on the app background; AA needs 4.5:1. |
| warning | #B7791F | #B54708 | Starter value is 3.6:1 on white, which fails AA everywhere. |
| radius | 6 / 10 / 14 / 20 | 4 / 6 / 8 / 12 | The brief asks for restrained, not heavily rounded, business screens. |
| canvas | used as app background | kept as Page Cream for warm surfaces; new `background` #F7F8FA for dense screens | Cream behind long tables tires the eye; cream stays for sign-in, empty states and print headers. |

Added: surface variants, status surfaces, focus, selected, sidebar colours, a dark theme, the 11-step type scale
from the brief (desktop and mobile sizes), control, row, sidebar, header and dialog sizes, breakpoints, and
`accentText` `#8A5A00` for gold-toned text (Kosha Gold itself is 2.1:1 on white, so it is used only for fills,
highlights and the logo).

## Rules

- Never hard-code a colour, size or font in an app. Add a token instead.
- Status is never colour alone: pair it with an icon and a word.
- Amounts, quantities and dates use tabular numerals.
- Icons: 16 px in dense tables, 20 px default, 24 px navigation, stroke 1.75.
