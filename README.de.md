# MixerDaemon

[English](README.md) | [Français](README.fr.md) | [Español](README.es.md) | **Deutsch**

Leichter Windows-Daemon, der **Voicemeeter** oder **MixerCraft** über Medientasten, den Windows-Lautstärkeregler und ein optionales HID-Mini-Keyboard steuert. Repository: [github.com/Morglaf/MixerDaemon](https://github.com/Morglaf/MixerDaemon).

## Voraussetzungen

- Windows 10/11 (x64)
- [Voicemeeter](https://vb-audio.com/Voicemeeter/) und/oder MixerCraft gestartet
- Zum Kompilieren: [Rust](https://rustup.rs)
- Für Releases: [Inno Setup 6](https://jrsoftware.org/isinfo.php), Git und [GitHub CLI](https://cli.github.com/)

## Installation

Laden Sie ein [Release](https://github.com/Morglaf/MixerDaemon/releases) herunter:

- `MixerDaemon-<version>-setup.exe` — Installer (Startmenü + optionaler Autostart)
- `MixerDaemon-<version>-portable.zip` — portable `mixerdaemon.exe`

Lokale Installation aus einem Klon:

```powershell
.\deploy.ps1
```

Das Skript baut die Release-Datei, kopiert sie nach `%LOCALAPPDATA%\Programs\MixerDaemon`, legt Startmenü- und Autostart-Verknüpfungen an und startet den Daemon.

## Kompilieren

```powershell
.\build.ps1
```

Die Datei liegt unter `target\release\mixerdaemon.exe`. Lokal kompilieren, um Fehlalarme von Windows Defender zu verringern (der Daemon fängt globale Eingaben ab).

## Release

Bei sauberem Git-Baum:

```powershell
.\release.ps1
```

Das Skript erzeugt Installer und portables Zip, setzt das Tag `vX.Y.Z` und veröffentlicht ein GitHub Release. Bei Bedarf `-BumpKind Minor` oder `-BumpKind Major`. `-DryRun` zeigt nur die nächste Version.

## Bedienung

Rechtsklick auf das Tray-Symbol: Szenen, aktiver Bus, umschaltbare Busse, Backend, neu verbinden, **Konfigurieren…**, Beenden.

**Konfigurieren…** öffnet das vollständige Panel:

- **Mixer** — Auto / Voicemeeter / MixerCraft, Verbindung, Busse
- **Lautstärke** — Zuordnung des Windows-Reglers 0–100 %
- **Tastenkürzel** — Buswechsel, Lautstärke +/−
- **Szenen** — Mini-Keyboard-Belegung und automatischer Szenenwechsel
- **Mini-Keyboard** — aktivieren, Gerät, Drehregler korrigieren
- **Einstellungen** — Sprache (Auto, Französisch, Englisch, Spanisch, Deutsch)

Standardkürzel:

| Taste | Aktion |
|-------|--------|
| **Lauter** | Windows- / Mixer-Lautstärke erhöhen |
| **Leiser** | Windows- / Mixer-Lautstärke verringern |
| **Stumm** | Zum nächsten umschaltbaren Bus wechseln |

Die Medien-Lautstärketasten bleiben bei Windows. Eigene Lautstärkekürzel nutzen die Schrittweite der Seite Lautstärke (0,5 / 1 / 2 / 5 dB).

## Lautstärkekurve

Standardmäßig ist der Windows-Regler **linear** von **−60 dB** (0 %) bis **+12 dB** (100 %). Kurve, Minimum und Maximum sind einstellbar. Die Amplitudenkurve bleibt verfügbar.

Nur der aktive umschaltbare Bus ist hörbar; die anderen sind stumm. Standard-Busse: **A1** und **A3**.

## Konfiguration

Datei: `%APPDATA%\mixerdaemon\config.json`

Vorhandene Einstellungen aus `%APPDATA%\voicemeeter-controller\` werden beim ersten Start kopiert.

Wichtige Felder: `backend`, `language`, `volume_min_db`, `volume_max_db`, `volume_curve`, `switch_buses`, `active_bus`, `hotkeys`, `scenes`, `mini_keyboard`.

## Mini-Keyboard

Aktivierung über Tray oder die Seite Mini-Keyboard. Standard-HID-Id: `1189:8890`. Exklusiver Zugriff verhindert, dass dieses Pad die Windows-Hauptlautstärke ändert. **Drehregler korrigieren** programmiert den Encoder als Mausrad.

Szenenbelegungen nutzen virtuelle Tastencodes (VK), nicht das AZERTY-Layout.

## Eigenes Symbol

Legen Sie `icon.ico` oder `app.ico` neben die EXE, um das Standard-Tray-Symbol zu ersetzen.

## Fehlerbehebung

| Problem | Versuch |
|---------|---------|
| Daemon verbindet sich nicht | Voicemeeter oder MixerCraft starten, dann **Neu verbinden** |
| Medientasten reagieren nicht | Eine andere App kann sie belegen; Kürzel im Panel ändern |
| Stumm schaltet auch Windows am Haupttastatur stumm | Verhalten der Haupttastatur; das HID-Pad ist isoliert, wenn aktiv |
| Exklusives HID-Öffnen schlägt fehl | Pad neu einstecken; Software schließen, die das Gerät sperrt |
| Kein Toast | Windows-Benachrichtigungen können aus sein; der Tray-Tooltip aktualisiert sich trotzdem |
| Defender blockiert die EXE | Lokal mit `--release` bauen und bei Bedarf eine Ausnahme setzen |

## Projektstruktur

```
src/                 Daemon, Mixer-Backends, Tray, Konfigurationspanel
locales/             UI-Texte (fr, en, es, de)
installer/           Inno-Setup-Skript
build.ps1            lokaler Release-Build
deploy.ps1           Build + Installation auf diesem PC
release.ps1          GitHub Release (Installer + portables Zip)
```
