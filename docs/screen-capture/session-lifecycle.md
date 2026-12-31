# Ciclo de vida de uma sessão ScreenCast

Fluxo completo de uma sessão, do início do app à restauração. Cada etapa indica
**o que acontece** e **quais componentes participam**.

## Diagrama de fluxo (caso típico com diálogo)

```
 App                Portal(frontend)         Backend(DE)         Compositor      PipeWire
  │                        │                     │                   │              │
  │ 1. inicia              │                     │                   │              │
  │                        │                     │                   │              │
  │ 2. CreateSession ─────▶│                     │                   │              │
  │                        │ resolve app_id      │                   │              │
  │◀── session_handle ─────│                     │                   │              │
  │                        │                     │                   │              │
  │ 3. SelectSources ─────▶│ valida options      │                   │              │
  │   (types, cursor,      │ (persist_mode,      │                   │              │
  │    persist_mode)       │  restore_token)     │                   │              │
  │◀── ok ─────────────────│                     │                   │              │
  │                        │                     │                   │              │
  │ 4. Start ─────────────▶│ repassa ───────────▶│ 5. mostra diálogo │              │
  │                        │                     │◀──────────────────┤ usuário      │
  │                        │                     │   escolhe monitor │ escolhe      │
  │                        │                     │◀──────────────────┤ confirma     │
  │                        │                     │ 6. pede captura ─▶│              │
  │                        │                     │◀── streams ───────│              │
  │                        │                     │ 7. cria nós ──────┼─────────────▶│
  │◀── streams(+token) ────│◀────────────────────│                   │              │
  │                        │                     │                   │              │
  │ 8. OpenPipeWireRemote ▶│ abre remote ────────┼───────────────────┼─────────────▶│
  │◀── fd ─────────────────│                     │                   │              │
  │                        │                     │                   │              │
  │ 9. lê frames via fd ───┼─────────────────────┼───────────────────┼──────────────▶
  │    (pw_context_connect_fd)                    │                   │              │
```

## Etapas detalhadas

### 1. O aplicativo inicia **[SPEC]**

- O app abre conexão com o **D-Bus session bus** e obtém o proxy do Portal
  (`org.freedesktop.portal.Desktop`, interface `org.freedesktop.portal.ScreenCast`).
- Nenhum acesso de mídia ainda.

### 2. O app solicita acesso ao ScreenCast Portal — `CreateSession` **[SPEC]**

- Chamada: `CreateSession(options a{sv}) → handle o`.
- Options aceitas: `handle_token` (s), `session_handle_token` (s). **Não há
  `app_id` nesta spec (v6).** **[SPEC]**
- O portal **resolve o `app_id`** a partir do remetente (unidade systemd `app-*`
  para apps nativos; runtime para Flatpak/Snap). Se não resolve, `app_id=""`.
  **[SOURCE: xdp-app-info-host.c]**
- Resultado: `session_handle` (object path
  `/org/freedesktop/portal/desktop/session/SENDER/TOKEN`). O handle da chamada
  chega via signal `Request::Response`. **[SPEC: Session/Requests]**
- **Participam:** App, Portal frontend.

### 3. O app configura o que gravar — `SelectSources` **[SPEC]**

- Chamada: `SelectSources(session_handle o, options a{sv}) → handle o`.
- Options: `types` (bitmask MONITOR/WINDOW/VIRTUAL), `multiple` (b),
  `cursor_mode` (u), `restore_token` (s, v4+), `persist_mode` (u, v4+).
- **Só pode ser chamada uma vez por sessão.** Options inválidas fecham a
  sessão. **[SPEC]**
- Se `restore_token` é passado, o portal central faz lookup (memória →
  PermissionStore) e o substitui por `restore_data`. **[SOURCE]**
- O portal repassa ao backend (`impl.portal.ScreenCast.SelectSources`) com o
  `app_id` resolvido. **[SOURCE]**
- **Participam:** App, Portal frontend, PermissionStore (se restore), Backend.

### 4. O portal apresenta a interface de autorização (diálogo) **[SPEC][SOURCE]**

- Chamada `Start(session_handle, parent_window s, options a{sv}) → handle o`.
- O backend do DE **mostra o diálogo** (KDE: `ScreenChooserDialog`; GNOME: UI
  própria). O usuário escolhe monitor/janela/tela e confirma.
- O diálogo pode durar muito → por isso o resultado vem via signal
  `Request::Response`, não por retorno síncrono (timeout D-Bus = 25 s).
  **[SPEC: Requests]**
- **Participam:** Backend DE, usuário, Compositor (listagem de saídas).

### 5. O usuário escolhe monitor, janela ou tela **[SOURCE]**

- KDE: o usuário vê as saídas (monitores), pode escolher região/workspace/
  virtual, e há a caixa **"lembrar"** (`allowRestore`). **[SOURCE:
  screencast.cpp, ScreenChooserDialog]**
