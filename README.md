# GrustyISOInjecter

A Windows 11 ISO driver injector built with Rust and [Slint](https://slint.dev/). Injects `.inf` drivers into a Windows ISO's `install.wim`, strips it to a single edition, and rebuilds a bootable ISO — all through a simple GUI.

## Features

- Browse and analyze Windows ISOs to list available editions
- Add drivers as `.inf` files, `.exe` installer packages, or folders
- Automatically extracts drivers from `.exe` installers (Inno Setup, 7-Zip archives, nested `.cab`/`.msi`/`.zip` files)
- Strips `install.wim` to a single selected edition
- Injects drivers via DISM and rebuilds a bootable ISO
- Build logs saved to `logs/` with timestamped filenames

## Runtime Requirements

The app must be **run as Administrator** (it auto-elevates on launch) because DISM requires it.

### Required

| Tool | Purpose | Install |
|------|---------|---------|
| **DISM** | Mounting/modifying WIM images and injecting drivers | Built into Windows (System32) |
| **oscdimg** | Rebuilding the bootable ISO | Install the [Windows ADK](https://learn.microsoft.com/en-us/windows-hardware/get-started/adk-install) — select "Deployment Tools" during setup |

### Optional (for `.exe` driver extraction)

| Tool | Purpose | Install |
|------|---------|---------|
| **7-Zip** | Extracting `.exe` archives and nested `.cab`/`.msi`/`.zip` files | `winget install 7zip.7zip` or download from [7-zip.org](https://www.7-zip.org/) |
| **innoextract** | Extracting Inno Setup installer `.exe` files (common for OEM driver packages) | `winget install dscharrer.innoextract` or download from [constexpr.org/innoextract](https://constexpr.org/innoextract/) |

The app auto-detects these tools at startup. If any optional tools are missing, a warning bar is shown in the UI. You only need them if you plan to add `.exe` driver packages.

## Building from Source

### Prerequisites

1. **Rust toolchain** (stable) with the MSVC target:
   ```
   rustup install stable-x86_64-pc-windows-msvc
   rustup default stable-x86_64-pc-windows-msvc
   ```

2. **Visual Studio Build Tools** or **Visual Studio** with the "Desktop development with C++" workload (provides the MSVC linker and Windows SDK).

3. **Windows SDK** (included with Visual Studio Build Tools) — needed by the `winresource` build dependency to embed the app icon and manifest.

### Build

```
git clone https://github.com/jwenzel2/rustyisoinjecter.git
cd rustyisoinjecter
cargo build --release
```

The output binary is at `target/release/rustyisoinjector.exe`.

### Project Structure

```
├── assets/
│   ├── icon.png          # App icon (source)
│   └── icon.ico          # App icon (multi-resolution, for Windows resource embedding)
├── src/
│   ├── main.rs           # App entry, UI wiring, build orchestration
│   ├── driver.rs         # Driver identification, extraction, and .inf discovery
│   ├── elevation.rs      # Admin privilege detection and UAC auto-elevation
│   ├── iso.rs            # ISO mounting, content copying, and rebuilding
│   ├── utils.rs          # External tool detection (DISM, oscdimg, 7-Zip, innoextract)
│   └── wim.rs            # WIM edition listing, stripping, and driver injection via DISM
├── ui/
│   └── main.slint        # UI layout (Slint markup)
├── app.manifest          # Windows application manifest (admin, DPI awareness)
├── build.rs              # Build script (Slint compilation, icon/manifest embedding)
├── Cargo.toml
└── Cargo.lock
```

## Usage

1. Launch `rustyisoinjector.exe` (it will prompt for admin if needed)
2. **Select a Windows ISO** and click **Analyze ISO** to read its editions
3. **Pick a Windows edition** from the dropdown
4. **Add drivers** — `.inf` files, `.exe` installer packages, or folders containing drivers
5. Choose an **output location** and click **Build ISO**
6. Build logs are saved to the `logs/` folder next to the executable
