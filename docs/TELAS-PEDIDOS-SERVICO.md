# Pedidos do app ao serviço (trilha S)

O app do Kalango Mind é cliente fino: só mostra o que o `kalango-knowd` responde. Onde o P1 **não** oferece o dado, a
tela mostra o estado vazio verdadeiro ou omite o controle, e o pedido fica aqui, com o formato que a tela espera.
Nada abaixo foi inventado no app. Cada item diz o que a tela faz **hoje** e o que passa a fazer quando o serviço
entregar.

Marcas: **[entregue]** o app já lê e usa; **[parcial]** parte veio, o resto segue pedido; **[falta]** ainda não existe.

Formato lido hoje (cada comando tem teste contra o serviço real em `crates/know-app/src/service_tests.rs` e
`service_b_tests.rs`):

- `search <texto> --limit N --json` → `{"entidades":[…], "trechos":[…], "total":N}`.
- `show <alvo> --json` → nota, entidade (com `resumo`, `resumo_origem`, `procedencia`, `taint`) ou afirmação (`texto,
  estado, confianca, taint, evidencias_detalhe[] {ref, tipo_fonte, trecho, sha256_curto, procedencia, peso, taint,
  capturado_em}, validade {mundo_de, mundo_ate, registro_de, registro_ate}, versoes[] {id, texto, de, ate, motivo},
  conta {fontes[], independentes, contradicao, valor, confere, formula}, relacoes[] ({tipo, id} para sujeito e
  objeto, {tipo, no} para documento ou trecho; sem o texto do alvo, ver o item 11), escopo, sensibilidade, confirmado_por, confirmado_em, revisao, pode_confirmar`).
- `vaults --json` → `{"cofres":[{raiz, modo, estado, ultimo_escaneamento, presente, vigiado, contagens {notas,
  trechos, notas_com_taint, quarentena, revisoes_pendentes}}]}`.
- `reviews --state pendente --limit --offset --json` → `{"revisoes":[{id, tipo, estado, referencia, motivo, criado_em,
  tem_token, taint, pode_confirmar}], "total"}`; `review <id> --json` (com `detalhe`); `reject <id>`;
  `reissue <id>`; `confirmar --token T -- <id>` (o app manda o token só pelo socket, lido no clique: TELAS §6).
- `quarantine list --json` → `{"itens":[{id, motivo, origem, trecho, sha256, criado_em}], "total"}`;
  `quarantine drop <id>`.

## Explorador (busca, lista, inspetor)

1. **[falta]** **Listar sem texto.** `search ""` devolve vazio. A tela começa em "Busque para começar" porque não há como listar
   os nós recentes. Pedido: `list [--kind K] [--status S] [--limit N] [--after CURSOR]`, ordenado por atualização,
   no mesmo formato de `entidades`/`trechos` (ou um array único `itens` com `tipo_do_item`).
2. **[parcial]** **Filtros de tipo, estado, fonte, tempo e escopo.** `search` aceita `--kind --status --source --since
   --until --scope`, e a barra de filtros do Explorador usa todos (cada palavra dos menus tem teste contra o serviço).
   Falta, e a tela diz:
   - **filtro de taint**: o "Com taint" fica desligado com o motivo. Pedido: `--taint com|sem`;
   - **validade no mundo**: o "válido hoje" do desenho não existe; o filtro de tempo chama-se "Registro" e filtra pela
     data em que o motor indexou o trecho ou atualizou a entidade. Pedido: `--valid-at AAAA-MM-DD`;
   - **quais escopos e tipos existem**: o menu de Escopo só oferece pessoal e compartilhado (a linha "Espaços" fica
     indisponível) e o de Tipo oferece as 9 palavras que o serviço escreve. Pedido: `facets --json`
     (`{"tipos":[{"valor","contagem"}], "estados":[…], "fontes":[…], "escopos":[…]}`);
   - um filtro de tipo deixa de fora os trechos sem nota, e um filtro de estado quer dizer "tem uma afirmação nesse
     estado" (o app escreve isso no menu).
3. **[entregue]** **Paginação.** `--offset` e `total` chegaram: "Mostrar mais" pede a página seguinte e o rodapé diz
   "Mostrando N de T". Falta só, em cada resultado, o subtítulo do desenho ("Projeto · 9 afirmações"): pedido
   `contagem_afirmacoes` em cada entidade.
