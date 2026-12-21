# Port a Rust (fase 1)

Port de `SonarLite.Core` a Rust, como primer paso para una posible versión Rust + Tauri.
La app WPF sigue siendo la única versión completa; esto todavía no tiene UI.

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

```powershell
cargo build --release --manifest-path rust\Cargo.toml
cargo test --manifest-path rust\Cargo.toml
scripts\start-headless.ps1 -Rust        # los scripts headless con el FakeGG de Rust
```

`fakegg` escribe en el mismo `%LOCALAPPDATA%\SonarLite\sonar.json` que la app, así que no
lo ejecutes con SonarLite en marcha. Para probar `--launch`, para antes la app con
`SonarLite.exe --exit`.
