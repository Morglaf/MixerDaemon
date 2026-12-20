# MixerDaemon

**English** | [Français](README.fr.md) | [Español](README.es.md) | [Deutsch](README.de.md)

Lightweight Windows daemon that drives **Voicemeeter** or **MixerCraft** from media keys, the Windows volume slider, and an optional HID mini keyboard. Repository: [github.com/Morglaf/MixerDaemon](https://github.com/Morglaf/MixerDaemon).

## Requirements

- Windows 10/11 (x64)
- [Voicemeeter](https://vb-audio.com/Voicemeeter/) and/or MixerCraft running
- For source builds: [Rust](https://rustup.rs)
- For releases: [Inno Setup 6](https://jrsoftware.org/isinfo.php), Git, and [GitHub CLI](https://cli.github.com/)

## Install

Download from [Releases](https://github.com/Morglaf/MixerDaemon/releases):

- `MixerDaemon-<version>-setup.exe` — installer (Start menu + optional startup)
- `MixerDaemon-<version>-portable.zip` — portable `mixerdaemon.exe`

Local install from a clone:

```powershell
.\deploy.ps1
```

This builds a release binary, copies it to `%LOCALAPPDATA%\Programs\MixerDaemon`, adds Start menu and Startup shortcuts, and launches the daemon.

## Build from source

```powershell
.\build.ps1
```

The binary is `target\release\mixerdaemon.exe`. Build locally to reduce Windows Defender false positives (the daemon hooks global input).

## Release

With a clean git tree:

```powershell
.\release.ps1
```

The script builds the installer and the portable zip, tags `vX.Y.Z`, and publishes a GitHub Release. Use `-BumpKind Minor` or `-BumpKind Major` when needed. `-DryRun` only prints the next version.

## Usage

Right-click the tray icon for quick actions: scenes, active bus, switchable buses, backend, reconnect, **Configure…**, quit.

**Configure…** opens the full panel:

- **Mixer** — Auto / Voicemeeter / MixerCraft, connection, buses
- **Volume** — Windows 0–100 % mapping
- **Hotkeys** — bus switch, volume up/down
- **Scenes** — mini-keyboard mappings and automatic scene switching
- **Mini keyboard** — enable, device, knob fix
- **Settings** — language (Auto, French, English, Spanish, German)

Default hotkeys:

| Key | Action |
|-----|--------|
| **Volume +** | Windows / mixer volume up |
| **Volume −** | Windows / mixer volume down |
| **Mute** | Switch to the next switchable bus |

Windows media volume keys stay handled by Windows. Custom volume hotkeys use the increment from the Volume page (0.5 / 1 / 2 / 5 dB).

## Volume mapping

By default the Windows slider is **linear** from **−60 dB** (0 %) to **+12 dB** (100 %). Curve, min, and max are configurable. Amplitude mapping remains available.

Only the active switchable bus is audible; the others are muted. Default switchable buses: **A1** and **A3**.

## Configuration

File: `%APPDATA%\mixerdaemon\config.json`

Existing settings from `%APPDATA%\voicemeeter-controller\` are copied on first launch.

Useful fields include `backend`, `language`, `volume_min_db`, `volume_max_db`, `volume_curve`, `switch_buses`, `active_bus`, `hotkeys`, `scenes`, and `mini_keyboard`.

## Mini keyboard

Enable it in the tray or the Mini keyboard page. Default HID id: `1189:8890`. Exclusive capture keeps this pad from changing the Windows master volume. **Fix knob** remaps the encoder to a mouse wheel.

Scene mappings use virtual-key codes (VK), not the AZERTY layout.

## Custom icon

Place `icon.ico` or `app.ico` next to the executable to replace the default tray icon.

## Troubleshooting

| Problem | What to try |
|---------|-------------|
| Daemon does not connect | Start Voicemeeter or MixerCraft, then **Reconnect** |
| Media keys do nothing | Another app may own them; change hotkeys in the panel |
| Mute also mutes Windows on the main keyboard | Expected for the main keyboard; the HID pad is isolated when enabled |
| Exclusive HID open fails | Unplug/replug the pad; close software that locks the device |
| No toast | Windows notifications may be off; the tray tooltip still updates |
| Defender blocks the exe | Build locally with `--release` and add an exclusion if needed |

## Project layout

```
src/                 daemon, mixer backends, tray, config panel
locales/             UI strings (fr, en, es, de)
installer/           Inno Setup script
build.ps1            local release build
deploy.ps1           build + install on this PC
release.ps1          GitHub Release (setup + portable zip)
```
