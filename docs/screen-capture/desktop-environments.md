# Diferenças entre ambientes gráficos

Comparação de como cada ambiente gráfico (DE/compositor) implementa o
ScreenCast, e como aplicativos de categorias diferentes (nativos, Flatpak,
Electron, navegadores) se comportam.

## Como o backend é escolhido (`portals.conf`) **[SPEC]**

O frontend do portal escolhe **qual backend** implementa cada interface via
arquivos de configuração no formato `.ini` (como unidades systemd):

- **DE/vendor fornece padrão:** `/usr/share/xdg-desktop-portal/DESKTOP-portals.conf`
  (ex.: KDE → `kde-portals.conf`; GNOME → `gnome-portals.conf`), onde
  `DESKTOP` é o nome de `XDG_CURRENT_DESKTOP` em minúsculas.
- **Usuário sobrescreve:** `~/.config/xdg-desktop-portal/portals.conf` (ou
  `DESKTOP-portals.conf` específico por desktop).
- **Administrador:** `/etc/xdg-desktop-portal/portals.conf`.
- Ordem de busca (maior precedência primeiro): `$XDG_CONFIG_HOME` →
  `$XDG_CONFIG_DIRS` → sysconfdir (`/etc`) → `$XDG_DATA_HOME` →
  `$XDG_DATA_DIRS` → datadir (`/usr/share`). Para cada nome em
  `XDG_CURRENT_DESKTOP` (separados por `:`), tenta `DESKTOP-portals.conf`
  antes do genérico `portals.conf`.

Formato do arquivo:

```ini
[preferred]
# usa xdg-desktop-portal-gtk para tudo...
default=gtk
# ...exceto ScreenCast, que usa o backend GNOME
org.freedesktop.impl.portal.ScreenCast=gnome
```

- Valores especiais: `none` (não prover essa interface) e `*` (usa o primeiro
  backend encontrado em ordem lexicográfica).
- A lista é separada por `;` e percorrida em ordem. **[SPEC: portals.conf(5)]**

> **Consequência prática:** em um sistema com múltiplos backends instalados
> (ex.: `-kde` **e** `-gtk`, como observado nesta máquina), o `portals.conf`
> do DE define qual responde. O backend errado pode responder se o
> `portals.conf` estiver ausente/inválido. **[EMPIRICO]**

## KDE Plasma **[SOURCE: xdg-desktop-portal-kde]**

- **Backend:** `xdg-desktop-portal-kde` (Qt/KDE). Serviço observado:
  `plasma-xdg-desktop-portal-kde.service`. **[EMPIRICO]**
- **Compositor:** KWin. O backend fala com o KWin via protocolos Wayland/KDE
  (`WaylandIntegration::startStreamingOutput/Window/Virtual` no código).
  **[SOURCE: screencast.cpp]**
- **Diálogo:** `ScreenChooserDialog` — lista saídas (monitores), Workspace,
  saídas virtuais; permite escolher região. **[SOURCE]**
- **Persistência:** caixa **"lembrar"** (`allowRestoreItem`), visível quando
  `persistenceRequested`. Ao confirmar **com** a caixa: backend devolve
  `persist_mode` + `restore_data`. **Sem** a caixa: só `streams` (sem
  persistência). **[SOURCE: screencast.cpp:251-253, 287-301, 406-411]**
- **Restauração:** com `restore_data` válida, verifica se todos os outputs
  restaurados ainda existem (`selectedOutputs.count() == restoreOutputs.count()`)
  e janelas por `appId` + similaridade de título (Levenshtein). Se válidos →
  **restauração silenciosa** (sem diálogo). Se não → diálogo. **[SOURCE:
  screencast.cpp:346-414]**
