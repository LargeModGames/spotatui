# The spotatui mark

The adapter of a 45 rpm single: the plastic part that makes a 7-inch record fit each player.
spotatui does the same for music sources.

| File | What it is |
| --- | --- |
| `spotatui-mark.svg` | The master drawing: the shape alone, in amber. Use it at 48 px and larger. |
| `spotatui-mark-32.svg` | The cut for 40, 32 and 24 px: no nubs. |
| `spotatui-mark-16.svg` | The cut for 20 and 16 px: no nubs and a smaller hole, so the ring of the hub stays whole. |
| `spotatui-app.svg`, `spotatui-app-32.svg`, `spotatui-app-16.svg` | The app icon, one for each cut: the slots and the hole are dark, so the mark also reads on a light taskbar. |
| `spotatui-mark-ink.svg`, `spotatui-mark-white.svg` | The master in one colour, for a light page and for a dark page. |
| `spotatui-icon.svg` | The mark on a dark tile with round corners. |
| `spotatui-icon-square.svg` | The mark on a dark square, for a platform that cuts the corners itself. |
| `spotatui-icon-macos.svg` | The tile with the margin that a macOS icon has. |
| `spotatui-lockup.svg`, `spotatui-lockup-light.svg` | The mark with the name beside it, for a dark page and for a light page. |

## Where the mark is used

- `.github/spotatui-logo.png` is the app icon at 1024 px. `.github/spotatui-banner.png` is the
  banner at the top of each README: the lockup on black.
- `desktop/icons/` holds the icons of the desktop app. `icon.ico` has 16, 20, 24, 32, 40, 48, 64 and
  256 px, each from the app icon of its size. `icon.icns` holds the macOS tile.
- `mobile/app/assets/` holds the icons of the mobile app.

## Rules

- The amber is `#f0a83a`. The dark of the slots and of the tile is `#121212`.
- On a light page, the amber of the lockup is `#b86e12`, so the name stays clear.
- The mark is flat: no gradient, no glow and no shadow.
- Prefer the shape alone. Use a tile only where a platform puts each icon on a square.
- One nub points up.
- Do not scale the master below 48 px, and do not scale a small cut above its sizes.

## Sources

- The mark is drawn for spotatui.
- The letters of the lockups are outlines of Hanken Grotesk ExtraBold, under the SIL Open Font
  License 1.1.
