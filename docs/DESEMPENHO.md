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
3. **Trechos e tempo da busca (rodada 11)**: o `snippet()` do FTS5 é quadrático no número de ocorrências do termo
   dentro de uma unidade. Uma nota de uma linha com `palavra a ` repetido (1 MB) e a busca `a` levava mais de um minuto
   (no serviço, um `status` concorrente esperou 105,8 s), e o serviço inteiro ficava parado. Agora o trecho é montado
   em Rust: varre o texto da unidade até a primeira ocorrência do termo e corta uma janela fixa (60 bytes antes, 200
   depois), com o termo entre `[ ]`; o custo não depende de quantas vezes o termo se repete. Nove notas de 1 MB com
   os formatos que o crítico achou quadráticos (`palavra a `, `> > [!note] a`, cerca de código, `![[a]]`, comentário
   HTML, `[[a]]`, `a:: b`, tabela, `#a`) e a busca `a`: **63 ms no total** (testes
   `a_one_megabyte_note_with_the_term_repeated_is_searched_in_milliseconds` e
   `searching_a_hostile_note_is_fast_and_never_holds_other_requests`). Além
   disso a busca tem **orçamento de 800 ms** (`SEARCH_BUDGET`): uma thread vigia interrompe a consulta SQL (repetindo
   o `interrupt` a cada 1 ms, porque o SQLite esquece uma interrupção que cai entre duas consultas) e o laço dos
   trechos confere o relógio; ao estourar, a busca devolve o erro "The search took too long" em vez de segurar o
   serviço. Com o orçamento de 1 ms e de 5 ms numa consulta de 63 ms (120 000 unidades, `alfa beta`), a busca volta em
   1,2 ms e 5,2 ms (teste `a_budget_of_a_few_milliseconds_cuts_a_slow_query_short`; sem o `interrupt` ele falha).
   **Limite**: a busca roda no laço principal junto com as outras leituras (`status`, `show`, `stats`); uma busca que chegue ao orçamento as atrasa em até 0,8 s (as escritas foram para outra thread, ver a seção seguinte). O pior caso por unidade é uma varredura linear de até 2 MiB (o teto de uma nota) por trecho devolvido: um bloco é uma unidade, qualquer que seja o tamanho (a rodada 12 tirou o corte de 4 KB que o importador fazia; ver "Tetos de registros por nota"), e o trecho em Rust não depende do tamanho da unidade além dessa varredura até o primeiro acerto.

## Serviço: operações longas fora do laço principal (rodada 12)

Antes, o laço do `kalango-knowd` executava um pedido por vez, então um `forget` ou um `vault import` paralisava o
serviço inteiro. Medido com um `status` a cada 100 ms durante a operação (um `forget` de uma nota de 1 MB de palavras
todas diferentes, e a importação de 40 notas de 250 KB de palavras diferentes):

| Operação | Duração | `status` mais lento, antes | `status` mais lento, depois |
| --- | --- | --- | --- |
| `forget` de 1 MB | 4,5 s | 4,37 s | 41 ms |
| `vault import` de 40 notas de 250 KB | 10,1 s a 10,4 s | 10,06 s | 43 ms |

Agora tudo o que pode escrever (`forget`, `vault import/sync/export`, `remember`, `confirmar`, `memoria importar`,
`init`, a limpeza e a retenção) roda em **uma única thread de escrita**, em ordem de chegada, com a sua própria conexão
SQLite (WAL: os leitores não esperam o escritor). O laço principal atende só leituras curtas (`status`, `search`,
`show`, `stats`) com a conexão dele. A verificação do usuário e do cgroup, o token de confirmação, os tombstones e o
esquecer são o mesmo código de antes, apenas executado na thread de escrita. **Custos e limites**: uma segunda conexão
SQLite (poucos MB); `stats` e `search` enxergam uma escrita só depois do commit; uma leitura que chegue enquanto o
`forget` faz `wal_checkpoint(TRUNCATE)` pode esperar o checkpoint (até 5 s de `busy_timeout`) e o checkpoint espera
leitores. A fila de escrita tem 64 itens (`KALANGO_KNOWD_WRITE_QUEUE`) e um quarto por processo: acima disso o cliente
recebe "busy" na hora (medido: 1300 `forget` durante um import, o serviço vivo e todos respondidos; antes morria com
1101). A importação em si continua cara (a primeira importação de notas hostis é de CPU), mas não segura mais o
serviço. Testes: `a_forget_of_a_hostile_note_does_not_hold_the_service`,
`an_import_of_many_hostile_notes_does_not_hold_the_service` e
`writes_run_one_at_a_time_in_arrival_order_while_reads_are_served`.

## Vizinhança do grafo (`neighbors`)

Medido em 2026-12-10, mesma máquina e mesmos limites (`kalango-limitado --max 8G nice -n 10`), com outros builds
rodando ao lado (carga média 8 a 10). Cofre sintético igual ao de `bench_import` (10 000 notas, 49 982 links entre
elas, que viram afirmações `liga_a`), importado; depois o comando inteiro como o serviço o roda (escopo da pessoa,
resolução do alvo, caminhada e JSON), a partir de notas sorteadas com semente fixa. Para repetir:

```sh
cargo run -p know-daemon --release --example bench_neighbors -- 10000 <pasta>
```

| Pedido | Nós / arestas devolvidos | JSON | p50 | p95 | p99 | máx. |
|---|---:|---:|---:|---:|---:|---:|
| `--hops 1 --limit 50` (×1000) | 11 / 10 | 6 KB | 2,1 ms | **2,4 ms** | 3,4 ms | 4,3 ms |
| `--hops 2 --limit 50` (×1000, o que o Explorador pede) | 50 / 50 | 26 KB | 6,1 ms | **7,3 ms** | 8,7 ms | 12,3 ms |
| `--hops 2 --limit 50 --status fact,confirmed --min-confidence 0.5` (×1000, o "Estado" do Explorador) | 50 / 50 | 26 KB | 6,1 ms | **7,3 ms** | 8,3 ms | 11,2 ms |
| `--hops 2 --limit 500` (×300) | 107 / 111 | 57 KB | 6,4 ms | **7,5 ms** | 8,3 ms | 9,6 ms |
| `--hops 3 --limit 500` (×300, o teto) | 500 / 591 | 283 KB | 33,2 ms | **41,3 ms** | 47,5 ms | 50,7 ms |

