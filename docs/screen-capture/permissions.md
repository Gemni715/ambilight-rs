# Permissões e persistência no ScreenCast

Como funcionam `persist_mode`, a criação/vida da autorização, a persistência
entre execuções e a opção "não perguntar novamente".

## `persist_mode` — valores e significado **[SPEC]**

A opção `persist_mode` (tipo `u`) é passada em `SelectSources()`. Valores:

| Valor | Nome | Significado na prática |
|---|---|---|
| `0` | `DoNot` / `NONE` | **Sem persistência.** Nenhuma autorização é guardada. Cada start pede diálogo. |
| `1` | `Transient` | **Persiste enquanto o aplicativo está em execução.** Guardada em memória. |
| `2` | `ExplicitlyRevoked` / `Persistent` | **Persiste até revogação explícita.** Guardada no PermissionStore (em disco). |

Default é `0`. Definir `persist_mode` só é permitido para sessões ScreenCast
(sessões RemoteDesktop persistentes só via interface RemoteDesktop). **[SPEC]**

Se a persistência for concedida, um **`restore_token`** é devolvido no signal
`Request::Response` do método `Start()`. **[SPEC]**

## Onde a autorização vive (confirmado no código do portal central) **[SOURCE]**

O portal central (`flatpak/xdg-desktop-portal`, arquivo
`desktop-portal/xdp-session-persistence.c`) implementa dois armazenamentos:

### `persist_mode = 1` → permissões **transitórias** (memória)

- Guardadas num `GHashTable` **em memória** do processo do portal.
- Chave: `"<sender>/<restore_token>"` (sender = nome único D-Bus, ex. `:1.123`).
- São **removidas no `peer-disconnect`** (quando o app desconecta do D-Bus).
- **Sobrevive?** Apenas enquanto o portal estiver no ar **e** o app mantiver a
  conexão. **Não sobrevive** ao restart do portal nem ao restart do app
  (novo sender name). **[SOURCE: xdp-session-persistence.c:45-65, on_peer_disconnect:22-36]**

### `persist_mode = 2` → permissões **persistentes** (PermissionStore)

- Guardadas no **PermissionStore** (`org.freedesktop.impl.portal.PermissionStore`,
  daemon `/usr/lib/xdg-permission-store`, pacote `xdg-desktop-portal`).
- A entrada é **keyed pelo `restore_token`** (id), com um mapa
  `app_permissions[app_id] = YES`.
- No lookup, o portal verifica que o `app_id` da requisição tem acesso
  (`g_variant_lookup(perms, session->app_id, ...)`).
- **Sobrevive?** Sim — ao fechamento do app, ao encerramento da sessão do
  usuário **e ao reboot** (está em disco). **[SOURCE:
  xdp-session-persistence.c:97-128, 149-177; EMPIRICO: daemon presente]**

> **Importante:** persistência ≠ transmissão ativa. Autorização persistente
> significa que o portal **pode re-conceder acesso sem diálogo** — mas o
> aplicativo ainda precisa **abrir uma nova sessão e reutilizar o
> `restore_token`**. A transmissão em si só existe enquanto a sessão está
> aberta. **[SPEC][SOURCE]**

## Ciclo de vida da autorização

| Momento | O que acontece |
|---|---|
| **Criação** | Quando o usuário **confirma o diálogo** do `Start()` **e** a persistência é concedida (backend devolve `restore_data` + `persist_mode`). O portal central gera o `restore_token` e grava conforme o modo. **[SPEC][SOURCE]** |
| **Existe enquanto…** | `mode=1`: app conectado (memória). `mode=2`: até revogação (disco). |
| **Deixa de existir** | `mode=1`: disconnect do app / restart do portal. `mode=2`: revogação explícita (ex. settings do sistema) **ou** quando o token é **usado uma vez** (single-use — ver `restore-token.md`). |
| **Sobrevive ao fechar o app?** | `mode=1`: **não** (memória + sender morre). `mode=2`: **sim** (disco). |
| **Sobrevive ao logout/login?** | `mode=1`: **não**. `mode=2`: **sim** em princípio (disco do usuário) — mas só é útil se o app reutilizar o token. |
| **Sobrevive ao reboot?** | `mode=1`: **não**. `mode=2`: **sim** em princípio. |
| **Condições para restaurar** | O app deve **passar o `restore_token`** no `SelectSources`/`CreateSession` da nova sessão; o portal faz lookup (memória → PermissionStore) e converte em `restore_data`; o backend restaura **se os recursos ainda existirem** (ver abaixo). |

## Restauração exige recursos ainda válidos **[SOURCE: KDE]**

No backend KDE (`src/screencast.cpp`, `Start`):

- Se há `restore_data` válida, o portal tenta casar as **outputs** e **janelas**
  restauradas com as atuais:
  - `valid = selectedOutputs.count() == restoreOutputs.count()` (todos os
    monitores restaurados ainda precisam existir).
  - Janelas: `tryMatchWindows` (appId + similaridade de título via
    Levenshtein); `valid = selectedWindows.count() == restoreWindows.count()`.
- Se `valid` → **restauração silenciosa** (sem diálogo).
- Se não → **mostra o diálogo** normalmente. **[SOURCE: screencast.cpp:346-414]**

Ou seja: **autorização persistente não garante restauração silenciosa** — se o
monitor/janela sumiu, o diálogo reaparece. **[SPEC][SOURCE]**

## A opção "Não perguntar novamente"

**Não existe um significado universal** — é uma escolha de UI do backend, não
um conceito da especificação. Determinações **[SOURCE][EMPIRICO]**:

