# Diagnóstico e depuração do compartilhamento de tela

Ferramentas, comandos e procedures para diagnosticar problemas de
compartilhamento de tela (ScreenCast) em Linux/Wayland, com riscos de cada
alteração.

## Ferramentas principais

| Ferramenta | Para quê |
|---|---|
| `busctl --user` | Inspecionar/chamar interfaces D-Bus do portal e do PermissionStore. |
| `wpctl status` | Ver clientes, sinks/sources e **streams de vídeo** do PipeWire. |
| `pw-dump` | Dump completo do grafo PipeWire (nós, links, permissões). |
| `journalctl --user -u <serviço>` | Logs do portal, backend e do app. |
| `systemctl --user status/list-units` | Estado dos serviços (portal, backend, app). |
| `ps -p <pid> -o args` | Identificar o processo por trás de um cliente PipeWire/D-Bus. |

## 1. Qual backend do portal está ativo? **[EMPIRICO]**

```bash
# Interfaces registradas no portal (quem as prover)
busctl --user list | grep -iE "portal|permission"

# Exemplo de saída observada:
#   org.freedesktop.portal.Desktop          ... xdg-desktop-por ...
#   org.freedesktop.impl.portal.desktop.kde ... xdg-desktop-por ...
#   org.freedesktop.impl.portal.desktop.gtk ... xdg-desktop-por ...
#   org.freedesktop.impl.portal.PermissionStore 3017 xdg-permission- ...
```

- O nome do processo na coluna revela **qual backend** responde
  (`xdg-desktop-por` = frontend; `xdg-desktop-por` com sufixo do DE = backend).
- Serviços por DE (observado): `plasma-xdg-desktop-portal-kde.service`
  (backend KDE), `xdg-desktop-portal-gtk.service` (backend GTK).
- **Qual backend é usado?** Ver `portals.conf` (ver `desktop-environments.md`):

```bash
# Configs efetivas (ordem de precedência)
ls -la ~/.config/xdg-desktop-portal/ /etc/xdg-desktop-portal/ \
       /usr/share/xdg-desktop-portal/ 2>/dev/null
cat ~/.config/xdg-desktop-portal/portals.conf 2>/dev/null
cat /usr/share/xdg-desktop-portal/kde-portals.conf 2>/dev/null
echo "$XDG_CURRENT_DESKTOP"
```

## 2. Recursos e versão da interface ScreenCast **[EMPIRICO]**

```bash
busctl --user introspect org.freedesktop.portal.Desktop \
  /org/freedesktop/portal/desktop org.freedesktop.portal.ScreenCast
```

Propriedades observadas nesta máquina (KDE, portal 1.22.2):

| Propriedade | Valor | Significado |
|---|---|---|
| `version` | `6` | Suporta `restore_token`/`persist_mode` (v4+), `pipewire-serial` (v6). |
| `AvailableSourceTypes` | `7` | MONITOR(1) + WINDOW(2) + VIRTUAL(4). |
| `AvailableCursorModes` | `7` | HIDDEN(1) + EMBEDDED(2) + METADATA(4). |

> Se `version < 4`, **não há** persistência/restore_token naquele portal.
> Verifique antes de culpar o app. **[SPEC][EMPIRICO]**

## 3. Sessão ativa vs. autorização persistente — **não confundir** **[SPEC][SOURCE]**

- **Sessão ativa:** existe enquanto o app mantém a sessão aberta
  (`CreateSession` → `Start` → streams). Verifique via `wpctl status`
  (streams de vídeo) e `busctl` (objeto de sessão no portal).
- **Autorização persistente:** registro no portal (memória ou
  PermissionStore) de que o app **pode** reobter acesso sem diálogo. Existe
  mesmo **sem** sessão ativa.
- **Transmissão ativa:** os frames fluindo (nós PipeWire conectados).

```bash
# Streams de vídeo ativos (sessão em transmissão)
wpctl status | sed -n '/Video/,/^$/p'

# Saída observada (ambilight-rs capturando via portal):
#  Video
#   └─ Streams:
#        89. kwin_wayland
#             84. output_1  >  ambilight-rs:input_1  [active]
#       106. ambilight-rs
#            100. input_1   <  kwin_wayland:output_1 [active]
```

- O nó `output_N` é criado pelo **compositor** (KWin) quando o backend do
  portal negocia a captura; o cliente (app) conecta um input a ele. **[EMPIRICO]**