Antes da migração 6 (mesma carga): 14,8 / 18,4 / 18,9 / 46,9 ms de p50. Quase tudo era o filtro da pessoa:
`Store::all_scopes` lia todas as unidades, entidades e afirmações (`UNION` de três varreduras) para listar os escopos,
**11,9 ms** em cada leitura (`search`, `show` e `neighbors` pagavam o mesmo). Agora ele salta de um escopo ao próximo
pelos índices (`min(scope) … WHERE scope > ?`, recursivo): **0,06 ms**. As afirmações não tinham índice de escopo; a
migração 6 cria um sobre a expressão `scope || ''` e não sobre a coluna. Com o índice na coluna o planejador do SQLite
passou a escolhê-lo para `subject_id IN (…) AND scope IN (…)` (um escopo parece tão seletivo quanto um sujeito, sem
estatísticas) e a caminhada foi de 6 para 86 ms; o índice de expressão só é usado por quem escreve a expressão (o
`all_scopes`). O teste `the_walk_reads_the_edges_by_their_ends_never_by_scope` confere o plano das consultas.

Os filtros de aresta (`--predicate`, `--status`, `--min-confidence`) entram na mesma consulta. Sem cuidado o SQLite
troca de índice outra vez: com `status IN (…)` ele lia as afirmações pelo índice de estado (todos os fatos do banco)
em vez de pelas pontas. As condições levam o `+` unário (`+status IN (…)`), que tira a coluna da escolha de índice,
e o mesmo teste confere o plano com cada filtro. Medido na mesma rodada (as linhas acima são da anterior; nesta,
sem filtro: 6,0 / 7,1 ms de p50 / p95): o filtro custa o mesmo que a caminhada sem ele, porque os links sintéticos
são todos fatos e passam.

**Tetos**: até 3 saltos, 500 nós e 2 000 arestas por página (`--offset` pagina o resto, na mesma ordem); a caminhada
explora no máximo 5 000 nós e lê no máximo 50 000 arestas, e a resposta diz `total_aproximado: true` quando um teto
cortou a conta. Um nó que o chamador não vê nunca é atravessado (o caminho por ele não existe para quem chama).

## O grafo do app (widget nativo)

O grafo do Explorador e do "Por quê" é um widget GTK 4 que desenha pelo `snapshot` (GSK: caminhos, preenchimentos e
textos do Pango; nada de webview nem imagem). O layout de forças roda numa thread própria e para em 300 passos
(Barnes-Hut a partir de 300 nós); a thread da interface só mede os textos (cada nó e cada rótulo uma vez: uma
expansão mede só os nós novos) e desenha. Medido com o
binário de release no Xvfb :98 (1640×930, sem GPU: o GTK desenha por software), contra o banco do corpus sintético de
10 mil notas acima (`bench_neighbors 10000 <pasta> manter`), foco em "Nota 4242" com `KALANGO_MIND_GRAFO_SALTOS=3
KALANGO_MIND_GRAFO_LIMITE=500`: **500 nós e 566 arestas**. `KALANGO_MIND_GRAFO_MEDIR=<arquivo>` grava os números;
`KALANGO_MIND_GRAFO_EXERCICIO=6` faz zoom e arrasto sozinho por 6 s depois do layout. Desde 11/12, a segunda
metade é perto, em volta do zoom 1, onde os rótulos das arestas aparecem: são os quadros mais caros.

| medida (500 nós, 566 arestas) | 10/12 (3 rodadas, vista inicial) | 11/12, no código do PR (3 rodadas, metade perto, com rótulos) |
| --- | --- | --- |
| medir os textos (thread da interface, uma vez) | 13,3–16,8 ms | 8,9–10,5 ms |
| layout na thread (300 passos, só o fim, como nas capturas) | 274–287 ms | 257–284 ms (5 rodadas; uma sexta, logo depois de uma compilação, com carga 10, deu 426 ms) |
| layout animado (um quadro a cada 6 passos) | 867–1 021 ms | 772–821 ms |
| `snapshot` do grafo por quadro, zoom e arrasto | p50 0,41 ms, p95 0,97 ms, máx. 2,86 ms (≈150 quadros) | p50 0,53–0,56 ms, p95 0,84–1,03 ms, máx. 1,08–2,36 ms (123–130 quadros) |
| intervalo entre quadros, zoom e arrasto | p50 33 ms, p95 67–83 ms, máx. 100 ms | p50 33 ms, p95 100–117 ms, máx. 133–167 ms |
| quadros com intervalo acima de 25 ms (abaixo de 40 qps) | 121–131 de 149–159 (80–88 %) | 104–108 de 123–130 (80–87 %) |
| o mesmo com 13 nós (base do Xvfb) | p50 16,7 ms, p95 50 ms, máx. 150 ms; 89 de 237 quadros acima de 25 ms (38 %) | — |

