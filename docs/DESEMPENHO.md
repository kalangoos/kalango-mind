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

O grafo do Explorador e do "Por quê" é um widget GTK 4 que desenha pelo `snapshot`, sem webview e sem uma imagem do
grafo inteiro. O layout de forças roda numa thread própria e para em 300 passos (Barnes-Hut a partir de 300 nós). A
thread da interface só mede os textos (cada nó e cada rótulo uma vez; uma expansão mede só os nós novos) e desenha. A
interface nunca espera o layout: arrastar, dar zoom e trocar de foco seguem respondendo enquanto ele roda. Um layout
novo (outro foco, uma expansão, um filtro, o canvas muito mais estreito ou largo) para o antigo no passo seguinte.

Os limites do desenho são os do main. No contexto esmaecido, o ícone, o nome e o taint só aparecem com zoom de 45 % ou
mais. Os nós inteiros nunca ficam menores que 75 % na tela. Os rótulos das arestas só aparecem com 60 % ou mais, e nunca
por cima de outro rótulo ou de um nó; a exceção são os números de passo do "Por quê". Só o que está na tela é desenhado.
No main, medido no Xvfb, o layout de 500 nós levava de 257 a 287 ms sozinho na thread.

**O gargalo.** O GTK 4.14 (o do Ubuntu 24.04 e do KalangoOS) tem os renderizadores de GPU ngl (o padrão), gl e vulkan. O
desenho do main (ff2dab9, o PR #3) usava caminhos (`append_fill`/`append_stroke`) para as arestas, os anéis, os círculos
e os ícones. No banco abaixo, com 2 000 nós no ngl, o `snapshot` do main levava de 0,9 a 1,2 ms por quadro e o quadro
inteiro, de 52 a 115 ms (p50), com só 107 a 517 nós de render: o tempo estava no renderizador, e não no `snapshot`. A
explicação provável, não confirmada aqui, é que o GTK 4.14 rasteriza cada caminho na CPU, com o cairo, em todo quadro. O
`GSK_DEBUG=fallback` não separa os dois desenhos: num Xvfb próprio, com o ngl forçado e 500 nós, os dois deram cerca de
15 avisos de nós do cairo por quadro (389 em 24 quadros no main, 338 em 23 no novo, com um binário anterior deste ramo,
das 17:53). A contagem parecida sugere que eles vêm de outras partes da janela, mas isso não foi conferido.

**O desenho novo usa só o que a GPU desenha sozinha.** Nenhum caminho é desenhado num quadro:
- retângulos arredondados (um recorte arredondado sobre uma cor) para as pílulas, os círculos de tipo, os pontos de
  longe, as bases dos rótulos, o taint e o minimapa;
- bordas para os anéis contínuos (fato, confirmado);
- gradientes lineares para as linhas das arestas (abaixo);
- texturas para os anéis tracejados (hipótese, registro) e os ícones, que o cairo desenha uma vez e a GPU só copia
  (abaixo);
- glifos do Pango para os textos.

Com 2 000 nós, um quadro agora tem de 14 mil a 24 mil nós de render, contra 107 a 517 no main (a tabela do banco,
abaixo): muitos nós baratos no lugar de poucos caros.

**As linhas.** Cada linha vira faixas. Uma faixa é um gradiente de lado a lado da linha, numa caixa: transparente nas
duas pontas, a cor cheia numa largura de 1 pixel a menos que a da linha, e uma rampa de 1 pixel centrada em cada borda
da linha. A tinta de lado a lado é a largura da linha, como no traço com caminho do main. Uma linha mais fina que 1
pixel sai com 1 pixel e mais fraca na mesma proporção. Cada pedaço reto de uma aresta contínua é uma faixa. Uma curva
tem até 24 pedaços; cada um fica a menos de 1/3 de pixel da curva enquanto ela se afasta até 190 pixels da corda. Num
tracejado, cada traço é uma faixa por pedaço que ele cobre.

A caixa de uma faixa é cortada num eixo, vertical ou horizontal, nunca girada. Num experimento (não publicado) que
girava um quadro por pedaço, com 2 000 nós no ngl, o quadro levou 9,9–10,7 ms no zoom (p50), contra 7,0–7,1 ms sem
girar, e 8,8–9,3 contra 5,4–5,9 ms no arrasto perto. Foi num banco anterior, sem a leitura da figura, por isso abaixo
dos números do banco de hoje. Por que girar custa tanto não foi investigado.

Os cortes:
- **Na ponta de um traço ou da aresta**, o corte é no eixo mais próximo da direção da linha. Assim, ao longo de qualquer
  paralela à linha, o traço e a falha têm o comprimento certo, em qualquer inclinação (o teste
  `a_dash_keeps_its_gap_at_any_slant` confere a 0°, 20°, 45° e 70°). A ponta fica reta no eixo, e não perpendicular à
  linha como no traço do main: até 45° de diferença. As pontas redondas viram retas com a mesma tinta (π × largura / 8 a
  mais de cada lado, até a metade da falha, para dois traços não se sobreporem). Um tracejado cujo período cabe em menos
  de 3 pixels sai como linha contínua, mais fraca na proporção da tinta.
- **Onde dois pedaços se encontram**, os dois usam o mesmo corte, no eixo mais próximo da direção média deles. Nada é
  pintado duas vezes e nada falta de lado a lado da faixa. Contra uma junção redonda, falta a cunha do lado de fora da
  curva. Perto da junta (3 unidades em volta, linha de 1,75), falta 0,06 % da tinta de 0° para 20° e 0,57 % de 0° para
  40°. Com o corte a 45° da bissetriz, falta 3,07 % de 30° para 60° e 3,12 % de 60° para 30°. Esses são casos do teste,
  que aceita até 3,5 % neles. Num porte em Python da conta do teste, que dá esses mesmos números, o pior caso de cada
  virada (de 2 em 2 graus) foi 1,73 % numa virada de 20°, 3,12 % numa de 30°, 4,57 % numa de 40° e 6,82 % numa de 52°; o
  teste confere viradas de 40° e de 120°, mas não o pior caso das viradas acima de 30°. Entre pedaços de uma mesma
  curva, a curva vira poucos graus por junta. Uma curva tão fechada que um dos pedaços ficaria a menos de 20° do corte
  comum usa o corte de cada pedaço e estende os dois além da junta até fechar o lado de fora; ali eles se sobrepõem.
  Isso vale até uma virada de 120° numa junta. Numa virada maior, a extensão para em √3 vezes o alcance da faixa, e
  falta uma parte do lado de fora perto da junta. Pela conta (num porte em Python), nas curvas das arestas, com até 16
  arestas entre os mesmos dois nós, a maior virada numa junta é de 52° nas arestas de 5 a 1 500 pixels e de 88° nas de 1
  a 5 pixels. O teste `a_line_round_a_bend_is_inked_once_with_no_hole` confere a junta comum e a curva fechada,
  inclusive em curvas que cruzam 45° (onde o eixo de cada pedaço muda) e com o primeiro pedaço fora dos eixos.

As arestas esmaecidas ficam num grupo de opacidade por nível de esmaecimento, embaixo das inteiras (o main agrupava por
estilo). Dentro do grupo as cores são opacas: onde duas linhas de 1 pixel ou mais se cruzam, o miolo não escurece, e só
as rampas da suavização se somam. As linhas mais finas que 1 pixel (as esmaecidas, de 1,25, abaixo do zoom 0,8) saem com
1 pixel e mais fracas, e essas se somam onde se cruzam, como a suavização de um traço. Só as faixas que caem na vista,
com 60 unidades de folga, são desenhadas.

**Os anéis tracejados.** O cairo desenha cada anel uma vez, com o contorno e os traços que o main pedia ao GSK em todo
quadro: o contorno da pílula recuado meia largura, começando no lado de cima e em sentido horário, os traços da hipótese
(4 e 3, pontas retas) e os pontos do registro (1,5 e 2,5, pontas redondas). A figura fica guardada pelo tipo, o tamanho
(1/16 de pixel), a escala, a cor e o lugar dentro do pixel (1/4 de pixel), em duas gerações de até 8 MiB, e vai em
pixels inteiros. Uma vista que usa mais figuras do que cabem numa geração redesenha algumas em todo quadro (pela conta,
não medido, a escala 2 com um canvas grande no zoom 0,5 chega perto disso). A última figura de cada nó fica à parte,
para o zoom (abaixo), até 4 096 nós e mais 8 MiB, e é esquecida quando o grafo é trocado por outro (um grafo que só
cresce mantém os índices dos nós, e as figuras). Um anel feito de faixas teria um nó de gradiente por traço: pela conta,
39 a 68 numa pílula de 120 × 28.

Enquanto a vista se move (a câmera ou o layout), o anel usa a figura feita para o começo do pixel, posta no lugar exato
pelo filtro linear da GPU, e não desenha uma figura para cada novo lugar. Durante o zoom, um tamanho novo não é
desenhado: o anel usa a última figura do mesmo nó, escalada. 150 ms depois do último quadro com uma figura assim, o
grafo é redesenhado com as figuras certas. O teste `a_ring_is_drawn_once_and_stands_in_while_the_view_moves` confere que
um anel no mesmo lugar não é desenhado de novo, que, com a vista em movimento, ele usa a figura já feita no lugar exato
e que, no zoom, nenhuma figura nova é desenhada.

**Os ícones** são texturas do mesmo jeito: desenhadas uma vez por tamanho, cor e fração de pixel e postas em pixels
inteiros na escala da superfície (fracionária também), em duas gerações de até 4 MiB. Durante o zoom, um ícone usa a
última figura do mesmo ícone e da mesma cor, escalada, e sai mais borrado ou mais serrilhado até o redesenho.

**Os rótulos das arestas.** O lugar de um rótulo é escolhido contra todos os nós do grafo (numa grade de caixas de 160
unidades) e contra os rótulos das arestas que passam pela vista com 60 unidades de folga, sempre na mesma ordem (o
caminho, as arestas inteiras, as esmaecidas, e pelo índice). Um rótulo posto fora da vista ocupa o lugar dele do mesmo
jeito e só não é desenhado. Como cada rótulo é posto contra os que vieram antes na ordem, uma aresta que entra na lista
ou sai dela ao arrastar pode, em cascata, fazer aparecer ou sumir um rótulo que vem depois, mesmo longe dela. Um rótulo
também some quando passa por baixo da barra de foco ou da lista, ou quando passam de 600 as arestas com rótulo na vista
(aí só os números do "Por quê" ficam). O teste `a_word_stays_put_while_the_view_moves` confere a colocação: quando uma
aresta sai da lista, o rótulo que ela tapava aparece e os outros ficam onde estavam, e um rótulo sob a barra de foco
fica de fora.

**Como medir.** Binário de release numa tela real (`:0`, NVIDIA, X11, GTK 4.14.5), contra o banco do corpus sintético de
10 mil notas acima (`bench_neighbors 10000 <pasta> manter`), com o serviço e os dados do laboratório. Foco em "Nota
4242" com `KALANGO_MIND_GRAFO_SALTOS=3 KALANGO_MIND_GRAFO_LIMITE=500`, o que dá 500 nós e 566 arestas. O app abre uma
janela só, onde o GNOME a põe, na escala 1.

Três ajudas de medida, que só valem com `KALANGO_MIND_GRAFO_MEDIR=<arquivo>` (sem ele, o app as ignora):
- `KALANGO_MIND_GRAFO_NOS=2000` junta caminhadas de 3 saltos em volta dos nós mais distantes até ter 2 000 nós e 2 825
  arestas (no máximo 5 000 nós).
- `KALANGO_MIND_GRAFO_ESTADOS=30,15` marca 30 % dos nós e das arestas como hipótese e 15 % como registro, sempre os
  mesmos (por um hash do id). As ligações do corpus inventado são todas fatos, e um Mind de verdade tem hipóteses (o que
  o modelo infere) e registros (o que os agentes fazem): anéis e arestas tracejados, números nas hipóteses.
- `KALANGO_MIND_GRAFO_EXERCICIO=12` move a câmera sozinho por 12 s depois do layout, em quatro trechos de 3 s:
  - "arrasto": longe (a vista de abertura), com os nós esmaecidos como pontos;
  - "zoom": até 150 % e de volta, duas vezes;
  - "arrasto_perto": no zoom 1, com os rótulos das arestas;
  - "denso": no zoom 0,5, logo acima do zoom em que os nós esmaecidos perdem o nome (0,45): a vista com mais nós
    inteiros.

O arquivo guarda os números por trecho, mais a animação do layout ("layout"). Para cada quadro em que o grafo desenhou,
ficam quatro tempos:
- o intervalo pelo relógio de parede, do fim de um quadro ao fim do próximo (`intervalo_relogio_ms`, o das tabelas);
- o intervalo pelo relógio de quadros do GTK, de um tique ao próximo (`intervalo_ms`);
- o quadro inteiro na thread da interface (de `before-paint` a `after-paint`);
- o `snapshot` do grafo.

O trecho de cada quadro é decidido antes de contar o intervalo dele, e o intervalo recomeça na troca de trecho: o
primeiro quadro de um trecho não carrega a espera do anterior.

Com vsync, cada quadro espera o compositor (veja "Com vsync", abaixo). Para medir o que cada quadro custa, as rodadas
principais usam `GDK_DEBUG=no-vsync`: a janela desenha os quadros um atrás do outro, na tela, com a GPU, e o intervalo é
o tempo que cada quadro levou. Um intervalo de até 16,7 ms cabe em 60 Hz.

"Antes" é o desenho do main (ff2dab9) com as mesmas ajudas de medida. "Depois" é o binário de release deste desenho (a
árvore `crates/` 88b149e), antes de ele ser posto em cima do main atual e das últimas correções; a rodada do fim
("Depois de juntar com o main") é do binário final. As rodadas são de 11/12, das 17:59 às 18:22, com a tela
desbloqueada. A pessoa estava longe do computador (de 3 a 17 minutos sem mexer nele). Todas as janelas abriram no
monitor de 3440 × 1440 a 50 Hz, com o canvas do desenho novo entre 622 × 791 e 624 × 793 pixels (o main não grava esse
tamanho). O monitor de 1080 × 1920 a 60 Hz ficou sem medida nesta série. Em cada rodada, antes e depois rodam um logo
depois do outro. A carga média (16 threads; outras compilações e agentes rodavam) foi de 3,5 a 12,8 nas janelas sem
vsync com 2 000 nós e de 4,8 a 35 com 500 nós (acima de 14 só nas cinco últimas: o depois no ngl, o vulkan e o gl da
terceira rodada). No banco, foi de 4,8 a 35, e com vsync, de 3,0 a 7,5. Os números brutos ficam fora do repositório, em
`~/.cache/noite-grafo-gpu/medidas/`: `s-*.json` sem vsync, `sb-*.json` no banco, `w-*.json` com vsync, `v-*.json` na
série anterior com vsync, `e*b-*.json` e `f*-*.json` no teste da vista densa, `c2-*.json` na confirmação, `x2-*` na
escala 2 e `fb-*` no teste do `GSK_DEBUG=fallback`. Os dois experimentos não publicados ficam em `antigas/q7-*` (as
faixas giradas) e em `diagnostico/y-*` (os retângulos de cor).

**Na tela, sem vsync, 2 000 nós, renderizador padrão (ngl)**: intervalo p50 / p95 / p99 (ms) e a parte dos quadros acima
de 16,7 ms. Cada célula vai da menor à maior das 3 rodadas.

| trecho (ngl) | antes | depois |
|---|---|---|
| layout | 129–157 / 177–201 / 204–239; 100,0 % | 4,4–4,6 / 16,0–17,0 / 21,9–23,2; 4,5–5,3 % |
| arrasto | 112–132 / 138–148 / 141–150; 100,0 % | 5,5–6,8 / 8,6–11,1 / 10,7–14,3; 0,0 % |
| zoom | 54,4–74,1 / 101–138 / 105–160; 100,0 % | 9,2–10,7 / 15,6–18,6 / 18,6–21,1; 2,9–8,9 % |
| arrasto perto | 47,3–51,0 / 55,2–64,4 / 58,0–66,4; 100,0 % | 8,7–9,1 / 12,2–13,0 / 14,6–16,4; 0,6 % |
| denso | 83,4–88,6 / 90,0–99,1 / 93–123; 100,0 % | 12,9–15,9 / 16,9–20,7 / 19,9–23,1; 6,7–36,8 % |

Cada rodada do desenho novo, com a carga: intervalo p50 (ms) e a parte dos quadros acima de 16,7 ms.

| rodada | monitor | carga | layout | arrasto | zoom | arrasto perto | denso |
|---|---|---|---|---|---|---|---|
| 1 | 50 Hz | 3,8 | 4,5; 5,0 % | 5,5; 0,0 % | 9,2; 2,9 % | 9,1; 0,6 % | 12,9; 6,7 % |
| 2 | 50 Hz | 7,7 | 4,4; 4,5 % | 5,7; 0,0 % | 10,7; 8,9 % | 8,7; 0,6 % | 14,8; 28,2 % |
| 3 | 50 Hz | 11,2 | 4,6; 5,3 % | 6,8; 0,0 % | 9,9; 3,8 % | 8,7; 0,6 % | 15,9; 36,8 % |

O tempo de desenho de cada quadro, p50 / p95 / p99 (ms): o `snapshot` do grafo e o quadro inteiro na thread da interface
(o `snapshot` de toda a janela, o renderizador e a troca de buffers).

| trecho (ngl) | antes: snapshot | antes: quadro | depois: snapshot | depois: quadro |
|---|---|---|---|---|
| layout | 1,0–1,3 / 1,7–2,4 / 2,2–4,1 | 128–157 / 204–209 / 212–239 | 2,4–2,5 / 8,1–8,5 / 11,1–14,5 | 4,4–4,6 / 16,2–16,8 / 22,1–23,7 |
| arrasto | 0,9–1,1 / 1,4–2,2 / 1,5–2,4 | 112–132 / 138–148 / 141–150 | 2,4–2,6 / 3,5–5,1 / 5,0–6,5 | 5,5–6,8 / 8,6–11,2 / 10,5–14,3 |
| zoom | 0,9–1,7 / 1,8–3,1 / 2,7–3,9 | 54,4–74,8 / 102–141 / 125–173 | 3,0–3,8 / 6,1–7,8 / 7,7–10,0 | 9,2–10,6 / 15,5–18,5 / 18,5–20,9 |
| arrasto perto | 1,1–1,2 / 1,4–2,0 / 2,2–2,5 | 47,3–50,9 / 54,8–64,4 / 55,2–73,2 | 3,2–3,4 / 5,0–5,7 / 6,3–7,6 | 8,7–9,1 / 12,2–12,9 / 14,0–16,0 |
| denso | 1,2–1,3 / 1,6–2,2 / 2,3–2,6 | 83,2–88,5 / 89,9–99,1 / 93–123 | 4,4–5,2 / 7,0–7,8 / 8,2–10,4 | 12,8–15,7 / 16,8–20,6 / 19,8–22,9 |

O main não chega a 60 Hz em nenhum trecho: todos os quadros passam de 16,7 ms. Com o desenho novo, o intervalo p50 cai
de 5,2 a 35 vezes, conforme o trecho e a rodada. O layout, o arrasto e o arrasto perto cabem em 60 Hz em 94,7 % dos
quadros ou mais, e o zoom, em 91 % ou mais. A vista densa (zoom 0,5) passou de 16,7 ms em 6,7 % dos quadros com carga
3,8, e em 28 a 37 % com carga 7,7 a 11,2. O layout animado (do começo ao último passo na tela) termina em 0,94 a 0,96 s;
no main, em 2,5 a 2,8 s. A thread do layout espera a interface receber as posições.

**A vista densa não cabe em 60 Hz.** No zoom 0,5, com 2 000 nós, um quadro tem 23,6 mil nós de render. Desses, 16,7 mil
são gradientes, e a maior parte são traços das arestas tracejadas (nesse zoom, um traço e a falha somam 4,5 pixels): sem
elas, ficam 5,4 mil gradientes. Para achar o gargalo, o mesmo grafo foi desenhado no banco com mais ou menos arestas
tracejadas (`KALANGO_MIND_GRAFO_ESTADOS`), com o binário juntado ao main e antes das últimas correções (árvore `crates/`
0c823e9), 2 rodadas por caso, carga de 8,2 a 11,6. Vista densa, p50 (ms):

| hipóteses, registros | nós de render | gradientes | `snapshot` | arestas | nós | quadro |
|---|---|---|---|---|---|---|
| 0 %, 0 % | 12,2 mil | 5,4 mil | 2,1–2,2 | 1,2 | 0,6 | 8,0–8,5 |
| 15 %, 8 % | 18,2 mil | 11,4 mil | 3,1–3,3 | 2,1–2,2 | 0,7 | 9,6–10,1 |
| 30 %, 15 % | 23,6 mil | 16,7 mil | 4,0–4,6 | 3,0–3,4 | 0,7–0,8 | 11,4–13,4 |
| 45 %, 22 % | 32,4 mil | 25,4 mil | 5,6–5,7 | 4,4 | 0,8 | 13,5–14,3 |

O quadro cresce com os nós de render: cerca de 0,3 ms a cada mil, dos quais cerca de 0,17 ms no `snapshot` do grafo,
quase tudo nas arestas. O resto fica no renderizador e na leitura da figura, que o banco não separa. Sem estados, somem
também os anéis tracejados e os números das hipóteses, mas o tempo dos nós quase não muda (0,6 a 0,8 ms). Na tela, sem
vsync, com os dois casos alternados (2 rodadas de cada, carga de 5,5 a 7,2), a vista densa sem estados teve intervalo
p50 de 8,8 e 12,7 ms, com 0 e 6,7 % dos quadros acima de 16,7 ms; com 30 % e 15 %, teve 15,7 e 18,0 ms, com 30 e 87 %
(pior que nas séries acima). Um experimento anterior, não publicado, trocou os gradientes dos traços por retângulos de
cor, com o mesmo número de nós (2,8 mil gradientes em vez de 16,7 mil). Num banco anterior, sem a leitura da figura, o
quadro não mudou além do ruído: p50 de 7,0 a 8,1 ms, contra 7,3 a 8,7 ms. Nas medidas, portanto, o quadro acompanha a
quantidade de nós, e trocar o tipo deles não o mudou. Na tela, o quadro inteiro leva de 2,3 a 3,2 vezes o `snapshot` do
grafo (no layout, 1,8 vez). O resto (o `snapshot` da janela, o renderizador e a troca de buffers) não foi medido por
partes. Desenhar os traços desse zoom como linha contínua mais fraca (a regra que já vale abaixo de 3 pixels) tiraria a
maior parte desses nós, mas mudaria o desenho das hipóteses nesse zoom. O ganho não foi medido: o caso sem estados tira
também os anéis tracejados e os números das hipóteses. Isso foi feito em 11/12/2026 (abaixo), como linha contínua com a
cor, o alfa e a largura da aresta, sem enfraquecer.

**Nível de detalhe das arestas tracejadas (regra aprovada pela pessoa em 11/12/2026).** Abaixo do zoom de 60 %
(`DASHES_FROM` em `graph.rs`, o mesmo limite das palavras das arestas), as hipóteses e os registros são desenhados
como linha contínua, com a mesma cor, o mesmo alfa e a mesma largura; do 60 % para cima, os traços voltam. Os anéis
tracejados dos nós não mudam. Medido no Xvfb (`:121`, 1 794 × 964, a janela de 1 640 × 930), com o renderizador
GL (`GskGLRenderer`) do Mesa sem GPU (`libEGL warning: DRI3 error`: o Xvfb não tem DRI3), 2 000 nós, 2 825 arestas,
30 % e 15 % de estados (`KALANGO_MIND_GRAFO_NOS=2000`, `ESTADOS=30,15`, `SALTOS=3`, `LIMITE=500`). "Antes" é o
binário release do main 605e4c3; "depois", o deste ramo; 3 rodadas alternadas de cada, carga de 3,9 a 11,2. Vista
densa (zoom 0,5), p50; cada célula vai da menor à maior rodada. Os brutos (`lod-{antes,depois}-{banco,exercicio}-N.json`,
`lod-*-banco500-N.json` e o `medir-lod.sh` que os gerou) estão em `~/.cache/noite-grafo-gpu/medidas/lod-xvfb/`:

| vista densa, 2 000 nós | antes | depois |
|---|---|---|
| nós de render | 29,9 mil | 13,2 mil (−56 %) |
| gradientes | 22,7 mil | 6,0 mil (−74 %) |
| arestas no `snapshot` (µs) | 4 059–4 542 | 1 361–1 469 |
| `snapshot` do grafo (ms), banco | 5,27–5,88 | 2,51–2,70 |
| quadro inteiro (ms), banco | 46,0–52,3 | 41,4–45,8 |
| intervalo do relógio (ms), exercício na tela, sem vsync | 47,2–52,1 | 42,8–45,2 |
| quadros acima de 16,7 ms, exercício | 100 % | 100 % |

O `snapshot` do grafo caiu à metade e os nós de render a menos da metade: os gradientes que sobram (6,0 mil) são os
do caso sem estados da tabela acima (5,4 mil). Os outros trechos não mudaram além do ruído (2 000 nós, quadro p50
antes / depois: arrasto 47,0–60,7 / 49,3–65,9; arrasto perto 34,5–40,0 / 34,3–39,8; zoom 40,7–46,1 / 39,3–44,0, com
16,9 mil e 14,0 mil nós de render; o arrasto tem os mesmos 17,6 mil nos dois). Com 500 nós (2 rodadas alternadas, carga
5,5 a 7,2), o quadro p50 da vista densa foi de 18,0–18,2 para 16,8–17,3 ms e o `snapshot`, de 1,25–1,29 para 0,78–0,79
ms; arrasto, arrasto perto e zoom ficaram em 16,0 a 19,1 ms nos dois.

**60 Hz na vista densa não estava verificado** (medido na tela em 16/12: abaixo, "Na tela, 16/12"). No Xvfb, o quadro
inteiro passa de 40 ms antes e depois: quem desenha é o Mesa na CPU (o renderizador Vulkan no mesmo Xvfb, com o binário
de depois, deu 71 ms de quadro p50, com o mesmo `snapshot` de 2,55 ms). As medidas com GPU acima foram feitas na tela, e
a regra deste trabalho foi rodar o app só no Xvfb. Pelas tabelas acima (o quadro na GPU acompanha os nós de render,
cerca de 0,3 ms a cada mil), a vista densa com 13,2 mil nós deve ficar perto do caso sem estados (quadro de 8,0 a 8,5 ms
no banco; na tela, 0 e 6,7 % dos quadros acima de 16,7 ms), mas isso é uma estimativa, não uma medida.

**Os outros renderizadores, 2 000 nós** (o GTK só usa o gl ou o vulkan se `GSK_RENDERER` mandar):

| trecho (gl) | antes | depois |
|---|---|---|
| layout | 130–134 / 299–317 / 406–445; 100,0 % | 4,1–6,3 / 12,4–17,2 / 30,3–32,5; 4,9–5,5 % |
| arrasto | 113–125 / 142–145 / 160–186; 100,0 % | 6,6–7,0 / 9,3–10,0 / 11,1–12,7; 0,0–0,2 % |
| zoom | 142–163 / 405–416 / 431–495; 100,0 % | 8,7–9,6 / 16,3–17,0 / 19,6–20,9; 3,7–6,7 % |
| arrasto perto | 256–262 / 263–302 / 263–302; 100,0 % | 10,1–11,6 / 14,9–16,0 / 17,3–18,2; 1,9–3,7 % |
| denso | 140–144 / 156–158 / 164–171; 100,0 % | 15,5–17,1 / 20,0–22,6 / 22,3–24,8; 25,4–59,3 % |

| trecho (vulkan) | antes | depois |
|---|---|---|
| layout | 201–219 / 298–330 / 326–354; 100,0 % | 8,2–12,5 / 21,0–30,6 / 35–145; 5,7–11,3 % |
| arrasto | 170–233 / 245–305 / 250–344; 100,0 % | 10,8–13,4 / 14,3–19,7 / 17,0–24,3; 1,5–18,3 % |
| zoom | 176–257 / 214–417 / 246–417; 100,0 % | 15,8–20,0 / 21,2–30,5 / 22,7–34,3; 38,0–83,2 % |
| arrasto perto | 160–189 / 182–267 / 190–350; 100,0 % | 15,0–17,7 / 18,3–21,7 / 21,2–25,2; 20,7–72,4 % |
| denso | 240–293 / 247–339 / 250–339; 100,0 % | 19,6–23,0 / 23,7–28,6 / 26,9–32,5; 98,6–100,0 % |

O tempo de desenho no gl e no vulkan, 2 000 nós, p50 / p95 / p99 (ms):

| trecho (gl) | antes: snapshot | antes: quadro | depois: snapshot | depois: quadro |
|---|---|---|---|---|
| layout | 0,8–1,0 / 1,7–2,2 / 2,3–4,4 | 130–134 / 404–418 / 406–444 | 2,4 / 6,4–7,7 / 11,5–13,9 | 4,1–6,2 / 17,4–19,0 / 32,0–33,8 |
| arrasto | 0,9 / 1,2–1,5 / 1,6–2,1 | 113–125 / 142–145 / 147–186 | 2,2–2,4 / 3,2–3,3 / 4,5–4,7 | 6,6–6,9 / 9,4–10,0 / 11,1–12,7 |
| zoom | 0,9–1,0 / 1,4–2,0 / 1,4–2,3 | 140–162 / 404–416 / 431–467 | 2,6–2,8 / 5,1–5,7 / 6,7–8,6 | 8,7–9,5 / 16,1–17,0 / 18,5–19,6 |
| arrasto perto | 1,1–1,3 / 1,3–1,4 / 1,3–2,5 | 256–262 / 261–279 / 263–302 | 3,1–3,5 / 5,1–5,7 / 6,2–6,4 | 10,1–11,6 / 14,5–15,8 / 17,1–17,8 |
| denso | 1,2–1,3 / 2,0–3,1 / 2,0–4,5 | 140–144 / 154–157 / 156–158 | 4,2–4,7 / 6,2–8,0 / 8,1–10,1 | 15,4–17,0 / 19,9–22,4 / 22,2–24,7 |

| trecho (vulkan) | antes: snapshot | antes: quadro | depois: snapshot | depois: quadro |
|---|---|---|---|---|
| layout | 1,0–1,3 / 2,0–2,3 / 2,4–3,6 | 196–218 / 308–330 / 326–354 | 2,3–3,0 / 7,3–10,9 / 14,6–15,3 | 8,1–12,2 / 21,7–30,2 / 67–145 |
| arrasto | 0,9–1,0 / 1,3–2,1 / 1,7–4,1 | 180–209 / 245–305 / 250–344 | 2,4–2,8 / 3,5–5,1 / 4,5–7,1 | 10,7–13,3 / 14,2–19,6 / 16,7–24,1 |
| zoom | 0,9–1,7 / 1,5–2,4 / 1,9–4,7 | 178–274 / 205–321 / 246–416 | 3,1–4,1 / 6,3–8,1 / 7,9–10,3 | 15,6–19,9 / 21,0–30,4 / 22,6–33,0 |
| arrasto perto | 1,1–1,3 / 1,5–2,1 / 1,5–2,6 | 160–189 / 182–267 / 190–350 | 3,2–4,0 / 4,7–6,2 / 6,1–7,2 | 15,0–17,7 / 18,2–21,7 / 21,1–22,9 |
| denso | 1,2–1,6 / 1,3–3,0 / 1,4–3,3 | 240–293 / 247–339 / 250–339 | 4,4–5,3 / 7,0–8,2 / 9,1–9,6 | 19,5–22,9 / 23,7–28,6 / 27,1–32,7 |

No gl, o desenho novo fica perto do ngl, mas a vista densa passa de 16,7 ms em 25 a 59 % dos quadros. No vulkan, só o
arrasto e o layout chegam perto de 60 Hz. O quadro inteiro do desenho novo leva de 8,1 a 22,9 ms no vulkan (p50), contra
4,4 a 15,7 ms no ngl, com um `snapshot` do grafo parecido (2,3 a 5,3 ms contra 2,4 a 5,2): o custo a mais é do
renderizador.

**500 nós** (a caminhada de 3 saltos do teto padrão):

| trecho (ngl) | antes | depois |
|---|---|---|
| layout | 24,3–26,5 / 28,8–46,7 / 53,8–56,7; 100,0 % | 2,3–2,8 / 5,3–6,0 / 7,3–13,7; 0,0 % |
| arrasto | 22,3–22,6 / 25,8–27,8 / 28,1–32,9; 100,0 % | 2,3–2,4 / 4,0–4,4 / 5,6–6,0; 0,0 % |
| zoom | 25,7–25,8 / 32,6–37,0 / 36,8–44,3; 100,0 % | 4,5–4,9 / 10,0–10,7 / 12,5–13,6; 0,0–0,5 % |
| arrasto perto | 24,9–25,7 / 28,8–37,8 / 29,8–44,9; 100,0 % | 5,5–6,0 / 8,2–9,0 / 10,2–11,0; 0,0–0,2 % |
| denso | 32,6–33,9 / 38,6–40,6 / 40,4–46,8; 100,0 % | 5,4–6,0 / 8,3–9,2 / 11,0–12,1; 0,2 % |

| trecho (gl) | antes | depois |
|---|---|---|
| layout | 29,5–34,0 / 37,6–91,0 / 62–112; 100,0 % | 2,6–7,5 / 5,9–25,6 / 13,4–27,2; 0,0–7,4 % |
| arrasto | 26,4–29,5 / 29,7–33,6 / 31,9–36,9; 100,0 % | 2,5–3,4 / 4,1–6,5 / 5,9–8,0; 0,0 % |
| zoom | 33,7–41,7 / 140–154 / 174–198; 100,0 % | 4,0–5,7 / 8,6–11,0 / 10,8–13,1; 0,0–0,2 % |
| arrasto perto | 78,1–92,0 / 96–103 / 105–107; 100,0 % | 5,3–7,3 / 8,0–10,6 / 9,4–12,2; 0,0–0,3 % |
| denso | 42,0–76,6 / 49–111 / 51–129; 100,0 % | 5,2–7,3 / 8,4–10,9 / 11,2–13,7; 0,0–0,6 % |

| trecho (vulkan) | antes | depois |
|---|---|---|
| layout | 57,1–79,4 / 83–112 / 87–143; 100,0 % | 6,5–7,8 / 15,6–21,6 / 16,8–34,8; 4,5–8,7 % |
| arrasto | 56,7–75,6 / 65,2–98,5 / 73–112; 100,0 % | 5,8–6,9 / 10,0–10,9 / 12,5–12,8; 0,0 % |
| zoom | 93–109 / 117–136 / 119–154; 100,0 % | 11,3–13,3 / 15,7–18,2 / 18,6–22,2; 2,7–14,5 % |
| arrasto perto | 103–120 / 134–144 / 139–157; 100,0 % | 10,9–12,8 / 13,9–16,3 / 14,9–20,4; 0,4–3,5 % |
| denso | 120–136 / 129–164 / 129–173; 100,0 % | 12,4–16,0 / 16,6–20,1 / 18,3–22,9; 4,7–34,1 % |

O tempo de desenho com 500 nós, no ngl, p50 / p95 / p99 (ms):

| trecho (ngl) | antes: snapshot | antes: quadro | depois: snapshot | depois: quadro |
|---|---|---|---|---|
| layout | 0,3–0,4 / 0,6–1,2 / 1,2–2,2 | 24,2–26,4 / 53,7–56,5 / 83,2–86,3 | 0,7 / 1,5–1,9 / 3,7–4,2 | 2,2–2,6 / 5,3–5,8 / 13,0–14,1 |
| arrasto | 0,3–0,4 / 0,5–0,6 / 0,8–1,0 | 22,2–22,5 / 25,8–27,8 / 28,1–32,8 | 0,6 / 0,9 / 1,4–1,6 | 2,2–2,4 / 3,9–4,3 / 5,5–5,9 |
| zoom | 0,4 / 0,7–0,9 / 1,2–1,4 | 25,5–25,7 / 32,6–36,9 / 36,8–43,0 | 0,8–0,9 / 1,6–1,7 / 2,2–2,8 | 4,5–4,8 / 9,8–10,5 / 12,5–13,1 |
| arrasto perto | 0,5 / 0,7–1,1 / 1,4–1,6 | 24,9–25,7 / 28,8–37,3 / 29,8–43,9 | 0,9–1,0 / 1,4–1,7 / 2,4–2,8 | 5,4–6,0 / 8,1–9,0 / 10,2–11,0 |
| denso | 0,6 / 0,9 / 1,4–1,5 | 32,4–33,9 / 38,2–40,0 / 38,9–43,0 | 1,2 / 1,8–2,0 / 2,6–3,2 | 5,4–6,0 / 8,3–9,1 / 10,5–12,0 |

O tempo de desenho com 500 nós, no gl e no vulkan, p50 / p95 / p99 (ms):

| trecho (gl) | antes: snapshot | antes: quadro | depois: snapshot | depois: quadro |
|---|---|---|---|---|
| layout | 0,3–0,4 / 1,0–1,7 / 1,1–1,9 | 29,6–33,8 / 62–112 / 131–175 | 0,7–1,5 / 1,8–6,1 / 3,1–8,4 | 2,5–6,3 / 5,7–26,8 / 13,3–57,5 |
| arrasto | 0,3–0,4 / 0,4–0,8 / 0,8–1,1 | 26,4–29,6 / 29,7–33,8 / 31,9–36,8 | 0,6–0,7 / 0,9–1,5 / 1,4–2,1 | 2,4–3,4 / 4,1–6,4 / 5,9–7,8 |
| zoom | 0,4 / 0,8 / 0,8–1,2 | 33,6–41,6 / 140–146 / 171–177 | 0,7–1,0 / 1,4–2,1 / 2,1–3,0 | 4,0–5,7 / 8,5–10,8 / 10,3–13,0 |
| arrasto perto | 0,4–0,5 / 0,7–0,9 / 0,7–1,4 | 77,6–91,3 / 96–102 / 103–107 | 0,9–1,2 / 1,2–1,9 / 2,2–2,9 | 5,3–7,3 / 7,9–10,6 / 9,4–12,1 |
| denso | 0,6–1,3 / 0,9–1,7 / 1,3–2,2 | 42,1–76,4 / 49–111 / 51–129 | 1,1–1,5 / 1,7–2,6 / 3,2–3,8 | 5,2–7,2 / 8,3–10,9 / 11,1–13,1 |

| trecho (vulkan) | antes: snapshot | antes: quadro | depois: snapshot | depois: quadro |
|---|---|---|---|---|
| layout | 0,4–0,6 / 0,7–1,5 / 0,9–1,9 | 56,9–79,2 / 87–143 / 92–188 | 0,7–0,9 / 2,7–4,1 / 4,8–8,7 | 6,2–7,5 / 16,4–34,6 / 35,1–51,3 |
| arrasto | 0,4–0,6 / 0,4–0,9 / 0,7–1,6 | 56,3–78,5 / 65,2–98,5 / 73–112 | 0,7–0,8 / 1,0–1,3 / 1,6–1,8 | 5,7–6,8 / 10,0–10,8 / 12,2–12,8 |
| zoom | 0,4 / 0,7 / 0,7–0,9 | 89–109 / 116–136 / 119–154 | 0,9–1,1 / 1,6–2,1 / 2,3–3,1 | 11,3–13,3 / 15,5–18,2 / 17,6–22,0 |
| arrasto perto | 0,4–0,5 / 1,0–1,1 / 1,1–1,5 | 102–114 / 117–142 / 139–146 | 1,0–1,1 / 1,4–2,0 / 1,9–2,6 | 10,8–12,7 / 13,7–16,2 / 14,8–19,7 |
| denso | 0,6–0,7 / 0,9–1,1 / 0,9–1,9 | 120–140 / 129–164 / 129–173 | 1,3–1,8 / 1,9–3,2 / 2,8–4,0 | 12,3–15,8 / 16,7–20,6 / 18,3–23,1 |

Com 500 nós, no ngl, de 0 a 0,5 % dos quadros do desenho novo passam de 16,7 ms, e o p99 fica em até 13,7 ms. No gl,
passam de 0 a 0,6 % fora do layout (no layout, até 7,4 %). No vulkan, passam até 8,7 % no layout (na terceira rodada,
com carga de 28), até 14,5 % no zoom e até 34 % no denso (os dois na segunda rodada, com carga de 8,9). O main passou de
16,7 ms em todos os quadros nos três renderizadores. O layout animado de 500 nós termina em 0,19 s (no main, em 0,53 a
0,56 s).

**Banco fora da tela.** `KALANGO_MIND_GRAFO_BANCO=240` desenha, depois do layout, o mesmo exercício de 240/60 s como 240
quadros um atrás do outro. Cada quadro passa pelo renderizador da janela numa textura, e a figura é lida de volta para a
memória dentro do tempo. Ler de volta espera a GPU terminar e soma o custo da leitura a todos os quadros (esse custo não
foi medido à parte). Sem compositor e sem relógio de quadros, o banco mede só o custo do desenho. O "quadro" é o
`snapshot`, o renderizador e a leitura. Com `KALANGO_MIND_GRAFO_FOTO=<prefixo>`, o quadro do meio de cada trecho vira
uma foto. Duas rodadas por caso. Na primeira rodada, a carga foi de 16 a 35 com 500 nós e de 12,6 a 16,2 no ngl com 2
000 nós; nas outras janelas, ficou abaixo de 12.

Quadro p50 / p95 / p99 (ms), 2 000 nós:

| trecho (ngl) | antes | depois |
|---|---|---|
| arrasto | 114–115 / 121–125 / 126–127 | 7,5–8,9 / 10,5–12,1 / 11,3–12,5 |
| zoom | 77,8–78,2 / 100–103 / 102–104 | 9,6–10,4 / 13,5–13,8 / 14,6–15,9 |
| arrasto perto | 51,9–53,5 / 58,9–64,1 / 63,2–65,8 | 8,9–9,3 / 11,0–11,8 / 11,9–13,5 |
| denso | 87,9–89,4 / 100–102 / 101–105 | 11,2–13,8 / 14,8–18,8 / 16,1–20,8 |

| trecho (gl) | antes | depois |
|---|---|---|
| arrasto | 145–157 / 160–172 / 161–174 | 9,6–10,6 / 12,1–15,1 / 14,8–15,8 |
| zoom | 195–201 / 408–410 / 414–436 | 12,0–14,4 / 18,1–21,2 / 19,1–25,0 |
| arrasto perto | 206–227 / 249–281 / 255–287 | 13,0–13,7 / 15,9–17,6 / 16,4–19,0 |
| denso | 159–162 / 182–191 / 188–194 | 17,8–17,9 / 22,4–25,6 / 24,3–32,4 |

| trecho (vulkan) | antes | depois |
|---|---|---|
| arrasto | 265–270 / 281–303 / 288–312 | 37,1–70,8 / 41,1–94,7 / 47–137 |
| zoom | 226–233 / 275–280 / 296 | 45,5–69,4 / 71–106 / 84–118 |
| arrasto perto | 223–252 / 241–310 / 250–348 | 63,2–75,5 / 77,7–88,4 / 78,6–93,9 |
| denso | 283–290 / 317–355 / 320–359 | 81,9–91,2 / 94–108 / 99–114 |

Os nós de render do quadro (p50), 2 000 nós, no ngl:

| trecho | antes | depois: todos | gradientes | texturas | cores | texto |
|---|---|---|---|---|---|---|
| arrasto | 107 | 14 990 | 9 330 | 14 | 2 803 | 13 |
| zoom | 206 | 14 314 | 9 208 | 103 | 2 409 | 100 |
| arrasto perto | 319 | 14 462 | 9 539 | 165 | 2 242 | 162 |
| denso | 517 | 23 592 | 16 730 | 483 | 2 667 | 441 |

Com 500 nós, no ngl, o quadro do desenho novo leva de 5,9 a 6,5 ms (p50) em todos os trechos; o do main levava de 18,9 a
39,4 ms. Que o quadro fique perto de 6 ms em todos os trechos sugere que a leitura de volta pesa nesse número.

**As fotos.** Cada foto do banco (o quadro do meio de cada trecho, 622 × 791) foi comparada com a do main, no mesmo
renderizador. No ngl e no vulkan, a tinta (a soma da opacidade) difere de −0,1 a +0,5 %, e o brilho, de +0,1 a +1,6 %.
Mudam de 5,5 a 49 % dos pixels (os que diferem mais de 8/255 num canal). Desses, de 59 a 73 % são semitransparentes nas
duas fotos, e de 90 a 98 % numa delas: é a borda suavizada das linhas e dos traços, que os caminhos do main e as faixas
não pintam igual. No gl, o main sai com defeitos nas fotos. Com 500 nós, no zoom, o foco "Nota 4242" virou uma mancha
escura sem nome. Com 2 000 nós, no arrasto, uma pílula ficou manchada. Numa série anterior, faltaram as arestas
tracejadas de destaque e o anel da seleção. O desenho novo sai sem esses defeitos no gl.

**Com vsync** (o jeito normal do app), na mesma tela, 3 rodadas: intervalo p50 e quadro inteiro p50 (ms), de todos os
trechos e rodadas.

| grafo | antes: intervalo p50 | antes: quadro p50 | depois: intervalo p50 | depois: quadro p50 |
|---|---|---|---|---|
| 12 nós | 33,1–34,5 | 2,6–10,2 | 33,3–33,5 | 1,0–2,7 |
| 500 nós | 43,9–82,2 | 21,3–41,7 | 26,1–35,1 | 3,2–5,7 |
| 2 000 nós | 66,5–121 | 43,7–103 | 29,9–35,9 | 5,7–12,5 |

Com vsync, o desenho novo com 2 000 nós fica no mesmo intervalo que um grafo de 12 nós: cerca de 33 ms pelo relógio de
parede, ou 30 quadros por segundo, com o trabalho do quadro de 1 a 13 ms. Pelo relógio de quadros do GTK, o intervalo
p50 do grafo de 12 nós é de 39,4 a 39,8 ms (cerca de 25 quadros por segundo), e o do desenho novo com 2 000 nós, de 32,2
a 39,8 ms. A tabela deixa de fora o layout do grafo de 12 nós, que tem um quadro só (de 7 a 18 ms). O relógio de quadros
do GTK informou 20 ms de atualização (50 Hz) em todas as rodadas. Num monitor de 50 Hz, 60 quadros por segundo não
cabem; nesta série, nem os 50 foram alcançados. Numa série anterior, no mesmo dia (16:37 às 16:40, com um binário
anterior deste ramo e carga de 4,2 a 14), o relógio também informou 20 ms no monitor de 60 Hz, e lá o grafo de 12 nós
ficou em cerca de 40 ms. No de 50 Hz, numa rodada de 500 nós do desenho novo, o p50 ficou em 20 a 21 ms nos trechos do
exercício, mas o p95 ficou em 40 a 42 ms, e de 29 a 35 % dos intervalos do relógio de quadros (e não do de parede, o das
tabelas) passaram de 25 ms; na rodada seguinte, o p50 ficou em 38 a 40 ms. **Assim, 60 quadros por segundo com vsync não
foram alcançados nesta área de trabalho.** O limite está fora do grafo, porque o grafo de 12 nós também fica nele; a
causa foi medida em 16/12 (abaixo, "Por que 33 a 40 ms com vsync"). Em 79 % das amostras desta série, a GPU estava nos
estados de economia (P5 e P8).

**Depois de juntar com o main.** O binário final (árvore `crates/` 16de904, de que este commit difere só em comentários,
testes e na ponta redonda da linha curta que liga o número de um passo do "Por quê" à aresta, que voltou a ter a tinta
de uma ponta redonda, e nas pontas redondas dos traços, que não passam mais da metade da falha: o desenho acima posto em
cima do main atual, 37b4018, que mudou outras partes do app, mais as últimas correções: a última figura do anel de cada
nó não é mais esquecida inteira quando só muda a de um nó, e o banco põe a figura nos pixels da tela) rodou uma rodada
de confirmação na mesma tela de 50 Hz, com carga de 7,4 a 7,8. Com 2 000 nós, no ngl e sem vsync (2 rodadas), o
intervalo p50 foi de 4,0 a 4,1 ms no layout, 5,0 a 5,2 no arrasto, 9,0 a 10,3 no zoom, 7,7 a 9,6 no arrasto perto e 11,9
a 15,1 no denso. Passaram de 16,7 ms de 3,6 a 4,3 % dos quadros no layout, 0 % no arrasto, 0,3 a 7,4 % no zoom, 0,3 a
0,7 % no arrasto perto e 3,4 a 22,6 % no denso. Com 500 nós, de 0 a 0,3 %. No banco (1 rodada), o quadro p50 foi de 7,5
ms no arrasto, 9,3 no zoom, 9,0 no arrasto perto e 11,4 no denso. Os números ficam em `c2-*.json`.

**Escala 2.** Num Xvfb próprio (`GDK_SCALE=2`, renderizador gl por software, sem GPU), o binário final (o mesmo da
confirmação; `x2-binario.log`) desenhou o banco com 2 000 nós (canvas de 900 × 825, ou 1 800 × 1 650 pixels). Nas fotos,
os anéis, os ícones e os tracejados saem nítidos, nos pixels da superfície.

**Na tela, 16/12 (este ramo, com os tracejados contínuos abaixo de 60 %).** Mesma máquina (Ryzen 7 5700G, RTX 3090
com o driver 580.196.07), a sessão da pessoa no `:0`: GNOME Shell 46.0 em X11 (mutter 46.2), GTK 4.14.5, renderizador
padrão (ngl), o mesmo laboratório e o mesmo exercício de 12 s (`KALANGO_MIND_GRAFO_EXERCICIO`). "Antes" é o release do
main (17b5e3a, com `crates/` igual ao 29bf322); "depois", o release deste ramo (537682c). Rodadas alternadas, uma
janela por vez, fechada pelo PID: 2 rodadas de cada com 2 000 nós (30 % de hipóteses e 15 % de registros), 1 rodada
com o grafo de 12 nós (1 salto), das 23:00 às 23:04, carga de 1,8 a 3,9. Todas as janelas abriram no monitor de
3 440 × 1 440 (DP-4, a 50 Hz), com o canvas de 622 a 624 × 789 a 793 pixels, o mesmo tamanho das séries acima. Nas
374 amostras do `nvidia-smi`, a GPU esteve em P5 (194), P2 (104), P3 (48) e P8 (28). Os números brutos ficam em
`~/.cache/noite-grafo-gpu/medidas/gs-*` (e `gt-*`, as rodadas de diagnóstico; a janela de prova e os scripts, em
`sonda-vsync/`).

Sem vsync (`GDK_DEBUG=no-vsync`), 2 000 nós: intervalo pelo relógio de parede p50 / p95 / p99 (ms) e a parte dos
quadros acima de 16,7 ms, da menor à maior rodada:

| trecho | antes (main) | depois (este ramo) |
|---|---|---|
| layout | 3,6–3,8 / 14,6–15,4 / 18,2–18,3; 4,0–4,1 % | 3,5 / 9,7–10,7 / 17,7–18,3; 1,6–2,1 % |
| arrasto | 5,1–5,3 / 8,1–8,3 / 9,5–9,8; 0 % | 5,0 / 7,9–8,1 / 9,4–9,7; 0 % |
| zoom | 8,3–8,9 / 13,6–14,3 / 15,6–17,6; 0,6–1,2 % | 6,6–6,9 / 11,7–12,0 / 13,7–14,1; 0,2–0,5 % |
| arrasto perto | 7,8–9,0 / 11,5–12,8 / 13,3–16,7; 0,3–0,9 % | 7,7–8,8 / 11,1–12,4 / 13,8–14,5; 0–0,3 % |
| **denso (zoom 0,5)** | 12,5–14,0 / 16,6–17,4 / 19,2–20,3; 4,8–7,7 % | **8,5–9,4 / 11,7–13,3 / 13,1–15,1; 0 %** |

Na vista densa, o `snapshot` do grafo foi de 4,15–4,61 para 2,18–2,33 ms (p50) e o quadro inteiro, de 12,4–13,8 para
8,4–9,4 ms. **O quadro da vista densa com 2 000 nós cabe em 60 Hz nesta máquina** (nenhum quadro passou de 16,7 ms nas
duas rodadas: o p99 foi de 13,1 a 15,1 ms e o mais lento, 16,4 ms). Com o grafo de 12 nós, o intervalo p50 ficou em 0,6
a 3,0 ms antes e 0,6 a 2,7 ms depois.

Com vsync (o jeito normal do app), intervalo p50 pelo relógio de parede e pelo relógio de quadros do GTK, e o quadro
inteiro p50 (ms), dos quatro trechos do exercício:

| grafo | antes: parede / GTK / quadro | depois: parede / GTK / quadro |
|---|---|---|
| 12 nós | 31,6–33,2 / 39,0–39,3 / 0,89–2,22 | 26,8–33,3 / 31,6–37,8 / 0,85–2,26 |
| 2 000 nós | 28,1–32,9 / 22,9–37,3 / 5,25–11,81 | 28,4–31,9 / 36,4–39,1 / 5,65–8,20 |

Com vsync, os dois ficam em cerca de 30 quadros por segundo, com 12 ou com 2 000 nós, e o quadro leva de 1 a 12 ms.
Numa janela que abriu no monitor de 60 Hz (DP-2, 1 080 × 1 920; rodadas `gt-*`, só deste ramo, canvas de 622 × 791), o
relógio do GTK também informou 20 ms de atualização: 12 nós com o intervalo p50 de 25,1 a 39,7 ms; 2 000 nós de 38,2 a
39,2 ms com vsync e, sem vsync, a vista densa em 8,4 / 12,1 / 14,6 ms (p50 / p95 / p99), 0,6 % acima de 16,7 ms.

**Por que 33 a 40 ms com vsync.** Não é o grafo nem o renderizador, e nada disso é nosso para corrigir:

- Uma janela GTK 4 de dez linhas (Python, sem nada do app: um `DrawingArea` redesenhado a cada tique, 1 640 × 930;
  `sonda-vsync/tick.py`) fica no mesmo lugar no `:0`. Com o relógio em 20 ms (DP-4 a 50 Hz), 3 s de cada com
  `GDK_DEBUG=frames`: intervalo do relógio p50 de 36,6 ms no ngl e de 39,6 ms no cairo, 40,0 ms pelo relógio de parede
  nos dois (`frames.log`, `frames-cairo.log`, 75 e 77 quadros). Refeita às 23h34 de 16/12, quando o DP-4 já estava em
  60 Hz (o modo foi trocado depois das medidas do app, não por mim) e o relógio em 16,67 ms: 33,3 ms p50 no ngl (242
  quadros em 8 s) e no cairo (247 quadros em 8 s), um quadro a cada duas atualizações também a 60 Hz
  (`tick-0-ngl-8s.txt`, `tick-0-cairo-8s.txt`). A mesma janela num Xvfb sem gerenciador de janelas fica em 16,7 ms
  (299 quadros em 5 s; `tick-xvfb-5s.txt`, e `frames-xvfb.log` com 179 quadros em 3 s).
- `GDK_DEBUG=frames` nessa janela, no `:0` com o relógio em 20 ms, 3 s de cada, sem o quadro 0 (o da abertura): no
  ngl, o quadro termina de 5,6 a 8,4 ms depois de começar (p50 6,6), o GTK prevê a apresentação em 20 ms, e o aviso de
  quadro desenhado do mutter (`_NET_WM_FRAME_DRAWN`) chega de 29,0 a 41,0 ms depois do começo (p5 38,7, p50 39,9; 72
  de 73 quadros, 98,6 %, acima de 30 ms), duas atualizações de 20 ms; no cairo, o aviso chega com p50 de 39,9 ms, 72
  de 76 quadros (95 %) acima de 30 ms. Com o relógio em 16,67 ms (`frames-0-ngl-16dez-2.log`), o aviso chega de 13,6
  a 33,4 ms (p50 33,2; 87 de 90 acima de 30 ms), de novo duas atualizações. O GTK no X11 só começa o quadro seguinte
  quando esse aviso chega; daí um quadro a cada duas atualizações (às vezes um a cada uma: por isso os p50 de 20 a 33
  ms em alguns trechos). Os brutos estão em `~/.cache/noite-grafo-gpu/medidas/sonda-vsync/`.
- No app, com 12 nós, nenhuma troca acerta a cadência: `GDK_DEBUG=gl-glx` (GLX em vez de EGL), `__GL_SYNC_TO_VBLANK=0`
  (o driver não espera o vblank na troca de buffers) e `GSK_RENDERER=cairo` (sem GL) dão intervalos p50 de 20 a 40 ms
  conforme o trecho, como o padrão.
- O mutter do X11 tem um relógio só para todos os monitores: o GTK recebeu 20 ms (50 Hz) também na janela do monitor de
  60 Hz. O DP-4 tem os modos de 60, 120, 144 e 165 Hz, mas está em 50 Hz; não troquei o modo da tela da pessoa.

O KalangoOS roda o niri (Wayland), em que o GTK não usa esse aviso do X11; o grafo lá não foi medido.

**Não verificado:** o Wayland (a sessão do KalangoOS), o app num monitor a 60 Hz ou mais com o relógio do compositor
nessa taxa (o app foi medido com o relógio do mutter em 50 Hz; só a janela vazia foi medida a 60 Hz), a escala fracionária (o X11 não tem; a conta da
posição dos ícones e dos anéis é a mesma, com a escala da superfície), o GTK 4.16 ou mais novo (outros renderizadores)
e máquinas sem GPU dedicada. **Não alcançado:** 60 quadros por segundo na tela com vsync nesta área de trabalho
(GNOME 46 em X11), com qualquer número de nós, até numa janela GTK 4 vazia; o vulkan em 60 Hz.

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
de criar uma unidade transitória (não medido à parte aqui; a medida com o escopo, numa VM do KalangoOS, fica no
pull request do KalangoOS que levar este código). A sincronização de um cofre vigiado roda uma vez por lote de
mudanças (o vigia espera 1,5 s sem mudanças), não por arquivo; cada trabalho deixa duas linhas no diário (começou e
terminou; a sincronização de um cofre vigiado, uma terceira, do serviço, com o que mudou), mais as do systemd sobre o
escopo.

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
- **Conferir o corpus num Obsidian real**: a P1 foi fechada sem isso por decisão do mantenedor (16/12, `PLANO.md`,
  seção 18). `conferido_no_obsidian` continua `false`, e o risco que sobra está na seção 11 do `OBSIDIAN.md`.
- **Confirmação**: o serviço não confia no chamador (nem num campo `typed`, nem num terminal, nem no cgroup, que um
  processo do mesmo usuário consegue trocar); lembrar cria item pendente e confirmar exige o código de uso único de
  `mind-confirm/`. A tela da pessoa que mostra o item e usa o código é da P6 (o app GTK); até lá o código é lido do
  arquivo. A caixa de areia que nega essa pasta aos agentes é o patch do `kalangod`, mesclado no KalangoOS em 27/11
  (https://github.com/kalangoos/kalangoos/pull/70 e #71) e provado numa VM pelo #77 (`DEFESA.md`).
- Os crates compartilhados `kalango-procedencia` e `kalango-privacidade`: o redator e as regras de ordens escondidas
  são cópias das regras do Train e do `kalango-agente` (ver NOTICE), a mudar para lá.
