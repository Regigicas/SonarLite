# Port a Rust (fases 1 y 2)

Port de SonarLite a Rust + Tauri. La app WPF sigue siendo la única versión completa: esta
todavía no tiene mezclador, apps ni presets (fase 3).

- **`sonarlite-core`**: el equivalente de `SonarLite.Core`.
  - `GgHost` es el GG falso. Usa axum y, como ASP.NET, ignora mayúsculas y la `/` final en las rutas.
  - `SonarProcess` mata GG, lanza Sonar con el entorno de GGEZ, vacía las dos salidas, lo
    reinicia si se cae (como mucho 3 veces en 2 minutos) y lo apaga con `EVENT_SHUTDOWN`.
  - `SonarClient` es el cliente REST con reqwest y el bucle de eventos de `/sock` con tungstenite.
  - `SonarConfig` guarda el preset como JSON crudo, igual que en .NET.
  - `to_decibels` usa la curva de volumen medida.
  - Las llamadas Win32 (buscar y matar procesos, leer la versión de GG) van con `windows-sys`.
- **`fakegg`**: el equivalente de `FakeGG`. Con `--launch` lanza también Sonar a través
  de `SonarProcess`, registra sus eventos y un resumen de lo que devuelve la API, y lo apaga
  limpiamente con Ctrl+C o con `POST /_fakegg/shutdown`. El log de Sonar va a
  `%LOCALAPPDATA%\SonarLite\logs-rust\sonar.log`.

- **`sonarlite-app`** (`sonarlite-rs.exe`): la app Tauri, con el mismo ciclo de vida que la de WPF.
  - **Instancia única**: usa el mismo mutex y los mismos eventos `Local\SonarLite*`, así que
    `SonarLite.exe --exit` también cierra la versión Rust y al revés. Una segunda ejecución
    abre la ventana de la que ya está en marcha. También acepta `--minimized`.
  - **Bandeja**: el mismo menú que la app normal. El clic izquierdo abre la ventana.
  - **Autostart**: las mismas entradas de `HKCU\...\Run`. Al activarlo aparca la de GG y,
    si una actualización de GG la vuelve a añadir, la aparca de nuevo al arrancar.
  - **Ventana**: de momento sólo muestra el estado de Sonar. Al cerrarla se destruye, para
    que WebView2 cierre sus procesos, y se recorta el working set.
  - **Apagado limpio**: también al cerrar sesión o apagar Windows. Una ventana oculta recibe
    `WM_QUERYENDSESSION` / `WM_ENDSESSION` y pide a Windows que espere a que Sonar se cierre.
  - **Archivos**: usa `settings.json` y `sonar.json` de `%LOCALAPPDATA%\SonarLite`, como la app
    .NET. Su log es `logs\sonarlite-rs.log` y el de Sonar, el mismo `logs\sonar.log`.

Memoria medida con Sonar en marcha (sin contar Sonar): con la ventana abierta, unos 160 MB
privados entre la app y los 6 procesos de WebView2. Con la ventana cerrada, la app se queda
en 6,9 MB privados (2,9 MB de working set) y WebView2 no deja ningún proceso.

```powershell
cargo build --release --manifest-path rust\Cargo.toml
rust\target\release\sonarlite-rs.exe     # para antes la app .NET con SonarLite.exe --exit
cargo test --manifest-path rust\Cargo.toml
scripts\start-headless.ps1 -Rust        # los scripts headless con el FakeGG de Rust
```

`fakegg` escribe en el mismo `%LOCALAPPDATA%\SonarLite\sonar.json` que la app, así que no
lo ejecutes con SonarLite en marcha. Para probar `--launch`, para antes la app con
`SonarLite.exe --exit`.