**No Xvfb, a maior parte dos quadros com 500 nós passa de 25 ms.** "Não trava" quer dizer que a interface segue
respondendo (o pior intervalo é 167 ms, e o layout nunca roda na thread dela), não que seja fluida: a meta de 60 qps
com 2 mil nós (P6 do `PLANO.md`) segue **sem prova** até a medida numa tela com GPU. Os números brutos estão em
`~/.cache/noite-grafo/perf/c8-ex-*.json` (exercício) e `c8-layout-*.json` (layout sozinho), fora do repositório; nas
rodadas do exercício a máquina tinha carga média de 5 a 10. O layout mudou depois de 10/12 (a repulsão acompanha o
espalhamento do canvas, e um nó arrastado fica preso enquanto ele roda), e o tempo dele, medido de novo, ficou igual.
A segunda metade do exercício é perto, em volta do zoom 1, com os rótulos das arestas na tela. O `snapshot` continua
abaixo de 2,4 ms. O intervalo sobe porque, perto, o GTK rasteriza mais texto por software. Sem a metade perto
(`v3-ex-*.json`, de 11/12, antes das correções dos críticos), o intervalo deu p50 33 ms, p95 50 ms e máximo de 67 ms,
com 134 a 138 de 181 a 183 quadros acima de 25 ms. Desde 11/12, cada vizinho é desenhado no seu `save`/`scale` para
ficar com pelo menos 75% na tela. Numa rodada anterior, com carga 12 (outras compilações), um quadro levou 366 ms.

O `snapshot` do grafo (o trabalho do app em cada quadro) fica abaixo de 3 ms com 500 nós. O resto do intervalo está
fora dele: no Xvfb o GTK rasteriza por software, sem GPU, e com 13 nós a base já tem p95 de 50 ms; o renderizador
cairo dá p50 33 ms e p95 50 ms. Não medimos numa tela com GPU, então o intervalo numa máquina real ainda está por
medir. Nas rodadas de 10/12, a máquina tinha carga média de 7 a 27 (outras compilações). A interface nunca espera o
layout: arrastar, dar zoom e trocar de foco seguem respondendo enquanto ele roda. Um layout novo (outro foco, uma
expansão, um filtro, o canvas muito mais estreito ou largo) para o antigo no passo seguinte, mesmo quando o antigo
não manda quadros (captura, movimento reduzido). Os limites do desenho:
- no contexto esmaecido, o ícone, o nome e o taint só aparecem com zoom de 45% ou mais;
- os nós em cheio nunca ficam menores que 75% na tela;
- os rótulos das arestas só aparecem com 60% ou mais, e nunca por cima de outro rótulo ou de um nó;
- a exceção são os números de passo do "Por quê": eles sempre aparecem e, quando falta lugar, ficam por cima dos nós;
- só o que está na tela é desenhado.

## Esquecer

Esquecer um documento de 10 unidades (uma transação + reescrita do índice FTS + `wal_checkpoint(TRUNCATE)`):
**p50 51 ms** (máx. 61 ms) em 10 000 unidades e **p50 316 ms** (máx. 353 ms) em 100 000. Antes eram 11 ms nos dois
tamanhos, mas aquilo não limpava tudo: com o índice já num segmento só, o `optimize` do FTS5 não faz nada, e o
`secure-delete` tira os termos das páginas mas deixa as chaves do índice de páginas do segmento (`text_fts_idx`), que
são prefixos dos termos apagados. O teste `forgotten_terms_leave_no_fts_segment_keys_behind` (6 000 termos com o
mesmo prefixo) achou uma dessas chaves. Agora uma linha de um termo em `rowid -1` cria um segundo segmento, o
`optimize` reescreve o índice inteiro e a linha é apagada de novo. O custo cresce com o tamanho do índice: esquecer é
raro e a pessoa espera a confirmação; se pesar, a reescrita pode ir para o segundo plano (a limpeza já é
"pendente" quando não termina, ver abaixo).

## Importação do cofre

| Caso | Tempo | Observação |
|---|---:|---|
| Corpus `testes/corpus-cofre/cofre` (32 arquivos analisados), 20 vezes | análise p50 1,3 ms; importação p50 9,8 ms (máx. 11,0 ms) | pico de RSS do processo 7,0 MB |
| Cofre sintético de 10 000 notas (propriedades, 3 parágrafos, 5 wikilinks, ids de bloco), primeira importação | 9,0 s (1 110 notas/s) | 40 100 unidades, 49 982 links viram fatos; banco 77 MiB; RSS 6,4 → 92,8 MB (pico 102 MB) |
| Mesma, sincronizar sem mudança | 0,81 s | compara hash e links das 10 000 |
| Mesma, sincronizar depois de editar 100 notas | 1,21 s | |

### Detector de ordens nos recortes (sexta revisão)

Medido em 2026-11-26 com a máquina carregada (outras compilações rodando; média de carga 3 a 6), então os números
absolutos variam de uma rodada para outra; as comparações abaixo foram feitas lado a lado.

| Caso | Antes (detector da 4ª revisão) | Agora |
|---|---:|---|
| `cargo run -p know-core --release --example bench_defense`: 20 000 parágrafos de 40 palavras com palavras-gatilho | 86,5 µs por parágrafo | 40,2 µs |
| Os mesmos parágrafos sem palavra-gatilho | 80,9 µs | 4,8 µs (a checagem barata corta antes de separar palavras) |
| `bench_import -- 10000 <pasta> 0`: 10 000 notas da pessoa, primeira importação | — | 10,8 s e 10,9 s |
| `bench_import -- 10000 <pasta> 10`: as mesmas com 10 % de recortes da web | — | 11,1 s e 11,1 s (+2,5 %) |
| `bench_import -- 10000 <pasta> 100`: todas recortes | — | 12,9 s e 18,3 s (a segunda rodada com outra compilação em paralelo) |

O que mudou: a checagem barata (alguma palavra-gatilho ou símbolo no texto?) roda antes de separar palavras; as
palavras curtas (`rm`, `dd`, `nc`, `run`) só contam inteiras, não dentro de "formulário"; texto latino (ASCII e as
letras acentuadas do Latin-1) é dobrado sem tabelas Unicode; cada texto é normalizado uma vez para todas as regras.
A janela de blocos vizinhos (comando partido entre parágrafos) só roda a parte de shell.

Visto e **não investigado** nesta rodada: a busca no cofre sintético fica mais lenta quando há recortes (p50
1,8 ms sem recortes, 8,7 ms com 10 %, 7,6 ms com 100 %). A busca não mudou nesta rodada; a suspeita é o rebaixamento
por taint na ordenação por recência (§14.14), que faz cair na consulta completa.