- A escolha define os *outputs* que serão capturados.

### 6. O portal concede ou nega o acesso **[SPEC][SOURCE]**

- Se confirmado → o backend inicia a captura; se rejeitado → `Response` com
  código de rejeição (a sessão pode ser fechada).
- Se `persist_mode != 0` **e** a caixa "lembrar" foi marcada (KDE), o backend
  devolve `persist_mode` + `restore_data`; o portal central gera o
  `restore_token`. **[SOURCE: screencast.cpp:287-301]**
- **Participam:** Backend, Portal central (token), PermissionStore (mode=2).

### 7. O app recebe os identificadores necessários **[SPEC]**

- O signal `Response` do `Start` traz `streams` (`a(ua{sv})`): tuplas de
  (node id, properties). Propriedades por stream: `id`, `position`, `size`,
  `source_type`, `mapping_id`, `pipewire-serial` (v6+). **[SPEC]**
- **v6+:** o node id na tupla está depreciado para targeting; prefira
  `pipewire-serial` + `PW_KEY_TARGET_OBJECT`. **[SPEC]**
- Traz também `restore_token` (se persistência concedida). **[SPEC]**

### 8. O PipeWire disponibiliza o fluxo de mídia **[SPEC][SOURCE]**

- O backend/compositor cria os **nós de screencast** no PipeWire.
- O app chama `OpenPipeWireRemote(session_handle, options) → fd h`.
- O fd aponta para um **PipeWire remote** com apenas os nós da sessão; o app
  cria o `pw_core` via `pw_context_connect_fd`. **[SPEC]**
- O portal central aplica as permissões PipeWire (`pw_permission` por stream
  id). **[SOURCE: screen-cast.c: append_stream_permissions]**
- **Participam:** App, Portal, PipeWire, WirePlumber (política).

### 9. O app começa a receber os dados **[SPEC][SOURCE]**

- O app lê os frames dos nós via PipeWire (callback `process`).
- No `ambilight-rs`: cada frame vira `HashMap<display_id, Vec<u8>>` (triplos
  RGB) com downsampling. **[SOURCE: src/capture/mod.rs]**
- A taxa depende do compositor (KWin entrega orientado a *damage*; ~23-25 fps
  em tela estática — comportamento do ambiente). **[EMPIRICO]**

### 10. A sessão termina ou é interrompida **[SPEC]**

- Fins possíveis: app fecha a sessão (`Session.Close()`), app morre (o portal
  fecha as sessões no *peer-disconnect*), usuário revoga, ou o compositor
  fecha (signal `Session::Closed`). **[SPEC: Session]**
- Ao fechar, o portal central **re-grava** as permissões (com um novo token) se
  a persistência estava ativa. **[SOURCE: xdp-session-persistence.c comment
  "they'll be stored again when the session is closed"]**

### 11. O app é encerrado/reiniciado e tenta restaurar (quando suportado) **[SPEC]**

- No reinício, o app (idealmente) passa o `restore_token` salvo no
  `SelectSources`. **[SPEC]**
- Se o token é válido **e** os recursos ainda existem → **restauração
  silenciosa** (sem diálogo). **[SOURCE: KDE screencast.cpp:393-394]**
- Caso contrário → diálogo novamente. **[SPEC]**
- **Participam:** App, Portal central (lookup), PermissionStore, Backend.

## Estados da sessão (backend KDE) **[SOURCE]**

O backend KDE acompanha o estado via `SCREEN_CAST_SESSION_STATE_*`
(ex.: `SELECTING_SOURCES`). A máquina de estados completa do frontend
(`screen-cast.c`) acompanha: criação → seleção de fontes → start → streams →
close. **[SOURCE]**

## Destruição de sessões órfãs **[SPEC: Session]**

- "A client who started a session vanishing from the D-Bus is equivalent to
  closing all active sessions made by said client." **[SPEC]**
- Ou seja: se o app morre sem `Close()`, o portal fecha as sessões no
  disconnect. Isso é o que limpa as permissões **transitórias** (mode=1).

## Case study: ciclo observado no `ambilight-rs` **[EMPIRICO]**

- Serviço systemd `--user` inicia → `CreateSession` (sem app_id) →
  `SelectSources(persist_mode=2)` → `Start` → **diálogo aparece a cada start**
  (pois o app descarta o `restore_token`) → usuário confirma → streams →
  captura ~25 fps.
- O diálogo mostra "aplicativo não identificado" (`app_id=""` por causa da
  unidade `app-ambilight-rs.service` sem prefixo `app-`).

## Referências

- Lifecycle (SPEC): [ScreenCast — Session lifecycle](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#session-lifecycle)
- Session: [SPEC](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Session.html)
- Requests: [SPEC](https://flatpak.github.io/xdg-desktop-portal/docs/requests.html)