- **Se não há streams de vídeo, não há transmissão** — mesmo que a
  autorização persista. **[SPEC]**

## 4. Inspecionar o PermissionStore (autorizações persistentes) **[SPEC][EMPIRICO]**

```bash
# O PermissionStore é um daemon dedicado (pacote xdg-desktop-portal)
ps -p $(pgrep -x xdg-permission-store) -o pid,args   # ex.: /usr/lib/xdg-permission-store

# Introspecção (tabelas/permissões)
busctl --user introspect org.freedesktop.impl.portal.PermissionStore \
  /org/freedesktop/impl/portal/PermissionStore \
  org.freedesktop.impl.portal.PermissionStore
```

- Métodos: `Lookup(table, id, app_permissions)`, `Set/Delete/...` (ver spec).
- **Risco:** o formato interno (GVariant/SQLite) é gerenciado pelo daemon —
  **não edite arquivos diretamente**; use a API D-Bus ou a UI do DE. **[SOURCE]**

## 5. Logs dos componentes **[EMPIRICO]**

```bash
# Portal central + backends + app
journalctl --user -u xdg-desktop-portal.service -n 100
journalctl --user -u plasma-xdg-desktop-portal-kde.service -n 100   # backend KDE
journalctl --user -u app-ambilight-rs.service -n 100                    # app (exemplo)

# Logs do portal via D-Bus (categoria Qt do backend KDE)
#   XdgDesktopPortalKdeScreenCast — mostra app_id, options, estados
```

- **Corridas benignas observadas no backend KDE** (captura funciona mesmo
  assim): `PipeWire remote error: -2 target not found` e `no global 84/109`
  no start da sessão. **[EMPIRICO]**
- O backend KDE loga `CreateSession called with parameters: ... app_id: ...`
  — útil para ver se o `app_id` está vazio. **[SOURCE: screencast.cpp:144-148]**

## 6. Problemas comuns e soluções

### 6.1 Diálogo mostra "aplicativo não identificado" **[SOURCE][EMPIRICO]**

- **Causa:** `app_id = ""`. Para app nativo, o portal só resolve `app_id` se
  a unidade systemd do processo começar com **`app-`**
  (`xdp-app-info-host.c:128-135`). App rodando como `meuapp.service` (sem
  prefixo) → `app_id` vazio.
- **Efeito:** identificação frágil no diálogo; persistência keyed-by-app_id
  comprometida (lookup persistente verifica `app_id`).
- **Soluções possíveis:**
  1. Renomear a unidade para `app-<id>.service` + `.desktop` correspondente
     (convenção Flatpak) — muda a identidade percebida pelo portal.
  2. Aceitar `app_id` vazio e não depender de persistência keyed-by-app.
  3. **Não** há `app_id` em `CreateSession` na spec v6 — não tente passá-lo
     ali (seria ignorado). **[SPEC]**

### 6.2 Diálogo aparece a cada start (sem restauração) **[SOURCE]**

Causas (na ordem mais provável):
1. **App não reutiliza o `restore_token`** (causa mais comum — ver
   `restore-token.md`). O app pede `persist_mode` mas nunca lê/guarda o
   token do `Start`.
2. **Usuário não marcou a caixa "lembrar"** no diálogo (backend KDE/GNOME).
3. **Recursos restaurados não batem** (monitor/janela mudou) → diálogo.
4. **`app_id` vazio/instável** compromete a chave persistente.
5. **Portal < v4** (sem suporte a persistência) — verifique `version`.

### 6.3 Captura não inicia / sem frames **[EMPIRICO]**

Checklist:
1. `wpctl status` — há streams de vídeo? Se não, a sessão não chegou ao
   `Start` ou o compositor não criou o nó.
2. O backend do DE está rodando? (`busctl --user list | grep impl.portal`).
3. Logs do backend (`journalctl --user -u <backend>.service`).
4. Permissões PipeWire: o portal central aplica `pw_permission` por stream;
   sem isso o cliente não enxerga o nó. **[SOURCE: screen-cast.c]**
5. App conectado ao **session bus** correto: `sudo` usa `/run/user/0/bus`
   (root) e quebra a captura — rode como o usuário da sessão. **[EMPIRICO]**

### 6.4 App não enxerga o nó de screencast **[SPEC][SOURCE]**

- O app deve usar o **fd do `OpenPipeWireRemote`** (`pw_context_connect_fd`),
  não uma conexão PipeWire global — o remote só expõe os nós da sessão.