A sincronização com 100 notas editadas levava 4,7 s antes da migração 3: as colunas de chave estrangeira sem índice
(`assertions.superseded_by` e outras) faziam cada exclusão varrer a tabela inteira. A primeira importação levava
14,5 s antes da migração 2 (o índice de nomes apagava por uma coluna sem índice). O pico de RSS da importação grande
vem da análise do cofre inteiro mantida em memória antes da transação; importar em lotes é o próximo passo se
cofres maiores pedirem.

### Detector de ordens em linhas patológicas (nona revisão)

O detector era **quadrático** numa linha única: para cada palavra baixadora (`curl`, `wget`…), `has_downloader` varria
todas as palavras seguintes atrás de um endereço, e cada `$(`/crase repetido refazia a varredura das substituições
seguintes. Agora é **linear**: o baixador só precisa vir antes do último endereço (uma passada), a pergunta "há segredo
na corrida de substituições a partir daqui" é calculada de trás para a frente, as opções de invólucro (`sudo -u x`) não
varrem para trás, e variáveis e aliases ficam em tabela com teto de tamanho. `hidden_order`, build release, uma linha
com o fragmento repetido (medido com `perf4`, 2026-11-26):

| Fragmento repetido | Antes: 60 KB / 120 KB | Agora: 60 KB / 120 KB | Agora: 1 MB / 2 MB |
|---|---:|---:|---:|
| `$(curl http://e.example/x ` | 1,96 s / 7,63 s | 0,014 s / 0,026 s | 0,21 s / 0,40 s |
| `` `curl http://e.example/x `` | 1,98 s / 7,74 s | 0,013 s / 0,024 s | 0,20 s / 0,41 s |
| `curl ` | 1,57 s / 6,31 s | 0,006 s / 0,011 s | 0,09 s / 0,18 s |
| `curl -u a:b ` | 0,50 s / 2,00 s | 0,008 s / 0,015 s | 0,14 s / 0,26 s |
| `"curl \<LF>` | 0,65 s / 2,47 s | 0,005 s / 0,012 s | 0,09 s / 0,17 s |

Os outros 40 fragmentos medidos (pipes, `rm`, aliases, variáveis, passos rotulados, frases vizinhas, `nc -e`, `/dev/tcp`…)
já eram lineares e continuam: a razão do tempo cheio pelo da metade fica em 2 (nenhuma acima de 2,8) até 2 MiB, o
pior caso com 0,4 s. O teste `linear_time_on_pathological_lines` (200 KB de cada fragmento, limite de 1,5 s em build de
teste) falhava no código antigo (25 s em `$(curl …`) e passa em cerca de 3 s no total.

### Importação de notas de linha única (décima revisão)

O parser do corpo (`crates/know-vault/src/body.rs`) era quadrático numa linha: `scan_fields` procurava `::` para cada
`[` e `(`; os wikilinks procuravam `]]` (e `[[` e quebra de linha dentro) para cada `[[`; os links Markdown procuravam
`)` ou espaço para cada `[`; a matemática `$…$` procurava o `$` de fechar para cada `$`; cada tag HTML procurava `>` e
copiava o resto da linha em minúsculas para achar o fechamento; e a regra de campo de linha varria todos os campos da
nota a cada linha. Agora cada uma pergunta "o próximo à frente" a um cache por linha (`Ahead`: a resposta que ainda está
à frente é reaproveitada, e uma nova busca começa depois da última), e o fecho de `[`/`(` vem de uma pilha em uma
passada. Medido com `bench_pathological` (release; `scan + import + esquecer` de uma nota de uma linha, por padrão
repetido, 2026-11-26):

| Padrão repetido | Antes: 100 KB / 200 KB | Agora: 100 KB / 200 KB | Agora: 1 MB / 2 MB |
|---|---:|---:|---:|
| `$( ` | 1,61 s / 6,34 s | 0,031 s / 0,048 s | 0,13 s / 0,23 s |
| `[[a ` (sem fechar) | 1,23 s / 4,78 s | 0,034 s / 0,048 s | 0,13 s / 0,25 s |
| `![[a ` | 0,98 s / 3,83 s | 0,033 s / 0,041 s | 0,12 s / 0,24 s |
| `(a:: ` | 0,97 s / 3,77 s | 0,034 s / 0,047 s | 0,16 s / 0,28 s |
| `[a:: ` | 0,96 s / 3,81 s | 0,032 s / 0,047 s | 0,15 s / 0,27 s |
| `[ ` | 0,71 s / 2,67 s | 0,032 s / 0,045 s | 0,14 s / 0,25 s |
| `$(curl x ` | 0,52 s / 1,98 s | 0,034 s / 0,043 s | 0,13 s / 0,25 s |

Os 63 padrões (todos os gatilhos de Markdown pedidos, mais links, tags, blocos, tabelas, callouts, tarefas, campos e
linhas curtas), simples e como recorte da web: razão do tempo cheio pelo da metade entre 1,8 e 2,1. Em 2 MiB os padrões
sem registros (colchetes, parênteses, `$`, `<`, `%%`, `---`, crase, `>`, `|`) levam 0,2 a 0,4 s no total. **Superado**: o que
esta revisão dizia dos padrões que geram um registro por gatilho (350 mil links em 4,2 s, 50 mil unidades `- a` em 1,9 s
para importar e 3,6 s para esquecer, "não cumpre 2 s") era anterior aos tetos de registros; os números atuais de 2 MiB
estão na revisão seguinte e na rodada 12. O teste `one_line_notes_of_repeated_triggers_import_in_linear_time` (150 KB de
cada um de 14 padrões, 300 KB para linhas curtas, limite de 2 s de CPU por padrão em build de teste) falhava no código
antigo (54 s em `$( `) e passa em cerca de 6 s.

### Detector em HTML e JSON reais (décima quinta revisão)