4. **[falta]** **Destaque do trecho.** O `snippet` marca o termo com `[colchetes]`, que se confunde com os colchetes das notas.
   Pedido: `destaques: [[inicio, fim], ...]` (deslocamentos em caracteres do `snippet`) em cada trecho.
5. **[entregue]** **Trecho sem arquivo.** `show unit:<unit_id>` e `forget unit:<id>` existem: um trecho sem
   `document_path` abre pelo `unit:` no inspetor (tipo "Trecho de texto", com o trecho, o escopo e a sensibilidade).
6. **[entregue]** **Resumo do nó.** `show` traz `resumo` e `resumo_origem` na entidade; a tela mostra o resumo e o selo
   "gerado pelo modelo · hipótese" quando a origem é o modelo.
7. **[entregue]** **Taint da entidade.** Antes só a nota e a afirmação traziam `taint`; a entidade herdava por união das afirmações, que a
   tela calculava. Chegou: `show <entidade>` traz `taint[]` e `procedencia[]` já agregados, e a tela usa os do serviço.

## Detalhe do fato

8. **[entregue]** **Evidência completa.** Hoje cada evidência é só `caminho#^bloco`. O desenho mostra trecho literal, SHA-256,
   procedência própria, peso e taint por evidência. Pedido em `afirmacoes[].evidencias[]`:
   `{"ref":"caminho#^bloco","trecho":"…","sha256":"…","procedencia":"vault:own|trace|external:mail","peso":0.8,
   "taint":["mail"],"capturado_em":"2026-11-18T16:05:00-03:00","atalho_hash":"…"}`.
9. **[entregue]** **Validade no tempo.** O serviço guarda versões (PLANO), mas o `show` não as devolve. A tela diz "o serviço ainda
   não informa". Pedido: `validade: {"mundo":{"de":"…","ate":null}, "registro":{"de":"…","ate":null}}` e
   `versoes[]` (`{id, de, ate, texto, motivo}`).
10. **[entregue]** **Conta da confiança.** A tela mostra o número do serviço e diz que a conta não aparece. Pedido:
    `confianca_conta: {"prior":…, "fontes":[{"ref","prior","suporte","decaimento","peso"}], "independentes":0.945,
    "contradicao":…, "formula":"…"}`.
11. **[parcial]** **Relações do fato.** Chegaram tipo, alvo, estado e confiança, sem o **nome** do alvo: o app pede `show`
    de cada `ent-`/`asr-` para escrever o nome (o id fica na dica). Pedido: `texto` (o nome) em cada relação, para
    não precisar de um `show` por linha; e N3 para as notas.
12. **[falta]** **Quem lê este fato.** O desenho mostra, por identidade que o `kalangod` reconhece (`PLANO.md` 6.6),
    se pode ler. Pedido: `leitores: [{"identidade","acesso":"le|sem_acesso"}]` respeitando o escopo de quem pergunta.
13. **[entregue]** **Quem confirmou.** `estado: confirmed` vem sem a pessoa e a data. Pedido: `confirmado_por`, `confirmado_em`.
14. **[falta]** **Fonte da nota com taint.** O desenho mostra endereço, data de captura e SHA-256 da fonte de uma nota da web.
    Pedido: `fonte: {"endereco","capturado_em","sha256"}` na nota; e o trecho em quarentena ligado ao nó
    (`quarentena: [{"id","trecho"}]`).
15. **[entregue]** **Confirmar com token.** `show` traz `revisao` e `pode_confirmar`. O detalhe e o "Por quê" mostram
    "Confirmar" sempre, ligado só para um fato que espera na fila, sem taint, que o serviço permite; desligado, a
    razão fica escrita embaixo. A chave é lida no clique (TELAS §6). Conteúdo de fora é recusado pelo app antes de
    olhar o `pode_confirmar`.

## Sincronização do cofre (V3)

Lido hoje, de verdade (testado contra o serviço real em `service_b_tests.rs`): `stats --json` (contagens, `db_bytes`,
`tags`, `tainted_units`), `vault sync --json` → `{"import": {added, changed, unchanged, removed, ignored, assertions,
quarantined, reviews, errors: [[caminho, mensagem]]}, "renamed": [[de, para]]}`. A tela mostra "Lendo…" enquanto o
`vault sync` espera (o pedido bloqueia até acabar) e, ao fim, o resumo da leitura em linhas por tipo.

