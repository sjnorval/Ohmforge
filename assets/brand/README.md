# Ohmforge brand

Licence: [CC-BY-SA-4.0](LICENSE.md). Colours: magenta `#ff2bd6`, cyan `#19f0ff`, white `#f4f4f6` on near-black `#060608`. The mark is a capital omega with a centre cut, a node ring and a cyan spine; the word is "OHM" in white and "FORGE" in magenta. Never recolour the word in-app by theme; the header lockup is used by the Cyber-brutalist theme only (Classic keeps its text label).

| File | Use |
|---|---|
| [`ohmforge-icon.svg`](ohmforge-icon.svg) | Square app icon (tile plus simplified mark). Reads at 16, 32 and 256 px. |
| [`ohmforge-mark.svg`](ohmforge-mark.svg) | Full mark with brackets and traces, transparent. 256 px and up; dark backgrounds. |
| [`ohmforge-stacked.svg`](ohmforge-stacked.svg) | Stacked lockup: mark above the word. Transparent; dark backgrounds. |
| [`ohmforge-horizontal.svg`](ohmforge-horizontal.svg) | Header lockup: simplified mark left, word right. Transparent; dark backgrounds. |
| [`ohmforge-splash.svg`](ohmforge-splash.svg) | Optional splash only: stacked lockup with digital rain and glitch slices. Not in-app chrome. |
| [`ohmforge.ico`](ohmforge.ico) | Windows icon: 16, 24, 32, 48, 64, 128, 256. |
| [`png/`](png/) | `ohmforge-icon-{16,24,32,48,64,128,256,512}.png`, `ohmforge-header-{1,2,3}x.png` (24 px logical height; the app loads one by display scale), `ohmforge-stacked-560.png`. |

The app window uses `png/ohmforge-icon-256.png`; the Cyber-brutalist dashboard header uses `png/ohmforge-header-*x.png`. To regenerate everything (it is deterministic):

```sh
python3 -m venv .venv && .venv/bin/pip install shapely cairosvg pillow
.venv/bin/python assets/brand/tools/build_brand.py assets/brand
```

The older `assets/icon-*.png`, `favicon*` and `social-preview.png` are unchanged.