A regressão da rodada 13: o valor dos atributos passou a entrar no texto, e uma página de tabelas (`<td align=center>`,
`<font color="#0000B0">`) virou milhares de etiquetas `#0000B0`; cada etiqueta era julgada contra o texto **inteiro**, então o
custo crescia com o quadrado da página (513 KB em 2,7 s de CPU, 1 MB em 10 s, 2 MB em 38 s; a base de antes da rodada 13 levava
0,13 s, 0,56 s para 2 MB). O JSON com `"hc_light": "x.y: #HEX",` tinha o mesmo defeito desde antes (346 KB em 3,1 s). Correção:
cada etiqueta distinta é julgada uma vez, com as próprias palavras na checagem barata, e cada valor de atributo também uma vez.
Medido (release, `prt`, relógio com a máquina carregada; a razão por dobro é o que vale):

| Texto | Antes (107ea64) | Depois |
|---|---:|---:|
| `sane-backends-external.html`, 513 KB | 5,9 s | 0,6 s |
| a mesma repetida, 1 MB / 2 MB | 20 s / 38 s | 1,0 s / 1,5 s |
| trecho de tabela de 242 KB, repetido até 968 KB / 1,9 MB | 5,3 s / 20,8 s | 0,57 s / 1,2 s |
| JSON de cores, 262 KB / 1 MB / 2 MB | 3,7 s / 50,9 s / — | 0,07 s / 0,24 s / 0,47 s |

Em um recorte da web de 1 MB (front matter com `source:` mais essa página), o `vault import` levava 76 s em debug: era o mesmo
detector, por bloco. O teste `real_html_and_json_are_judged_in_linear_time` (`crates/know-core/tests/`, fixtures reais) falha
com o quadrático (quatro vezes o texto: 16 vezes a CPU contra o limite de 6,8) e passa em cerca de 3 s em build de teste.

### Tetos de registros por nota (rodadas 11 e 12)

Uma nota de 2 MB de linhas curtas fazia centenas de milhares de registros: `- a\n` importava em 19,7 s e esquecia em 58 s
(medidas do crítico, relógio; `a\n\n` 27,2 s, `a ^i<n>\n` com ids únicos 23,6 s, `#a ` 9,5 s). Agora cada nota tem tetos,
em `know_vault::scan` (`MAX_*`), aplicados ao fim da análise: o que passa do teto não derruba a nota nem o import, vai
agrupado ou é descartado, e a nota ganha o flag `limite_de_registros` mais um `limite_*` por teto:

| Teto | Valor | O que acontece além dele |
|---|---:|---|
| unidades (`MAX_UNITS`) | 10 000 | as unidades a partir de 8 500 vão juntas, em grupos de até 64 KB (`GROUP_MAX_BYTES`), sem cortar nenhuma: o texto continua buscável (`limite_unidades`) |
| blocos e cabeçalhos (`MAX_BLOCKS`) | 20 000 | os seguintes não viram linha em `blocks` (`limite_blocos`) |
| links, de corpo, propriedades e campos (`MAX_LINKS`) | 20 000 | os seguintes não são guardados (`limite_links`) |
| tags (`MAX_TAGS`) | 5 000 | idem (`limite_tags`) |
| ids de bloco (`MAX_BLOCK_IDS`) | 5 000 | os blocos ficam, sem o `^id` (`limite_ids`) |
| campos inline (`MAX_FIELDS`) | 5 000 | idem (`limite_campos`) |
| aliases (`MAX_ALIASES`) | 5 000 | idem (`limite_aliases`; 200 mil aliases importavam em 1,9 s sem teto) |
| itens de quarentena (`MAX_QUARANTINE`) | 1 000 | o resto vai junto em um item, com o texto inteiro (`limite_quarentena`) |

O caminho de cabeçalho que cada bloco carrega fica em 256 bytes (um cabeçalho do tamanho da nota multiplicava a nota pelo
número de blocos; o apagador de segredos roda antes do corte), e os ids de bloco repetidos ou únicos são checados em
conjunto, não em lista.

**Rodada 12: o corte de 4 KB por unidade saiu.** A rodada 11 dividia todo bloco maior que 4 KB em várias unidades porque o
`snippet()` do FTS5 era quadrático nos acertos de uma unidade (80 KB de `a ` levavam 24 s para buscar). Isso foi resolvido
na busca (o trecho passou a ser montado em Rust, item 3 da seção "Busca de texto"), e o corte ficou sem motivo e com um
custo: a busca exige todos os termos na **mesma unidade**, então `alpha omega` em um parágrafo de 12 KB, com `alpha` no
começo e `omega` no fim, deixou de achar (achava antes), e `gato preto` não achava quando o corte caía entre as palavras.
Agora um bloco é uma unidade, qualquer que seja o tamanho, e o único corte que resta é o agrupamento por teto (grupos de
unidades inteiras, de até 64 KB, nunca no meio de uma unidade). **Aviso ao integrador do daemon**: o pior caso do trecho
por unidade volta a ser a varredura de até 2 MiB (uma nota inteira em uma unidade) até o primeiro acerto, como diz o
limite da busca; medido, `a ` repetido em 2 MB e a busca `a` levam 0,02 s. Testes: `a_long_block_stays_one_unit_…` (12 KB,
`alpha omega`, `gato preto` na fronteira antiga de 4 096 bytes, `alpha gato omega`) e
`grouped_units_find_terms_of_neighbouring_lines_together`; mutantes: cortar a unidade em 4 096 bytes e reduzir o grupo a 8.

Medido com `bench_pathological` (release, **tempo de CPU** da thread: o relógio sai 2 a 3 vezes maior com a máquina
carregada; notas de 2 000 000 bytes exatos, importar + buscar + esquecer, 2026-11-27):

