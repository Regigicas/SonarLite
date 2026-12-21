# Código

Workspace de Cargo con tres crates. Se compila con cargo a secas: sin npm y sin la CLI de
Tauri.

```powershell
cargo build --release --manifest-path rust\Cargo.toml   # rust\target\release\SonarLite.exe y fakegg.exe
cargo test --manifest-path rust\Cargo.toml
scripts\publish.ps1                                      # compila e instala en %LOCALAPPDATA%\Programs\SonarLite
```

## `sonarlite-core`

Lo que no depende de la ventana:

- `GgHost` es el GG falso. Usa axum y, como el GG real, ignora mayúsculas y la `/` final en las
  rutas.
- `SonarProcess` mata GG, lanza Sonar con el entorno de GGEZ, vacía las dos salidas, lo
  reinicia si se cae (como mucho 3 veces en 2 minutos) y lo apaga con `EVENT_SHUTDOWN`.
- `SonarClient` es el cliente REST con reqwest y el bucle de eventos de `/sock` con tungstenite.
- `SonarConfig` guarda el preset como JSON crudo, porque `PUT /configs` reemplaza la
  configuración entera.
- `to_decibels` usa la curva de volumen medida.
- Las llamadas Win32 (buscar y matar procesos, leer la versión de GG) van con `windows-sys`.

## `sonarlite-app` (`SonarLite.exe`)

La app de bandeja, con Tauri 2.

- **Instancia única**: el mutex `Local\SonarLite` y los eventos `Local\SonarLite.Show` /
  `Local\SonarLite.Exit`. Una segunda ejecución abre la ventana de la que ya está en marcha, o
  la cierra con `--exit`. Con `--minimized` arranca solo en la bandeja.
- **Bandeja**: abrir, reiniciar Sonar, iniciar con Windows, volver a SteelSeries GG y salir.
  Los iconos del menú son glifos de Segoe Fluent Icons dibujados con GDI (`icons.rs`).
- **Autostart**: la entrada `SonarLite` de `HKCU\...\Run`. Al activarlo aparca la de GG en
  `HKCU\Software\SonarLite\ParkedRun` y, si una actualización de GG la vuelve a añadir, la
  aparca de nuevo al arrancar.
- **Ventana**: tres pestañas.
  - **Mezclador**: volumen y silencio de cada canal, salida física, preset, ChatMix y
    "Mostrar dB".
  - **Presets**: el editor completo, con la curva del ecualizador arrastrable y las reglas
    de GG para crear, duplicar, renombrar, restablecer, borrar y marcar favoritos.
  - **Aplicaciones**: rutas por app con reglas para la próxima vez y "Siempre".

  Al cerrarla se destruye, para que WebView2 cierre sus procesos, y se recorta el working set.
  Al volver a abrirla aparece donde estaba.
- **Controlador** (`controller.rs`): el estado del mezclador, los presets y las aplicaciones,
  sin la parte visual. Vive mientras vive la app, no la ventana, así que con la ventana cerrada
  sigue escuchando los eventos de Sonar, aplicando las reglas de rutas y restaurando las salidas
  perdidas. La página (`ui/`, HTML y JavaScript sin npm) le pide instantáneas (`snapshot`,
  `poll`) y le manda los cambios como comandos de Tauri.
- **Apagado limpio**: también al cerrar sesión o apagar Windows. Una ventana oculta
  (`session_end.rs`) recibe `WM_QUERYENDSESSION` / `WM_ENDSESSION` y pide a Windows que espere
  a que Sonar se cierre.
- **Archivos** en `%LOCALAPPDATA%\SonarLite`: `settings.json` (`settings.rs`), `sonar.json`
  (la dirección de Sonar) y `logs\sonarlite.log` y `logs\sonar.log`.

Memoria sin contar Sonar: con la ventana cerrada, unos 20 MB de working set (6 a 9 MB
privados) y ningún proceso de WebView2. Con la ventana abierta, unos 235 MB privados entre la
app y WebView2.

## `fakegg`

Un `GgHost` en un puerto fijo para los scripts `scripts\start-headless.ps1` /
`stop-headless.ps1`. Con `fakegg --launch` lanza también Sonar a través de `SonarProcess`,
registra sus eventos y un resumen de lo que devuelve la API, y lo apaga limpiamente con Ctrl+C
o con `POST /_fakegg/shutdown`. El log de Sonar va a `%LOCALAPPDATA%\SonarLite\logs-fakegg\`.

`fakegg` escribe en el mismo `%LOCALAPPDATA%\SonarLite\sonar.json` que la app, así que no lo
ejecutes con SonarLite en marcha: ciérrala antes con `SonarLite.exe --exit`.
