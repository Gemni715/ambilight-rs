# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.3.0] — 2026-12-31

*Execução do Plano.md: auditoria + reengenharia do pipeline, config local
persistente e serviço systemd habilitado. Dispositivo físico confirmado
ao vivo (1a86:fe07, 54 lâmpadas, DP-1 1920×1080).*

### Added

- **Config local persistente** (`~/.config/ambilight-rs/config.toml`):
  valores efetivos explícitos (enhance/temporal/sampling) — `print-config`
  confirma o load; sem mudança de comportamento.
- **Serviço systemd --user habilitado** (`systemctl --user enable --now`):
  autostart no login, `Restart=on-failure` (recuperação de crash), token
  de restore persistente (start silencioso).
- **Perfil de release explícito** (`Cargo.toml`): `opt-level = 3`,
  `debug = false`, `incremental = false` + LTO/strip — build determinístico.

### Changed

- Bump de versão 0.2.12 → **0.3.0** (Cargo.toml, PKGBUILD, tests).
- `packaging/ambilight-rs.service`: `Documentation` corrigida para o repo
  canônico `Gemni715/ambilight-rs` (antes fork `m1uryci0`).
- `release.yml`: comentário "PRIVATE" → "PUBLIC" (repo público desde v0.2.12).

## [0.2.12] — 2026-12-28

*Sistema de versão: a versão instalada fica visível e há verificação de
atualizações contra o GitHub. 151 testes (antes 143), clippy 0 avisos.*

### Added

- **Módulo `version.rs`**: versão compilada (`CARGO_PKG_VERSION`),
  consulta da API do GitHub (`releases/latest` via `curl` — sem nova
  dependência HTTP; `curl` declarado no PKGBUILD) e classificação com o
  semver fiel do app (`semver::compare`). Token opcional `GITHUB_TOKEN`
  (aumenta o rate-limit do API; só é obrigatório se o repo voltar a ser
  privado). Falhas viram `Unavailable` com o motivo — nunca panic.
- **GUI**: linha "Versão X" sob o título + botão **"Verificar
  atualizações"** com resultado inline:
  - `✓ Versão mais recente (X)` (verde)
  - `⬆ Nova versão disponível: Y (instalada: X)` + link do repo (laranja)
  - `Verificação indisponível: <motivo>` (cinza)
  O check roda em thread própria (curl espera até 10 s sem travar a UI);
  `checking` evita requests sobrepostos.
- **Tray**: item informativo **"Versão X"** (desabilitado/cinza — clicar
  não faz nada) + item **"Verificar atualização"** (abre a janela e roda
  o check; resultado visível na janela).
- **Auto-check no start** (prioridade 7 da missão): 3 s após o arranque,
  o supervisor roda o check uma vez (fora do runtime, via
  `spawn_blocking`) e grava o resultado no status compartilhado — se
  houver versão nova, a janela mostra "⬆ Nova versão disponível" sem o
  usuário clicar em nada.

### Changed

- **Repositório tornado PÚBLICO** (antes privado): a API do GitHub sem
  autenticação passa a responder, permitindo o check de versão sem token.
- PKGBUILD: `curl` adicionado aos `depends`; versão 0.2.12.
- Correção de texto no aviso 040404 da GUI ("(eça o login)" →
  "(depois refaça o login)").

## [0.2.11] — 2026-12-28

*Auditoria completa do código-fonte: correções de bugs e melhorias de
estabilidade/eficiência. 143 testes (antes 139), clippy 0 avisos.*

### Fixed

- **hidraw EINTR (hid.rs/hidrb.rs)**: um `read()` interrompido por sinal
  (EINTR) era tratado como "device gone" — emitia `Disconnected` espúrio e
  removia o device do registry em todo sinal (ex.: SIGTERM/SIGINT).  Agora
  EINTR continua o loop (`ReadAction::Retry`); só EOF (n==0) ou erro real
  (ENODEV/EIO/…) encerram.  `serial.rs` já tratava corretamente.