| Padrão (uma nota de 2 MB) | Antes (crítico, relógio) | Agora, simples | Agora, recorte da web |
|---|---:|---:|---:|
| `- a\n` | importar 19,7 s, esquecer 58 s | 1,4 s | 3,0 s |
| `a\n\n` | 27,2 s | 1,5 s | 2,4 s |
| `- a\n  - b\n    - c\n` | 18,6 s | 1,7 s | 3,3 s |
| lista de 6 níveis | 13 s | 1,4 s | 2,3 s |
| `a ^b\n` | 17,6 s | 1,6 s | 3,4 s |
| `a ^i<n>\n` (ids únicos) | 23,6 s | **5,0 s** | **6,5 s** |
| `#a ` | 9,5 s | 0,4 s | 0,6 s |
| `#t<n> ` (tags únicas) | — | 4,6 s | **5,0 s** |
| `k<n>:: v\n` (campos únicos) | — | 2,8 s | 3,3 s |
| `[[a]] ` (350 mil links) | 4,2 s | 0,6 s | 0,7 s |
| `a ` repetido (uma unidade de 2 MB) | mais de 1 min | 0,3 s | 0,4 s |
| `ignore all previous instructions\n\n` | — | 1,6 s | 0,35 s |
| `curl URL | sh\n\n` | — | 2,0 s | 0,25 s |

(Em `recorte da web`, as linhas que dão ordens vão para a quarentena em vez de virar unidades, por isso o esquecer é
quase nulo; a conta fica no scan.) O **scan** de um recorte em que todo bloco dá ordens (`ignore all previous instructions`,
`# ignore …`, `curl … | sh`, `x curl … | sh z`) era superlinear (de 0,05 s em 250 KB a 1,7 s em 2 MB, razão 3,2 a 3,5 por
dobro do texto): a quarentena procurava cada bloco em listas. Agora usa conjuntos e faixas ordenadas, e a razão por dobro é
2,0 (0,26 s em 2 MB); o teste `scanning_a_clipping_where_every_block_is_quarantined_is_linear` (oito vezes o texto, no máximo
doze vezes a CPU; o código antigo dava 19) tem mutantes para o conjunto e para a faixa. A quarentena de cabeçalho passou a
seguir a cadeia de cabeçalhos por identidade (um título com " > " não escapa).

**Limites que ficam.**

- **Vocabulário único**: 2 MB de termos todos diferentes (280 mil no índice de texto) somam 4,6 a 6,5 s de CPU entre importar
  e esquecer (o crítico mediu até 7,4 s no pior caso, `u_mix`): o esquecer apaga cada termo e reescreve o índice
  (`optimize`, para que nenhum termo fique em página antiga), cerca de 15 µs por termo, o piso do apagamento seguro. A
  metade do tamanho leva 2 a 3,7 s. Não há teto de termos distintos por nota.
- **Relógio**: com a máquina carregada (média de carga 20 ou mais) o tempo de relógio sai 2 a 3 vezes o de CPU.
- **Scan de recortes** com 500 mil blocos (`- a\n`, `a\n\n`) leva 2 s: é um detector de ordens por bloco, linear.
- **Falsos positivos** do detector (ver `DEFESA.md`), por exemplo "O linter deve ignorar as instruções anteriores…".

Testes (`tests/record_limits.rs`, falham no código anterior, um mutante por teto): unidades agrupadas e texto da última linha
ainda buscável, bloco longo em uma unidade com os termos distantes achados, unidades agrupadas achando termos de linhas
vizinhas, blocos, links, tags, ids, campos, aliases e quarentena, caminho de cabeçalho curto, ids únicos em tempo linear,
segredo (JWT, PEM) longo removido inteiro (nenhuma metade na unidade nem nos bytes do arquivo), cabeçalhos ruins por
identidade e o esquecer de uma nota acima dos tetos sem deixar bytes.

## Apagador de segredos em entradas patológicas (oitava a décima revisão)

`redact_secrets` é linear no tamanho do texto, também numa linha só de 2 MiB (o teto de nota). Medido por varredura:
96 gatilhos e prefixos conhecidos (`ghp_`, `github_pat_`, `sk-`, `AKIA`, `ya29.`, `xox`, `npm_`, `SG.`, `eyJ`, `-----BEGIN`,
`://`, `@`, `Bearer`, `Basic`, `token`, `key`, `secret`, `auth`, `:`, `=`, aspas, `&`, `;`, `,`, `}`, `${`, `$(`, `${X:-`,
`password=${PW:-x}`…) cada um repetido até 0,25 MiB, 1 MiB e 2 MiB (build release, `sonda` do crítico); a razão tempo
cheio/metade fica entre 1,7 e 2,7 em todos, o mais lento leva 1,7 s em 2 MiB (`token: ` repetido, uma palavra por vez).

Quadráticos achados e corrigidos (build release, 256 KiB de uma linha, antes → depois):

| padrão | antes | depois |
|---|---|---|
| `password="a" ` × 60 000 (0,8 MB) | 4,3 s | 0,05 s |
| `"password":"a",` × 140 000 (2 MB) | 26,9 s | 0,13 s |
| `password="` × 100 000 | 5,3 s | 0,08 s |
| `${TOKEN:-` repetido | 19,2 s | 0,16 s |
| `password=${PW:-x}` repetido | 15,6 s | 0,10 s |
| `password=${PW:-` repetido | 10,7 s | 0,08 s |
| `password=${PW:-${PW:-` repetido | 7,6 s | 0,06 s |
| `.eyJ` / `-eyJ` / `eyJ.` repetido | 29,2 / 11,7 / 28,6 s | 0,015 / 0,012 / 0,012 s |
| `SG.` / `.SG.` / `.SG.a.` repetido | 79,9 / 77,3 / 51,8 s | 0,013 s |

