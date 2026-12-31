# Arquitetura do compartilhamento de tela no Linux

Este documento descreve a responsabilidade de cada componente do sistema de
compartilhamento de tela, como eles se comunicam e suas dependências.

## Visão geral

O compartilhamento de tela em um desktop Linux moderno (Wayland) é um sistema
em camadas. Nenhuma camada única faz tudo; cada uma tem uma responsabilidade
clara:

```
┌─────────────────────────────────────────────────────────────────┐
│  APLICATIVO CLIENTE (ex.: ambilight-rs, OBS, Chromium)          │
│  - fala apenas com o Portal (D-Bus) e com o PipeWire (fd)       │
│  - NÃO toca no compositor diretamente                           │
└───────────────┬─────────────────────────────┬───────────────────┘
                │ D-Bus (session bus)         │ file descriptor (PipeWire)
                │ org.freedesktop.portal.*    │ pw_context_connect_fd
                ▼                             ▼
┌───────────────────────────────┐   ┌──────────────────────────────┐
│  XDG DESKTOP PORTAL (frontend)│   │  PIPEWIRE (daemon)           │
│  xdg-desktop-portal           │   │  - captura/mix/transporte    │
│  - autoriza, resolve app_id,  │   │  - expõe streams de vídeo    │
│    gerencia restore_token,    │   │  - nós de mídia (node ids)   │
│    guarda permissões          │   │                              │
└───────────────┬───────────────┘   └───────────────┬──────────────┘
                │ D-Bus (impl.portal.*)             │ PipeWire protocol
                ▼                                   ▼
┌───────────────────────────────┐   ┌──────────────────────────────┐
│  BACKEND DO AMBIENTE GRÁFICO  │   │  WIREPLUMBER (policy daemon) │
│  xdg-desktop-portal-kde       │──▶│  - decide políticas/rotas    │
│  (ou -gnome, -gtk, -wlr...)   │   │  - gerencia a sessão PipeWire│
│  - mostra o diálogo ao usuário│   │                              │
│  - fala com o compositor      │   │                              │
└───────────────┬───────────────┘   └──────────────────────────────┘
                │ KWin wayland protocols
                ▼
┌───────────────────────────────┐
│  COMPOSITOR (KWin / Mutter)   │
│  - captura a tela (screencast)│
│  - produz os frames de vídeo  │
└───────────────────────────────┘
```

**Regra de ouro:** o aplicativo cliente só conhece duas interfaces — o
**Portal** (para pedir acesso e autorização) e o **PipeWire** (para receber os
dados de vídeo). Ele não conhece o compositor nem o backend do DE.

## Responsabilidade de cada componente

### PipeWire — fluxo de mídia **[SPEC][SOURCE]**

- Servidor de mídia que faz **captura, transporte e transmissão** de fluxos de
  áudio e vídeo.
- No compartilhamento de tela, o compositor (via backend do portal) cria **nós
  de vídeo** (screencast streams). O aplicativo conecta-se a um *PipeWire
  remote* e lê os frames desses nós.
- O aplicativo recebe do Portal um **file descriptor** de um PipeWire remote
  (`OpenPipeWireRemote`), criado com `pw_context_connect_fd`. Só os nós de
  screencast da sessão ficam visíveis nesse remote. **[SPEC]**
- Desde a **versão 6** da interface ScreenCast, o *node id* na tupla de stream
  está **depreciado** para targeting (ids são reutilizados após destruição);
  prefira a propriedade `pipewire-serial` + `PW_KEY_TARGET_OBJECT`. **[SPEC]**

### XDG Desktop Portal (frontend) — intermediação e autorização **[SPEC][SOURCE]**

- O serviço `xdg-desktop-portal` (frontend) expõe as interfaces
  `org.freedesktop.portal.*` que os **aplicativos** usam.
