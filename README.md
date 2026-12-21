# Sonar Lite

Sustituto ligero de la app SteelSeries GG para controlar **Sonar**. Reutiliza el driver,
el APO y el backend oficial (`SteelSeriesSonar.exe`), pero sin GGEZ / GG / Engine / Prism:
la app hace de "GG" para Sonar y ofrece su propia interfaz en la bandeja del sistema.

| | GG oficial | Sonar Lite |
|---|---|---|
| Procesos | 5 | 2 (SonarLite + SteelSeriesSonar) |
| RAM de la app (working set) | ~900 MB | ~20 MB en reposo, con la ventana cerrada |

![Mezclador](docs/img/mezclador.png)

![Editor de presets](docs/img/presets.png)

![Enrutado de aplicaciones](docs/img/aplicaciones.png)

## Requisitos

- Windows 10/11 con **SteelSeries GG instalado** (Sonar Lite usa su `SteelSeriesSonar.exe`, su driver y su APO).
- WebView2 Runtime para la ventana (viene con Windows 11).
- [Rust](https://rustup.rs) estable (toolchain MSVC) para compilar.

## Uso

```powershell
scripts\publish.ps1        # compila y publica en %LOCALAPPDATA%\Programs\SonarLite
```

Si SonarLite está en marcha, el script lo cierra limpiamente antes de copiar el ejecutable y lo
vuelve a abrir después. Con `-Start` lo abre aunque no estuviera en marcha.

- Al arrancar cierra GG si está abierto y lanza Sonar contra el GG embebido.
- Icono de bandeja: clic = abrir; menú = reiniciar Sonar, **Iniciar con Windows (en lugar de GG)**,
  **Volver a SteelSeries GG** (p. ej. para actualizar firmware) y Salir.
- `SonarLite.exe --minimized` arranca solo en la bandeja; `SonarLite.exe --exit` cierra la
  instancia en marcha limpiamente.
- Logs: `%LOCALAPPDATA%\SonarLite\logs\` (`sonarlite.log` y `sonar.log`).
- Al cerrar la ventana la app se queda en la bandeja y WebView2 se cierra del todo, así que en
  reposo solo ocupa unos MB.

Funciones: volumen y mute de master y de los 5 canales (en % o en dB reales), ChatMix,
dispositivo físico de cada canal, preset de EQ por canal, edición y gestión de presets, enrutado
de aplicaciones a canales y desactivación de canales.

### Presets

- La pestaña "Presets" edita el preset seleccionado del canal elegido. Los cambios se aplican y se
  guardan al momento, como en GG.
- Ecualizador paramétrico de 10 bandas en todos los canales: cada banda se activa o desactiva y
  tiene tipo (campana, estante de graves o de agudos, paso bajo, paso alto o rechazo), frecuencia
  (20–20000 Hz), ganancia (±12 dB) y factor Q (0,5–10), con deslizador y casilla para escribir el
  valor. La curva de respuesta se dibuja encima: arrastra un punto para mover su banda y usa la
  rueda del ratón para cambiar su Q.
- Juego, Media y Aux: refuerzos de graves, voz y agudos, audio espacial (auriculares o
  altavoces), aumento de volumen y Smart Volume.
- Chat y Micrófono: cancelación de ruido IA (ClearCast), reducción de ruido de fondo y de
  impactos, puerta de ruido (con umbral automático) y estabilizador de volumen.
- Nuevo, Duplicar, Renombrar, Restablecer, Borrar y favorito (★, salen primero en las listas).
  Los presets de SteelSeries se pueden editar y restablecer, pero no renombrar ni borrar.

### Desactivar canales

- Las casillas **Canales: Media / Aux** de la barra inferior activan o desactivan esos canales,
  igual que en GG (Juego, Chat y Micrófono no se pueden desactivar).
- Un canal desactivado desaparece del mezclador, de la lista de canales de "Aplicaciones" y del
  panel de sonido de Windows (Sonar oculta su dispositivo virtual).
- Sonar lo guarda en su base de datos y lo respeta al reiniciarse; también si el dispositivo se
  desactiva desde el panel de sonido de Windows.

### Enrutado de aplicaciones

- La pestaña "Aplicaciones" lista las apps que suenan ahora y las que han sonado antes (o que
  añadas por nombre de proceso).
- En una app **sin audio**, elegir canal deja un cambio pendiente: se aplica en cuanto la app abra
  su sesión de audio, que es el primer momento en que Windows acepta el cambio.
- Algunas apps no se mueven mientras suenan; la fila lo indica y Windows aplicará el canal al
  reiniciarlas (lo recuerda por ruta del ejecutable).
- **Siempre**: reaplica el canal en cada arranque. Útil para apps que cambian de ruta al
  actualizarse (Discord instala cada versión en `app-x.y.z`, y Windows pierde el canal).

## Limitaciones conocidas

- **Rueda física de ChatMix** del casco: llega vía SteelSeries Engine, que no se ejecuta.
- La curva del ecualizador no incluye los refuerzos de graves, voz y agudos: el APO los aplica
  aparte y su forma no se conoce.
- El enrutado por app es solo de salida (no micrófono).

## Estructura

Escrito en Rust, con [Tauri 2](https://tauri.app) para la ventana. Se compila solo con cargo, sin
npm ni la CLI de Tauri. Más detalle en [crates/README.md](crates/README.md).

- `crates/sonarlite-core` — `GgHost` (GG mínimo), `SonarProcess` (lanza/vigila Sonar), `SonarClient` (API REST).
- `crates/sonarlite-app` — la app de bandeja (`SonarLite.exe`); la página de la ventana está en `ui/`.
- `crates/fakegg` + `scripts/*-headless.ps1` — modo sin interfaz, para pruebas.
- `docs/sonar-api.md` — arquitectura de Sonar y mapa de su API.
- `_decompiled/` — referencia local del código de SteelSeries (ignorado por git, no redistribuir).

## Aviso

Proyecto no oficial, sin relación con SteelSeries ni respaldado por ella. "SteelSeries", "GG" y
"Sonar" son marcas de sus respectivos propietarios. Este repositorio no incluye ni redistribuye
software de SteelSeries; necesita una instalación existente de GG.

## Licencia

[MIT](LICENSE).
