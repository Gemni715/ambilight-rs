# `restore_token` e recuperação de sessões

Como funciona o token de restauração, seu ciclo de vida e as limitações de cada
implementação.

## Para que serve **[SPEC]**

O `restore_token` é um **token opaco (string)** que permite a um aplicativo
**restaurar uma sessão anterior sem novo diálogo de seleção**. Ele é o
mecanismo padronizado de "continuidade" do ScreenCast: a autorização persiste,
e o token é a **chave** para reobter essa autorização.

> **Distinção fundamental (não confundir):**
> - **Autorização persistente** = o registro de que o app pode usar o recurso
>   (vive no portal: memória ou PermissionStore).
> - **`restore_token`** = a **chave** que o app guarda para recuperar essa
>   autorização na próxima execução.
> - **Transmissão ativa** = a sessão em si (streams PipeWire), que só existe
>   enquanto o app mantém a sessão aberta.
>
> Autorização persistente **não** significa transmissão permanente: o app ainda
> precisa abrir sessão e usar o token. **[SPEC][SOURCE]**

## Como é gerado **[SPEC][SOURCE]**

- Gerado pelo **portal central** (não pelo backend) quando a persistência é
  concedida.
- O portal central chama `xdp_session_persistence_generate_and_save_restore_token`
  ao iniciar a sessão; grava o `restore_data` do backend associado ao token
  (memória para `mode=1`, PermissionStore para `mode=2`). **[SOURCE:
  screen-cast.c:122-126; xdp-session-persistence.c:253-289]**
- O token é devolvido ao app **no signal `Response` do `Start()`**, como a
  opção `restore_token` (`s`). **[SPEC]**
- O backend **não vê o token** — só o portal central o maneja; ele converte
  token → `restore_data` antes de chamar o backend. **[SOURCE:
  screen-cast.c:620-623 comment]**

## Como o app deve armazená-lo **[SPEC][SOURCE]**

- A spec **não impõe** um local: o app decide (arquivo de config, estado do
  app, etc.). O token é opaco e pode ser tratado como bytes/string.
- O app deve guardar **o token mais recente** (pois é single-use — ver abaixo).
- Em `ashpd` 0.14.3, o token da resposta vem de
  `Streams::restore_token()` (`Option<&str>`). **[SOURCE: ashpd
  `src/desktop/screencast.rs:222-226`]**

## Como usar em uma nova solicitação **[SPEC][SOURCE]**

- O app passa o `restore_token` como opção em `SelectSources()` (opção
  `restore_token`, tipo `s`, adicionada na **versão 4** da interface). **[SPEC]**
- O portal central, ao ver `restore_token`, faz lookup:
  1. **Memória** (transient, `mode=1`) — chave `sender/token`.
  2. **PermissionStore** (persistent, `mode=2`) — chave `token`, verificando
     acesso do `app_id`.
  3. Se encontrado, **substitui** `restore_token` por `restore_data` e segue.
  4. Se **não** encontrado (inválido/expirado), a opção é **ignorada** e o
     usuário é prompted normalmente. **[SOURCE:
     xdp-session-persistence.c:180-251; screen-cast.c:475-505]**

## Restauração de uma sessão anterior **[SPEC][SOURCE: KDE]**

1. App passa `restore_token` (+ `persist_mode`) no `SelectSources`.
2. Portal central converte token → `restore_data`.
3. Backend (KDE) verifica se os recursos restaurados **ainda existem**:
   - outputs: todos os monitores restaurados precisam existir.
   - janelas: match por `appId` + similaridade de título (Levenshtein).
4. Se válidos → **restaura silenciosamente** (sem diálogo) e devolve os streams.
5. Se inválidos → **mostra o diálogo**. **[SOURCE: screencast.cpp:346-414]**

## O token é reutilizável? **[SPEC]**

**Não — é *single-use*.**

- "The restore token is invalidated after using it once. To restore the same
  session again, use the new restore token sent in response to starting this
  session." **[SPEC: SelectSources]**
- No lookup, o portal **apaga** a entrada encontrada (medida de segurança);
  ela é **re-criada quando a sessão é fechada** (com um novo token). **[SOURCE:
  xdp-session-persistence.c:202-228 comment + delete calls]**
