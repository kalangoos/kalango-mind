# Desempenho e estado da P1

Medido em 2026-11-26 numa AMD Ryzen 7 5700G (16 threads), 48 GB de RAM, NVMe (ext4, disco raiz), Linux 6.17,
rustc 1.98.0, perfil `release`, SQLite embutido pelo rusqlite 0.43. Cada medição rodou sob
`kalango-limitado --max 8G nice -n 10`, com o banco numa pasta temporária no disco raiz (nunca em `/mnt/servidores`).
Os números são de uma rodada (a variação entre duas rodadas seguidas ficou abaixo de 10 %); nada aqui é alvo: é o que
rodou. Para repetir:

```sh
cargo run -p know-store --release --example bench_fts -- 100000 <pasta>
cargo run -p know-vault --release --example bench_import -- 10000 <pasta>
```

## Busca de texto (FTS5, BM25)

Unidades sintéticas: vocabulário de 5 000 palavras inventadas com distribuição de Zipf (as primeiras aparecem em
quase toda unidade, como "de" e "o" em português), 60 palavras por unidade, 10 unidades por documento; 1 000 buscas
de 1 a 3 termos tirados da mesma distribuição, limite 10, escopo da pessoa.

| Unidades | Inserção | Banco | p50 | p95 | p99 | máx. | 1ª busca após abrir |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 10 000 | 0,55 s (18 200/s) | 9,2 MiB | 1,1 ms | **2,8 ms** | 3,5 ms | 4,6 ms | — |
| 100 000 | 7,3 s (13 700/s) | 88,4 MiB | 4,1 ms | **17,1 ms** | 28,4 ms | 36,7 ms | 2,5 ms |

Antes (mesma carga, mesma máquina, antes da ordenação por termos frequentes): 10 000 unidades p95 6,9 ms; 100 000
unidades p50 6,3 ms, **p95 68,0 ms**, p99 86,0 ms, máx. 92,3 ms, 1ª busca 51,0 ms.

Cofre sintético de 10 000 notas (40 100 unidades, ver abaixo): p50 7,6 ms, **p95 8,8 ms**, p99 13,3 ms, máx. 25,0 ms.
O critério da P1 no plano ("p95 < 20 ms em 10 mil notas sintéticas") **passa**.

O que mudou, na ordem em que as medições mandaram:

1. A consulta começava pelo índice de escopo das unidades e refazia o `MATCH` para cada linha (10 000 unidades
   levavam minutos). Agora o FTS conduz (`CROSS JOIN`), os 64 melhores vêm ordenados de dentro do FTS5 e o filtro
   de escopo é aplicado em cima, com a consulta exata filtrada como reserva; os trechos (`snippet`) só são montados
   para as linhas devolvidas.
2. O p95 de 68 ms em 100 000 vinha das buscas em que **todos** os termos estão em mais de 30 % das unidades (como
   "de" e "o"): o idf do BM25 desses termos é praticamente zero (o FTS5 o limita a 1e-6), então pontuar dezenas de
   milhares de linhas não diz nada sobre a ordem. Nesses casos a busca devolve as unidades mais recentes que casam
   (`ORDER BY rowid DESC`, que o FTS5 percorre sem pontuar), e o resultado diz `ranking: "recentes"`. A frequência de
   cada termo vem da tabela `fts5vocab` (migração 4). Nas 1 000 buscas, 185 caíram nesse caso em 100 000 unidades.
   Uma busca com qualquer termo menos frequente continua no BM25, e o custo fica limitado pelas linhas que casam com
   o termo mais raro.

## Esquecer

Esquecer um documento de 10 unidades (uma transação + `optimize` do FTS + `wal_checkpoint(TRUNCATE)`): p50 11 ms
nos dois tamanhos; o primeiro esquecimento depois de uma carga grande paga a fusão dos segmentos do FTS (54 ms em
10 000 unidades, 333 ms em 100 000). O `optimize` está ali por garantia: no teste de bytes o rastro também sumia
sem ele, mas em índices grandes os separadores de página do FTS5 (`*_idx`) podem guardar um prefixo do termo
apagado; a fusão regrava tudo.

## Importação do cofre