- Responsabilidades no caso do ScreenCast:
  - **Resolver a identidade do app** (`app_id`) a partir do remetente D-Bus
    (ver `app-id` abaixo).
  - **Criar/gerenciar a sessão** (`CreateSession`).
  - **Validar opções** (`persist_mode`, `restore_token`, `types`,
    `cursor_mode`, `multiple`).
  - **Gerenciar o `restore_token`**: gerar, guardar (em memória ou no
    PermissionStore) e mapear token → `restore_data` do backend. **O backend
    nunca vê o restore_token.** **[SOURCE]**
  - Repassar a chamada ao **backend** do ambiente gráfico
    (`org.freedesktop.impl.portal.ScreenCast`).
- O frontend **não desenha o diálogo** — quem desenha é o backend do DE.

### ScreenCast Portal — disponibilizar tela/janelas/monitores **[SPEC]**

- Interface `org.freedesktop.portal.ScreenCast` (frontend) e
  `org.freedesktop.impl.portal.ScreenCast` (backend).
- É quem disponibiliza o compartilhamento de **monitores**, **janelas** e
  **monitores virtuais** (tipos: `1`=MONITOR, `2`=WINDOW, `4`=VIRTUAL).
- Fluxo: `CreateSession` → `SelectSources` (configura o que gravar) →
  `Start` (normalmente mostra o diálogo e devolve os streams) →
  `OpenPipeWireRemote` (fd de mídia). **[SPEC]**

### WirePlumber — política da sessão PipeWire **[SOURCE][DEPENDE]**

- Daemon de **política** do PipeWire (quando usado — é o padrão em
  distribuições como Arch/Fedora).
- Gerencia a sessão PipeWire: descobre nós, aplica permissões, decide rotas de
  mídia e expõe os streams aos clientes.
- Não participa da **decisão de autorização** (isso é do Portal); participa da
  **gestão do fluxo** após a autorização.
- **Depende** de estar rodando para o PipeWire funcionar plenamente; o
  captura/screencast depende da cadeia compositor → backend → PipeWire →
  WirePlumber. **[EMPIRICO]**

### Ambiente gráfico (DE) — backend do portal + compositor **[SOURCE]**

- Cada DE fornece um **backend** do portal:
  - KDE Plasma → `xdg-desktop-portal-kde` (KWin).
  - GNOME → `xdg-desktop-portal-gnome` (Mutter).
  - GTK/genérico → `xdg-desktop-portal-gtk`.
  - wlroots (Hyprland/Sway) → `xdg-desktop-portal-wlr` / `-hyprland` / `-rix`.
- O backend:
  - **Mostra o diálogo** de seleção/autorização ao usuário.
  - Fala com o compositor via protocolos Wayland (ex.: KDE usa
    `zkde_screencast_unstable_v1` / KWin wayland).
  - Cria os streams de screencast no PipeWire.
  - Implementa a persistência de acordo com o `persist_mode`/`restore_data`
    (detalhes em `permissions.md` e `desktop-environments.md`).
- O frontend escolhe **qual backend** usar via `portals.conf` e ordem de
  registration. **[SPEC]**

### Aplicativo cliente **[SPEC][SOURCE]**

- Programa que solicita o compartilhamento (ex.: `ambilight-rs`, OBS,
  Chrome/Chromium "share screen", Firefox).
- Fala **apenas** com o Portal (D-Bus) e com o PipeWire (fd).
- Deve: criar sessão, selecionar fontes, iniciar, abrir o remote PipeWire e
  ler os frames. Para persistência, deve **guardar e reutilizar o
  `restore_token`** (ver `restore-token.md`).

## Como os componentes se comunicam

1. **App → Portal (D-Bus session bus):** o app chama
   `org.freedesktop.portal.ScreenCast.CreateSession/SelectSources/Start`.
   Cada chamada devolve um *handle* de `Request`; o resultado chega via signal
   `org.freedesktop.portal.Request::Response` (não via retorno síncrono, porque
   diálogos podem durar mais que o timeout de 25 s do D-Bus). **[SPEC:
   Requests]**
2. **Portal → Backend (D-Bus):** o frontend repassa ao backend
   `org.freedesktop.impl.portal.ScreenCast.*`, incluindo o `app_id` resolvido.