- **Captura I420 com stride (capture/mod.rs)**: os offsets dos planos U/V
  usavam `w*h` (assume stride == width).  Com buffer padding (stride maior
  que a largura) os planos caíam dentro do plano Y — cores erradas.  Agora
  usa `stride*h` para o plano U e `(stride/2)*(h/2)` para o plano V.
- **Captura formato BGR (capture/mod.rs)**: `V::BGR` não era tratado e caía
  no fallback de RGB packed, trocando os canais R e B.  Adicionado o
  tratamento explícito de `V::BGR` com ordem de canais invertida.
- **connect.rs — dedupe de uuid**: o comentário dizia "quirk preserved" mas
  o código não era fiel ao JS original.  Documentada a divergência (o Rust
  continua o loop após um uuid duplicado; o `return` do JS sairia do
  autoConnect inteiro) — comportamento estritamente mais robusto.

### Added

- **Claim `inflight` no autoConnect**: caminhos em conexão são reclamados
  antes de conectar, então duas chamadas concorrentes de `autoConnect` (a
  inicial de 2 s competindo com a do hotplug) nunca abrem o mesmo device
  duas vezes.  Verificado ao vivo no boot: "path already in flight,
  skipping".
- **Hotplug baseado no registry (main.rs)**: a detecção de "device novo"
  agora compara os paths descobertos com os paths COM objeto de device
  registrado.  Isso também pega reconexão do MESMO path dentro da janela de
  poll de 500 ms (o `Disconnected` removeu o objeto -> reconecta) e
  self-heal: um path que falhou ao conectar permanece não-registrado e
  reagenda o autoConnect.
- **Retry do tray na inicialização (gui/mod.rs)**: sem host StatusNotifier
  (boot lento), o tray agora tenta a cada 250 ms por até 10 s antes do
  fallback da janela visível.
- **Lock por-uid no fallback `/tmp` (main.rs)**: com `XDG_RUNTIME_DIR`
  ausente o lock passa a ser `/tmp/ambilight-rs-<uid>.lock` — dois usuários
  na mesma máquina nunca colidem no `/tmp` mundial-escritável.

### Changed

- **Captura ociosa quando Desligado (capture/mod.rs)**: a thread PipeWire
  recebe a flag compartilhada Liga/Desliga; com o switch OFF o callback
  pula TODO o trabalho de pixels (downsample + emissão) e limpa qualquer
  frame antigo — custo de CPU ~0 enquanto o ambilight está desligado
  (prioridade 4 da missão: eficiência).  O stream continua fluindo
  (buffers dequeados e descartados).  Modo headless passa uma flag
  sempre-verdadeira.

## [0.2.10] — 2026-12-28

*Start automático com ícone na bandeja e sem diálogo de permissão.*

### Added

- **`gui --auto-on`**: inicia a GUI com o switch Liga já pressionado — o
  compartilhamento de tela começa na própria inicialização, sem interação.
  Usado pelo serviço systemd para o ambilight ligar sozinho no login.

### Changed

- **O serviço systemd agora roda `ambilight-rs gui --auto-on`** (modo GUI na
  bandeja) em vez de `ambilight-rs run` (headless).  Efeitos:
  - **Ícone na bandeja do painel** (StatusNotifier/KSNI, pura Rust via
    D-Bus): menu de botão direito com "Ligar/Desligar", "Abrir a interface"
    e "Fechar tudo"; clique esquerdo abre a janela.  A janela inicia
    escondida (operação em segundo plano).
  - O compartilhamento continua começando automaticamente no login
    (`--auto-on` pressiona o Liga na inicialização).

### Fixed

- **Diálogo de permissão em toda inicialização.**  O app apagava o
  `restore-token` do portal no desligamento (SIGTERM), então o start
  seguinte não passava token algum e o portal-kde voltava a mostrar
  "Compartilhamento de tela solicitado".  Agora o token é PRESERVADO no
  desligamento: o permission store do portal
  (`~/.local/share/flatpak/db/screencast`, chaveado por app id) o persiste
  entre reinícios e reboots, e o backend KDE valida as saídas salvas pela
  POSIÇÃO da tela (estável entre reboots) — todo start seguinte restaura a
  sessão em silêncio.  O loop de retry para token obsoleto (limpar +
  repetir) foi mantido como autonecária.

