# Third-Party Notices

NovaClash source code is licensed under the **MIT License** (see [LICENSE](LICENSE)).

NovaClash interacts with and/or bundles the following third-party open-source projects, each governed by its own license:

## 1. Mihomo (Clash.Meta)
- **Project**: [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo)
- **License**: GNU General Public License v3.0 (GPL-3.0)
- **Usage**: NovaClash does not link against or modify Mihomo source code. It invokes the standalone `mihomo` executable as an external child process and communicates over the local HTTP/WebSocket controller API.
- **Distribution Notice**: Prebuilt release packages of NovaClash that bundle `mihomo.exe` distribute it as an independent executable under the terms of the GPL-3.0. Complete corresponding source code for Mihomo is available at https://github.com/MetaCubeX/mihomo.

## 2. MetaCubeX Geodata (`geoip.metadb` / `GeoSite.dat`)
- **Project**: [MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat)
- **Usage**: Optional pre-seeded GeoIP and GeoSite rule databases bundled in release packages so first launch works without external downloads.

## 3. Miuix
- **Project**: [compose-miuix-ui/miuix](https://github.com/compose-miuix-ui/miuix)
- **License**: Apache License 2.0
- **Usage**: Official UI component library (`miuix-ui`, `miuix-glass`, `miuix-blur`, `miuix-icons`). Webfont loader utilities and `FontStyles.kt` adapted from the Miuix Web sample retain their original copyright and Apache-2.0 notices.

## 4. MiSans Font
- **Source**: Xiaomi MiSans Variable Font
- **Usage**: `misans_latin.woff2` and MiSans CJK font subsets are used for UI typography.

## 5. Core Frameworks & Crates
- **Tauri v2** (MIT / Apache-2.0) — https://github.com/tauri-apps/tauri
- **Compose Multiplatform & Kotlin** (Apache-2.0) — https://github.com/JetBrains/compose-multiplatform
- **Boa JS Engine** (Unlicense / MIT) — https://github.com/boa-dev/boa
