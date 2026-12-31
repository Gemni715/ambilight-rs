# Glossário técnico

Termos e definições usados nesta base de conhecimento. Cada termo indica a
origem da definição quando relevante: **[SPEC]** (freedesesktop), **[SOURCE]**
(código verificado), **[EMPIRICO]** (observado nesta máquina).

## A

**app_id** — Identificador estável do aplicativo (ex. `org.gnome.Terminal`,
ou o `.desktop` de um Flatpak). O portal o resolve a partir do remetente:
para apps nativos, via unidade systemd `app-*`; para Flatpak/Snap, via o
runtime. Se não resolvido, `app_id = ""` → "aplicativo não identificado".
**[SPEC][SOURCE: xdp-app-info-host.c]**

**ashpd** — Biblioteca Rust (client) para o XDG Desktop Portal via D-Bus
(zbus). Usada pelo `ambilight-rs`. Fornece `Screencast`, `CreateSessionOptions`,
`SelectSourcesOptions`, `PersistMode`, `Streams::restore_token()` etc.
**[SOURCE: ashpd 0.14.3]**

## B

**backend (portal)** — Implementação do portal para um ambiente gráfico
(`xdg-desktop-portal-kde`, `-gnome`, `-gtk`, `-wlr`, `-hyprland`). Mostra o
diálogo, fala com o compositor e cria os streams. Interface
`org.freedesktop.impl.portal.*`. **[SPEC]**

**buffer / shm** — Formato de frames de vídeo no PipeWire (shared memory).
O app lê os frames via callback `process` do PipeWire. **[SPEC][SOURCE]**

## C

**compositor** — Programa que compõe a tela (KWin, Mutter, Hyprland,
wlroots-based). Captura a tela e produz os frames. **[SPEC]**

**CreateSession** — Método do ScreenCast que cria uma sessão; options:
`handle_token`, `session_handle_token` (na spec v6 **não há `app_id`**).
Devolve `session_handle`. **[SPEC]**

**CursorMode** — Modo do cursor na captura: `HIDDEN` (1, esconde),
`EMBEDDED` (2, desenha no frame), `METADATA` (4, metadado separado).
**[SPEC]**

## D

**D-Bus session bus** — Barramento de mensagens da sessão do usuário
(`$XDG_RUNTIME_DIR/bus`, ex. `/run/user/1000/bus`). O portal e o app se
comunicam por ele. `sudo` usa o bus do root (`/run/user/0/bus`) e quebra a
captura. **[EMPIRICO]**

**damage-based capture** — Compositor entrega frames apenas quando há
"damage" (regiões alteradas). No KWin, tela estática → baixa taxa (~23-25
fps com movimento). **[EMPIRICO]**

## F

**frontend (portal)** — Serviço `xdg-desktop-portal` que expõe as interfaces
`org.freedesktop.portal.*` aos apps. Autoriza, resolve `app_id`, gerencia o
`restore_token` e repassa ao backend. Não desenha o diálogo. **[SPEC][SOURCE]**

## H

**handle / session_handle** — Object paths opacos. `handle` identifica uma
chamada (`Request`); `session_handle` identifica a sessão
(`/org/freedesktop/portal/desktop/session/SENDER/TOKEN`). **[SPEC: Session]**

## M

**media.class** — Propriedade PipeWire que classifica nós (ex.
`Stream/Input/Video`, `Stream/Output/Audio`). **[SPEC: PipeWire]**

**MONITOR / WINDOW / VIRTUAL** — Tipos de fonte do ScreenCast (bitmask
`types`: 1/2/4). **[SPEC]**

## N

**node (nó)** — Elemento do grafo PipeWire (fonte, sink, stream). Nós de
screencast são criados pelo compositor/backend. Desde a v6, o node id da
tupla de stream está depreciado para targeting; prefira `pipewire-serial`.
**[SPEC]**

**node id** — Identificador numérico do nó no grafo PipeWire. Reutilizado
após destruição → por isso a depreciação na v6. **[SPEC]**

## O

**OpenPipeWireRemote** — Método que devolve um **fd** de um PipeWire remote
contendo apenas os nós da sessão. O app conecta com `pw_context_connect_fd`.
**[SPEC]**

## P

**persist_mode** — Opção de `SelectSources` (tipo `u`): `0` = sem
persistência (default); `1` = enquanto o app roda (memória); `2` = até
revogação explícita (PermissionStore, disco). **[SPEC]**

**PipeWire** — Servidor de mídia (captura, transporte, transmissão de
áudio/vídeo). **[SPEC]**

**pipewire-serial** — Propriedade de stream (v6+) que identifica
permanentemente o nó; use com `PW_KEY_TARGET_OBJECT` para targeting.
**[SPEC]**

**portal** — XDG Desktop Portal: sistema de intermediação de acesso a
recursos do desktop (screencast, câmera, arquivos, etc.) com autorização do
usuário. **[SPEC]**