C1. **[parcial]** **Listar cofres e estado.** `vaults` chegou: a tela mostra a pasta, "lido em <data>", "Pasta não
    encontrada", "N esperando você" (fila + quarentena). Os conflitos vêm da fila do serviço: cópias de conflito
    (`reviews --kind conflito`) e notas com marcadores de merge (`reviews --kind cofre`, motivo `marcadores_de_merge`).
    Falta o estado "lendo". Pedido do que falta: `"estado": "lendo"` com `lendo: {"feitas","total"}`; e um filtro
    `reviews --reason <motivo>`, porque hoje o app lê até 10 páginas de `cofre` para achar os marcadores e, além
    disso, mostra "N+".
C2. **[parcial]** **Conflitos com diff.** O cartão "Conflitos" lista cada conflito (nota, motivo em palavras, data) e
    abre o item na fila de revisão. Falta ver as duas versões lado a lado e resolver ("ainda não disponível" na tela).
    Pedido: `vaults conflicts --json` → `[{"nota","motivo":"fusao_3_vias|syncthing|marcadores_git","sua":"…",
    "do_motor":"…"}]` (linhas do diff já calculadas) e `vault resolve <nota> --keep mine|engine` (só a pessoa; nunca
    marcador `<<<<<<<` na nota dela).
C3. **[falta]** **Progresso e leituras do dia.** Hoje só há o resumo final (contagens). Pedido: `vault sync` com progresso
    (`--json-lines`: `{"feitas":120,"total":1284}`) ou `vaults` com `lendo: {"feitas","total"}`; e o histórico
    `vault log --since hoje --json` → `[{"quando","tipo":"nova|alterada|movida|apagada|motor","nota","detalhe"}]`
    (a lista do design "Hoje · 17 mudanças", com o arquivo de cada uma).
C4. **[falta]** **Pausar e retomar a leitura.** `vault pause <cofre>` / `vault resume <cofre>`; hoje o vigia só se liga ou desliga
    por `KALANGO_KNOWD_WATCH` ao iniciar o serviço. O botão "Pausar leitura" fica desligado com a explicação.
