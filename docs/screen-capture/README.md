# Compartilhamento de tela no Linux — base de conhecimento técnica

Documentação de referência sobre o sistema de compartilhamento de tela do
Linux: **PipeWire**, **XDG Desktop Portal**, **ScreenCast API** e os
ambientes gráficos (KDE Plasma, GNOME, etc.).

O objetivo é ser uma base consultável durante desenvolvimento, manutenção e
depuração de aplicativos Linux que capturam tela. O princípio fundamental:

> **PipeWire é responsável pelo fluxo de mídia. O XDG Desktop Portal intermedeia
> o acesso aos recursos do desktop e as decisões de autorização. A persistência
> e a restauração de sessões dependem do suporte do portal, do ambiente gráfico
> e do aplicativo.**

## Documentos

| Arquivo | Conteúdo |
|---|---|
| [`architecture.md`](architecture.md) | Arquitetura geral e responsabilidade de cada componente. |
| [`permissions.md`](permissions.md) | `persist_mode`, permissões, persistência, "não perguntar novamente". |
| [`restore-token.md`](restore-token.md) | Mecanismo `restore_token` e recuperação de sessões. |
| [`session-lifecycle.md`](session-lifecycle.md) | Ciclo de vida completo de uma sessão (11 etapas). |
| [`desktop-environments.md`](desktop-environments.md) | Diferenças entre GNOME, KDE e outros; apps nativos vs Electron/Chromium/Firefox. |
| [`troubleshooting.md`](troubleshooting.md) | Diagnóstico, ferramentas, comandos e riscos de alteração. |
| [`glossary.md`](glossary.md) | Termos e definições técnicas. |

## Como usar esta base

Ao implementar ou modificar qualquer funcionalidade de compartilhamento de
tela:

1. **Consulte primeiro** os documentos deste diretório.
2. Identifique **qual componente** é responsável pelo comportamento
   (portal central? backend do DE? PipeWire? aplicativo?).
3. Respeite as **APIs oficiais** (especificações freedesktop.org).
4. Considere as **diferenças entre ambientes gráficos** — o que é padronizado
   vs. particularidade de implementação está marcado em cada documento.
5. **Documente** qualquer comportamento novo ou descoberta neste diretório,
   para que futuras decisões não dependam de suposições.

## Convenções de verificação

Cada afirmação importante está marcada com uma etiqueta de origem:

- **[SPEC]** — especificação oficial freedesktop.org (autoritativa).
- **[SOURCE]** — código-fonte verificado (portal central, backend KDE/GNOME,
  biblioteca do aplicativo). Caminho/arquivo indicado.
- **[EMPIRICO]** — observado nesta máquina (KDE Wayland, versões indicadas).
- **[DEPENDE]** — comportamento que depende da versão do portal / DE / app;
  marcado como tal quando não puder ser confirmado universalmente.
- **[NÃO-CONFIRMADO]** — hipótese plausível ainda não verificada.

## Ambiente de referência (onde as evidências [EMPIRICO] foram coletadas)

- Arch Linux / CachyOS, **KDE Plasma 6.8.4** (KWin 6), Wayland.
- `xdg-desktop-portal` **1.22.2** (frontend + `/usr/lib/xdg-permission-store`).
- `xdg-desktop-portal-kde` **6.8.4** (backend ativo: `org.freedesktop.impl.portal.desktop.kde`).
- `xdg-desktop-portal-gtk` também presente (backend GTK/GNOME, inativo neste desktop).
- PipeWire **1.6.12** + WirePlumber **0.5.21**.
- Interface `org.freedesktop.portal.ScreenCast` **versão 6** (verificada via `busctl`).

## Fontes principais

- Especificação ScreenCast (v6): <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html>
- Especificação Session: <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Session.html>
- Especificação PermissionStore: <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.PermissionStore.html>
- Convenções (Requests/Terminology): <https://flatpak.github.io/xdg-desktop-portal/docs/requests.html>
- Portal central (fonte): <https://github.com/flatpak/xdg-desktop-portal> — `desktop-portal/screen-cast.c`, `desktop-portal/xdp-session-persistence.c`, `shared/xdp-app-info-host.c`.
- Backend KDE (fonte): <https://github.com/KDE/xdg-desktop-portal-kde> — `src/screencast.cpp`.
- Backend GNOME (fonte): <https://github.com/GNOME/xdg-desktop-portal-gnome> — `src/screencast.c`.
- Biblioteca cliente `ashpd` 0.14.3 (código local no registry do Cargo).

_Última atualização: 2026-12-27._