**portals.conf** — Arquivo `.ini` que escolhe qual backend implementa cada
interface (`[preferred]`, `default=`, `org.freedesktop.impl.portal.*=`).
**[SPEC: portals.conf(5)]**

**PermissionStore** — Daemon (`/usr/lib/xdg-permission-store`, pacote
`xdg-desktop-portal`) que guarda autorizações persistentes
(`org.freedesktop.impl.portal.PermissionStore`). Chave: `restore_token`;
verifica acesso por `app_id`. **[SPEC][EMPIRICO][SOURCE]**

**pw_permission** — Permissão aplicada pelo portal central aos nós PipeWire
da sessão (`struct pw_permission` por stream id). **[SOURCE: screen-cast.c]**

## R

**remote (PipeWire remote)** — Conexão PipeWire criada a partir de um fd
externo; expõe apenas os nós permitidos àquele cliente. Aparece como cliente
no grafo global. **[SPEC][EMPIRICO]**

**Request / Response** — Padrão assíncrono do portal: cada chamada devolve um
`handle`; o resultado chega via signal `org.freedesktop.portal.Request::Response`
(campos `response` (u) e `options`/`results` (a{sv})). **[SPEC: Requests]**

**restore_data** — Dados opacos que descrevem como restaurar a sessão
(provider, versão, payload específico do backend — ex. outputs/janelas no
KDE, session no GNOME). Gerado pelo backend, convertido a partir do
`restore_token` pelo portal central. **[SPEC][SOURCE]**

**restore_token** — Token opaco (string) que o app guarda para restaurar a
sessão sem novo diálogo. **Single-use**: invalidado após uso; cada `Start`
emite um novo. Passado em `SelectSources` (v4+). **[SPEC]**

## S

**ScreenCast** — Interface `org.freedesktop.portal.ScreenCast` (frontend) /
`org.freedesktop.impl.portal.ScreenCast` (backend). Compartilha monitores,
janelas e telas virtuais. Fluxo: `CreateSession` → `SelectSources` →
`Start` → `OpenPipeWireRemote`. **[SPEC]**

**sender** — Nome único D-Bus do cliente (ex. `:1.123`). Usado como parte da
chave de permissões transitórias (`sender/restore_token`). **[SOURCE]**

**SelectSources** — Método que configura o que gravar (options: `types`,
`multiple`, `cursor_mode`, `restore_token`, `persist_mode`). Chamado **uma
vez** por sessão. **[SPEC]**

**Session** — Interface `org.freedesktop.portal.Session` (`Close`). Cliente
quesome do D-Bus = fecha todas as suas sessões ativas. **[SPEC]**

**Start** — Método que inicia a captura (normalmente mostra o diálogo) e
devolve `streams` (+ `restore_token` se persistência concedida). **[SPEC]**

## T

**transient permissions** — Permissões guardadas em **memória** do portal
(`persist_mode=1`), chave `sender/restore_token`, removidas no
peer-disconnect. **[SOURCE: xdp-session-persistence.c]**

## U

**unidade systemd `app-*`** — Convenção (Flatpak) de nomear unidades como
`app-<app_id>.service`. O portal usa isso para resolver `app_id` de apps
nativos. Sem o prefixo → `app_id = ""`. **[SOURCE: xdp-app-info-host.c]**

**XDG_CURRENT_DESKTOP** — Variável de ambiente com os desktops da sessão
(separados por `:`), usada para escolher o `portals.conf` específico.
**[SPEC: portals.conf(5)]**

## W

**WirePlumber** — Daemon de **política** do PipeWire (gestão de sessão,
rotas, permissões de mídia). Não decide autorização (isso é do Portal).
**[SOURCE][EMPIRICO]**

**wlroots** — Biblioteca para compositores Wayland (Sway, river, etc.);
backend de portal `xdg-desktop-portal-wlr`. **[SOURCE]**

**zkde_screencast_unstable_v1** — Protocolo Wayland/KDE usado pelo backend
KDE para negociar screencast com o KWin. **[SOURCE: xdg-desktop-portal-kde]**

## Termos específicos do `ambilight-rs` (app) **[SOURCE: código do repo]**

**SyncRunner** — Componente que envia frames ao dispositivo DX Light;
`enabled: Arc<AtomicBool>` — quando `false`, descarta frames (GUI desligado).

**capture frame** — `HashMap<displayId, Vec<u8>>` com triplos RGB (uma amostra
por pixel após downsampling), produzido a cada frame do PipeWire.

**SAMPLING_RATE** — Taxa de amostragem de pixels (10) usada no downsampling
do frame para o protocolo DX Light.

**persist_mode usado pelo app** — `PersistMode::ExplicitlyRevoked` (mode 2),
mas o app **descarta o `restore_token`** → sem restauração (ver
`restore-token.md`).

**unidade do app** — `app-ambilight-rs.service` (systemd `--user`), sem prefixo
`app-` → `app_id = ""` → "aplicativo não identificado" no diálogo.