3. **Backend → Compositor (Wayland):** o backend pede ao compositor a captura
   (ex.: KWin screencast).
4. **Backend/Compositor → PipeWire:** os streams de vídeo são criados como nós
   PipeWire.
5. **App → PipeWire (fd):** o app abre o remote via `OpenPipeWireRemote`
   (`pw_context_connect_fd`) e lê os frames dos nós da sessão.
6. **PermissionStore (D-Bus):** o frontend usa
   `org.freedesktop.impl.portal.PermissionStore` (daemon
   `/usr/lib/xdg-permission-store`) para guardar permissões persistentes.
   **[EMPIRICO][SOURCE]**

## Resolução de identidade do app (`app_id`) **[SOURCE]**

Ponto crítico para o diálogo mostrar "aplicativo não identificado":

- O portal central resolve o `app_id` do remetente. Para apps **Flatpak/Snap/
  Linyaps**, a identidade vem do próprio runtime.
- Para apps **nativos (host)**, o código em `shared/xdp-app-info-host.c`
  (`get_app_from_pid`) usa `sd_pid_get_user_unit(pid, &unit)` e **só aceita a
  unidade se o nome começar com `app-`** (convenção Flatpak, ex.
  `app-org.foo.Bar.service`):

  ```c
  res = sd_pid_get_user_unit (pid, &unit);
  if (res == -ENODATA || res < 0 || !unit || !g_str_has_prefix (unit, "app-"))
    return FALSE;          // app_id não resolvido
  ```

  Se falhar, `app_id = ""` (vazio). **[SOURCE: xdp-app-info-host.c:128-135,
  233-234]**

- **Consequência prática:** um app nativo iniciado por uma unidade systemd
  nomeada `meuapp.service` (sem prefixo `app-`) **não tem `app_id` estável** →
  o diálogo mostra "aplicativo não identificado" e a persistência keyed-by-
  app_id fica frágil. **[SOURCE][EMPIRICO]**
- A especificação ScreenCast v6 **não** traz `app_id` como opção de
  `CreateSession` (apenas `handle_token` e `session_handle_token`); a
  identidade é resolvida pelo portal a partir do remetente. **[SPEC]**

## Dependências (resumo)

| Componente | Depende de | Depende de quem |
|---|---|---|
| App cliente | Portal (D-Bus), PipeWire (fd) | — (iniciador) |
| Portal frontend | Backend do DE, PermissionStore, systemd (app_id) | App, backend |
| Backend DE | Compositor (Wayland), PipeWire | DE, compositor |
| Compositor | Driver GPU, sessão Wayland | Hardware/DE |
| PipeWire | WirePlumber (política), compositor (frames) | Backend/DE |
| WirePlumber | PipeWire, sessão do usuário | PipeWire |

## Case study: `ambilight-rs` (este repositório)

- Cliente nativo em Rust (`ashpd` 0.14.3 + PipeWire). **[SOURCE:
  `src/capture/mod.rs`]**
- Captura via Portal ScreenCast (`CreateSession` + `SelectSources` com
  `CursorMode::HIDDEN`, `SourceType::MONITOR`, `multiple=true`,
  `PersistMode::ExplicitlyRevoked`) + `OpenPipeWireRemote`. **[SOURCE]**
- Roda como serviço systemd `--user` nomeado **`app-ambilight-rs.service`** →
  **sem prefixo `app-`** → `app_id` vazio → diálogo "aplicativo não
  identificado". **[EMPIRICO][SOURCE: `packaging/app-ambilight-rs.service`]**
- **Descarta o `restore_token`** devolvido pelo `Start` → sem restauração →
  diálogo a cada start (ver `permissions.md` e `restore-token.md`). **[SOURCE]**

## Referências

- Especificação ScreenCast v6: <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html>
- Arquitetura do portal: <https://flatpak.github.io/xdg-desktop-portal/docs/architecture.html>
- `shared/xdp-app-info-host.c` (flatpak/xdg-desktop-portal): <https://github.com/flatpak/xdg-desktop-portal/blob/main/shared/xdp-app-info-host.c>