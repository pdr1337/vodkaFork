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

| `LARP_BENCH_KEY` | ligado | `0` desliga a marcação de testes com F11 |
| `LARP_CPU_LOG` | ligado | `0` desliga a linha `pedrovodka: cpu` |

## Protocolo de teste

1. Faça o backup do save com `Backup-Save.ps1`.
2. No jogo, posicione-se no início do percurso, que deve ser sempre o mesmo: trajeto de carro de uns 2 minutos, com o mesmo horário e clima no jogo.
3. Aperte **F11** para começar a marcação (toca um som) e **F11** de novo no fim (outro som). Dá para fazer vários percursos na mesma sessão.
4. Feche o jogo e rode o resumo:

```powershell
.\pedrovodka\Analyze-Log.ps1
```

O resumo mostra a sessão inteira e, separado, só o tempo entre as marcações F11: FPS real, frame times, hitches por causa, VRAM, streaming e CPU por grupo de threads. Outras formas de usar:

- `-List` lista as sessões do log.
- `-Session 3 -CompareSession 5` compara duas sessões do mesmo log.
- `-Compare <outro launcher.log>` compara com outro log, por exemplo o do oficial em `%APPDATA%\app.skuza.vodka\logs`.

### O que o log do PedroVodka registra a mais

- `dstorage: backlog`, a cada 10 s: leituras de streaming, leituras feitas pelos leitores extras, esperas por espaço no buffer e pico da fila.
- `pedrovodka: cpu`, a cada 5 s: quantos núcleos lógicos cada grupo ocupou (1,00 = um núcleo inteiro) e as 5 threads mais ocupadas. Os grupos são `title` (o jogo), `translators` (tradução de comandos de GPU), `recorders`, `streaming`, `textures`, `pipelines`, `audio`, `driver`, `layer` e `other`.
- `pedrovodka: bench start` e `bench end`, nas marcações F11.

### Build de diagnóstico

Para investigar algo a fundo, rode o workflow **PedroVodka build** à mão com o perfil `diag`:

```powershell
gh workflow run pedrovodka.yml --ref pedrovodka -f profile=diag
```

Ele gera um `vodka.exe` com as estatísticas internas do VODKA, por exemplo o tempo de espera de cada leitura de streaming. Esse build é mais lento no jogo, então use só para investigar. Depois, volte para a build normal com `-Rollback` ou instalando a build release.