## [0.2.9] — 2026-12-28

*Exact colour synchronisation: the temporal-smoothing deadband fix.*

### Fixed

- **"Some colours do not sync" (stuck lamps).**  The adaptive smoother kept
  its state ROUNDED (integer) and blended `prev + (input - prev) * alpha`
  with `alpha ≥ 0.35`: a 1-unit difference (`prev=100`, `input=101` →
  `100.36` → rounds back to `100`) stuck the lamp on the OLD colour
  **forever**; a 2-unit difference stuck one step short (`101` vs `102`).
  The lamp only moved when the screen changed enough to escape the deadband
  — exactly the reported symptom ("I change the colours and when the screen
  reaches a different colour the stuck lamp finally changes").
  The state is now kept in **FLOAT** (`f32`, unrounded) and **snaps** to the
  input once the blended output already rounds to it on every channel
  (`|out - in| ≤ 0.5`).  Result: a steady input is reproduced EXACTLY, ±1
  changes converge in ~2 frames, near-black tones converge too (previously
  a `(1,0,0)` pixel over a black state stayed OFF).  Small changes still
  blend smoothly (the ramp test proves monotone, non-overshooting tracking);
  black-turns-off-immediately, first-frame passthrough and `Undefined`
  passthrough are unchanged.  100% Rust, no new dependencies; state per
  device is 12 bytes/lamp in `f32` (lighter than the previous `Color` clone).

### Tests

- 4 regression tests: `single_unit_change_converges_exactly`,
  `two_unit_change_converges_exactly`, `near_black_dark_color_converges`,
  `gradual_changes_stay_smooth`; `converges_to_steady_input` tightened to
  exact equality.  **134/134** pass, clippy 0/0, fmt clean.

## [0.2.8] — 2026-12-28

*Full-audit pass: device-constant corrections + verification of the whole
pipeline against the original Electron app and the physical device.*

### Fixed

- **BLE/DONGLE udev rules + docs used the wrong VID:PID.**  The original
  module `51800` defines `BLE_VID = 65450 (0xFFAA)` and
  `DONGLE_PID = 22102 (0x5656)`; the Rust constants already carried the
  correct decimal values, but the hex comments (`0xFF1A`, `0x5646`), the
  udev rules (`ff1a:5555`, `ff1a:5646`) and the README table disagreed, so
  the udev rules would never match a real BLE/dongle device.  All three now
  use `ffaa:5555` (BLE) and `ffaa:5656` (DONGLE).  The USB LIGHT/KEYBOARD/
  MOUSE/CDC pairs were verified identical to the original
  (`1a86:fe07`, `145f:0339`, `145f:0377`, `1a86:fe0c`).
- **`RgbBoth` mean brightness in adaptive enhancement** now uses
  `max(r, g, b)` (consistency with the `Rgb`/`Rgb2` variants) — the adaptive
  saturation modulation sees the dominant channel of every colour shape.

### Documented

- Stale "capped at 1" doc comment in `src/color/enhance.rs` corrected to the
  real `SATURATION_CAP` (1.5).

### Verified (audit)

- Full source audit of every module against the original webpack bundles
  extracted from `app.asar` (quiklight-desktop 3.11.0) with REA + direct
  comparison: transport `5786` (delay 200, `Buffer.alloc(50,4)` default,
  `0x00` prefix, 64-byte chunks, byte-3 response match), protocol `60895`
  (action map 128–152, "SC"/"RB" headers, checksum, `setSectionLED` offset-5
  segments, `setSyncScreen` id@4/action@5 quirk), device `51545`
  (`id=040404` fallback = bytes 5–7 of `50×0x04`, `getDeviceFullInfo`
  parsing), connect `96439` (3 autoConnect retries: disconnect/300 ms/
  reconnect/100 ms/re-read; store fallback for HID `< 1.7.3`), sync `90337`
  (`040404` skip, `syncMode==1` gate, 10-frame ring average), catalog `88632`
  (109 entries incl. `040404`, `000603`), `INDICES_TO_REMOVE` list.
- Physical device probed directly over hidraw with the original protocol
  (`readDeviceInfo`, action 130): `id=000603`, `version=1.9.4`,
  `uuid=cdab58dd2dbd5246`, `displaySize=24`, `lampsAmount=54` — matches the
  catalog entry `pc_sync_backlight` and all previous live logs.
- HID report descriptor of `1a86:fe07` re-read from sysfs: vendor page
  `0xFF00`, 64-byte input/output reports, **no report-ID item** — consistent
  with the `0x00`-prefix write convention.
- `cargo test` 130/130, `cargo clippy --all-targets` 0/0, `cargo fmt` clean.

## [0.2.7] — 2026-12-28

*Adaptive wider colour gamut ("gama de cor maior adaptável").*

### Added

- **Adaptive saturation adaptation** (`src/color/enhance.rs`, `[enhance]
  adaptive`, default `true`): the saturation boost is modulated automatically
  by the frame's mean brightness.  Dark scenes get MORE saturation (colours
  pop out of the dark), bright scenes get LESS (avoids washing out).
  Modulation clamped to [0.5, 1.5].  This extracts the dominant pigment of
  every colour, scene-aware ("algo automático que pega o pigmento da cor").
