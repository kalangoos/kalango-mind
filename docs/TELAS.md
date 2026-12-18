# Kalango Mind — plano das telas (o app GTK)

Plano de construção do app GTK do Kalango Mind a partir do design aprovado (página **39 · Kalango Mind** do FigCraft,
mesclada em `kalangoos/design`, PR #5). Complementa a seção 13 do [`PLANO.md`](PLANO.md); onde os dois divergem, este
documento diz e pede decisão (seção 10). Escrito em 2026-11-27, **sem compilar nada**: tudo o que aparece como "o P1
tem" foi lido no código de `main` (commit `bebc738`), não executado agora. A seção 11 lista o que não foi verificado.

## 1. Fontes e o que foi lido

- Design: `exports/vitrine/39-Kalango_Mind/` (82 PNGs; a cópia local `kalangoos-design` está atrás do `origin/main`,
  use o `origin/main` ou o worktree `kalangoos-design-worktrees/conhecimento`), `tokens/tokens-{dark,light}.css`,
  `README.md` e `CHANGELOG.md` do repositório do design. A especificação em texto de cada tela **não existe fora do
  FigCraft**: o que há em texto é o `PLANO.md §13` e o painel "Componentes" (PNG). Medidas exatas saem do arquivo
  `KalangoOS-DesignSystem.figcraft` (ver 8.2), não dos PNGs.
- **Os PNGs da vitrine não servem de ouro para comparar pixel.** São miniaturas: as telas largas (quadro 1640) saem a
  1152 px de largura (escala 0,70) e as estreitas (480) a 288 px (escala 0,60); além disso o quadro largo inclui a
  área de trabalho (barra superior, dock, papel de parede) em volta da janela. O ouro tem de ser exportado a 1x do
  nó da janela (8.2).
- Código do Mind: `crates/know-daemon` (`lib.rs`, `server.rs`, `commands.rs`, `confirm.rs`, `client.rs`),
  `crates/know-store` (migrações 0001 a 0005, `lib.rs`, `search.rs`), `docs/DESEMPENHO.md`, `AGENTS.md`.
- Referência de app: `kalango-train/crates/kalango-train-app` (`ui/`, `style.rs`, `i18n.rs`, `motion.rs`, `vm.rs`,
  `data.rs`, `daemon.rs`, `worker.rs`, `tests.rs`, `scripts/capturas.sh`), e no KalangoOS os crates `kalango-i18n` e
  `kalango-movimento`.

## 2. O que o P1 oferece de verdade (a base de tudo)

**O protocolo do serviço é a linha de comando, não uma API.** O soquete `$XDG_RUNTIME_DIR/kalango/know.sock` recebe
uma linha JSON `{"args": [...]}` (os argumentos da CLI) e devolve uma linha `{"ok", "out", "err"}`, onde `out` é texto
ou, com `--json` na frente dos argumentos, JSON. Uma conexão por pedido, resposta de uma vez, **sem eventos, sem
progresso e sem cursor/paginação**. O serviço confere `SO_PEERCRED` (mesmo uid) e o cgroup do par (recusa quem está em
`kalango-agentes.slice`). Há uma única thread de escrita com fila de 64 (cheia: "ocupado" na hora), até 32 conexões
de leitura, e a busca tem orçamento de 800 ms. O serviço é ativado pelo soquete e sai depois de 10 min sem pedidos.

| Comando | Argumentos | O que devolve em `--json` (lido no código) |
|---|---|---|
| `status` | — | `via` (`kalango-knowd` ou `direto`), `pid`, `db` |
| `stats` | — | contagens: cofres, documentos, unidades, entidades, afirmações, fatos, hipóteses, confirmados, registros, evidências, links, etiquetas, revisões pendentes, quarentena, tamanho |
| `search <q> --limit n` | só texto e limite | `entidades[]` e `trechos[]` (unidade, caminho, bloco, título, trecho, pontuação, procedência, `taint_kinds`, `in_facts`, `ranking`) |
| `show <alvo>` | documento, entidade ou afirmação | documento: caminho, tipo, procedência, taint, marcas, entidade, afirmações; entidade: id, nome, tipo, aliases, afirmações; afirmação: id, texto, estado, confiança, taint e **só a referência** de cada evidência |
| `forget <alvo> [--preview] [--yes]` | nota, entidade ou afirmação | `resumo` e `itens` da cascata (a prévia existe) |
| `remember <texto> --about --kind [--pasted]` | — | cria item **pendente** + revisão; `id`, `revisao` e o **caminho** do arquivo com o token; texto colado vai para a fila sem token; texto com ordem escondida vai para a quarentena |
| `confirmar <revisão> --token` | — | confirma **só** revisões `lembrar` de fato limpo (sem taint) e só com o token cujo hash o serviço guardou |
| `vault import/sync/export` | pasta, modo (`leitura`, `pasta_kalango`, `notas_da_pessoa`), `--allow-large`, `--include-tainted/--include-sensitive`, `--json-file` | resumo do que fez; bloqueia o pedido até terminar |
| `memoria importar` | `--dir` | importa a `memoria.json` no escopo `pendente` (só a pessoa lê); repetir só traz mudanças |
| `init` | `--vault` | cria o banco e a pasta do cofre |

Medido (DESEMPENHO.md): busca de texto com 100 000 unidades p50 6 ms, p95 17 ms; serviço responde `status` em ~40 ms
durante um `forget` de 1 MB. O armazém já tem tabelas para `reviews`, `quarantine`, `grants`, `context_log`,
`derivations`, `links` e validade bitemporal das afirmações (`valid_from`, `valid_to`, `recorded_ns`, `retracted_ns`,
`superseded_by`), mas **nenhum comando as expõe** (só `Store::reviews()`, `Store::quarantine()` etc. dentro do processo
do serviço). Não existem ainda os crates `know-graph`, `know-embed`, `know-extract`, `know-context`, `know-assembly`.

## 3. Inventário de telas

Fonte: nomes dos 82 PNGs e o `PLANO.md §13`. Janela larga (quadro 1640, a janela ocupa ~1400 px) e estreita
(480 px, a janela inteira; a barra lateral de ícones vira o seletor "Explorador ▾" no cabeçalho). "Claro" = existe
versão no tema claro. Marcas de capacidade: **TEM** = o P1 já oferece; **PARCIAL** = o P1 tem parte (descrita);
**FALTA** = precisa de trabalho no serviço (P2+ ou "P1.x", pequenas leituras sobre tabelas que já existem).

A barra lateral tem 8 destinos mais Ajustes (no pé): Explorador, Revisão, Linha do tempo, Cofre, Contexto,
Permissões, Quarentena, Esquecer. Quando a tela 15 (Procedimentos) for desenhada, ela vira o nono destino.
Cabeçalho: marca, migalhas ("Kalango Mind › Explorador"), campo "Buscar no conhecimento ou pedir… Ctrl K", controles
da janela.

### 3.1 Telas

| # | Tela | Mostra | Variantes no design | Estados | Comandos e capacidades |
|---|---|---|---|---|---|
| 1 | **Explorador** | Busca, abas Grafo/Lista, filtros (Tipo, Estado, Fonte, Tempo, Escopo), lista de resultados à esquerda, grafo no centro (foco "Em Orla · vizinhança de 1 salto · 8 de 1 284 nós", zoom, minimapa, legenda), inspetor do nó à direita (resumo, afirmações, validade, procedência, ações "Por que você acredita nisso?", "Abrir detalhe", "Esquecer…"); chave "Com taint"; o nó do tipo "código" (um símbolo citado, `CODIGO.md` §6) **a desenhar** na fase C3 do índice | larga, estreita, clara larga, clara estreita, **nó com taint** (larga, estreita) | vazio, carregando, sem resultado, nó selecionado, nó com taint, foco ligado | `search` **PARCIAL** (texto, filtros de tipo, estado, fonte, tempo e escopo e paginação com `--offset` **TEM**; faltam vetores e "pedir", P2); `show` **PARCIAL**; grafo **FEITO** (`neighbors` com filtros de tipo de aresta, estado e confiança; widget nativo `ui/graph.rs`, fatia V6) |
| 2 | **Detalhe do fato** | Estado epistêmico (Registro › Hipótese › Fato › Confirmado) com cor e rótulo, medidor de confiança com a conta, validade no tempo, evidências como cartões (fonte, trecho, SHA-256 conferido, procedência, taint), ações Confirmar / Está errado / Esquecer | larga, estreita, clara larga, clara estreita | fato com fonte, hipótese, confirmado, com taint (sem Confirmar) | `show` **PARCIAL**: estado, confiança, taint e referências existem; faltam no JSON o trecho, a procedência por evidência, a validade, escopo, sensibilidade e a **conta da confiança** (a função pura existe em `know-core/confidence.rs`, sem comando); Confirmar **PARCIAL** (seção 6); "Está errado" **FALTA** (não há comando que rejeite/retrate) |
| 3 | **Por que você acredita nisso?** | Caminho destacado no grafo, passo a passo (passo 1 a 3 no protótipo), cartão de evidência por aresta, o que pesou na confiança | larga, clara larga, passo 2 de 3 estreita e clara | passo N de M | derivação (`derivations` + `evidence`) **FALTA** o comando `why`; conta da confiança **PARCIAL** (função existe); caminho no grafo **FEITO** (`neighbors` da afirmação, o mesmo widget do Explorador) |
| 4 | **Fila de revisão** | Abas Tudo/Lições/Fatos/Fusões/Conflitos/Cofre, lista com tipo, origem, confiança; painel central com "De onde veio (a fonte primeiro)", texto editável (Quando/Fazer/Porque, escopo, "vale para"), aviso "Onde entra se você aprovar"; ações Aprovar na memória, Editar e aprovar, Manter como hipótese, Rejeitar; "Aprovar em lote…" só com filtro e amostra; itens com taint com cadeado e **nunca em lote**; faixa da quarentena ao lado | larga, estreita, clara larga, clara estreita; "revisar lição" (estreita, clara); "aprovado na memória" (larga, estreita) | vazia, item selecionado, aprovado (voa para a memória), próximo item, lote com amostra | listar e contar por aba (`reviews --kind --state`), `review <id>`, aprovar com a chave (`confirmar --token`, `reissue`) e `reject` **TEM**; conflitos do cofre entram como itens; editar e aprovar, manter como hipótese, lote e fusões **FALTA** (R3, P3) |
| 5 | **Linha do tempo de um fato** | Tempo do mundo e tempo do registro, versões, quem mudou e por quê; marcador "hoje" | larga, clara larga, estreita | com uma versão, com várias, retratado | `show` traz `versoes[]` e `validade` (**PARCIAL**); falta o tempo do mundo por versão e "quem mudou e por quê" (T1, T2) |
| 6 | **Sincronização do cofre** | Pasta, estado (lendo, em dia, pausado), notas novas/alteradas, conflitos com diff, o que o motor escreveu | larga, clara larga, estreita | em dia, lendo, pausado, com conflito | `vault import/sync/export` **TEM** (resultado só no fim, sem progresso); listar cofres e estado **FALTA** (`Store::vaults()` existe, sem comando); conflitos com diff **FALTA** (fusão em três vias existe em `know-vault/merge.rs`, sem lista); "o que o motor escreveu" **PARCIAL** (`vault_writes`, sem comando) |
| 7 | **Inspetor de contexto** | Tarefas dos agentes à esquerda; orçamento de tokens (fixo, da tarefa, livre), bloco fixo, bloco da tarefa com citações e pontuações, cortado por orçamento, resposta do agente com citações usadas, estado do motor; "Abrir no Train" | larga, clara larga, estreita, clara estreita | com tarefa, sem registro | **FALTA tudo (P5)**: só há a tabela `context_log`; quem a escreve é o `know-context` (não existe). Tela sem dado real até lá |
| 8 | **Permissões por identidade** | As identidades que o `kalangod` reconhece à esquerda (o motor dos agentes; a plataforma de agentes inteira, com os agentes e Fluxos dela listados dentro, todos com a mesma concessão; outros programas da pessoa; `PLANO.md` 6.6); escopos lidos e propostos por chave, sensibilidades (comum, pessoal, sensível; segredo nunca), "o que é ferramenta e o que é só seu", faixa "Aplicado no banco, não na tela"; "Ver o que ele leu"; **repositórios por identidade** (fase C3 do `CODIGO.md`): os repositórios do índice de código, cada um com um interruptor por identidade (a concessão `repo:<id>`, só leitura), todos desligados por padrão e com a raiz de cada um à vista; mudar concessões fica desligado, com o motivo à vista, até o `kalangod` recusar a janela do Mind às ferramentas de tela (`PATCH-KALANGOOS.md` §5) | larga, clara larga, estreita, clara estreita | por identidade | concessões (`grants`) **FALTA** ler e gravar (nenhum comando); a lista de agentes e Fluxos vem do `kalangod`/Fluxos, **não do Mind** (dependência do KalangoOS) |
| 9 | **Quarentena** | Cartões "Ordem escondida" / "Imita o sistema" com trecho, fonte e motivo; nunca vai a agente; "abrir" | larga, estreita (sem claro) | vazia, com itens | `quarantine list` e `drop` **TEM** ("só a pessoa vê, nenhuma ferramenta lê"); o app é o único leitor legítimo e não oferece liberar; bloquear a fonte **FALTA** |
| 10 | **Esquecer e exportar** | Esquecer item, fonte, pessoa ou tudo, com a cascata visível; exportar (cofre Markdown, JSON) sem os itens com taint por padrão. Protótipo: confirmar, some aos poucos, esquecido | larga, clara larga, estreita | prévia, confirmando, esquecido | `forget --preview/--yes` **TEM** (item/nota/entidade/afirmação); esquecer **fonte, pessoa, tudo** **PARCIAL** (sem alvo "fonte"/"tudo"); `vault export` **TEM** (flags de taint e sensível) |
| 11 | **Ajustes** | Modelos (vetores, reordenação, d1), indexação que cede à pessoa, orçamento de contexto (nunca abaixo de 600 tokens, para a forma reduzida de um procedimento caber, `PLANO.md` 10), armazenamento e retenção, aprender com conversas/episódios; **Código** (repositórios do índice, estado da leitura, "a raiz mudou", arquivos não analisados e o motivo, "N arquivos com segredo no nome, não indexados" sem nomes, vigia sem vagas; `CODIGO.md`), **a desenhar** na fase C3 do índice | larga, clara larga, estreita (Código: nenhuma ainda) | — | retenção **PARCIAL** (`retention.rs` no armazém, sem comando); armazenamento **PARCIAL** (`stats`); modelos P2; orçamento P5; aprender com episódios P4; Código **FALTA tudo** (fases C1 a C4 de `CODIGO.md`) |
| 12 | **Primeiro uso** | Escolher ou criar o cofre, importar a Memória atual, o que o motor vai e não vai fazer | larga, estreita | — | `init`, `vault import`, `memoria importar` **TEM** |
| 13 | **Estados** | Vazio, indexando, motor desligado ("o serviço é ativado pelo soquete e sai depois de 10 minutos… não respondeu em 5 s"), erro ("não consegui abrir o banco… `SQLITE_BUSY`"), modelo ausente ("busca só por texto, falta o modelo de vetores") | cada um em larga, estreita, clara larga, clara estreita | os cinco | motor desligado **TEM** (conexão recusada/tempo); erro do banco **TEM** (a mensagem do serviço); **indexando** com progresso **FALTA** (nada informa andamento); **modelo ausente** **FALTA** (P2) |
| 14 | **Integração com o sistema** | "Agentes › Memória" leva ao app; chip "por quê?" na conversa; aviso "Lembrado"; ilha de atividade ao indexar; botão "Guardar como procedimento" na conversa (`PLANO.md` 6.8, **a desenhar**) | larga e estreita | — | fora do app: patches no KalangoOS (`PATCH-KALANGOOS.md`; o botão, §5), 5.4 |
| 15 | **Procedimentos** (`PLANO.md` 6.8, decididos em 2026-12-11) | Lista (nome, quando usar, Fluxo ligado, usos e resultado), detalhe e editor dos passos (com as duas contagens de tokens, do bloco inteiro até 450 e da forma reduzida até 240, cada uma com o limite das partes, e o "Aprovar" bloqueado acima delas; "escolher o Fluxo" só depois das mudanças (a) e (b) da 6.8), versões e propostas com a diferença e a origem em primeiro plano, rascunhos de agente só para leitura | **a desenhar** no FigCraft (página 39) antes do código; entra na barra lateral como nono destino quando desenhada | lista vazia, com propostas, "Aprovar" bloqueado com o passo e o motivo, editor e "Aprovar" desligados até o `kalangod` recusar a janela do Mind às ferramentas de tela, rascunho de agente, "precisa de nova aprovação", "difere da versão aprovada", "veio de outra máquina", "o Fluxo mudou desde que você aprovou" | falta tudo: tipo, tabelas e comandos (fase P5b); o `confirmar` de hoje só aceita revisões `lembrar` |

Painéis de apoio do design (não são telas, são a especificação): **Componentes** (nó do grafo por tipo/estado/taint,
arestas, chips de estado e procedência, medidor de confiança, cartão de evidência, filtros e legenda, item de fila e de
quarentena, linha do tempo bitemporal), **Movimento** (linguagem), **Princípios de design**, **Ícone do app**, **logo**.
Os nove quadros de "Fluxo 1/2/3" são protótipos (Por quê, Aprovar, Esquecer): viram os testes de interação (8.1).

### 3.2 Capacidades que o app precisa e o P1 não tem

| Capacidade | Situação | O que falta, concretamente |
|---|---|---|
| Resultado tipado (não texto) | PARCIAL | `--json` existe, mas o contrato é "a saída da CLI". Falta um conjunto de respostas JSON versionadas (`api: 1`) com os campos das telas |
| Busca com filtros e paginação | TEM (parcial) | `search --kind --status --source --since --until --scope --offset` e `total`: a barra de filtros e o "Mostrar mais" usam; faltam filtro de taint, validade no mundo e `facets` (pedido 2); busca vetorial/híbrida e "pedir" = P2 |
| Vizinhança / grafo | FEITO | `neighbors <alvo> --hops ≤3 --limit ≤500 --max-edges ≤2000 --offset N` (caminhada em largura pelas afirmações, pelos índices de sujeito e objeto; pedido N7). A meta do PLANO P6 (2 mil nós a 60 qps) foi medida numa tela com GPU em 11/12, sem vsync. No renderizador padrão (ngl), o layout, o arrasto, o zoom e o arrasto perto passam de 16,7 ms em 0 a 8,9 % dos quadros. A vista densa (zoom 0,5) ainda não cabe: de 6,7 a 37 % dos quadros passam de 16,7 ms. Com vsync, num monitor de 50 Hz, o app ficou em cerca de 33 ms por quadro até com 12 nós, um limite fora do grafo (`DESEMPENHO.md`) |
| Caminho / "por quê" | PARCIAL | `show` traz as evidências, a conta da confiança (`conta`) e as relações `deriva_de` (a tela "Por quê" usa isso); falta `why <afirmação>` (árvore de derivação, W1) e `path <a> <b>` (P6) |
| Linha do tempo de um fato | PARCIAL | `show` traz `versoes[]` e `validade` (mundo e registro); falta o tempo do mundo por versão e quem mudou (T1, T2) |
| Fila de revisão | TEM (parcial) | `reviews --kind --state --limit --offset` (cada aba carrega e conta pelo serviço), `review <id>`, `reject <id>`, `confirmar --token -- <id>` (token só pelo soquete, lido no clique); faltam `approve --edited`, `keep-hypothesis` e o lote (R3). Itens com taint nunca são confirmados |
| Reemitir token | TEM | `reissue <revisão>`: o token some no reinício (tmpfs) e a tela oferece "Pedir uma chave nova" (seção 6) |
| Quarentena | TEM | `quarantine list --limit --offset` e `quarantine drop`; o app não oferece `release` (o desenho não tem "liberar para o agente"); falta `block-source` |
| Cofres e sincronização | PARCIAL | `vaults` (lista, modo, último escaneamento, estado, contagens), resumo de `import/sync`; os conflitos vêm da fila (`reviews --kind conflito` e `cofre`/`marcadores_de_merge`). Faltam progresso, "lendo", diff e resolver (C1–C3) |
| Permissões | FALTA | `grants list/set` (só o app grava, também os `repo:<id>` do índice de código); o roteiro de agentes vem do `kalangod` |
| Contexto de agentes | FALTA (P5) | `context list/show` sobre `context_log` |
| Eventos / atualização ao vivo | FALTA | o protocolo é pedido e resposta; o app faz sondagem leve (5.2). Um `subscribe` (P2+) evitaria isso |
| Estado do motor e modelos | FALTA | `status` só diz quem respondeu; falta: indexando N de M, fila de vetorização, modelo presente, GPU (P2) |
| Esquecer por fonte, pessoa, tudo | PARCIAL | alvos além de nota/entidade/afirmação |
| Atalho de abertura / deep link | FALTA | nada no Mind; é do app (5.4) |

Essas leituras novas são pequenas (tabelas e funções do armazém já existem), mas **mexem no `know-daemon` e no
protocolo**, e o P1 está em validação por críticos: nada disso entra antes de o P1 ser aprovado (seção 7, trilha S).

## 4. Regras que valem para toda tela (do KalangoOS e do `AGENTS.md`)

Design primeiro (pixel match com o FigCraft; nenhuma tela existe em código antes de existir no design: o design está
aprovado); tokens do design (`tokens-dark.css`, `tokens-light.css`) e tema claro; **sem sombras**; cantos 8
(janela e painéis), 6 (cartões, chaves), 4 (controles); círculos só em pontos, chaves e botões da janela; telas que se
auto-ajustam (colunas que cabem, conteúdo que rola, painéis que cedem; nenhuma largura fixa de janela); strings em
pt-BR por `tr("English")` com catálogo, identificadores em inglês; sem tela duplicada; nunca apps ou telas de outro
sistema; testes que capturam e comparam; ícones comparados ampliados (borda desenhada, tamanho, vão); CSS do usuário
em `~/.config/gtk-4.0` não pode redondear botões nem tirar o preenchimento (carregar em
`STYLE_PROVIDER_PRIORITY_USER + 1`; usar `auditar-botoes.py`); desempenho medido antes e depois.

## 5. Arquitetura do app

### 5.1 Onde mora e como se chama

Crate **`know-app`** no workspace do Mind (como o `PLANO.md §5.1`), binário **`kalango-mind-app`** (acompanha o
`kalango-mind` da CLI e o `kalango-train-app` do Train), id do aplicativo `os.kalango.Mind`. É **cliente fino**: não
abre o banco, não contém regra de conhecimento; fechar a janela não para nada. Depende de `know-core` (tipos,
confiança, i18n) e de `know-daemon` só pelo cliente do soquete (nunca de `know-store` no código de produção: o
serviço segura o `mind.db.lock`, o app **não pode** abrir o banco como o Train faz com o dele). Dependências
novas: `gtk4` 0.9 (`v4_14`), `async-channel`, `serde_json`, e `rustix` (já no workspace) para o token.

### 5.2 Módulos (espelham o Train, com as trocas necessárias)

```
crates/know-app/
  src/main.rs          argumentos, GApplication única, ações (--section, --node, --why, --review)
  src/daemon.rs        cliente do soquete: pedido {args}, resposta {ok,out,err}, tempos por tipo, "motor desligado",
                       iniciar o serviço quando o soquete não responde (sem root, sem shell, como o Train faz)
  src/api.rs           funções tipadas sobre o soquete: search(), show(), stats()... (monta os args, lê o JSON)
  src/worker.rs        uma thread que dona as conexões; fila de pedidos com geração (descarta resposta velha);
                       respostas voltam ao laço do GTK por async-channel
  src/data.rs          tipos de linha (o que a tela lê), conversões do JSON do serviço
  src/vm/<tela>.rs     modelos de visão: estado → texto, cor, tom (funções puras, testadas sem GTK)
  src/ui/mod.rs        janela, barra lateral/seletor (larga ↔ estreita), roteamento das telas
  src/ui/<tela>.rs     uma tela por arquivo
  src/ui/widgets.rs    rótulos, chips, botões, cartão, faixa, estado vazio, esqueleto, medidor de confiança
  src/ui/graph.rs      widget do grafo (8.4)
  src/ui/anim.rs       relógio de quadros e molas (copiado do Train)
  src/confirm.rs       entrega segura do token (seção 6)
  src/style.rs         tokens escuro/claro + regras CSS (uma constante por tela em src/style/<tela>.rs)
  src/i18n.rs          tr()/trf() com catálogo; locales/pt_BR/<tela>.json (um arquivo por tela)
  src/motion.rs        molas do "Movimento" do design (rápida, suave, elástica, lenta), movimento reduzido
  src/icon_data.rs     ícones desenhados (mesma técnica do Train; comparar ampliado)
  src/sample.rs        (só teste) cofre e fatos inventados; src/tests/<tela>.rs
  tests/               captura e comparação (8.3), tamanho de janela, fluxos do protótipo
  goldens/<tela>/      PNG 1x exportados do FigCraft + geometria (8.2)
```

**Fio de interface.** Nenhuma chamada ao serviço, nenhuma leitura de arquivo e nenhum cálculo de layout do grafo no
fio principal do GTK. Toda interação com o serviço passa pelo `worker`; cada pedido carrega uma `gen` e a tela só
aplica a resposta mais nova (digitar na busca com atraso de 120 ms; resposta velha é jogada fora). Pedidos longos
(`vault import/sync/export`, `forget --yes`) vão em conexão própria e a tela mostra andamento indeterminado até o
serviço informar progresso (FALTA, 3.2).

**Atualização.** Sem eventos, o app sonda `stats` (ou `status`) a cada 5 s **só enquanto a janela está visível e
ativa**; fechada ou minimizada, não manda nada, para não manter vivo um serviço que sairia sozinho depois de 10 min.

**Estados do motor** (as cinco telas de "Estados") viram um `EngineState` único no modelo de visão: `Ready`,
`Starting`, `Off` (conexão recusada ou resposta > 5 s), `Error { code }` (`SQLITE_BUSY` etc., mensagem do serviço
traduzida), `Indexing { done, total }` (quando o serviço informar), `ModelMissing { name, size }` (P2). Todas as telas
leem esse estado e mostram a faixa do design; nenhuma tela inventa o seu.

### 5.3 Reaproveitamento (Train, shell, KalangoOS)

- **Copiar do Train, com a origem anotada em comentário**: `anim.rs`, `motion.rs`, `i18n.rs`, `widgets.rs` (rótulo,
  chip, botão, segmentado, cartão, faixa, estado vazio, esqueleto, `flow`/`Packed`/`Wrap` das telas que se ajustam),
  `style.rs` (a estrutura; os valores vêm dos tokens), técnica de ícones desenhados, `worker.rs` (padrão), `daemon.rs`
  (padrão de "iniciar como processo da pessoa"). O Train já copia o padrão de `kalango-i18n` e de `kalango-movimento`
  em vez de depender deles; seguimos igual para a primeira versão.
- **Decisão pedida (10.5)**: extrair um crate comum `kalango-ui` (widgets, tokens, anim, ícones) no repositório do
  KalangoOS quando o Mind for o terceiro app a copiar. Até lá, um teste confere que os tokens do `style.rs` são iguais
  aos arquivos `tokens-*.css` do design (vendorizados em `design/tokens/`).
- **O que é só do Mind** (nada no Train): o widget do grafo, o cartão de evidência com SHA, a linha do tempo bitemporal,
  o medidor de confiança com a conta, a faixa de nó com taint.
- **Shell** (Configurações › Agentes › Memória): fica como cliente do `status`/`stats` e ganha o botão "Abrir Kalango
  Mind"; não vira outra tela de conhecimento (sem tela duplicada). Hoje essa página lê a `memoria.json`; passa a ler o
  serviço quando os nomes antigos `memoria.*` chamarem as novas ferramentas (P2).

### 5.4 Como o app abre

- **Aplicativo único** (`GApplication` sem `NON_UNIQUE`, ao contrário do Train, que abre uma janela por execução), com
  `HANDLES_COMMAND_LINE`: uma segunda chamada confere os argumentos dela, passa a linha de comando à primeira e sai; a
  janela aberta vem à frente e vai para a seção, o fato e a busca pedidos (sem argumentos, só vem à frente). Argumentos:
  `--section explorer|review|timeline|why|vault|context|permissions|quarantine|forget|settings`, `--fact <id da
  afirmação>` (abre o detalhe, ou a linha do tempo / o "por quê" com `--section`) e `--search <texto>`.
  **Ainda não**: `--node`, `--why`, `--review` e o
  esquema `kalango-mind://node/<id>`; eles só servem aos abridores do KalangoOS abaixo, que também são futuros.
- **Abridores**: Configurações › Agentes › Memória (botão); lançador/dock (ícone `kalango-mind` já em `icones/`);
  atalho **Ctrl K** dentro do app (campo de busca); "Abrir no Kalango Mind" no Train (um rastro → `--node` ou, a partir
  da P4, a lista de episódios); chip "por quê?" na conversa do shell (`--why`); aviso "Lembrado" (`--review`); ilha de
  atividade (abre `--section vault`). Os quatro últimos são patches no KalangoOS (`PATCH-KALANGOOS.md`).
- **Diálogos e apps do sistema, nunca os do GNOME**: "Escolher outra pasta…" (primeiro uso) e "Salvar a exportação JSON"
  usam `gtk::FileDialog`, e "Ver o registro" / "Abrir a pasta" usam `gtk::FileLauncher`. No KalangoOS a sessão liga
  `GDK_DEBUG=portals` e o `kalangoos-portals.conf` manda o `FileChooser` para o seletor do `kalango-shell`
  (`arquivos_seletor.rs`); o texto abre no Editor do sistema (`kalangoos-mimeapps.list`: `text/plain=os.kalango.Editor`).
  Fora do KalangoOS (o laboratório) vale o que a máquina tiver; o app não traz seletor próprio.
- **"Ver o registro" mostra o registro de verdade**, venha o motor de onde vier: subido pela janela ("Ligar o motor"),
  ele escreve em `$XDG_DATA_HOME/kalango/mind/logs/knowd.log` (a pasta do próprio Mind, que o KalangoOS tira dos
  agentes como tira o banco; pasta 0700, arquivo 0600, uma linha com a hora e quem o ligou a cada vez); subido pelo
  soquete (o caso normal no KalangoOS), escreve no diário do systemd da pessoa. O botão abre o mais recente dos dois: o
  arquivo, ou as últimas 2000 linhas do diário (`journalctl --user -u kalango-knowd.service -u
  'kalango-conhecimento-*.scope'`, o serviço e o trabalho de fundo) gravadas em `knowd-journal.log` ao lado (0600). Sem
  nenhum dos dois (um diário sem nada do motor também conta assim), o aviso diz que ainda não há registro do motor na
  conta; um diário que não se lê (sem o `journalctl`, ele saindo com erro ou sem terminar em 5 s) é dito como tal, e,
  havendo o arquivo, o botão abre o arquivo e diz ao lado que o diário, que pode ser mais novo, não se leu. Um clique
  enquanto o registro é lido não pede outro. Um "Ligar o motor" que
  falha deixa as linhas dele no arquivo, mas não a hora: o diário do motor que roda continua sendo o mais recente. O
  registro da versão anterior (`$XDG_STATE_HOME/kalango/mind-app/knowd.log`) passa para a pasta nova. O botão é a ação
  do app `show-log`; "JSON" + "Exportar…" também é uma ação, `export-json` (os testes da ISO do KalangoOS as chamam pelo
  barramento da sessão): ela traz a janela para a frente e, pedida antes de o motor responder, espera por ele até 60 s,
  perguntando por ele a cada 2 s, pelo código, mesmo com a janela atrás de outras (o teste de tela não cobre esse caso;
  depois disso o aviso diz que não começou), e com o diálogo de salvar aberto um segundo pedido não abre outro. O teste de tela clica no botão do
  aviso e confere que ele fica no mesmo lugar em todos os casos, e manda a `export-json` com o motor ainda desligado (o
  diálogo abre quando ele sobe).

## 6. Fluxo seguro de confirmação (o token)

Regra do projeto: **nada que um chamador diga confirma**. Um pedido "lembre que…" cria um item pendente e um token de
uso único; o serviço guarda só o SHA-256 em `reviews.token_sha256`; o token vai uma vez para
`$XDG_RUNTIME_DIR/kalango/mind-confirm/<revisão>.token` (pasta 0700, arquivo 0600, aberto com `openat` e
`O_NOFOLLOW`, sem seguir links) só como **entrega** à sessão da pessoa; a confirmação é conferida contra o hash, nunca
contra o arquivo. O sandbox do `kalangod` nega essa pasta aos agentes.

O app é o cliente legítimo. Fluxo:

1. A fila mostra o item `lembrar` pendente (texto, origem, "orienta agentes?", escopo) vindo de `reviews` (FALTA, 3.2).
2. A pessoa clica **Aprovar na memória**. O clique é a única ação que lê o token; nada é lido ao abrir a tela.
3. `confirm.rs` abre `$XDG_RUNTIME_DIR/kalango/mind-confirm` pelo mesmo caminho seguro do serviço (`know_daemon::confirm`
   expõe `confirm_dir`/`private_dir_at`; falta uma função pública `read` que abra `<revisão>.token` relativo ao
   descritor com `O_NOFOLLOW`, confira dono = uid e modo 0600, e leia até 64 bytes; hoje só há `issue`/`burn`/
   `matches`), recusa links, arquivo de outro dono ou permissão frouxa.
4. Envia `{"args":["confirmar","<revisão>","--token","<token>"]}` **pelo soquete** (o token nunca vai em argv de
   processo, em variável de ambiente, em registro, em modelo de visão, em texto de widget ou em captura de tela),
   apaga a cópia da memória (`zeroize` do buffer) e mostra o resultado. O serviço queima o arquivo.
5. Sem arquivo (reinício da máquina, saída da sessão, itens antigos): o app **não confirma**; mostra "Sem chave de
   confirmação: peça de novo" e oferece `reissue` (FALTA; decisão 10.4). Itens colados e itens com taint **não têm token
   e nunca podem ser confirmados pelo app**: só Manter como hipótese, Editar, Rejeitar.
6. Aprovação em lote: só itens sem taint, com filtro explícito e amostra obrigatória (o design diz "Conferir amostra de
   2"); cada item usa o seu token, um pedido por item, parando no primeiro erro.

O que esse desenho **não** impede, e que o plano deve dizer em voz alta: (a) um processo do mesmo uid **fora** do slice
dos agentes que leia o arquivo do token consegue confirmar; (b) uma sessão de controle de tela do agente
(`kalango-tela`, que injeta ponteiro e teclado pelo protocolo com portão do niri) poderia **clicar** em "Aprovar".
Mitigações propostas, a validar com o `kalangod`: o controle de tela não age em janelas do `os.kalango.Mind` (regra de
janela no portão do niri), ou o botão exige um segundo gesto que o injetor não faz (decisão do mantenedor, 10.6). Isso
é do KalangoOS, não do app; fica registrado como risco R2.

## 7. Ordem de construção: fatias verticais pequenas

Cada fatia = tela + dados reais do serviço + testes + captura comparada com o design + revisão cega (gauntlet:
"APROVADO/REPROVADO" por um crítico sem contexto; o construtor corrige; novo crítico julga de novo, até aprovar).
Duas trilhas:

- **Trilha S (serviço)**: pequenas leituras e escritas no `know-daemon`/`know-store` que o app precisa (3.2), cada
  uma com teste de escopo e de não-confirmação. Só começa depois de o P1 ser aprovado. Um agente por vez, mexe em
  `crates/know-daemon` e `crates/know-store`.
- **Trilha A (app)**: `crates/know-app`. Não toca o código do serviço; quando precisa de comando que não existe,
  desenvolve contra o que existe e registra o pedido na trilha S.

### 7.1 Fatia F0 (sequencial, 1 agente): fundação

Esqueleto do crate; `style.rs` com os tokens escuro e claro e as regras da janela; `i18n` + catálogo por tela;
`motion`; `widgets` base; `daemon.rs` + `api.rs` + `worker.rs` (status, stats); janela com barra lateral (larga) e
seletor no cabeçalho (estreita), troca larga/estreita por largura do espaço (sem tamanhos fixos); campo de busca do
cabeçalho; **faixa de estado do motor** (`EngineState`); o cofre de teste inventado; o **harness**: serviço de teste
em pasta temporária, captura, exportação dos ouros do FigCraft, comparador, medida de geometria (seção 8). Saída:
janela vazia do design (cabeçalho, barra, faixa de estado) bate com o ouro "Estado · vazio" e "Estado · motor
desligado", largo/estreito/claro; `cargo test -p know-app` verde; nenhum acesso ao home real.

### 7.2 Ondas (depois da F0)

Telas **só com dados do P1** primeiro; as que pedem a trilha S depois. No máximo **2 construtores ao mesmo tempo**
(regra da fila noturna; se a pessoa liberar 3, a onda 1 cabe em 3). Cada construtor é dono dos arquivos da sua tela
(`ui/<tela>.rs`, `vm/<tela>.rs`, `style/<tela>.rs`, `locales/pt_BR/<tela>.json`, `tests/<tela>.rs`,
`goldens/<tela>/`), então não há conflito de arquivo; os pontos compartilhados (`ui/mod.rs`, `style.rs`,
`i18n.rs`, `ui/widgets.rs`) mudam só na F0 ou pelo integrador, que registra uma linha por tela. Um widget que duas telas
precisam sobe para `widgets.rs` pelo integrador, não por quem o inventou.

| Onda | Fatias (uma tela por agente) | Dados | Depende de |
|---|---|---|---|
| 1 | **V1 Primeiro uso + Estados** (vazio, motor desligado, erro; "indexando" e "modelo ausente" só a casca) — **V2 Esquecer e exportar** | `init`, `vault import`, `memoria importar`, `status`, `stats`, `forget --preview/--yes`, `vault export` (**TEM**) | F0 |
| 2 | **V3 Cofre** (pasta, importar, sincronizar, exportar; estado e conflitos só quando a trilha S entregar `vaults`) — **V4 Explorador: busca, lista e inspetor + Detalhe do fato** (sem grafo) | `search`, `show` (**PARCIAL**), `vault sync`; S1: `search` com filtros/offset, `show` completo, `vaults` | F0; S1 |
| 3 | **V5 Fila de revisão + Quarentena + confirmar** — **V6 Grafo** (widget + foco por vizinhança, filtros, minimapa; **feito**: `neighbors` no serviço, pedido N7) | S2: `reviews`, `reject`, `reissue`, `quarantine`; S3: `neighbors` | V4 (inspetor); S2; S3 |
| 4 | **V7 Por quê + Linha do tempo** — **V8 Permissões + Ajustes** | S4: `why`, `timeline`, `grants`; retenção | V4, V6; S4 |
| 5 | **V9 Inspetor de contexto** (P5) — **V10 Integração com o sistema** (patches no KalangoOS: botão, chip, aviso, ilha; app único e esquemas) | `context_log` (P5); PR no KalangoOS | P5; V5 |

O que fica **para depois do P1** (e não é construído pelas ondas 1 a 2 além da casca; o grafo entrou depois, com o
`neighbors`): "pedir"
(pergunta em linguagem natural), busca vetorial e híbrida (P2), extração, fusões e conflitos (P3), episódios do Train
(P4), inspetor de contexto com dados (P5), comunidades e mapas (P7), e os aviso/ilha/chip do shell. Cada tela entregue
mostra o **estado vazio verdadeiro** do que ainda não tem dado, nunca dado inventado (o design do inspetor com
tarefas só existe com dado real).

## 8. Estratégia de testes e de desempenho

### 8.1 O serviço de teste

Nunca o home real, nunca o cofre real, nunca a GPU sem `KALANGO_KNOW_GPU=1`, dados sempre inventados (a família do
design: Marina Duarte, Orla, Maré Alta, `exemplo.test`; o mesmo vocabulário nos ouros e no fixture).

- **O serviço roda como subprocesso** (`kalango-knowd`) com `XDG_RUNTIME_DIR` e `XDG_DATA_HOME` numa pasta temporária
  curta e 0700 (limite de caminho de soquete), `KALANGO_KNOWD_WATCH=0`, `KALANGO_KNOWD_IDLE_SECS` alto. Subprocesso e
  não em processo: `XDG_RUNTIME_DIR` é variável global e o fluxo do token depende dela; testes em paralelo
  se atropelariam.
- **O fixture é produzido pela mesma porta da produção**: `init`, `vault import` do corpus `testes/corpus-cofre`
  ampliado com as notas inventadas do design, `remember` (cria o pendente e o token), `memoria importar`. O que a P1 não
  consegue produzir (hipótese de lição, fusão, conflito, afirmação com versões, taint de página, quarentena) entra por
  um ajudante de teste que usa a **API pública do armazém** (`insert_assertion`, `add_review`, `add_quarantine`) com
  o serviço parado; nenhum modelo falso, nenhum atalho no app (`AGENTS.md`: testes de modelo usam o modelo real;
  aqui não há modelo na P1).
- Camadas: (1) funções puras dos modelos de visão (sem GTK; a maior parte dos testes, como o `tests.rs` do Train);
  (2) o cliente contra o serviço de teste (mensagens, tempos, "ocupado", motor desligado, resposta > 5 s com um
  `kalango-knowd` com `test-hooks`); (3) o fluxo do token (item pendente → arquivo → clique → confirmado; arquivo
  falso/link/permissão frouxa → recusa; token errado → recusa; item com taint → sem botão); (4) GTK com display
  (`KALANGO_MIND_GTK=1`, `#[ignore]` como o `gtk_smoke` do Train); (5) captura e comparação (8.3); (6) os três
  fluxos do protótipo como roteiros (Por quê passo 1→3, Aprovar 1→3, Esquecer 1→3).
- Testes de tradução: todo `tr("…")` tem entrada no catálogo pt-BR; nenhuma string de pessoa fora de `tr()`.
- Testes do `AGENTS.md` que o app herda: a lista do banco nunca mostra o que o escopo da pessoa não cobre; esquecer pela
  tela some dos bytes do banco depois do checkpoint (o teste do serviço roda; o do app confere a tela).

### 8.2 Ouros (goldens) do FigCraft

Slice F0 exporta, do `KalangoOS-DesignSystem.figcraft` (servidor headless do FigCraft, `export` do nó, **não** do
aplicativo aberto: a regra do projeto é editar só pelo aplicativo, e aqui só se lê), **o nó da janela do app** de cada
quadro (sem papel de parede, barra nem dock) a 1x, em PNG, mais um JSON de geometria por tela (`x, y, w, h` e cor de
preenchimento dos nós nomeados: barra lateral, cabeçalho, cartões, botões, chips, ícones). Vão para
`testes/design/<tela>-<variante>.{png,json}`, com o SHA-256 do `.figcraft` de origem no manifesto. Se o export em 1x do
nó da janela não for possível, o fallback é exportar o quadro todo e recortar pelo retângulo do nó, e isso fica
registrado no manifesto. Feito: 88 ouros (escuros e claros; largos, de 1 024 e de 480 px) em `testes/design/`, a 1x,
com o SHA-256 do `.figcraft` em `testes/design/manifesto.json`. Quem os gera é `scripts/exportar-ouros.py
<arquivo.figcraft> [filtro] [--paralelo N]`, com o `figcraft-cli` 0.20 ou mais novo (o formato salvo pelo 0.20 tem nós
espelho, cujas propriedades vêm da fonte com as trocas por cima, e guarda o tipo e o texto em `kind`); só lê o arquivo.

### 8.3 Captura e comparação

Duas fontes de captura, a mesma comparação:

- **Rápida (todo teste de tela)**: GTK com display virtual (Xvfb) e `WidgetPaintable` → textura → PNG, no tamanho da
  variante (largo ≈ 1400 × ~790 como a janela do quadro; estreito 480 × ~516; medir no nó), fonte Inter e JetBrains
  Mono instaladas, sem animação, relógio e dados congelados (hora do quadro: "dom 15 nov 02:00"; o fixture grava as
  datas relativas ao mesmo "agora").
- **Fiel (por onda, antes de aprovar)**: a sessão aninhada do niri do KalangoOS sobre Xvfb, como o
  `scripts/capturas.sh` do Train (`niri msg action screenshot-window`, janelas flutuantes, sem sombra nem animação,
  `prefer-no-csd`), porque só ela mostra a janela como o sistema a mostra.

**Comparação** (um binário de teste, `know-app/tests/pixel.rs`, ou `scripts/comparar.py` com `python3 -I`):

1. Geometria: para cada nó nomeado do JSON do design, o widget de mesmo nome (`set_widget_name`) tem retângulo
   dentro de **±1 px** e, para cor de preenchimento chapada, o pixel central da captura difere **≤ 3 por canal**.
   Esta é a verificação que pega desalinhamento de ícone e de coluna, a que o PNG sozinho esconde.
2. Pixel: diferença por pixel em RGB, depois de **reduzir os dois a metade com filtro de caixa** (para absorver a
   suavização de texto, que o FigCraft e o Pango desenham diferente). Falha se **mais de 1,5 %** dos pixels
   diferirem mais de **12/255** em algum canal, ou se algum bloco de 32 × 32 px passar de **8 %**. O canvas do
   grafo não tem tolerância própria: o cofre de teste tem outros nós que o mock do design (outros nomes, outra
   vizinhança), e as posições saem do layout de forças, que é determinístico (mesma semente, mesma ordem), mas não
   têm por que cair nas do mock. Por isso as telas com grafo têm limites próprios na seção `[frozen]` de
   `crates/know-app/tests/pixel.toml` (o medido com uma pequena folga), cada uma com a nota "com o grafo (N7)", e não os
   limites gerais. O que é conferido no canvas:
   - os controles (zoom, foco, legenda, minimapa, "Legenda") ficam a ±1 px dos lados do canvas do design;
   - os nós desenhados em cheio ficam inteiros dentro do canvas, sem sobrepor outro nó e sem ficar sob um controle;
   - o foco do Explorador está entre eles, e o botão "Sair do foco" aparece em toda largura.
3. Estas são **tolerâncias iniciais**: a F0 calibra uma vez numa tela que já foi aprovada a olho (o Train tem as
   suas comparações em `docs/capturas/comparacao`), congela os números em `tests/pixel.toml` e **qualquer
   aumento por tela precisa de uma nota no commit** explicando o motivo (texto, fonte).
4. Em falha, o teste grava o par e o mapa de diferença em `target/mind-capturas/` (nunca no repositório) e imprime a
   porcentagem e o bloco pior.
5. Além do pixel, o olhar: ampliar lado a lado e conferir o alinhamento de cada ícone (borda desenhada, tamanho,
   vão), como pedem as regras do KalangoOS; as comparações aprovadas ficam em `docs/capturas/` (JPG, como no Train).

Auto-ajuste: varredura de largura de janela de 480 a 1640 em passos que cruzam os pontos de quebra; o teste falha se
algum widget ficar cortado ou com largura mínima maior que o espaço (como o `KALANGO_TRAIN_DEBUG_WIDTH` do Train), se
houver rolagem horizontal, ou se o tamanho mínimo da janela passar de 480 px.

Feito em `know-app/src/display_tests.rs` (`#[ignore]`: precisa de um Xvfb e do app compilado desta árvore;
`FONTCONFIG_FILE=<fontconfig com a Inter> KALANGO_MIND_DISPLAY=:98 cargo test -p know-app -- --ignored display_`):
as 11 telas e o primeiro uso em 8 larguras
(480 a 1640) contra um serviço próprio com o corpus inventado. Falha se a janela crescer além do tamanho dado ou se um
widget com nome sair dela de lado; e confere a ±1 px a moldura de cada tela contra o seu ouro (trilho, busca,
controles da janela; as colunas de largura fixa em `COLUMNS`). O desenho tem 1 px de borda de janela que o app deixa
ao compositor: o que se prende à esquerda/topo fica 1 px para dentro no ouro, o que se prende à direita/base 1 px
para fora. As capturas usam a Inter do desenho (a fontconfig do laboratório, `~/.cache/mind-app/fontes/fonts.conf`; o teste
falha se ela não achar a Inter). O pixel de cada tela é julgado contra `know-app/tests/pixel.toml`: o padrão do plano
e, por ouro, o número medido quando a tela foi aprovada a olho, com margem pequena e o motivo (os dados do corpus
não são os do desenho). Os números e o mapa de diferença de cada tela ficam em `target/<perfil>/mind-capturas/`, e
as comparações lado a lado (ouro | app) em `docs/capturas/`.

### 8.4 Desempenho

Orçamentos a medir e escrever em `docs/DESEMPENHO.md` (antes e depois, números, máquina de referência):

- **Busca e lista**: o serviço faz a busca com 100 000 unidades em p95 17 ms; a lista de resultados e a fila usam
  `gtk::ListView` com `gio::ListStore`, **virtualizadas** (só as linhas visíveis existem como widget), carregando por
  janelas de 50 a 200 (o serviço ainda não pagina: até lá, `--limit` maior e "mostrar mais"). Meta: rolar 100 000 itens
  sem quadro acima de 16 ms; memória do app em repouso com 100 000 resultados carregados em janelas < 80 MB (a medir).
- **Nada síncrono no fio de interface**: nenhuma chamada ao soquete, nada de `std::fs` e nenhum layout de grafo no fio
  principal; um teste com um serviço de teste lento (`test-hooks`) confere que o fio responde (quadro < 50 ms) enquanto
  a busca demora.
- **Grafo**: começa pelo caso de uso do design (foco por vizinhança, ≤ 50 nós por pedido, ≤ 300 visíveis) com o
  `gtk::Snapshot` (nós de renderização GSK, GPU quando o renderizador for GL/Vulkan, cairo como queda); texto do nó em
  `pango::Layout` em cache; só desenha o que está na área visível; layout de forças incremental (Barnes-Hut a partir de
  ~500 nós) numa thread, posições devolvidas por canal, com orçamento de 4 ms por quadro. Meta da P6 do plano: **2 mil
  nós a 60 qps**, medida numa tela com GPU em 11/12 e 16/12 (`DESEMPENHO.md`): sem vsync, com 2 mil nós, 97,9 % dos
  quadros ou mais de cada trecho cabem em 16,7 ms, e todos os da vista densa; com vsync, o GNOME 46 em X11 desta
  máquina segura qualquer janela GTK 4 em 30 a 40 ms, e o Wayland não foi medido; a versão 1 só promete 300.
- **Arranque e repouso**: a janela abre antes do primeiro dado (esqueleto do design) e a primeira busca não bloqueia;
  o app não sonda enquanto está oculto; RSS em repouso com a janela aberta e vazia a medir (alvo declarado só depois da
  medida, sem número inventado).
- **Anti-vazamento**: reutilizar as técnicas do KalangoOS (`testar-memoria.sh`, janelas escondidas, ciclo de referência
  do dock) e rodar o app 200 trocas de tela e conferir que o RSS não cresce.

## 9. Riscos

| # | Risco | Efeito | Resposta |
|---|---|---|---|
| R1 | O serviço é uma CLI em soquete: texto/JSON frouxo, sem eventos nem progresso | O app vira um parser frágil; estados "indexando" e "andamento" não têm dado | Trilha S entrega respostas JSON versionadas e `status` com andamento **antes** das telas que dependem; até lá o app só usa campos que um teste de contrato fixa; um teste de contrato por comando quebra se o serviço mudar |
| R2 | Clique do app confirma; um injetor de entrada (`kalango-tela`) ou processo do mesmo uid fora do slice pode confirmar | A garantia "nada confirma sozinho" depende do sandbox do `kalangod`, não do app | Seção 6; regra de janela no portão do niri e/ou gesto extra; teste de fumaça no KalangoOS com o controle de tela tentando aprovar |
| R3 | O token some no reinício (tmpfs) | Itens `lembrar` pendentes ficam inconfirmáveis; a pessoa acha que "não funciona" | `reissue` (decisão 10.4); o app explica o estado; o serviço pode reemitir ao subir |
| R4 | Ouro e captura não são comparáveis (fonte, antialiasing, escala dos PNGs da vitrine) | Teste de pixel instável ou frouxo demais | Exportar do `.figcraft` a 1x; geometria por nó como verificação principal; calibração única e congelada (8.2–8.3) |
| R5 | A janela larga do design é um quadro de desktop 1640, a janela real do sistema pode ter outro tamanho | Comparar com tamanho errado | Medir o nó da janela no `.figcraft`; testar também 3 larguras intermediárias só por auto-ajuste (sem ouro) |
| R6 | Grafo com 2 mil nós a 60 qps é a parte de maior risco técnico | Atraso; tentação de "imagem" do grafo | Versão 1 só com foco por vizinhança (≤ 300); P6 mede a meta cheia; o grafo nunca é imagem (`AGENTS.md`) |
| R7 | O P1 muda enquanto o app é construído (críticos ainda estão reprovando rodadas) | Contratos quebram | A trilha A começa pela F0 e pela onda 1 (comandos que o P1 já fechou); testes de contrato; congelar o protocolo na aprovação do P1 |
| R8 | Telas sem dado real no P1 (inspetor de contexto, permissões, linha do tempo, indexando, modelo ausente) | Pressão para inventar dados | Regra: tela só com dado real; até lá, estado vazio verdadeiro; nada de dado de exemplo em produção |
| R9 | Cópia de widgets entre Train, Cast, Audio e Mind | Divergência de aparência e correção em quatro lugares | Decisão 10.5; teste de tokens contra o design; anotar a origem de cada arquivo copiado |
| R10 | Dados pessoais em captura | Vazamento | Fixture 100 % inventado; capturas só do serviço de teste; revisão cega confere |
| R11 | A sondagem mantém o serviço vivo | Perde-se o ganho de memória em repouso | Sonda só com a janela visível e ativa |
| R12 | Concorrência de agentes compilando (cadeado do cargo, oomd) | Lentidão, morte da sessão | Trabalho pesado por `kalango-limitado`, diretório de destino persistente por repositório, `sccache` ligado, no máximo 2 construtores |

## 10. Decisões que dependem da pessoa

1. **Nome do app e do binário.** Proposta: crate `know-app`, binário `kalango-mind-app`, id `os.kalango.Mind` (o
   `PLANO.md §13` diz `kalango-know`, mas a CLI já virou `kalango-mind`). O nome "Kalango Mind" ainda é provisório.
2. **Onde o app mora.** Proposta: no workspace do Mind (`crates/know-app`), como pede o plano, não em um repositório
   próprio. Alternativa: repositório separado como o Train, se for ser publicado com outro ritmo.
3. **O grafo entra na primeira versão?** O PLANO diz P6. Proposta: **sim, em versão reduzida** (foco por vizinhança de
   1 a 2 saltos, ≤ 300 nós, sobre `entities`/`assertions`/`links` que o P1 já grava, com o comando `neighbors`
   simples) na onda 3; o grafo grande, caminhos e comunidades ficam P6/P7. Sem o grafo o Explorador do design
   (a tela principal) não tem seu centro; com ele, adiantamos a P6 sobre dado real.
4. **Reemitir token.** Aceita um `reissue <revisão>` que qualquer par autenticado (mesmo uid, fora do slice dos
   agentes) peça? Ele só reescreve o arquivo (a decisão ainda é do clique); mas amplia a superfície do item (a).
5. **Crate comum de UI** (`kalango-ui`) no KalangoOS, ou seguir copiando por app?
6. **Proteção do clique** contra injeção de entrada (R2): regra no portão do niri, gesto extra ou aceitar o risco
   documentado.
7. **Antecipar as telas antes do P6** e **construtores simultâneos**: proposta de 2 (regra atual da fila noturna);
   com 3 a onda 1 termina antes.
8. **Atualização ao vivo**: aceitar a sondagem leve agora ou pedir `subscribe` no serviço antes da V3?
9. **Telas sem dado (contexto, permissões, linha do tempo)**: entregar só a casca com o estado vazio ou esperar a
   fase do dado (proposta: esperar, para não ter tela morta no produto).
10. **Escopo de "esquecer tudo" e "esquecer uma pessoa"**: precisam de um alvo no serviço e de aprovação com cascata.

## 11. Não verificado (leia antes de confiar)

Estado em dezembro de 2026, depois das rodadas de crítica do app (o texto do plano original, de antes de existir
código, saiu daqui):

- O app compila e é testado: `cargo test --workspace` (os testes de serviço rodam contra o `kalango-knowd` real) e os
  testes de tela de `know-app/src/display_tests.rs`, que pedem um Xvfb e por isso ficam `#[ignore]` (§8.3).
- A captura rápida (`WidgetPaintable` → textura → PNG) funciona no Xvfb; a captura fiel pela sessão aninhada do
  niri **não** foi feita para este app.
- As 11 telas de `screens()` em `display_tests.rs` (as 24 comparações de `docs/capturas/`, larga e 480 px) foram
  comparadas com os seus ouros escuros de dois jeitos: pelo teste da moldura (as âncoras de cada tela a ±1 px do ouro,
  as colunas, a janela que não cresce e nada fora dela, em 8 larguras) e a olho. Os ouros escuros de **estados**
  (`estado-vazio`, `estado-erro`, `estado-motor-desligado` e `explorador-no-com-taint`, largos e de 480 px) **não**
  estão no teste: foram vistos só a olho, contra as capturas `w-*`/`e-*` do passeio do laboratório.
- O teste de tela captura o primeiro estado de cada seção. O item aberto, "Pedir uma chave nova" e a prévia do
  esquecer foram vistos no passeio do laboratório, a 1640 e a 480 px (passos 22–24 e `n*-480`); não há moldura de
  teste para esses estados.
- O pixel **não** compara com o desenho: os dados do corpus de teste não são os do desenho (nomes, textos, contagens,
  uma versão em vez de quatro), e a diferença passa dos 1,5 % do plano em toda tela. Os limites de
  `know-app/tests/pixel.toml` estão congelados no medido mais uma folga; o pixel só pega uma tela que mudar de
  repente (regressão). Quem diz "igual ao desenho" é a moldura, mais o olhar.
- O app é escuro. Os tokens claros respondem só a `KALANGO_MIND_TEMA=claro` (um tema claro do sistema não liga o app
  no claro). Só os 11 estados claros do grafo (acima) foram comparados com os seus ouros claros; as outras telas
  claras, não.
- **Clique protegido** (decisão da memória das telas): o app lê a chave de uso único só no clique, da pasta 0700 da
  sessão; recusa aprovar quando roda no slice dos agentes; agente nenhum recebe a chave; a cópia em memória é zerada
  depois do envio. Tudo isso tem teste contra o serviço (`service_tests.rs`). **Não** há atraso nem segundo gesto:
  contra um injetor de entrada (`kalango-tela`) clicando em "Aprovar", o risco R2 continua aberto e a escolha é do
  KalangoOS (§10, item 6: regra no portão do niri ou gesto extra).
- O aviso do motor parado diz "Os agentes seguem sem ele. Nada foi perdido." e não repete o "dizem isso no inspetor
  de contexto" do desenho: o inspetor ainda não mostra o estado dos agentes (V9, `context_log`).
- O grafo (Explorador e "Por quê") está no teste de tela. Em 8 larguras ele confere:
  - o canvas aparece, com o foco e cada nó desenhado em cheio inteiros dentro dele;
  - nenhum nó fica sobre outro nem sob um controle, e os controles ficam dentro do canvas;
  - o "Sair do foco" aparece em toda largura do Explorador, e o "Passo k de N" do "Por quê" estreito fica sempre
    visível;
  - cada número de passo do "Por quê" fica dentro do canvas, fora dos nós e dos controles, sobre a sua aresta ou a
    até 40 px dela, ligado por um traço.

  Contra o ouro, o canvas tem a largura e a altura do desenho, e no Explorador também o topo (no "Por quê" o
  cabeçalho quebra as palavras do fato, que não são as do desenho, e o canvas sobe ou desce com ele); o zoom, a barra de foco, a legenda e o
  minimapa ficam à mesma distância das bordas do canvas que no desenho (±1 px). O "ainda não disponível" da chave
  "Com taint" saiu da linha dos filtros para o tooltip: com ele a linha quebrava e o canvas descia 29 px. O layout de
  forças não é o do desenho (os nós caem em outros lugares).
- O grafo se ajusta à largura:
  - num canvas estreito os nós ficam mais juntos (até 55% da distância do desenho, nunca um sobre o outro), e a
    vista inicial mostra os vizinhos diretos inteiros;
  - abaixo de 560 px de canvas, ou de 640 px de altura no Explorador, os controles vão para os lugares do desenho
    estreito, e a barra de foco fica só com o nome e "Sair do foco". A legenda e o minimapa do desenho largo tomam
    150 px embaixo, e num canvas baixo (o de 700 e 860 px de janela, com o inspetor embaixo) a vizinhança encolhia
    até o texto ficar com uns 8 px. O zoom só some no "Por quê" da janela estreita (o desenho de 480 px); num canvas
    estreito de janela mais larga ele fica, no lugar do desenho estreito;
  - a coluna de resultados só fica ao lado do grafo a partir de 1 340 px de janela. Abaixo disso os resultados estão
    na aba "Lista": ao lado da coluna (282 px) e do inspetor (370 px), o grafo ficaria com menos de 560 px, o
    mínimo dos controles do desenho largo. O desenho só tem as larguras de 1 640 e 480 px, então esta é uma regra
    de ajuste, não um ouro;
  - entre 700 e 1 000 px de janela o inspetor vai para baixo do grafo com 380 px de altura (no estreito, a folha do
    desenho tem 240 px), e o grafo fica com o resto (uns 400 px numa janela de 930);
  - num grafo grande (centenas de nós empurram os vizinhos para longe), a vista inicial afasta até 20% para mostrar
    os vizinhos diretos. Os nós em cheio nunca ficam menores que 75% na tela, com o nome a 9 px ou mais, e as
    arestas deles ficam com 1 px ou mais. Só o contexto esmaecido encolhe com o zoom (abaixo de 45%, vira pontos). No
    minimapa, os pontos do contexto diminuem com o número de nós e ficam mais apagados, e os nós em cheio ficam por
    cima deles.
- Os filtros do Explorador valem para o grafo:
  - "Estado" vai para o serviço (`neighbors --status`): a caminhada só segue as arestas nesses estados, então as
    páginas seguintes trazem os nós que passam, e não só escondem os da página que já veio;
  - "Tipo" e "Escopo" escondem os nós que deixam de fora (o serviço filtra arestas, e estes são dos nós). O foco
    fica sempre, e um tipo ou escopo que os menus não listam (um lugar, um espaço) também fica;
  - "Fonte" e "Registro" falam das notas e trechos dos resultados, e os nós do grafo não têm nem uma nem outro, então
    não mudam o grafo;
  - uma nova resposta da busca (um filtro, "Mostrar mais") mantém o foco, as expansões e o nó escolhido no grafo
    enquanto o resultado em foco segue na lista. Só quando ele sai da lista o primeiro resultado é aberto.
- O teclado: as setas levam ao nó mais perto na direção da seta, dentro de 45° dela (fora disso, só quando não há
  nenhum nó nesse cone). Espaço ou duplo clique expandem o nó. Os vizinhos de um vizinho que já vieram como contexto
  esmaecido passam a aparecer em cheio, e isso conta como novidade. Um aviso só aparece quando nada muda na tela (os
  vizinhos já estavam em cheio) ou quando os filtros escondem tudo o que veio. Enquanto a expansão de um nó não volta,
  outro pedido para o mesmo nó não é mandado. A lista de vizinhos tem uma linha por vizinho, com as ligações juntas
  ("→ liga a, ← responsável"). Arrastar um nó enquanto o layout roda segura o nó ali, e o resto se
  acomoda em volta; um filtro ou uma expansão nesse meio tempo segura só os nós arrastados, e o resto segue o layout.
  Ao andar pelo teclado, o nó escolhido vem para a parte do canvas que a lista de vizinhos aberta deixa livre. O
  canvas é um grupo para o leitor de tela (o nome dele diz a vizinhança e a escolha), e cada escolha nova é dita na hora.
- O clique pega o nó que está desenhado por cima: a escolha, os vizinhos em cheio e só então o contexto esmaecido
  (abaixo de 45%, só o ponto dele). Um clique no minimapa não chega aos nós de baixo dele. Um nó do contexto esmaecido
  que fica mais da metade sob o que flutua (barra de foco, zoom, lista, minimapa) não é desenhado nem clicado, para
  não sobrar uma ponta cortada dele na borda. O "+" e o "−" do teclado aproximam em volta do nó escolhido (os botões,
  em volta do centro).
- As palavras das arestas: as do "Por quê" (o número do passo) aparecem sempre, por cima dos nós, sobre a aresta ou
  logo ao lado dela com um traço. As da vizinhança em cheio procuram um lugar livre ao longo da aresta ou ao lado; as
  do contexto esmaecido só aparecem no meio da aresta, quando há espaço.
- O número no nó: o desenho escreve a confiança de crenças (fatos e hipóteses). Os nós do grafo são entidades e
  notas, que não têm confiança própria, e o número da ligação que chegou a cada um repetia o mesmo 0,80 em todas as
  notas. Ele só aparece numa hipótese, onde diz quão firme é a ligação.
- No "Por quê" não há inspetor: o nó escolhido aparece embaixo à esquerda com "Abrir detalhe". A lista de vizinhos
  tem "Trazer os vizinhos" e "Abrir detalhe", e o botão dela fica também no "Por quê" estreito. Com a lista aberta, outra
  crença no "Por quê" troca as linhas dela. No "Por quê" largo, um número de passo clicado no grafo traz o cartão desse
  passo para a vista e o contorna por um instante (no estreito, ele mostra o passo, como no desenho).
- **Os estados do grafo têm desenho** (página 39 do FigCraft, 22 quadros, escuros e claros, a 1 640, 1 024 e 480 px):
  a lista de vizinhos (o painel de 300 px ao lado do grafo no largo; no médio e no estreito, por cima do canvas, até
  8 px do zoom), "Nada em foco" depois de "Sair do foco", a barra de foco no estreito, o cartão do nó escolhido no
  "Por quê" (com o traço do passo: a linha de 1,25 px e o ponto na aresta), o cartão do passo clicado
  (contorno de 2 px no acento; o rótulo de um passo sozinho aceso, como o "2 prefere" do desenho, não aparece em
  nenhum dos 22 estados, porque os passos 1 e 2 do corpus dividem a mesma aresta: não verificado), e o cabeçalho do "Por quê" em duas linhas (a pergunta; o estado e "Voltar ao grafo").
  O teste `display_the_graph_states_match_their_frames` captura os 22 com o serviço do corpus e compara cada um com
  o seu ouro: o canvas com a largura a ±2 px e a altura a ±3 px do desenho (a borda de 1 px da janela, que o desenho
  tem e o app deixa ao compositor, explica 2 px), e o topo a ±2 px onde o que está acima dele não depende dos dados (o
  Explorador; no "Por quê", o cabeçalho quebra as palavras do fato); os controles por cima dele a ±1 px dos lados do
  canvas, com o tamanho a ±1 px (a lista, que se estica com o canvas, pelos dois lados; a barra de foco e o cartão do
  nó escolhido, cuja largura segue o nome, só pela altura); no "Por quê", o inspetor ("O
  que pesou na confiança") a ±1 px do lugar e da largura do desenho em todos os estados, com o passo clicado ou não, e
  o ponto do traço do passo fora dos nós e do anel do nó escolhido; com a lista por cima do canvas (abaixo de 1 340
  px), nem minimapa nem legenda; os textos de cada estado, o cartão do passo clicado aceso na borda e o pixel
  (`pixel.toml`). Os dados do corpus não são os do desenho (o Farol e 2 vizinhos, não a Orla e 7; 2 passos em vez de
  3), e o pixel fica congelado no medido.
- **Nível de detalhe das arestas tracejadas** (regra aprovada pela pessoa em 11/12/2026): abaixo do zoom de 60 % (a
  vista densa é a 50 %), as hipóteses e os registros são desenhados como linha contínua, com a mesma cor, o mesmo alfa
  e a mesma largura; do 60 % para cima, onde também aparecem as palavras das arestas, os traços voltam. Os quadros do
  desenho estão no zoom normal e não mudam. As medidas estão em `DESEMPENHO.md`.
- Arestas nos dois sentidos entre os mesmos nós (A → B e B → A) ficam em curvas de lados opostos, e as que dizem a
  mesma coisa levam uma palavra só. Ao abrir a lista de vizinhos ao lado do canvas, a vizinhança vai para o espaço à
  direita dela. As palavras das arestas não ficam sob o que flutua por cima (barra de foco, zoom, legenda, lista,
  minimapa).
- A barra de foco diz "vizinhança de 1 salto" como o desenho: em cheio ficam os vizinhos diretos, e esmaecido o
  contexto até os saltos pedidos (o tooltip diz quantos). Depois de expandir um nó, ela diz até quantos saltos vão os
  nós em cheio ("vizinhança de 2 saltos"). O total de nós diz "pelo menos" quando a contagem do serviço foi cortada, e
  as ligações que o teto da página deixou de fora aparecem no tooltip e na lista de vizinhos. Quando o teto de leitura
  do serviço parou a caminhada no meio, os dois dizem também que algumas ligações entre esses nós não foram lidas.
- Os orçamentos de desempenho (8.4) não foram medidos para o app, exceto o grafo (`DESEMPENHO.md`: no Xvfb, sem GPU, e
  na tela com GPU, em X11).
- Nada foi testado no KalangoOS de verdade (diálogos do sistema, portal, Editor): o §5.4 diz o que a sessão faz, lido
  dos arquivos do KalangoOS.