- Desde a **v6**, prefira `pipewire-serial` + `PW_KEY_TARGET_OBJECT` em vez
  do node id da tupla (ids são reutilizados). **[SPEC]**

### 6.5 Timeout D-Bus (25 s) em chamadas síncronas **[SPEC]**

- Diálogos podem durar mais que o timeout do D-Bus → o resultado vem via
  signal `Request::Response`, **não** via retorno síncrono. Use o padrão
  assíncrono (handle + signal). **[SPEC: Requests]**

### 6.6 Múltiplos backends respondendo **[EMPIRICO]**

- KDE + GTK backends ambos rodando: o `portals.conf` decide quem responde.
  Se o backend errado responder (ex. GTK num desktop KDE), verifique
  `portals.conf` e `XDG_CURRENT_DESKTOP`. **[SOURCE: portals.conf(5)]**

## 7. Teste manual do fluxo com `busctl` **[EMPIRICO]**

```bash
# 1) Criar sessão
busctl --user call org.freedesktop.portal.Desktop \
  /org/freedesktop/portal/desktop org.freedesktop.portal.ScreenCast \
  CreateSession a{sv} 2 "handle_token" s "teste1" "session_handle_token" s "ses1"
# → devolve handle o; acompanhe o signal Request::Response

# 2) Selecionar fontes (com o session_handle recebido)
busctl --user call org.freedesktop.portal.Desktop \
  /org/freedesktop/portal/desktop org.freedesktop.portal.ScreenCast \
  SelectSources oa{sv} 2 <session_handle> 1 "types" u 1 "multiple" b true

# 3) Start (mostra o diálogo)
busctl --user call org.freedesktop.portal.Desktop \
  /org/freedesktop/portal/desktop org.freedesktop.portal.ScreenCast \
  Start oa{sv} 2 <session_handle> ""

# 4) Ouvir o response
busctl --user monitor org.freedesktop.portal.Desktop \
  path=/org/freedesktop/portal/desktop/interface=org.freedesktop.portal.Request
```

- O `Response` traz `streams` (`a(ua{sv})`) e, se persistência concedida,
  `restore_token` (`s`). **[SPEC]**

## 8. Riscos de alterar permissões/arquivos **[SOURCE]**

| Alteração | Risco | Reversível? |
|---|---|---|
| Editar arquivos do PermissionStore diretamente | Médio — formato gerenciado pelo daemon (GVariant/SQLite). | Sim (restaurar backup), mas pode corromper se editar à mão. |
| Revogar via UI do DE / `PermissionStore.Delete` | Baixo — caminho recomendado. | Sim (novo diálogo re-granta). |
| Apagar o `restore_token` do app | Baixo — força novo diálogo. | Sim. |
| Alterar `portals.conf` | Médio — pode trocar o backend de todas as interfaces. | Sim (restaurar arquivo). |
| Renomear unidade systemd (`app-*`) | Médio — muda identidade/autostart. | Sim. |
| `setfacl` em dispositivos (ex. hidraw) | Baixo — temporário (some no reboot). | n/a. |
| `usermod -aG input` | Baixo — permanente, requer re-login. | Sim (`gpasswd -d`). |

## 9. Fluxo de decisão (diagnóstico rápido) **[EMPIRICO][SOURCE]**

```
Sessão não captura?
├─ wpctl status sem streams de vídeo?
│  ├─ Sim → o Start não completou:
│  │  ├─ Backend do DE rodando? (busctl --user list)
│  │  ├─ Diálogo apareceu e foi confirmado?
│  │  └─ Logs do backend (journalctl --user -u <backend>)
│  └─ Não (streams ok) → problema é no app (leitura do fd/PipeWire)
├─ Diálogo toda hora?
│  ├─ App reutiliza restore_token? (ver código do app)
│  ├─ Caixa "lembrar" marcada? (ver backend)
│  └─ version do portal >= 4? (busctl introspect)
└─ "aplicativo não identificado"?
   └─ unidade systemd do app começa com "app-"? (xdp-app-info-host.c)
```

## Referências

- Spec ScreenCast: <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html>
- Spec PermissionStore: <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.PermissionStore.html>
- `portals.conf(5)`: <https://github.com/flatpak/xdg-desktop-portal/blob/main/doc/portals.conf.rst.in>
- `xdp-app-info-host.c`: <https://github.com/flatpak/xdg-desktop-portal/blob/main/shared/xdp-app-info-host.c>