# PedroVodka

Fork pessoal do [VODKA](https://github.com/skuza-oss/vodka) (por skuza, baseado no `larp`), ajustado para um PC específico:
Ryzen 5 5600X (6C/12T), RTX 3060 12 GB, 16 GB de RAM, 1080p, preset Series S, DLSS + DLSS Frame Generation 2x.

Não é o build oficial. Licença GPL-3.0-or-later, como o original. Os créditos são do skuza e dos contribuidores do VODKA e do larp.

## Branches

- `main`: espelho do original (`upstream` = `skuza-oss/vodka`).
- `pedrovodka`: o que roda no PC. Cada push compila o `vodka.exe` no GitHub Actions (workflow **PedroVodka build**).
- `fix/...`: mudanças isoladas, integradas em `pedrovodka`.

## Instalação (uma vez)

A pasta `C:\PedroVodka` é uma cópia portátil da pasta oficial. Ela tem o próprio launcher-config, uma **cópia** do save e o seu próprio cache. O save oficial em `%APPDATA%\app.skuza.vodka` não é tocado.

```powershell
.\pedrovodka\Install-PedroVodka.ps1 -Build <pasta do artefato baixado>
```

`-Cache Copy` (padrão) duplica o cache de ~19 GB, `-Cache Link` compartilha o cache com o oficial e `-Cache Fresh` começa do zero.

## A cada build nova

```powershell
.\pedrovodka\Backup-Save.ps1
```

```powershell
.\pedrovodka\Install-PedroVodka.ps1 -Build <pasta do artefato>
```

Para voltar ao `vodka.exe` anterior: `.\pedrovodka\Install-PedroVodka.ps1 -Rollback`. Para restaurar o save: `.\pedrovodka\Backup-Save.ps1 -Restore latest`.

O launcher do PedroVodka pode avisar que há uma atualização: **ignore**, porque atualizar colocaria o `vodka.exe` oficial de volta.

## Mudanças em relação ao oficial

Veja a seção "Unreleased" do `CHANGELOG.md`.

| Variável | Padrão no PedroVodka | Efeito |
|---|---|---|
| `LARP_DSTORAGE_STAGING_MB` | 128 (com 12 GB de RAM ou mais) | Buffer de streaming do DirectStorage |
| `LARP_DSTORAGE_BURST_PRIORITY` | normal | `below` volta à prioridade baixa da v0.7.3 |
| `LARP_DSTORAGE_BACKLOG_LOG` | ligado | `0` esconde a linha `dstorage: backlog` |

## Protocolo de teste

Sempre o mesmo percurso: o mesmo trajeto de carro, uns 2 minutos, com o mesmo horário e clima no jogo. Depois envie o `launcher.log` da sessão. Comparamos FPS real (linhas `fps,`), hitches e `thin_wait_ms`, e as linhas `dstorage: backlog`.
