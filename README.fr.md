# MixerDaemon

[English](README.md) | **Français** | [Español](README.es.md) | [Deutsch](README.de.md)

Daemon Windows léger qui pilote **Voicemeeter** ou **MixerCraft** via les touches multimédia, le curseur de volume Windows et un mini-clavier HID optionnel. Dépôt : [github.com/Morglaf/MixerDaemon](https://github.com/Morglaf/MixerDaemon).

## Prérequis

- Windows 10/11 (x64)
- [Voicemeeter](https://vb-audio.com/Voicemeeter/) et/ou MixerCraft lancé
- Pour compiler : [Rust](https://rustup.rs)
- Pour les releases : [Inno Setup 6](https://jrsoftware.org/isinfo.php), Git et [GitHub CLI](https://cli.github.com/)

## Installation

Téléchargez une [release](https://github.com/Morglaf/MixerDaemon/releases) :

- `MixerDaemon-<version>-setup.exe` — installeur (menu Démarrer + démarrage optionnel)
- `MixerDaemon-<version>-portable.zip` — `mixerdaemon.exe` portable

Installation locale depuis un clone :

```powershell
.\deploy.ps1
```

Le script compile, copie le binaire dans `%LOCALAPPDATA%\Programs\MixerDaemon`, ajoute les raccourcis Démarrer et Démarrage, puis lance le daemon.

## Compilation

```powershell
.\build.ps1
```

Le binaire se trouve dans `target\release\mixerdaemon.exe`. Compilez sur votre machine pour limiter les faux positifs de Windows Defender (le daemon intercepte des entrées globales).

## Release

Avec un arbre git propre :

```powershell
.\release.ps1
```

Le script produit l’installeur et le zip portable, pose le tag `vX.Y.Z` et publie une GitHub Release. `-BumpKind Minor` ou `-BumpKind Major` si besoin. `-DryRun` affiche seulement la prochaine version.

## Utilisation

Clic droit sur l’icône tray : scènes, bus actif, canaux switchables, backend, reconnexion, **Configurer…**, quitter.

**Configurer…** ouvre le panneau complet :

- **Mixer** — Auto / Voicemeeter / MixerCraft, connexion, bus
- **Volume** — correspondance du curseur Windows 0–100 %
- **Raccourcis** — switch de bus, volume +/−
- **Scènes** — mappings du mini-clavier et bascule automatique
- **Mini-clavier** — activation, périphérique, correction du knob
- **Paramètres** — langue (Auto, français, anglais, espagnol, allemand)

Raccourcis par défaut :

| Touche | Action |
|--------|--------|
| **Volume +** | Monte le volume Windows / mixer |
| **Volume −** | Baisse le volume Windows / mixer |
| **Mute** | Passe au bus switchable suivant |

Les touches volume média restent gérées par Windows. Les raccourcis volume personnalisés utilisent l’incrément de la page Volume (0,5 / 1 / 2 / 5 dB).

## Courbe de volume

Par défaut le curseur Windows est **linéaire** de **−60 dB** (0 %) à **+12 dB** (100 %). Courbe, min et max sont configurables. Le mapping amplitude reste disponible.

Seul le bus switchable actif est audible ; les autres sont mutés. Bus switchables par défaut : **A1** et **A3**.

## Configuration

Fichier : `%APPDATA%\mixerdaemon\config.json`

Les réglages existants de `%APPDATA%\voicemeeter-controller\` sont copiés au premier lancement.

Champs utiles : `backend`, `language`, `volume_min_db`, `volume_max_db`, `volume_curve`, `switch_buses`, `active_bus`, `hotkeys`, `scenes`, `mini_keyboard`.

## Mini-clavier

Activez-le dans le tray ou la page Mini-clavier. Identifiant HID par défaut : `1189:8890`. La capture exclusive empêche ce pad de modifier le volume principal Windows. **Corriger le knob** reprogramme l’encodeur en molette souris.

Les mappings de scènes utilisent des codes de touches virtuelles (VK), pas la disposition AZERTY.

## Icône personnalisée

Placez `icon.ico` ou `app.ico` à côté de l’exécutable pour remplacer l’icône tray par défaut.

## Dépannage

| Problème | Piste |
|----------|--------|
| Le daemon ne se connecte pas | Lancer Voicemeeter ou MixerCraft, puis **Reconnecter** |
| Les touches média ne réagissent pas | Une autre appli peut les capturer ; changer les raccourcis dans le panneau |
| Mute coupe aussi le son Windows sur le clavier principal | Comportement du clavier principal ; le pad HID est isolé s’il est activé |
| Ouverture HID exclusive impossible | Débrancher/rebrancher le pad ; fermer le logiciel qui le verrouille |
| Pas de toast | Notifications Windows peut-être désactivées ; le tooltip tray se met quand même à jour |
| Defender bloque l’exe | Compiler en local avec `--release` et ajouter une exclusion si besoin |

## Structure du projet

```
src/                 daemon, backends mixer, tray, panneau de config
locales/             chaînes UI (fr, en, es, de)
installer/           script Inno Setup
build.ps1            build release local
deploy.ps1           build + installation sur ce PC
release.ps1          GitHub Release (installeur + zip portable)
```