C5. **[parcial]** **Configuração de cada cofre.** Os três interruptores ("Notas suas: só leitura", "Escrever em
    Kalango/", "Propriedades kalango-* nas suas notas") seguem o `modo` que `vaults` traz (N11): `leitura`,
    `pasta_kalango` ou `notas_da_pessoa`; com um modo que o app não conhece mostram "—". Falta mudar pela tela.
    Pedido: `vault set <cofre> --propriedades on|off` (ou o `vault mode` do N11), só a pessoa.
C6. **[falta]** **Notas do motor.** O número "Do motor · em Kalango/" precisa de `vaults` com `"geradas": 42`.

## Ajustes (V11)

Vivo hoje: o estado do motor (do `status`: quem respondeu e o pid) e o armazenamento (do `stats --json`: `db_bytes`,
documentos, trechos, entidades, afirmações, evidências, links, etiquetas, registros, trechos com taint, lápides,
segredos descartados) e o caminho do banco (`status.db`). O resto é o desenho com controles travados e a fase que o
traz; nenhum modelo aparece como carregado e nenhum valor é inventado. Os interruptores que o serviço não
conhece (indexação, aprender, "hipóteses entram como talvez", cópia própria) mostram "—" apagado no lugar da chave,
com o chip da fase: a tela não afirma ligado nem desligado.

A1. **Estado dos modelos (P2).** Pedido: `models --json` → `[{"papel":"vetores|reordenacao|extracao|decisoes",
    "modelo":"LFM2.5-Embedding-350M","estado":"carregado|desligado|esperando|pronto|ausente","vram_mb":700,
    "comando":"llama-server --embeddings"}]`. Hoje cada linha diz "chega com a P2" e o nome é o que o plano prevê.
A2. **Regras de indexação que cede à pessoa (P2).** Pedido: `settings get|set` com `indexacao: {"so_sem_entrada_s":60,
    "pausar_tela_cheia":true,"bateria_so_texto":true,"esperar_gpu":true}` e `indexacao_estado: {"pausada":true,
    "motivo":"uso da maquina","retoma_em_s":60}` (para o aviso "Pausado: você está usando a máquina").
A3. **Orçamento de contexto (P5).** Pedido: `settings` com `contexto: {"tokens_por_tarefa":2000,"maximo_por_fonte":2,
    "hipoteses_se_sobrar":true}` ("Hipóteses entram como talvez"); os campos ficam travados em "—" até lá.
A4. **Retenção e limite do banco.** Pedido: `settings` com `retencao: {"hipoteses_dias":60,"contexto_dias":30,
    "copia_propria":true}` e `armazenamento: {"limite_bytes":2147483648}` (a barra "412 MB de 2 GB"; sem limite
    informado a tela mostra só o tamanho). Os seletores e o interruptor ficam travados.
A5. **Aprender (P4).** Pedido: `settings` com `aprender: {"conversas":true,"episodios_train":true,
    "reflexao_noturna":true,"email_web":false}` (e_mail e web sempre com taint, nunca regra).
A6. **Gravar ajustes.** Só a pessoa grava; o serviço valida e devolve o valor aplicado (nunca a tela decide).

## Telas da trilha S

Fila de revisão, Quarentena, Linha do tempo e "Por quê" já leem o serviço (marcas abaixo). Permissões e Inspetor de
contexto continuam **cascas honestas**: o desenho, o estado do motor, cada lista vazia de verdade e cada botão desligado
com o motivo. Os pedidos G e X ficam só neste documento: a tela não lista comandos nem pedidos.

**Fila de revisão** (R)
R1. **[parcial]** `reviews --kind K` chegou: cada aba carrega a sua página e o seu número do serviço (uma chamada
    leve `--limit 0` por tipo; Fatos junta `fato` e `expirada`, Cofre junta `cofre`, `procedencia` e `quarentena`, e
    "Mostrar mais" guarda um cursor por tipo). Falta:
    - `--kind` com vários tipos e `total_por_tipo` na resposta (hoje são 9 chamadas por atualização);
    - `resumo` e `confianca` em cada revisão (o app pede `show` de cada `asr-`, no máximo 8 ao mesmo tempo);
    - a ordem "fonte primeiro" (o app mostra "mais antigos primeiro") e `criado_em` com mais que segundos (itens do
      mesmo segundo saem por id);
    - revisões do tipo `licao` e `fusao`: o serviço não as escreve, então Lições e Fusões mostram 0 com
      "ainda não disponível".
R2. **[parcial]** `review <id> --json` → o item com `fontes[]` (episódio, preferência, trecho, SHA-256, procedência), o texto editável
    (`quando`, `fazer`, `porque`, `escopo`, `vale_para`) e `onde_entra` (quem lê se aprovar).
R3. **[parcial]** Chegaram `confirmar --token` e `reject`. Faltam `--edited`, `keep-hypothesis` e o lote
    (os botões "Editar e aprovar", "Manter como hipótese" e "Aprovar em lote…" ficam desligados com o motivo).
    Pedido original: `approve <id> --token T [--edited <json>]`, `keep-hypothesis <id>`, `reject <id>` e `approve-batch --filter … --sample`
    (só a pessoa; itens com taint nunca entram no lote nem viram regra, preferência, procedimento ou lição).
R4. **[entregue]** `reissue <revisão>` para o token (o token mora no tmpfs e some no reinício; TELAS §6).

**Quarentena** (Q)
Q1. **[entregue]** `quarantine list --limit --offset --json` → `{"itens":[{id, motivo, origem, trecho, sha256,
    criado_em}], "total"}`; a tela pagina com "Mostrar mais". Só o app lê (nenhuma ferramenta de agente). Faltam só
    `procedencia` e `detectado_por` por item, e um filtro por motivo (o "Motivo ▾" do desenho estreito).
Q2. **[parcial]** `drop` chegou ("Apagar o trecho"); falta `block-source` ("Bloquear a fonte" desligado). O
    `release` do serviço não é oferecido pelo app, como manda o desenho. `quarantine drop <id>` e `quarantine block-source <fonte>`; **não** existe "liberar para o agente".

**Linha do tempo de um fato** (T)
T1. **[parcial]** `show` traz `versoes[]` e a validade do fato; falta o tempo do mundo **por versão** (a coluna
    "Tempo do mundo" só tem o da versão vigente). As duas perguntas o app responde pela cadeia, na data clicada.
    Pedido original: `timeline <afirmação> --json` → `versoes: [{"id","valor","mundo":{"de","ate"},"registro":{"de","ate"},"estado",
    "substitui","motivo"}]` (as colunas `valid_from/valid_to/recorded_ns/retracted_ns/superseded_by` já existem no
    armazém) e as duas perguntas "o que era verdade em <data>" / "o que o sistema achava em <data>".
T2. **[falta]** `versoes[].quem` (pessoa, agente, importação) e `motivo`, se o registro de ações tiver o dado.

**Por que você acredita nisso?** (W)
W1. **[falta]** `why <afirmação> --json` → a árvore de derivação (`passos: [{"de","para","relacao","evidencia","estado"}]`).
W2. **[parcial]** A conta chegou ("O que pesou"); falta `o_que_mudaria[]` (cartão "ainda não disponível"). `confianca_conta` (ver pedido 10 do Explorador) com `o_que_mudaria[]` (cenários: "um novo DOCX enviado…").

**Permissões por identidade** (G)
G1. **[falta]** `grants list [--identity I] --json` → `{"escopos":[{"escopo","le","propoe"}],"sensibilidades":{"comum","pessoal",
    "sensivel"}}` (segredo nunca).
G2. **[falta]** `grants set <identidade> <escopo> --reads on|off --proposes on|off` (só a pessoa; o serviço devolve o valor aplicado).
G3. **[falta]** O roteiro de agentes e fluxos vem do `kalangod`; o app só mostra o que ele (ou o `know`) devolver.

**Inspetor de contexto** (X, P5)
X1. **[falta]** `context list [--agent A] --json` → `[{"id","agente","pergunta","quando","trace"}]` (sobre `context_log`).
X2. **[falta]** `context show <id> --json` → `orcamento {fixo, tarefa, livre, limite}`, `bloco_fixo[]`, `bloco_tarefa[]` (citação,
    pontuação, estado, taint), `cortados[]` (motivo), `resposta {texto, citacoes_usadas[]}`, `motor {estado, ms,
    vetores, reordenacao}`. Hoje o bloco "Motor" da tela mostra só o que o app sabe: ligado/parado, sem vetores.
X3. **[falta]** O que um agente recebeu enquanto o motor estava parado (uma entrada do `context_log` com
    `motor {estado: "parado"}`). Sem isso o aviso do motor parado não pode dizer, como o desenho, que os agentes "dizem
    isso no inspetor de contexto": hoje diz só "Os agentes seguem sem ele. Nada foi perdido."

## Novos pedidos (vistos ao ligar as telas)

N1. **[falta]** **"Está errado" fora da fila.** Hoje só se rejeita o que espera na fila (`reject <revisão>`). O
    detalhe e o "Por quê" desligam "Está errado" para um fato sem revisão. Pedido: `retract <afirmação>` (só a pessoa;
    grava lápide sem conteúdo para não propor de novo) e `correct <afirmação> --text …` para "Corrigir…".
N2. **[falta]** **Sem número quando não há número.** `show` manda `confianca: 0` num fato confirmado e num pedido sem
    evidência; o app mostra "—" nos dois (a premissa é a ação da pessoa, ou ainda não há fonte). Pedido:
    `confianca: null` nesses casos.
N4. **[falta]** **Fórmula da conta.** `conta.formula` vem como texto em português sem acentos. O app traduz a fórmula que
    conhece palavra por palavra (um teste avisa se ela mudar) e mostra outra como veio. Pedido: um código da fórmula
    (`formula_id`) em vez do texto.
N5. **[falta]** **Estimativa e escolhas da exportação.** O desenho mostra escopo, "Incluir hipóteses" e "Estimativa: N
    afirmações, M MB". Pedido: `export --scope`, `--hypotheses on|off` e `export --estimate --json`.
N6. **[falta]** **Prévia do esquecer completa.** A prévia não conta "Derivados só dele" nem a lápide, e o serviço decide
    sozinho o que derivou sai junto. Pedido: essas linhas na prévia e `forget --with-derived on|off`.
N3. **[falta]** **Relação com uma nota.** `relacoes[]` traz `{"no":"document:8","tipo":"deriva_de"}`, mas `show
    document:8` não abre. A linha mostra "nota nº 8 do cofre" sem clique. Pedido: o caminho da nota no lugar do id
    (`show` já abre caminhos) ou `show document:<id>`.
N7. **[entregue]** **Vizinhança do grafo.** `neighbors <alvo> [--hops 1..3] [--limit ≤500] [--max-edges ≤2000]
    [--offset N] [--predicate trabalha_em,usa] [--status fact,hypothesis] [--min-confidence 0..1] --json` →
    `{"nos":[{id, nome, tipo, salto, estado, confianca, via, taint, escopo, sensibilidade, grau}], "arestas":[{id, de,
    para, predicado, rotulo, estado, confianca, taint}], "total", "total_aproximado", "arestas_cortadas",
    "arestas_incompletas", "proximo", "total_nos", "predicados", "estados", "confianca_minima"}`. Os filtros escolhem as
    arestas que a caminhada segue (no SQL, antes da paginação): um nó que só se alcança por uma aresta de fora não vem,
    e as páginas seguintes continuam a mesma caminhada filtrada. O "Estado" do Explorador vai para o `--status`. O alvo
    é uma entidade, uma nota (pelo caminho) ou uma afirmação (as duas pontas); a caminhada respeita o escopo e a
    fronteira de agente e pessoa como o `show`. O app desenha o grafo do Explorador (foco por vizinhança, zoom,
    minimapa, legenda, lista dos vizinhos) e o caminho do "Por quê" com o mesmo widget nativo (`ui/graph.rs`); medidas
    em `DESEMPENHO.md`. `arestas_cortadas` conta as arestas que o `--max-edges` deixou fora da página;
    `arestas_incompletas` diz que o teto de leitura do serviço (50 mil arestas) parou a caminhada no meio de uma camada,
    e então podem faltar arestas entre os nós que vieram, sem contagem.
N8. **[falta]** **Esquecer por fonte, por pessoa e tudo.** As abas "Uma fonte", "Uma pessoa" e "Tudo" do Esquecer
    ficam desligadas com o motivo: `forget` só aceita um alvo. Pedido: `forget --source <procedência>`,
    `forget --person <entidade>` (o que fala dela e o que ela disse) e `forget --all` (sempre com prévia e lápides).
N9. **[falta]** **Editar o resumo da entidade.** O inspetor mostra o resumo e quem o escreveu; o "Editar" do desenho
    não existe porque o serviço não aceita resumo da pessoa. Pedido: `summary <entidade> --text …` (só a pessoa; o
    resumo dela passa a valer sobre o do modelo).
N10. **[falta]** **Fatos que vieram de um trecho retido.** O "Ver os N fatos" da quarentena não aparece: a lista não
    diz quantos fatos saíram do resto da nota. Pedido: `fatos_da_nota` (contagem e ids) em cada item de
    `quarantine list`.
N11. **[falta]** **Modo de cada cofre.** `vaults` traz o `modo` e a tela de Cofre liga as três chaves a ele, mas não há
    como mudar o modo pelo app. Pedido: `vault mode <cofre> leitura|pasta_kalango|notas_da_pessoa` (só a pessoa).
N12. **[falta]** **Validade da entidade e da nota.** O inspetor mostra VALIDADE (tempo do mundo e do registro) só para a
    afirmação, que traz `validade`; para entidade, nota e trecho a seção diz "ainda não disponível". Pedido: `show`
    com `validade: {"de","ate","registrado_em"}` também na entidade (a união das suas afirmações) e na nota.
N13. **[falta]** **Volatilidade.** O chip "volatilidade lenta" do detalhe do fato não tem campo no serviço e não aparece.
    Pedido: `show <afirmação>` com `"volatilidade": "lenta|media|rapida"` (o que a P3 usar para vencer hipóteses).
N14. **[falta]** **Fonte de uma nota colada.** Para uma nota, `show` traz `sha256` e `escritor`, mas não a URL nem a data
    da captura ("Fonte" no desenho do nó com taint). Pedido: `fonte: {"url","capturado_em"}` quando a nota veio de fora.
N15. **[falta]** **Procedência coerente na entidade.** A entidade "Colado do fórum" vem com `taint: ["web"]` e
    `procedencia: []`: a tela mostra o taint, mas não tem de onde dizer a fonte. Pedido: `procedencia[]` da entidade
    como união das procedências das suas afirmações, como já é o `taint[]`. Até lá, a "Procedência" do inspetor mostra o
    conteúdo de fora marcado (`external:web`), nunca "o serviço não diz" debaixo de um aviso "Veio de fora".
N16. **[falta]** **Taint no item da fila que veio de fora.** O item "Recorte da web · Procedência" chega com `taint: []`.
    A lista usa o próprio `motivo` do serviço (`recorte_da_web`, `colado`) para mostrar o cadeado do desenho no lugar da
    caixa de lote. Pedido: o `taint[]` do item, como a nota já traz.