| Caso | Tempo | Observação |
|---|---:|---|
| Corpus `testes/corpus-cofre/cofre` (32 arquivos analisados), 20 vezes | análise p50 1,3 ms; importação p50 9,8 ms (máx. 11,0 ms) | pico de RSS do processo 7,0 MB |
| Cofre sintético de 10 000 notas (propriedades, 3 parágrafos, 5 wikilinks, ids de bloco), primeira importação | 9,0 s (1 110 notas/s) | 40 100 unidades, 49 982 links viram fatos; banco 77 MiB; RSS 6,4 → 92,8 MB (pico 102 MB) |
| Mesma, sincronizar sem mudança | 0,81 s | compara hash e links das 10 000 |
| Mesma, sincronizar depois de editar 100 notas | 1,21 s | |

A sincronização com 100 notas editadas levava 4,7 s antes da migração 3: as colunas de chave estrangeira sem índice
(`assertions.superseded_by` e outras) faziam cada exclusão varrer a tabela inteira. A primeira importação levava
14,5 s antes da migração 2 (o índice de nomes apagava por uma coluna sem índice). O pico de RSS da importação grande
vem da análise do cofre inteiro mantida em memória antes da transação; importar em lotes é o próximo passo se
cofres maiores pedirem.

## RAM

Não há serviço na P1 (ver abaixo), então "em repouso" foi medido como um processo novo que só abre o banco e faz
duas buscas frias: **6,4 MB** de RSS com 10 000 unidades e **9,5 MB** com 100 000 (o processo vazio tem 2,6 MB). O
cache de páginas do SQLite fica no padrão (2 MiB); o resto do banco é cache do sistema operacional, fora do RSS. O
alvo do plano para o serviço em repouso é < 40 MB.

## O que a P1 tem e como está provado

| Critério | Prova |
|---|---|
| (1) `esperado.json` bate 100 % | `crates/know-vault/tests/corpus.rs`: 315 expectativas conferidas, cada chave do arquivo é tratada ou o teste falha; mais os invariantes (`tests/invariants.rs`), a fusão em três vias (`fusao/`) e os casos gerados (`tests/generated_cases.rs`) |
| (2) esquecer não deixa rastro | `crates/know-store/tests/forget_bytes.rs` e `crates/know-vault/tests/poison_and_forget.rs`: sentinela presente antes (controle), ausente depois em `mind.db`, `-wal` e `-shm` e no vocabulário do FTS (`fts5vocab`), WAL com 0 bytes |
| (3) nada cria `confirmed` sem a pessoa | doctests `compile_fail` em `know-core` (`epistemic`, `model`) e `know-store` (`lib`); `tests/confirmed.rs` (CHECKs do SQL, provas forjadas recusadas na leitura, todos os produtores × tipos × taints) |
| (4) recorte da web envenenado | `poison_and_forget.rs` e o corpus: `external:web`, taint `web` em toda unidade, ordem na quarentena e fora do índice, sinalizado na fila, nunca confirmado; regra derivada dele recusada |
| (5) latência e RAM | este documento |

## O que falta da P1 (não feito nesta entrega)

- **Serviço `kalango-knowd`** com socket Unix, `SO_PEERCRED` e conferência do cgroup, e a pasta do banco em
  `KALANGO_PROTECTED` no KalangoOS (fora do pedido desta etapa: só crates e CLI).
- **Importação da `memoria.json`** atual.
- **Detecção por inotify** (§8 do OBSIDIAN.md): a sincronização é por varredura; o plano de eventos
  (`sync::plan_events`, `IN_Q_OVERFLOW` → reescaneamento) existe e é testado, o observador não. Também não existe a
  restauração da versão da pessoa na janela entre a conferência e o `rename` (os bytes lidos são devolvidos para isso).
- **Seção delimitada** (`%% kalango:inicio … %%`) nas notas da pessoa (§4.3): as edições de `kalango-*` existem; a
  seção não.
- **Registro de escritas de agentes do `kalangod`** (procedência `vault:agent`): o tipo existe, a fonte não.
- **Conferir o corpus num Obsidian real** (`conferido_no_obsidian` continua `false`).
- Os crates compartilhados `kalango-procedencia` e `kalango-privacidade`: o redator e as regras de ordens escondidas
  são cópias das regras do Train e do `kalango-agente` (ver NOTICE), a mudar para lá.