- **Particularidades observadas nesta máquina:** logs benignos de corrida no
  start da sessão ("PipeWire remote error: -2 target not found", "no global
  84/109") — a captura funciona mesmo assim. O nó de screencast do KWin
  (ex. `output_1`) aparece no grafo PipeWire global e é conectado ao cliente.
  **[EMPIRICO]**
- **Permissões PipeWire:** o portal central aplica `pw_permission` por stream
  (ver `architecture.md`). **[SOURCE: screen-cast.c]**

## GNOME **[SOURCE: xdg-desktop-portal-gnome]**

- **Backend:** `xdg-desktop-portal-gnome`.
- **Compositor:** Mutter.
- **Diálogo:** widget GTK próprio (`ScreenCastWidget`) com **caixa de
  persistência** (`persist_check`, `GtkCheckButton`). A caixa **só é visível
  quando `persist_mode == PERSISTENT` (mode 2)**; com mode 1 (transient) ou 0,
  não aparece. `screen_cast_widget_get_persist_mode()` devolve `NONE` se a
  caixa estiver desmarcada. **[SOURCE: screencastwidget.c:56-57, 749-764]**
- **Persistência:** ao concluir o diálogo com `persist_mode != NONE`, o
  backend serializa a sessão como `restore_data` com provider `"GNOME"` e
  `RESTORE_FORMAT_VERSION`, e devolve `persist_mode` + `restore_data`.
  **[SOURCE: screencast.c:244-256, 167-195]**
- **Restauração:** `handle_select_sources` lê `restore_data (suv)`; se
  provider == `"GNOME"` e versão bate, guarda em `restored.data`. A
  restauração usa `streams_to_restore`/`record_selections` do
  `GnomeScreenCastSession`. O comportamento exato de restauração silenciosa
  **depõe da versão** do portal-GNOME. **[SOURCE: screencast.c:60-64,
  296-297, 786-797]** **[DEPENDE]**
- **Diferença vs KDE:** no GNOME a caixa de lembrança só aparece para
  `mode=2` (persistente); no KDE a caixa aparece quando persistência é
  solicitada (modes 1 e 2). **[SOURCE]**

## wlroots (Sway, etc.) — `xdg-desktop-portal-wlr` **[SOURCE: emersion/xdg-desktop-portal-wlr]**

- **Backend:** `xdg-desktop-portal-wlr` (para compositores wlroots: Sway,
  river, etc.).
- **Persistência:** **não há caixa no chooser** — há um TODO no código
  ("Chooser option to confirm the persist mode"). A persistência é forçada
  pela **variável de ambiente `XDPW_PERSIST_MODE`** (`transient` /
  `permanent` / outra → `PERSIST_NONE`). Sem a variável → `PERSIST_NONE`.
  **[SOURCE: screencast.c:166-181]**
- **Restauração:** suporta `restore_data` com vendor `"wlroots"`, versão 1
  (campos `output_name`, `toplevel_identifier`). Com dados válidos →
  `xdpw_wlr_target_from_data` inicializa o alvo **silenciosamente** (sem
  chooser). Dados de outro vendor são ignorados. **[SOURCE: screencast.c:402-469]**
- **Cursor:** `METADATA` não é suportado → cancela; padrão `EMBEDDED`.
  **[SOURCE]**

## Hyprland — `xdg-desktop-portal-hyprland` (backend novo, hyprwm) **[SOURCE: hyprwm/xdg-desktop-portal-hyprland]**

- **Backend:** `org.freedesktop.impl.portal.desktop.hyprland` (C++/sdbus).
  Implementa **ScreenCast versão 6** (`version` = 6; `AvailableSourceTypes`
  = VIRTUAL|MONITOR|WINDOW; `AvailableCursorModes` = HIDDEN|EMBEDDED).
  **[SOURCE: Screencopy.cpp:774-787]**
- **Persistência:** lê `persist_mode` (rejeita > 2) e `restore_data` no
  `SelectSources`; possui gerenciador próprio de tokens
  (`ScreencopyRestore::issue/consume`, in-memory, keyed por appid).
  **[SOURCE: Screencopy.cpp:84-107, 234-238]**
- **Diálogo:** `hyprland-share-picker` (picker próprio); a seleção carrega
  `allowToken` (decisão de persistência). Se não consegue emitir o grant de
  restauração, avisa "sharing without persistence". **[SOURCE:
  Screencopy.cpp:234-238]**
- **Restauração:** com `restore_data` válida (workspace/janela/output ainda
  existentes) → restaura sem diálogo. **[SOURCE: Screencopy.cpp:107-130]**
- **Nota:** o picker do Hyprland e o wlr são implementações diferentes; o
  backend hyprland **não** é o `xdg-desktop-portal-wlr`. **[SOURCE]**

## Tabela comparativa **[SOURCE][SPEC]**

| Ambiente | Backend | Caixa "lembrar" no diálogo | Persistência | Restauração silenciosa |
|---|---|---|---|---|
| **KDE Plasma** | `xdg-desktop-portal-kde` | Sim (`allowRestoreItem`, modes 1 e 2) | `persist_mode` + `restore_data` | Sim, se outputs/janelas ainda existirem |
| **GNOME** | `xdg-desktop-portal-gnome` | Sim (`persist_check`, **só mode 2**) | provider `"GNOME"` + `RESTORE_FORMAT_VERSION` | Depende da versão **[DEPENDE]** |
| **wlroots (Sway)** | `xdg-desktop-portal-wlr` | **Não** (env `XDPW_PERSIST_MODE`) | vendor `"wlroots"` v1 | Sim, se output/toplevel exist |
| **Hyprland** | `xdg-desktop-portal-hyprland` (novo) | Sim (picker `allowToken`) | tokens in-memory (`ScreencopyRestore`) | Sim, se workspace/janela exist |
| **GTK genérico** | `xdg-desktop-portal-gtk` | Depende | — | **[NÃO-CONFIRMADO]** |

> **Ponto-chave:** a especificação define apenas `persist_mode` +
> `restore_token`. **A UI (caixa "lembrar") e a política de restauração são
> decisões de cada backend.** O que vale é o comportamento do backend do DE
> instalado, não a spec. **[SPEC][SOURCE]**

## Aplicativos nativos vs empacotados vs Electron/navegadores

### Aplicativos nativos (host) **[SOURCE: xdp-app-info-host.c]**

- `app_id` resolvido via unidade systemd **`app-*`** (convenção Flatpak).
  Sem esse prefixo → `app_id = ""` → "aplicativo não identificado" no
  diálogo e persistência keyed-by-app_id frágil.
- Conectam-se ao Portal via D-Bus session bus e ao PipeWire via fd do
  `OpenPipeWireRemote`.

### Flatpak / Snap / Linyaps **[SPEC][SOURCE]**

- A identidade (`app_id`) vem do próprio runtime (`.desktop` do app).
- O portal usa `xdp-app-info-flatpak.c` / `-snap.c` / `-linyaps.c`.
- Entitlements podem restringir acesso a interfaces do portal. **[SPEC:
  Entitlements]**

### Electron (apps que usam `desktopCapturer`) **[SOURCE: Chromium]**

- Apps Electron que capturam tela via `desktopCapturer.getSources()` herdam
  o comportamento do Chromium embutido.
- No **Wayland**, o Chromium atual usa o **Portal ScreenCast** (não PipeWire
  direto): `modules/desktop_capture/linux/wayland/screencast_portal.cc`.
  **[SOURCE: WebRTC main]**
- Verifica a `version` do portal; se `>= 4`, envia `persist_mode` +
  `restore_token` no `SelectSources`. **[SOURCE: screencast_portal.cc:276-291]**
- Guarda o `restore_token` recebido do `Start` num **gerenciador em memória**
  (`RestoreTokenManager`, keyed por source id) — persiste **durante a vida do
  processo**, não entre restarts do app. **[SOURCE: restore_token_manager.cc]**
- **Consequência:** um app Electron no Wayland pode restaurar a sessão
  **dentro da mesma execução** (ex. reiniciar um stream), mas **não entre
  restarts** (token em memória morre). **[SOURCE]**
- Apps Electron que capturam via módulos Node nativos (não Chromium) podem
  seguir outro caminho (ex. PipeWire direto) — **depende da implementação**.
  **[DEPENDE]**

### Navegadores (Chrome/Chromium, Firefox)

- **Chrome/Chromium no Wayland:** usa o Portal ScreenCast (via WebRTC, como
  acima). **[SOURCE: screencast_portal.cc]**
- **Chrome em X11:** não usa o portal para captura (caminho X11 próprio do
  WebRTC). **[DEPENDE]**
- **Firefox no Wayland:** usa o portal para compartilhamento de tela
  (apoiado desde ~Firefox 72); o comportamento exato de persistência
  **depõe da versão**. **[DEPENDE][NÃO-CONFIRMADO para detalhes]**
- **Importante:** navegadores mostram o **próprio picker** (UI do browser) e
  por trás usam o portal — o diálogo do portal pode não aparecer, mas a
  autorização passa pelo mesmo fluxo. **[DEPENDE]**

## Case study: `ambilight-rs` neste ambiente **[EMPIRICO][SOURCE]**

- Ambiente: KDE Plasma 6.8.4 (KWin), backend `xdg-desktop-portal-kde` ativo;
  `xdg-desktop-portal-gtk` também presente (inativo neste desktop).
- App nativo em Rust (`ashpd`) rodando como `app-ambilight-rs.service` (sem
  prefixo `app-`) → `app_id = ""`.
- Usa `PersistMode::ExplicitlyRevoked` (mode 2) mas **descarta o
  `restore_token`** → diálogo a cada start (ver `permissions.md` e
  `restore-token.md`).
- Referência de implementação correta: **WebRTC/Chromium**
  (`screencast_portal.cc` + `RestoreTokenManager`) — guarda o token e o
  re-passa no `SelectSources`. **[SOURCE]**

## Referências

- `portals.conf(5)`: <https://github.com/flatpak/xdg-desktop-portal/blob/main/doc/portals.conf.rst.in>
- Backend KDE: <https://github.com/KDE/xdg-desktop-portal-kde/blob/master/src/screencast.cpp>
- Backend GNOME: <https://github.com/GNOME/xdg-desktop-portal-gnome/blob/main/src/screencast.c>
- Backend wlroots: <https://github.com/emersion/xdg-desktop-portal-wlr/blob/master/src/screencast/screencast.c>
- Backend Hyprland: <https://github.com/hyprwm/xdg-desktop-portal-hyprland/blob/main/src/portals/Screencopy.cpp>
- WebRTC screencast portal: <https://webrtc.googlesource.com/src/+/refs/heads/main/modules/desktop_capture/linux/wayland/screencast_portal.cc>
- Chromium desktop_capture: <https://chromium.googlesource.com/chromium/src/+/main/content/public/browser/desktop_capture.cc>