- **Quem implementa:** o **backend do ambiente gráfico** (a caixa de
  confirmação), **não** o aplicativo e **não** a spec em si. A spec define
  apenas `persist_mode` + `restore_token`.
- **KDE Plasma:** o diálogo (`ScreenChooserDialog`) tem uma caixa
  **"permitir/lembrar"** (`allowRestoreItem`, visível quando
  `persistenceRequested`). Ao confirmar **com** a caixa marcada, o backend
  devolve `persist_mode` + `restore_data`; **sem** a caixa, **não** devolve
  (`continueStartAfterDialog(..., allowRestore=false)` → só `streams`).
  **[SOURCE: screencast.cpp:213-302, 406-411]**
- **GNOME:** o backend também implementa `persist_mode`/`restore_data`
  (provider `"GNOME"`). A UI própria possui controle de lembrança; o
  comportamento exato de persistência entre restarts **depõe da versão**
  (ver `desktop-environments.md`). **[SOURCE: GNOME/src/screencast.c:244-256]**
- **Relação com `persist_mode`:** a caixa **só tem efeito se `persist_mode !=
  0`**. Com `persist_mode=0`, não há o que "lembrar". Com `persist_mode=1/2`,
  a caixa controla se o backend gera o `restore_data`/token. **[SOURCE]**
- **Onde a decisão é guardada:** no portal central (memória para `mode=1`,
  PermissionStore para `mode=2`), **não** no app. O app só guarda o
  `restore_token` (se quiser restaurar). **[SOURCE]**
- **Por que um app continua perguntando mesmo com a caixa marcada:**
  1. O app **não reutiliza o `restore_token`** (causa mais comum — ver abaixo).
  2. O backend **não gera** `restore_data` porque a caixa não foi marcada.
  3. Os recursos restaurados **não batem** (monitor/janela mudou) → diálogo.
  4. `app_id` instável/vazio compromete a chave de permissão persistente.

### Case study: por que o `ambilight-rs` pergunta a cada start **[SOURCE][EMPIRICO]**

O app atual (`src/capture/mod.rs`):

```rust
let session = proxy.create_session(Default::default()).await?;   // sem app_id
proxy.select_sources(&session, SelectSourcesOptions::default()
    .set_cursor_mode(CursorMode::HIDDEN)
    .set_sources(SourceType::MONITOR)
    .set_multiple(true)
    .set_persist_mode(PersistMode::ExplicitlyRevoked))           // mode = 2
    .await?;
let response = proxy.start(&session, None, Default::default()).await?...;
let streams: Vec<Stream> = response.streams().iter().cloned().collect();
//  ❌ response.streams().restore_token() é DESCARTADO
```

Problemas:

1. **`restore_token` descartado.** O app pede `persist_mode=2`, mas nunca lê
   `Streams::restore_token()` da resposta do `Start`, nem o re-passa no
   `SelectSources` seguinte. Sem token reutilizado, o portal não faz lookup →
   **diálogo a cada start**, mesmo que o usuário marque a caixa. **[SOURCE:
   ashpd `Streams::restore_token()`; `src/capture/mod.rs:641-666`]**
2. **`app_id` vazio.** Serviço `app-ambilight-rs.service` (sem `app-`) → `app_id=""`
   → "aplicativo não identificado" e persistência keyed-by-app_id frágil.
   **[SOURCE: xdp-app-info-host.c; packaging/app-ambilight-rs.service]**
3. **Sem `app_id` no `CreateSession`.** `create_session(Default::default())` não
   envia identidade (a spec v6 nem prevê `app_id` em CreateSession). **[SPEC]**

**Para a restauração silenciosa funcionar seria necessário:** (a) usuário marca
a caixa "lembrar" no diálogo; (b) o app **salva** o `restore_token` e o
**re-passa** no `SelectSources` de cada start; (c) os monitores selecionados
continuem existindo.

> **Atualização (2026-12-27): (b) implementado e verificado.** O app agora
> salva o `restore_token` em `$XDG_STATE_HOME/ambilight-rs/restore-token`
> (0600) e o re-passa no `SelectSources`. **Teste empírico no portal KDE
> (6.8.4):** após o primeiro start com a caixa "lembrar" marcada, restarts
> consecutivos do serviço restauram a sessão **sem diálogo** (~0.3 s até o
> primeiro frame, log `portal: restore_token saved (persistence granted)`).
> Ver `restore-token.md`. **[EMPIRICO]**

## Revogação **[SPEC][DEPENDE]**

- "Até revogação explícita" (`mode=2`) implica um mecanismo de revogação no
  sistema (ex. painel de permissões do DE / `PermissionStore.Delete`).
- A localização exata da revogação **depende do DE** e da versão. Em KDE,
  verificar as configurações de permissões do portal. **[DEPENDE][NÃO-CONFIRMADO
  para o caminho exato]**

## Riscos de alterar permissões

- **Não** recomendado editar arquivos internos do portal/PermissionStore
  diretamente (formato é GVariant/SQLite gerenciado pelo daemon).
- Revogar re-grant via UI do DE é o caminho seguro.
- Apagar o `restore_token` do app força novo diálogo (sem risco).

## Referências

- `persist_mode`/`restore_token`: [SPEC ScreenCast — SelectSources/Start](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#org-freedesktop-portal-screencast-selectsources)
- PermissionStore: [SPEC](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.PermissionStore.html)
- `xdp-session-persistence.c`: <https://github.com/flatpak/xdg-desktop-portal/blob/main/desktop-portal/xdp-session-persistence.c>
- `screencast.cpp` (KDE): <https://github.com/KDE/xdg-desktop-portal-kde/blob/master/src/screencast.cpp>