- **Fluxo correto do app:**
  - Start #1 → recebe `token_1` → **salva** `token_1`.
  - Start #2 → passa `token_1` → restaura → recebe `token_2` → **salva**
    `token_2` (substitui `token_1`).
  - Start #3 → passa `token_2` → …
- Se o app guardar o token mas **não o atualizar** após cada uso, na terceira
  execução o token já foi invalidado → lookup falha → diálogo. **[SPEC][SOURCE]**

## Token inválido ou expirado **[SPEC]**

- Se o token não é encontrado (nunca existiu, já usado, ou revogado):
  - A opção `restore_token` é **ignorada**.
  - O usuário é **prompted normalmente** (diálogo).
- Não é um erro fatal — é um *fallback* para o fluxo interativo. **[SPEC:
  SelectSources "If the stored session cannot be restored, this value is
  ignored and the user will be prompted normally."]**

## Limitações que dependem da implementação do portal **[DEPENDE]**

- **Suporte à versão 4+:** `restore_token`/`persist_mode` foram adicionados na
  **versão 4** da interface ScreenCast. Portals antigos (< 4) não suportam.
  Verificar a propriedade `version` via `busctl`. **[SPEC][EMPIRICO: versão 6
  nesta máquina]**
- **Backend precisa restaurar:** mesmo com token válido, o backend DE decide se
  restaura silenciosamente ou mostra diálogo (depende de recursos existirem e
  da implementação do backend). **[SOURCE: KDE/GNOME]**
- **`app_id` estável:** para `mode=2`, o lookup verifica o `app_id`. Um `app_id`
  vazio/instável (app nativo sem unidade `app-*`) pode comprometer a chave.
  **[SOURCE: xdp-session-persistence.c:170]**
- **RemoteDesktop:** sessões ScreenCast persistentes de *remote desktop* só são
  tratadas pela interface RemoteDesktop (não ScreenCast). **[SPEC]**
- **Permissões transitórias (`mode=1`):** morrem no disconnect/restart do app —
  o token só é útil dentro da mesma "vida" do app/portal. **[SOURCE]**

## Case study: `ambilight-rs` e o `restore_token` **[SOURCE]**

O app atual **descarta** o token:

```rust
let response = proxy.start(&session, None, Default::default()).await?
    .response()?;
let streams: Vec<Stream> = response.streams().iter().cloned().collect();
// response.streams().restore_token()  ← disponível, mas NUNCA lido/guardado
```

Consequência: mesmo com `persist_mode=2` e a caixa "lembrar" marcada pelo
usuário, na próxima execução o app **não passa** `restore_token` → o portal não
faz lookup → **diálogo sempre**. **[SOURCE: src/capture/mod.rs:658-666]**

**Implementação correta (referência para um futuro ajuste):**

```rust
// 1) Na resposta do Start, capturar o token:
if let Some(token) = response.streams().restore_token() {
    // salvar token em config.toml (seção [portal] restore_token = "...")
}

// 2) Em execuções futuras, passá-lo no SelectSources:
let mut opts = SelectSourcesOptions::default()
    .set_cursor_mode(CursorMode::HIDDEN)
    .set_sources(SourceType::MONITOR)
    .set_multiple(true)
    .set_persist_mode(PersistMode::ExplicitlyRevoked);
if let Some(saved) = load_saved_restore_token() {
    opts = opts.set_restore_token(saved);
}
proxy.select_sources(&session, opts).await?;
```

> **Atualização (2026-12-27): implementado e verificado no portal KDE.**
> O `restore_token` agora é gravado em
> `$XDG_STATE_HOME/ambilight-rs/restore-token` (fallback
> `$HOME/.local/state/...`, modo 0600) e re-passado no `SelectSources`.
> **Teste empírico (KDE 6.8.4, portal 1.22.2):** após o primeiro `Start`
> com a caixa "lembrar" marcada, cada `systemctl --user restart` do serviço
> restaura a sessão **silenciosamente** — `portal: restore_token saved
> (persistence granted)` em ~0.3 s e primeiro frame em ~0.3 s, **sem
> diálogo**. **[EMPIRICO]**
>
> Observação: o token devolvido pelo portal KDE foi **idêntico** entre
> restarts neste ambiente (o portal central reemite o mesmo token para a
> mesma seleção), o que não altera o fluxo correto (guardar o mais recente
> a cada `Start`). **[EMPIRICO]**

> **Atualização (2026-12-28, v0.2.10): token preservado no desligamento —
> start silencioso em todo boot.** O app antigo **apagava** o token no
> SIGTERM (`clear_restore_token()`), então o arranque seguinte não passava
> token algum e o portal-kde voltava a mostrar o diálogo. Agora o token é
> **preservado** no desligamento (`run`/`run_gui`): o PermissionStore do
> portal central (`~/.local/share/flatpak/db/screencast`, table `screencast`,
> chmod via `xdg-permission-store`) persiste o token **em disco** — sobrevive
> a restarts do portal e a **reboots** — e o backend KDE valida as saídas
> salvas pela **posição** da tela (`uniqueId = "XxY"` do canto
> superior esquerdo, estável entre reboots — `outputsmodel.cpp`).
> **Teste empírico (KDE 6.8.4, portal 1.22.2):** com o token preservado,
> `systemctl --user restart` → restore silencioso em ~30 ms; restart da stack
> de portal (proxy de boot, processos frescos + DB do disco) → silencioso em
> ~14 ms, **sem diálogo**. O loop de retry (token obsoleto → limpar +
> repetir) permanece como autonecária. **[EMPIRICO]**

## Implementação no `ambilight-rs` (v0.2.1) **[SOURCE: src/capture/mod.rs]**

- **Leitura:** `load_restore_token()` lê o arquivo e retorna `Option<String>`
  (trim; vazio → `None`).
- **Escrita:** `save_restore_token()` grava 0600, cria o diretório pai;
  melhor esforço (falha só significa novo diálogo no próximo start).
- **Fluxo:** `SelectSources` recebe `set_restore_token(saved)` quando há
  token; após o `Start`, `response.restore_token()` é salvo se presente.
- **Testes:** roundtrip, trim/vazio, sobrescrita (single-use) — 3 novos
  testes (118/118 passando).

## Referência de implementação: WebRTC/Chromium **[SOURCE]**

O Chromium (via WebRTC) implementa exatamente este padrão no Wayland —
útil como modelo:

- `modules/desktop_capture/linux/wayland/screencast_portal.cc`:
  - Verifica a propriedade `version` do portal; se `>= 4`, envia
    `persist_mode` + `restore_token` (se não vazio) no `SelectSources`.
    **[SOURCE: screencast_portal.cc:276-291]**
  - Lê o `restore_token` da resposta do `Start` e o guarda em
    `restore_token_` (`SetRestoreToken`/`restore_token()`).
    **[SOURCE: screencast_portal.cc:458-461, 471-480]**
- `modules/desktop_capture/linux/wayland/restore_token_manager.cc`:
  - Gerenciador **em memória** (singleton) mapeando `source id → {token,
    persist_mode}`. Persiste durante a vida do processo, **não entre
    restarts**. **[SOURCE: restore_token_manager.cc:27-40]**

**Lições para o `ambilight-rs`:**
1. O token deve ser lido da resposta do `Start` e re-passado no
   `SelectSources` seguinte (o app atual faz nenhum dos dois).
2. Para persistência **entre restarts** (caso do serviço systemd), o token
   precisa ser guardado em **disco** (ex. `config.toml`) — o modelo em
   memória do Chromium só serve dentro de uma execução.
3. Atualizar o token a cada `Start` (single-use): guardar sempre o mais
   recente.

## Referências

- `restore_token` (SelectSources/Start): [SPEC](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
- `xdp-session-persistence.c`: <https://github.com/flatpak/xdg-desktop-portal/blob/main/desktop-portal/xdp-session-persistence.c>
- `screen-cast.c`: <https://github.com/flatpak/xdg-desktop-portal/blob/main/desktop-portal/screen-cast.c>
- `screencast_portal.cc` (WebRTC/Chromium): <https://webrtc.googlesource.com/src/+/refs/heads/main/modules/desktop_capture/linux/wayland/screencast_portal.cc>
- `restore_token_manager.cc` (WebRTC/Chromium): <https://webrtc.googlesource.com/src/+/refs/heads/main/modules/desktop_capture/linux/wayland/restore_token_manager.cc>