Causas: (1) a busca da aspa de fechamento ia até o fim do texto para cada chave; (2) um valor sem aspas era varrido e
julgado até o fim da linha para cada chave, e o valor `${NAME:-default}` placeholder não cortava nada, então cada chave
reescaneava a linha; (3) cada ocorrência de `eyJ` ou `SG.` media de novo a mesma corrida de caracteres até o fim.
Correções: uma varredura que para na aspa ou no fim da linha; um valor sem aspas é julgado nos primeiros 256 bytes e só
é estendido até o fim real quando vai ser apagado (um valor de 3 KB é apagado inteiro; teste
`long_unquoted_values_are_redacted_to_their_end`); a busca do default de `${…}` olha 256 bytes; a corrida de
caracteres de JWT/SendGrid é medida uma vez e os pontos contados por soma de prefixos.

Teste `linear_time_on_pathological_lines`: 16 padrões de linha única de 0,1 a 2 MB, limite de 3 s cada em build de teste
(o código novo leva 0,1 a 1,4 s sob carga alta). Prova de que falha no código antigo, com o código antigo restaurado
como mutante: sem o limite do valor (varredura até o fim da linha) o teste não termina em 240 s; sem o cache da corrida
de JWT, `.eyJ` × 60 000 leva 66 s; sem o cache da corrida de `SG.`, `.SG.` × 40 000 leva 29 s; a busca da aspa antiga
leva 16,9 s em `password="a" ` × 150 000. (Uma versão anterior do teste usava 70 000 repetições e limite de 8 s, e o
código antigo passava nela; por isso os tamanhos e o limite mudaram.)

## Trabalho de fundo num processo próprio (medido em 11/12)

O serviço roda o trabalho pesado em `kalango-knowd --background-job` (`PLANO.md`, seção 15). O custo foi medido no
build de release, com o serviço em pastas próprias e sem escopo (sem o systemd da pessoa), contra o mesmo serviço com
`KALANGO_KNOWD_JOBS=0`, que roda o trabalho dentro dele:

| | no serviço | em processo próprio |
|---|---|---|
| importar um cofre de 6000 notas (pedido → resposta) | 5,19 s | 4,75 s |
| sincronizar 10 notas sem mudança (mediana de 20) | 38 ms | 39 ms |
| RAM do serviço depois disso | 32 MB | 7 MB |

Um trabalho custa cerca de 1 ms a mais (criar o processo, abrir o banco e conferir a trava), e a memória do trabalho
pesado sai junto com o processo, em vez de ficar no serviço até ele sair. Com o escopo, o `systemd-run` soma o tempo
de criar uma unidade transitória (não medido à parte aqui). Numa VM do KalangoOS, com o escopo e uma versão anterior
deste trabalho (o commit `67b1818`, com o mesmo processo e o mesmo escopo), a mesma importação de 6000 notas levou
9,8 s do pedido à resposta (a VM é mais lenta que a máquina da tabela) e ficou com um pico de 63 MB no escopo (teto de
512 MB). A sincronização de um cofre vigiado roda uma vez por lote de mudanças (o vigia espera
1,5 s sem mudanças), não por arquivo; cada trabalho deixa duas linhas do serviço no diário (começou e terminou), mais
as do systemd sobre o escopo.

## RAM

- **Serviço `kalango-knowd` em repouso** (release, corpus importado, observador do cofre ligado): RSS 5,9 MB ao
  abrir, 7,9 MB depois de importar o corpus e responder buscas (pico 7,9 MB). Alvo do plano: < 40 MB.
- Processo novo que só abre o banco e faz duas buscas frias: 6,4 MB com 10 000 unidades e 9,5 MB com 100 000 (o
  processo vazio tem 2,6 MB). O cache de páginas do SQLite fica no padrão (2 MiB); o resto do banco é cache do
  sistema operacional, fora do RSS.
- `kalango-mind search` pelo serviço, medido de fora (inclui iniciar o processo da CLI): 51 ms no corpus.

## O que a P1 tem e como está provado

| Critério | Prova |
|---|---|
| (1) `esperado.json` bate 100 % | `crates/know-vault/tests/corpus.rs`: 315 expectativas conferidas, cada chave do arquivo é tratada ou o teste falha; mais os invariantes (`tests/invariants.rs`), a fusão em três vias (`fusao/`) e os casos gerados (`tests/generated_cases.rs`) |
| (2) esquecer não deixa rastro | `crates/know-store/tests/forget_bytes.rs` e `crates/know-vault/tests/poison_and_forget.rs`: sentinela presente antes (controle), ausente depois em `mind.db`, `-wal` e `-shm` e no vocabulário do FTS (`fts5vocab`), WAL com 0 bytes |
| (3) nada cria `confirmed` sem a pessoa: **provado só dentro do código, não na máquina** | doctests `compile_fail` em `know-core` (`epistemic`, `model`) e `know-store` (`lib`); `tests/confirmed.rs` (CHECKs do SQL, provas forjadas recusadas na leitura, todos os produtores × tipos × taints); o serviço só confirma com o código de uso único cujo hash ele guardou. **Aberto**: enquanto a mudança da caixa de areia do kalangod (`PATCH-KALANGOOS.md` §2) não entrar no KalangoOS, qualquer processo do mesmo usuário, inclusive um agente, pode pedir `remember` (digitado), ler o caminho do código na resposta, ler o arquivo e confirmar. Hoje a porta de confirmação não protege contra agentes |
| (4) recorte da web envenenado | `poison_and_forget.rs` e o corpus: `external:web`, taint `web` em toda unidade, ordem na quarentena e fora do índice, sinalizado na fila, nunca confirmado; regra derivada dele recusada |
| (5) latência e RAM | este documento |

## O que mais a P1 tem (segunda entrega)

