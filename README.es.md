# MixerDaemon

[English](README.md) | [Français](README.fr.md) | **Español** | [Deutsch](README.de.md)

Daemon ligero de Windows que controla **Voicemeeter** o **MixerCraft** con las teclas multimedia, el control de volumen de Windows y un miniteclado HID opcional. Repositorio: [github.com/Morglaf/MixerDaemon](https://github.com/Morglaf/MixerDaemon).

## Requisitos

- Windows 10/11 (x64)
- [Voicemeeter](https://vb-audio.com/Voicemeeter/) y/o MixerCraft en ejecución
- Para compilar: [Rust](https://rustup.rs)
- Para las releases: [Inno Setup 6](https://jrsoftware.org/isinfo.php), Git y [GitHub CLI](https://cli.github.com/)

## Instalación

Descargue una [release](https://github.com/Morglaf/MixerDaemon/releases):

- `MixerDaemon-<version>-setup.exe` — instalador (menú Inicio + arranque opcional)
- `MixerDaemon-<version>-portable.zip` — `mixerdaemon.exe` portable

Instalación local desde un clon:

```powershell
.\deploy.ps1
```

El script compila, copia el binario a `%LOCALAPPDATA%\Programs\MixerDaemon`, crea accesos del menú Inicio y de Inicio de Windows, y lanza el daemon.

## Compilación

```powershell
.\build.ps1
```

El binario queda en `target\release\mixerdaemon.exe`. Compile en su equipo para reducir falsos positivos de Windows Defender (el daemon intercepta entrada global).

## Release

Con el árbol git limpio:

```powershell
.\release.ps1
```

El script genera el instalador y el zip portable, crea la etiqueta `vX.Y.Z` y publica una GitHub Release. Use `-BumpKind Minor` o `-BumpKind Major` si hace falta. `-DryRun` solo muestra la siguiente versión.

## Uso

Clic derecho en el icono de la bandeja: escenas, bus activo, buses conmutables, backend, reconectar, **Configurar…**, salir.

**Configurar…** abre el panel completo:

- **Mixer** — Auto / Voicemeeter / MixerCraft, conexión, buses
- **Volumen** — correspondencia del control de Windows 0–100 %
- **Atajos** — cambio de bus, volumen +/−
- **Escenas** — asignaciones del miniteclado y cambio automático
- **Miniteclado** — activar, dispositivo, corregir el knob
- **Ajustes** — idioma (Auto, francés, inglés, español, alemán)

Atajos por defecto:

| Tecla | Acción |
|-------|--------|
| **Volumen +** | Sube el volumen de Windows / mixer |
| **Volumen −** | Baja el volumen de Windows / mixer |
| **Silencio** | Pasa al siguiente bus conmutable |

Las teclas multimedia de volumen siguen a cargo de Windows. Los atajos de volumen personalizados usan el incremento de la página Volumen (0,5 / 1 / 2 / 5 dB).

## Curva de volumen

Por defecto el control de Windows es **lineal** de **−60 dB** (0 %) a **+12 dB** (100 %). Curva, mínimo y máximo son configurables. El mapeo por amplitud sigue disponible.

Solo el bus conmutable activo se oye; los demás se silencian. Buses conmutables por defecto: **A1** y **A3**.

## Configuración

Archivo: `%APPDATA%\mixerdaemon\config.json`

Los ajustes existentes de `%APPDATA%\voicemeeter-controller\` se copian en el primer arranque.

Campos útiles: `backend`, `language`, `volume_min_db`, `volume_max_db`, `volume_curve`, `switch_buses`, `active_bus`, `hotkeys`, `scenes`, `mini_keyboard`.

## Miniteclado

Actívelo en la bandeja o en la página Miniteclado. Id HID por defecto: `1189:8890`. La captura exclusiva impide que este pad cambie el volumen maestro de Windows. **Corregir el knob** reprograma el encoder como rueda del ratón.

Las asignaciones de escena usan códigos de tecla virtual (VK), no la distribución AZERTY.

## Icono personalizado

Coloque `icon.ico` o `app.ico` junto al ejecutable para sustituir el icono predeterminado de la bandeja.

## Problemas

| Problema | Qué probar |
|----------|------------|
| El daemon no conecta | Abra Voicemeeter o MixerCraft y pulse **Reconectar** |
| Las teclas multimedia no responden | Otra app puede capturarlas; cambie los atajos en el panel |
| Silencio también silencia Windows en el teclado principal | Comportamiento del teclado principal; el pad HID queda aislado si está activo |
| Falla la apertura HID exclusiva | Desconecte y vuelva a conectar el pad; cierre el software que lo bloquea |
| No hay notificación | Las notificaciones de Windows pueden estar desactivadas; el tooltip de la bandeja sí se actualiza |
| Defender bloquea el exe | Compile en local con `--release` y añada una exclusión si hace falta |

## Estructura del proyecto

```
src/                 daemon, backends del mixer, bandeja, panel de configuración
locales/             textos de la UI (fr, en, es, de)
installer/           script de Inno Setup
build.ps1            compilación release local
deploy.ps1           compilar + instalar en este PC
release.ps1          GitHub Release (instalador + zip portable)
```
