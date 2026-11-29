# Kithscope desktop icon

Glass Beacon is the selected artwork. `Kithscope.png` is the transparent 1024 × 1024 raster master.

| Platform | Asset | Contents |
| --- | --- | --- |
| macOS | `Kithscope.icns`, `Kithscope.iconset/` | Standard iconset with 16, 32, 128, 256 and 512 pt at 1× and 2×. Built with iconutil. |
| Windows | `Kithscope.ico` | Ten 32-bit frames from 16 to 256 px, including 20, 24, 40 and 48 px. |
| Linux | `linux/hicolor/<size>/apps/kithscope.png` | Eleven transparent PNGs from 16 to 512 px. The desktop entry can use `Icon=kithscope`. |

The files supply the selected appearance. Native light/dark/tinted overrides and a layered Icon Composer source are outside this set.

All ten macOS renditions decode with iconutil. Its legacy 16 and 32 px 1× renditions show slight color differences from the source PNGs. Each Windows frame matched its Linux PNG pixel-for-pixel. Windows and Linux desktop rendering remains unverified.