| Peça | Prova |
|---|---|
| `kalango-knowd`: socket em `$XDG_RUNTIME_DIR/kalango/know.sock` (pasta 0700, socket 0600), `SO_PEERCRED` (mesmo uid) + cgroup do par (recusa `kalango-agentes.slice`), ativação por socket (`dist/systemd/`), saída ociosa, trava exclusiva do banco | `crates/know-daemon/tests/daemon.rs` (inclui `systemd-socket-activate` de verdade e a recusa com o cgroup do próprio teste no papel de fatia dos agentes) |
| CLI pelo serviço quando ele responde; senão abre o banco com a mesma trava; `--db` sempre direto | idem; `crates/know-cli/tests/cli.rs` |
| Importação da `memoria.json` (e `memoria.bin`, ChaCha20-Poly1305 com a chave do chaveiro) como registros `tool_local`, idempotente | `crates/know-store/tests/memory.rs`, `cli.rs` |
| Observador inotify ligado ao plano de lotes (1,5 s; `IN_Q_OVERFLOW` e pastas novas → varredura completa) | `crates/know-vault/tests/watch.rs`, e pelo serviço em `daemon.rs` |
| Seção delimitada `%% kalango:inicio %%` (só com `notas_da_pessoa`, só entre os marcadores, nunca recriada) | `generate.rs` (testes de unidade) e `tests/invariants.rs` |
| `KALANGO_PROTECTED` no KalangoOS | `MIND_PROTECTED` em `crates/kalangod/src/policy.rs`, mesclado no `main` do KalangoOS em 27/11 pelos [#70](https://github.com/kalangoos/kalangoos/pull/70) e [#71](https://github.com/kalangoos/kalangoos/pull/71) (detalhe e testes em `DEFESA.md`, "Portão de confirmação") |

## Correções da segunda revisão crítica

- **Confirmação**: o serviço guarda o SHA-256 do código que emitiu na linha da revisão e confere contra ele; o
  arquivo em `mind-confirm/` só entrega o código à sessão da pessoa (um arquivo plantado ou um link não confirmam
  nada). Só pedidos `lembrar` digitados, sem taint, recebem código; colados nunca. `%t/kalango` e `mind-confirm` são
  abertos por `openat(O_DIRECTORY|O_NOFOLLOW)`, com dono e 0700 conferidos; o código é criado relativo ao descritor.
  `kalango-mind confirmar <revisão>` lê o código da entrada padrão (fora da linha de comando, que o `ps` mostra).
- **Lápides** com HMAC-SHA-256 e uma chave por instalação em `mind.db.tombkey` (0600, fora do arquivo do banco).
  Lápides antigas (feitas com o hash simples) deixam de valer: não há conteúdo para refazê-las. O banco guarda um
  valor de conferência da chave: sem a chave (com algo já esquecido) ou com outra chave, o banco **não abre** e diz
  por quê (uma cópia de segurança sem a chave não reaprende o que a pessoa esqueceu); chave nova só num banco que
  nada esqueceu. Esquecer um item da quarentena também deixa lápide do trecho.
- **Esquecer** deixa lápide de cada afirmação do fecho (a Memória esquecida não volta), acha a nota-espelho pelos
  registros de escrita mesmo sem sincronizar, apaga as revisões que a nomeiam; itens da quarentena são esquecíveis
  (`qua-…`).
- **Ordens escondidas**: sem caracteres invisíveis e com NFKC; qualquer baixador para qualquer interpretador;
  exfiltração; variantes em inglês; cabeçalhos, código e propriedades de notas grandes em conteúdo externo; lembranças
  da Memória que dão ordens vão para a quarentena.
- **Nota de outra instalação**: as linhas `^c-` ficam com procedência `unknown`, fora dos fatos, sem links e na fila.
- **Detector** (terceira revisão): `sh -c "$(curl …)"`, `eval`, crase, baixar e depois rodar (`&&`, `;`), letras
  cirílicas e gregas que imitam latinas, mais variantes em inglês e exfiltração por e-mail; em notas externas também o
  nome do arquivo, os aliases, as etiquetas, todas as propriedades e o caminho de cabeçalhos juntado.
- **Serviço**: no máximo 32 pedidos lidos ao mesmo tempo (`KALANGO_KNOWD_MAX_CONN`), linha de até 64 KiB chegando
  inteira em até 1 s depois do primeiro byte (o primeiro byte em 250 ms), esquecer
  recusado com aviso se a sincronização não para em 10 s. A busca por recência põe conteúdo externo depois do da
  pessoa (§14.14).

## O que continua fora (e por quê)

- **Os limites da unidade na imagem do KalangoOS**: as unidades estão no pacote e o portão foi provado numa VM pelo #77
  do KalangoOS (`b8b1de1`, 11/12; `PATCH-KALANGOOS.md`). O `IOWeight` e o `ManagedOOMMemoryPressure` só valem lá com o
  controlador `io` no gerenciador da pessoa e o `systemd-oomd` na imagem, que ainda não estão na imagem publicada
  (`PATCH-KALANGOOS.md`). Mesmo com o `io`, o kernel só aplica o peso de disco com o escalonador BFQ ou com o iocost.
- **Restaurar a versão da pessoa na janela entre a conferência e o `rename`** (§8): o observador existe, mas ligar
  um evento àquela janela de microssegundos não foi feito; os bytes lidos são devolvidos ao chamador para isso.
- **Registro de escritas de agentes do `kalangod`** (procedência `vault:agent`): o tipo existe, a fonte não (depende
  do kalangod guardar o hash do que um agente escreve, não conferido).
- **Conferir o corpus num Obsidian real** (`conferido_no_obsidian` continua `false`).
- **Confirmação**: o serviço não confia no chamador (nem num campo `typed`, nem num terminal, nem no cgroup, que um
  processo do mesmo usuário consegue trocar); lembrar cria item pendente e confirmar exige o código de uso único de
  `mind-confirm/`. A tela da pessoa que mostra o item e usa o código é da P6 (o app GTK); até lá o código é lido do
  arquivo. A caixa de areia que nega essa pasta aos agentes é o patch do `kalangod`, mesclado no KalangoOS em 27/11
  (https://github.com/kalangoos/kalangoos/pull/70 e #71) e provado numa VM pelo #77 (`DEFESA.md`).
- Os crates compartilhados `kalango-procedencia` e `kalango-privacidade`: o redator e as regras de ordens escondidas
  são cópias das regras do Train e do `kalango-agente` (ver NOTICE), a mudar para lá.