- **Super-saturation cap 1.5** (`SATURATION_CAP`): the HSV saturation result
  is no longer capped at 1.0 (pure hue) but at 1.5, so colours can be pushed
  past pure hue — a wider reproducible gamut.  Pure hues stay exact;
  low-saturation colours are pushed towards their dominant pigment.

### Changed

- `Enhancer::from_store` now takes an `adaptive` flag; `Store` gains
  `enhance_adaptive` (default `true`).  Setting `[enhance] adaptive = false`
  disables the scene-aware modulation.

## [0.2.6] — 2026-12-28

*Portal handshake resilience + clear token on shutdown.*

### Changed

- **Portal handshake retries** (`src/capture/mod.rs` `start()`): up to
  3 attempts when the portal request fails (`Portal request didn't
  succeed with no information`), clearing the restore-token file between
  tries.  A stale token (previous session's PipeWire node destroyed)
  self-heals instead of failing the start.
- **Token cleared on shutdown** (`src/main.rs`, `src/capture/mod.rs`):
  `clear_restore_token()` removes the token file when the app stops
  (`run_gui` + headless `run`), so the next start shows the dialog
  instead of restoring a dead node.

## [0.2.5] — 2026-12-27

*Start hidden in the tray + Liga/Desligar from the tray menu + black → off.*

### Changed

- **Portal handshake retries** (`src/capture/mod.rs` `start()`): up to
  3 attempts when the portal request fails (`Portal request didn't
  succeed with no information`), clearing the restore-token file between
  tries.  A stale token (previous session's PipeWire node destroyed)
  self-heals instead of failing the start.  The token file is also
  cleared on shutdown (`run_gui` / headless `run`).
- **Black turns the light off** (`src/color/temporal.rs`,
  `src/color/sync.rs`): a pure-black pixel `(0,0,0)` now outputs
  `(0,0,0)` immediately — `AdaptiveSmoother::smooth` skips the blend
  with the previous output and `ring_average` skips the ring mean.
  Previously black pixels stayed dimly lit with the previous frame's
  colour.  The `dark_lift` / gamma / saturation steps already preserved
  pure black; near-black tones are still lifted (dimly lit).

### Added

- **Start hidden in the tray** (`src/main.rs` `run_gui`): on launch the
  window is NOT opened — the process goes straight to the hidden wait loop
  (the first `gui::launch()` is skipped via a `first_launch` flag). The
  switch starts Desligado (OFF) and the capture starts only on the first
  Liga, so the lights stay off until activated. Without a StatusNotifier
  host the app falls back to the old behaviour (window opens immediately,
  closing it exits).
- **Tray menu "Ligar/Desligar"** (`src/gui/mod.rs`): a third context-menu
  item (stable id `ligar_desliga`) toggles the Liga/Desliga switch without
  opening the window — `TrayAction::Toggle` → `GuiShared::toggle()` (flip
  `on` + `send_set_on`), the same path as the GUI button / Enter-Space.
  Drained both from the hidden wait loop and from `GuiApp::ui()` while the
  window is visible.

## [0.2.4] — 2026-12-27

*Vivid colour preset + close-to-tray on X (system tray, pure-Rust SNI/ksni).*

### Added

- **Close-to-tray on X** (`src/gui/mod.rs`, `src/main.rs`): pressing the
  window's X closes it for real while the process keeps running — the
  capture/sync pipeline stays alive (Liga keeps syncing). A system-tray icon
  (new dependency `tray-icon` 0.29 with the `ksni` feature: pure-Rust SNI over
  D-Bus, **no GTK, no libappindicator, no XWayland**) appears in the taskbar
  tray area. Right-clicking it shows a context menu with **Abrir a interface**
  (re-opens the GUI; eframe reuses its thread-local event loop, so re-running
  `run_native` is supported) and **Fechar tudo** (lights off + disconnect +
  exit). Left/middle-click also re-opens the GUI. Ctrl+C/SIGTERM closes the
  app whether the window is open or hidden (the hidden wait-loop polls the quit
  flag every 50 ms). If no StatusNotifier host is available, the app falls
  back to the old behaviour (close = exit).
- **Tray icon is generated procedurally** (rounded dark tile + gradient
  ambilight border, mirroring the app icon) because `Icon::from_path` is
  Windows-only and the tray-icon crate pulls in no image decoder. Covered by
  unit tests (shape, transparent corners, gradient stops).

### Changed

- **Vivid colour preset** (`src/color/enhance.rs`, `src/config.rs`): the
  `[enhance]` defaults are raised to `saturation 2.6` (was 1.4),
  `gamma 0.82` (was 0.92) and `dark_lift 45` (was 28) — mission "cores o mais
  fortes/vívidas possíveis". Every step remains hue-preserving, so pure hues
  (blue stays blue — regression-tested) keep their identity while
  washed-out/low-saturation colours gain intensity. All values stay inside the
  existing clamps (saturation ≤ 3.0, gamma ≥ 0.2, dark_lift ≤ 128);
  `enabled = false` still reproduces the un-enhanced colours.

## [0.2.3] — 2026-12-27

*Complete verification + optimization pass: zero clippy warnings, robust
transport writes, and a per-frame conversion memo in the sync engine.*

### Changed

- **Transport `write_fd` is now robust** (`src/transport/mod.rs`): loops over
  short writes and retries on `EINTR`.  hidraw writes of <= 65 bytes are atomic
  in practice, so this is invisible in normal operation but strictly safer (the
  single-write port would drop the tail of a short write and surface `EINTR` as
  an error).
- **`dataList` is capped at 512 entries** (`src/transport/mod.rs`): the
  original grows it unbounded (a multi-day session accumulates every received
  frame).  `find` only matches a recent response's packet-id byte, so dropping
  the oldest entries is behaviourally invisible.  Documented deviation.
- **Sync engine memoises the full-frame RGB conversion** (`src/sync/mod.rs`):
  when several devices share a monitor, the faithful sampling path converts the
  same bytes once per `displayId` and borrows the result instead of re-running
  `frame_to_colors` per device.  The border path never touches the memo.
  2 regression tests (shared display -> identical rings; distinct displays ->
  distinct rings, proving the memo is keyed correctly).

### Fixed

- **Two clippy errors** — `is_close_to_black` Black arm reduced to `0 < threshold`
  (r=g=b=0, semantics identical); capture `stride <= 0` on a `usize` -> `stride == 0`.
- **`match_monitor_size` dead branch** (`src/color/grid.rs`): the unreachable
  `n >= 42` arm (shadowed by `n >= 33`) is removed; rewritten with
  `RangeInclusive::contains` for clarity.
- **Identity `map_err`** removed in `device/ble.rs`; `e.get(i).unwrap_or(&0)`
  replaced with direct indexing in `device/{ble,dongle}.rs` `set_section_led`.
- **GUI viewport** built in the `NativeOptions` initializer
  (`src/gui/mod.rs`) instead of a post-hoc field assignment.
- `clamp_5_100` uses `i32::clamp`; `js_write_u*`/`write_rb` take `&mut [u8]`
  slices; `streams().to_vec()` instead of `iter().cloned().collect()`;
  `contains()` instead of `iter().any()`; `.div_ceil()` instead of hand-rolled
  ceiling division; instance lock opens without `truncate`.

### Verified

- `cargo clippy --all-targets`: **0 errors, 0 warnings** (was 2 errors + ~60
  warnings).  `cargo test`: **122/122 pass** (2 new memo regression tests).
  Faithful-port index loops kept with `#![allow(clippy::needless_range_loop)]`
  + fidelity comment (layout.rs, lowlight.rs) rather than rewritten.

## [0.2.2] — 2026-12-27

*Colour fix: the perceptual-enhancement HSV round-trip had sectors 4 and 5
swapped, rotating red<->blue for every hue in [240°,360°) — blue scenes lit
the lamps purple/magenta instead of blue.*

### Fixed

- **Blue rendered as purple/magenta** (`src/color/enhance.rs`): the
  `hsv_to_rgb` sector table had sector 4 ([240°,300°), blue->magenta) and
  sector 5 ([300°,360°), magenta->red) swapped, which rotated R<->B for every
  hue in [240°,360°).  Pure blue (0,0,255) came out magenta (255,0,255) — the
  "azul veio roxo" report.  The sector table is corrected (sector 4 =
  `(t,p,v)`, sector 5 = `(v,p,q)`); hue now round-trips exactly across the
  whole colour wheel.  2 new regression tests (HSV round-trip over 10 hues;
  blue stays blue through the full enhancer).

### Verified

- 120/120 tests pass (2 new).  Full colour pipeline audited end-to-end
  (capture RGB triples -> border sampling -> calibration -> enhancement ->
  temporal smoothing -> low-light -> layout proto -> USB): channel order
  `(R,G,B)` preserved at every stage; `hsl_saturate` is the identity at the
  default `syncSaturation=0`; compression scales all channels uniformly (hue
  preserved); the faithful path matches the JS reference.

## [0.2.1] — 2026-12-27

*Portal persistence completed: the app now reuses the `restore_token` so the
screen-selection dialog is shown only once.*

### Added

- **Portal `restore_token` save/reuse** (`src/capture/mod.rs`): the app reads
  the `restore_token` returned by `Start()` and re-passes it on the next
  `SelectSources()`, enabling the portal to restore the session silently.
  The token is stored in `$XDG_STATE_HOME/ambilight-rs/restore-token`
  (fallback `$HOME/.local/state/...`), mode 0600, refreshed on every `Start`
  (single-use token). 3 new tests (roundtrip, trim/empty, overwrite).

### Fixed

- **CI: Arch package build OOM-killed** — the release workflow's makepkg build
  was SIGKILL-ed (out of memory) during the final fat-LTO link because
  makepkg's `debug` option appended `-C debuginfo=2` to `RUSTFLAGS`.  The
  PKGBUILD now pins `options=('!debug')` and the workflow clears
  `DEBUG_RUSTFLAGS`, matching the portable build's memory profile.  (This is
  why the v0.2.0 release run failed; v0.2.1 publishes cleanly.)

### Verified

- **Silent restore on KDE 6.8.4 / portal 1.22.2 (empirical):** after the
  first confirmation with the "remember" box ticked, every service restart
  restores the session without a dialog — `portal: restore_token saved
  (persistence granted)` and first frame in ~0.3 s. 118/118 tests pass.

## [0.2.0] — 2026-12-27

*Mission "APRIMORAMENTO ABSOLUTO": deep improvement of every component of the
port (colour quality, responsiveness, transitions, efficiency, stability,
background operation), verified end-to-end on real hardware.*

### Added

- **Perceptual colour enhancement** (`[enhance]`, new `src/color/enhance.rs`):
  hue-preserving dark-tone lift (default 28), perceptual saturation boost
  (default 1.4) and luminance gamma (default 0.92), applied after the device
  colour calibration. All values clamped to safe ranges; disable with
  `enabled = false`.
- **Adaptive temporal smoothing** (`[temporal]`, new `src/color/temporal.rs`):
  exponential smoothing that is smooth on small changes (`base` = 0.35) and
  fast on large scene changes (`fast` = 0.9 above `threshold` = 64). Replaces
  the legacy ring average inside the same `syncMode == 1` gate; `mode = "ring"`
  restores the faithful legacy behaviour, `"off"` disables it.
- **Narrow-border sampling** (`[sampling]`, new `src/color/border.rs`): border
  grid cells sample narrow strips hugging the screen edges (the physical LED
  positions, `strip` = 2 downsampled px ≈ 20 px at full res) directly from the
  raw RGB frame — no full-frame `Vec<Color>` conversion (~500 KB/frame saved at
  1080p). `mode = "original"` restores the faithful four-way sampling. Applies
  to the HID/serial light path with `syncArea == 0` only.
- **systemd --user service** (`packaging/ambilight-rs.service`): autostart on
  `graphical-session.target`, `Restart=on-failure` (2 s backoff), graceful
  SIGTERM shutdown. Install hint in the post-install script. Package upgrades
  reload + restart the unit when enabled.
- **Single-instance lock**: non-blocking `flock` on
  `$XDG_RUNTIME_DIR/ambilight-rs.lock` (kernel-released, crash-safe); a second
  `run`/GUI instance exits with a clear message.
- **SIGTERM/SIGINT handling**: headless shuts down gracefully (lights off,
  devices disconnected — `Be()` analogue); the GUI closes on the next repaint.
- **Config path fallback**: `$HOME/.config/ambilight-rs/config.toml` is used
  when `XDG_CONFIG_HOME` is unset (systemd --user services).
- **Portal persistence**: `PersistMode::ExplicitlyRevoked` — the screen-
  selection dialog is confirmed once; later starts are approved automatically.
- 22 new unit tests (enhance/temporal/border/config stages) — 115 total.

### Changed

- **Latest-wins frame queue** (documented deviation): the frame channel is
  drained to the newest frame on each message instead of queuing every frame
  (`De()`'s `VecDeque`); the LED strip always shows (near-)current content.
  `breaking` drop semantics and the Liga/Desliga gate unchanged.
- `Store::default()` now delegates to `Store::from_config(&AppConfig::default())`
  — single source of truth for defaults.
- Package version 0.2.0 (Cargo.toml + PKGBUILD in sync); post-install hook
  refreshes and restarts the user service on upgrade.

### Verified (real hardware, KDE Wayland)

- Headless run with the new pipeline: 1400+ frames processed, `dropped=0`,
  light `000603` v1.9.4 (54 lamps) connected, zero errors.
- systemd service: autostart, crash recovery (`kill -9` → restart), graceful
  stop, single-instance contention message — all verified live.
- `cargo test`: 115/115; release build clean (no warnings).

## [0.1.0] — 2026-12-27

*Initial native Rust port of the DX Light (Robobloq quiklight) Ambilight/
Sincronizar feature for Arch Linux / CachyOS (Wayland).*

### Added

- Faithful port of all 25 original JS modules: portal/PipeWire screen capture
  (stride downsampling + throttling), USB HID / CDC serial / BLE / dongle
  transports and device classes, exact packet builders (`SC` setSyncScreen,
  64-byte reports, `0x00` prefix), the full per-frame colour pipeline
  (grid sampling, layout, low-light, ring average, black-edge removal),
  109-entry device catalog, semver-gated behaviour, activation-code HMAC.
- Native egui GUI (Liga/Desliga, pure Rust — wgpu/Wayland), headless `run`,
  `list-devices`, `list-monitors`, `print-config` subcommands.
- Arch package (PKGBUILD + install hooks): binary, udev rules, desktop entry,
  icon, docs; TOML config with electron-store-compatible defaults.

[0.2.0]: https://github.com/Gemni715/ambilight-rs/releases/tag/v0.2.0
[0.1.0]: https://github.com/Gemni715/ambilight-rs