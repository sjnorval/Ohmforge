# Ohmforge brand

Licence: [CC-BY-SA-4.0](LICENSE.md). Colours: magenta `#ff2bd6`, cyan `#19f0ff`, white `#f4f4f6` on near-black `#060608`. The mark is a capital omega with a centre cut, a node ring and a cyan spine; the word is "OHM" in white and "FORGE" in magenta. Never recolour the word in-app by theme; the header lockup is used by the Cyber-brutalist theme only (Classic keeps its text label).

| File | Use |
|---|---|
| [`ohmforge-icon.svg`](ohmforge-icon.svg) | Square app icon (tile plus simplified mark). Reads at 16, 32 and 256 px. |
| [`ohmforge-mark.svg`](ohmforge-mark.svg) | Full mark with brackets and traces, transparent. 256 px and up; dark backgrounds. |
| [`ohmforge-stacked.svg`](ohmforge-stacked.svg) | Stacked lockup: mark above the word. Transparent; dark backgrounds. |
| [`ohmforge-horizontal.svg`](ohmforge-horizontal.svg) | Header lockup: simplified mark left, word right. Transparent; dark backgrounds. |
| [`ohmforge-splash.svg`](ohmforge-splash.svg) | Optional splash only: stacked lockup with digital rain and glitch slices. Not in-app chrome. |
| [`ohmforge.ico`](ohmforge.ico) | Windows icon: 16, 24, 32, 48, 64, 128, 256. Embedded in `of-app.exe` by `winresource`. |
| [`png/`](png/) | `ohmforge-icon-{16,24,32,48,64,128,256,512}.png`, `ohmforge-header-{1,2,3}x.png` (24 px logical height; the app loads one by display scale), `ohmforge-stacked-560.png`. |

The app window uses `png/ohmforge-icon-256.png`; the Windows executable uses `ohmforge.ico`; the Cyber-brutalist dashboard header uses `png/ohmforge-header-*x.png`.

The same icon also feeds the web and README assets in [`assets/`](../): `favicon-16.png`, `favicon-32.png`, `favicon.ico` (16, 32, 48), `apple-touch-icon.png` (180), `icon-192.png`, `icon-512.png`, and `social-preview.png` (1280×640, word left and mark right — the README banner and the image to upload as the GitHub social preview). The mdBook skeleton uses [`docs/theme/favicon.png`](../../docs/theme/favicon.png) and `favicon.svg`.

To regenerate everything (it is deterministic):

```sh
python3 -m venv .venv && .venv/bin/pip install shapely cairosvg pillow
.venv/bin/python assets/brand/tools/build_brand.py assets/brand
```

