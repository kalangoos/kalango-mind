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
  conta {fontes[], independentes, contradicao, valor, confere, formula}, relacoes[] {tipo, alvo, texto, estado,
  confianca, taint}, escopo, sensibilidade, confirmado_por, confirmado_em, revisao, pode_confirmar`).
- `vaults --json` → `{"cofres":[{raiz, modo, estado, ultimo_escaneamento, presente, vigiado, contagens {notas,
  trechos, notas_com_taint, quarentena, revisoes_pendentes}}]}`.
- `reviews --state pendente --limit --offset --json` → `{"revisoes":[{id, tipo, estado, referencia, motivo, criado_em,
  tem_token, taint, pode_confirmar}], "total"}`; `review <id> --json` (com `detalhe`); `rejeitar <id>`;
  `reissue <id>`; `confirmar --token T -- <id>` (o app manda o token só pelo socket, lido no clique: TELAS §6).
- `quarantine list --json` → `{"itens":[{id, motivo, origem, trecho, sha256, criado_em}], "total"}`;
  `quarantine drop <id>`.

## Explorador (busca, lista, inspetor)

1. **[falta]** **Listar sem texto.** `search ""` devolve vazio. A tela começa em "Busque para começar" porque não há como listar
   os nós recentes. Pedido: `list [--kind K] [--status S] [--limit N] [--after CURSOR]`, ordenado por atualização,
   no mesmo formato de `entidades`/`trechos` (ou um array único `itens` com `tipo_do_item`).
2. **[falta]** **Filtros de tipo, estado, fonte, tempo e escopo.** Hoje a tela só avisa, em uma linha, que eles aparecem quando
   o serviço os oferecer. Pedido: `search ... --kind pessoa,projeto --status hypothesis,fact --source vault:own,external:web
   --since 2026-11-01 --scope Trabalho`, com os valores aceitos listados por `facets --json`
   (`{"tipos":[{"valor","contagem"}], "estados":[...], "fontes":[...], "escopos":[...]}`).
3. **[parcial]** **Paginação.** `total` chegou: a tela diz "os primeiros 20 de N, refine a busca". Falta `--offset`
   ou cursor na busca para "mostrar mais". Pedido: `--offset N` ou cursor, e
   `total` na resposta (`{"total": 14, ...}`) para o "Resultados · 14".
4. **[falta]** **Destaque do trecho.** O `snippet` marca o termo com `[colchetes]`, que se confunde com os colchetes das notas.
   Pedido: `destaques: [[inicio, fim], ...]` (deslocamentos em caracteres do `snippet`) em cada trecho.
5. **[falta]** **Trecho sem arquivo.** Um trecho sem `document_path` (memória, quarentena) aparece na lista mas não abre.
   Pedido: `show unit:<unit_id>` (e `forget unit:<id>`), ou `alvo` pronto para `show` em cada trecho e entidade.
6. **[entregue]** **Resumo do nó.** `show` não traz resumo. Hoje a tela mostra a afirmação (texto) ou, para entidade e nota,
   apenas a lista de afirmações. Pedido: `resumo` (texto curto) em entidade e nota, com `resumo_origem`
   (`modelo` ou `pessoa`) para o selo "gerado pelo modelo · hipótese" do desenho.
7. **[entregue]** **Taint da entidade.** Só a nota e a afirmação trazem `taint`; a entidade herda por união das afirmações, que a
   tela calcula. Pedido: `taint[]` e `procedencia[]` já agregados na entidade.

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
11. **[parcial]** **Relações do fato.** Chegaram tipo, alvo, estado e confiança; falta o **nome** do alvo (a tela
    mostra o id, que abre o nó). O desenho lista sujeito, substitui, contradiz e deriva. Pedido: `relacoes: [{"tipo":
    "sujeito|substitui|contradiz|deriva", "id", "texto", "estado", "confianca", "taint"}]`.
12. **[falta]** **Quem lê este fato.** O desenho mostra, por agente, se pode ler. Pedido: `leitores: [{"agente","acesso":
    "le|sem_acesso"}]` respeitando o escopo de quem pergunta.
13. **[entregue]** **Quem confirmou.** `estado: confirmed` vem sem a pessoa e a data. Pedido: `confirmado_por`, `confirmado_em`.
14. **[falta]** **Fonte da nota com taint.** O desenho mostra endereço, data de captura e SHA-256 da fonte de uma nota da web.
    Pedido: `fonte: {"endereco","capturado_em","sha256"}` na nota; e o trecho em quarentena ligado ao nó
    (`quarentena: [{"id","trecho"}]`).
15. **[entregue]** **Confirmar com token.** O app não oferece "Confirmar" no Explorador nem no detalhe: confirmar é o fluxo da fila
    de revisão (com o token da seção 6 do TELAS). Quando a fila existir, o `show` deve dizer `pode_confirmar: false`
    para qualquer coisa com taint, e o app mostra o botão só quando for verdadeiro.

## Sincronização do cofre (V3)

Lido hoje, de verdade (testado contra o serviço real em `service_b_tests.rs`): `stats --json` (contagens, `db_bytes`,
`tags`, `tainted_units`), `vault sync --json` → `{"import": {added, changed, unchanged, removed, ignored, assertions,
quarantined, reviews, errors: [[caminho, mensagem]]}, "renamed": [[de, para]]}`. A tela mostra "Lendo…" enquanto o
`vault sync` espera (o pedido bloqueia até acabar) e, ao fim, o resumo da leitura em linhas por tipo.

C1. **[parcial]** **Listar cofres e estado.** `vaults` chegou: a tela mostra a pasta, "lido em <data>", "Pasta não
    encontrada", "N esperando você" (fila + quarentena). Falta o número de conflitos e o estado "lendo".
    Pedido do que falta: `"conflitos": 0` em `contagens` e `"estado": "lendo"` com `lendo: {"feitas","total"}`
    (o bloco "Conflitos" mostra "—" até lá).
C2. **[falta]** **Conflitos com diff.** Hoje o cartão "Conflitos" diz que o serviço não lista. Pedido: `vaults conflicts --json` →
    `[{"nota","motivo":"fusao_3_vias|syncthing|marcadores_git","sua":"…","do_motor":"…"}]` (linhas do diff já
    calculadas) e `vault resolve <nota> --keep mine|engine` (só a pessoa; nunca marcador `<<<<<<<` na nota dela).
C3. **[falta]** **Progresso e leituras do dia.** Hoje só há o resumo final (contagens). Pedido: `vault sync` com progresso
    (`--json-lines`: `{"feitas":120,"total":1284}`) ou `vaults` com `lendo: {"feitas","total"}`; e o histórico
    `vault log --since hoje --json` → `[{"quando","tipo":"nova|alterada|movida|apagada|motor","nota","detalhe"}]`
    (a lista do design "Hoje · 17 mudanças", com o arquivo de cada uma).
C4. **[falta]** **Pausar e retomar a leitura.** `vault pause <cofre>` / `vault resume <cofre>`; hoje o vigia só se liga ou desliga
    por `KALANGO_KNOWD_WATCH` ao iniciar o serviço. O botão "Pausar leitura" fica desligado com a explicação.
C5. **[falta]** **Configuração de cada cofre.** Os três interruptores ("Notas suas: só leitura", "Escrever em Kalango/",
    "Propriedades kalango-* nas suas notas") ficam apagados porque o serviço não diz o que cada cofre tem.
    Pedido: `vaults --json` com `"politica": {"notas_so_leitura": true, "escreve_kalango": true, "propriedades": false}`
    e `vault set <cofre> --propriedades on|off`.
C6. **[falta]** **Notas do motor.** O número "Do motor · em Kalango/" precisa de `vaults` com `"geradas": 42`.

## Ajustes (V11)

Vivo hoje: o estado do motor (do `status`: quem respondeu e o pid) e o armazenamento (do `stats --json`: `db_bytes`,
documentos, trechos, entidades, afirmações, evidências, links, etiquetas, registros, trechos com taint, lápides,
segredos descartados) e o caminho do banco (`status.db`). O resto é o desenho com controles travados e a fase que o
traz; nenhum modelo aparece como carregado e nenhum valor é inventado.

A1. **Estado dos modelos (P2).** Pedido: `models --json` → `[{"papel":"vetores|reordenacao|extracao|decisoes",
    "modelo":"LFM2.5-Embedding-350M","estado":"carregado|desligado|esperando|pronto|ausente","vram_mb":700,
    "comando":"llama-server --embeddings"}]`. Hoje cada linha diz "chega com a P2" e o nome é o que o plano prevê.
A2. **Regras de indexação que cede à pessoa (P2).** Pedido: `settings get|set` com `indexacao: {"so_sem_entrada_s":60,
    "pausar_tela_cheia":true,"bateria_so_texto":true,"esperar_gpu":true}` e `indexacao_estado: {"pausada":true,
    "motivo":"uso da maquina","retoma_em_s":60}` (para o aviso "Pausado: você está usando a máquina").
A3. **Orçamento de contexto (P5).** Pedido: `settings` com `contexto: {"tokens_por_tarefa":2000,"maximo_por_fonte":2,
    "hipoteses_se_sobrar":true}`; os campos ficam travados em "—" até lá.
A4. **Retenção e limite do banco.** Pedido: `settings` com `retencao: {"hipoteses_dias":60,"contexto_dias":30,
    "copia_propria":true}` e `armazenamento: {"limite_bytes":2147483648}` (a barra "412 MB de 2 GB"; sem limite
    informado a tela mostra só o tamanho). Os seletores e o interruptor ficam travados.
A5. **Aprender (P4).** Pedido: `settings` com `aprender: {"conversas":true,"episodios_train":true,
    "reflexao_noturna":true,"email_web":false}` (e_mail e web sempre com taint, nunca regra).
A6. **Gravar ajustes.** Só a pessoa grava; o serviço valida e devolve o valor aplicado (nunca a tela decide).

## Telas da trilha S

Fila de revisão, Quarentena, Linha do tempo e "Por quê" já leem o serviço (marcas abaixo). Permissões e Inspetor de
contexto continuam **cascas honestas**: o desenho, o estado do motor, cada lista vazia de verdade e cada botão desligado
com o motivo; o cartão "O que falta no serviço" lista os pedidos G e X.

**Fila de revisão** (R)
R1. **[parcial]** A lista chegou sem texto nem confiança: o app pede `show` de cada `asr-` para o título e o
    número, e ordena "mais antigos primeiro" (o serviço não ordena "fonte primeiro"). Pedido original: `reviews [--kind lesson|fact|merge|conflict|vault] [--state pending] --json` →
    `[{"id","tipo","origem","confianca","taint":[],"criado_em","resumo"}]` ordenados "fonte primeiro". Hoje só se sabe
    quantos (`stats.reviews_pending`), e a tela mostra esse número no cabeçalho da lista.
R2. **[parcial]** `review <id> --json` → o item com `fontes[]` (episódio, preferência, trecho, SHA-256, procedência), o texto editável
    (`quando`, `fazer`, `porque`, `escopo`, `vale_para`) e `onde_entra` (quem lê se aprovar).
R3. **[parcial]** Chegaram `confirmar --token` e `rejeitar`. Faltam `--edited`, `keep-hypothesis` e o lote
    (os botões "Editar e aprovar", "Manter como hipótese" e "Aprovar em lote…" ficam desligados com o motivo).
    Pedido original: `approve <id> --token T [--edited <json>]`, `keep-hypothesis <id>`, `reject <id>` e `approve-batch --filter … --sample`
    (só a pessoa; itens com taint nunca entram no lote nem viram regra, preferência, procedimento ou lição).
R4. **[entregue]** `reissue <revisão>` para o token (o token mora no tmpfs e some no reinício; TELAS §6).

**Quarentena** (Q)
Q1. **[entregue]** (faltam só `procedencia` e `detectado_por` por item) `quarantine list --json` → `[{"id","motivo":"hidden_order|imita_sistema|envenenamento","trecho","fonte",
    "procedencia","sha256","detectado_por","quando"}]`. Só o app lê (nenhuma ferramenta de agente). Hoje só
    `stats.quarantine`.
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

**Permissões por agente** (G)
G1. **[falta]** `grants list [--agent A] --json` → `{"escopos":[{"escopo","le","propoe"}],"sensibilidades":{"comum","pessoal",
    "sensivel"}}` (segredo nunca).
G2. **[falta]** `grants set <agente> <escopo> --reads on|off --proposes on|off` (só a pessoa; o serviço devolve o valor aplicado).
G3. **[falta]** O roteiro de agentes e fluxos vem do `kalangod`; o app só mostra o que ele (ou o `know`) devolver.

**Inspetor de contexto** (X, P5)
X1. **[falta]** `context list [--agent A] --json` → `[{"id","agente","pergunta","quando","trace"}]` (sobre `context_log`).
X2. **[falta]** `context show <id> --json` → `orcamento {fixo, tarefa, livre, limite}`, `bloco_fixo[]`, `bloco_tarefa[]` (citação,
    pontuação, estado, taint), `cortados[]` (motivo), `resposta {texto, citacoes_usadas[]}`, `motor {estado, ms,
    vetores, reordenacao}`. Hoje o bloco "Motor" da tela mostra só o que o app sabe: ligado/parado, sem vetores.

## Novos pedidos (vistos ao ligar as telas)

N1. **[falta]** **"Está errado" fora da fila.** Hoje só se rejeita o que espera na fila (`rejeitar <revisão>`). O
    detalhe e o "Por quê" desligam "Está errado" para um fato sem revisão. Pedido: `retract <afirmação>` (só a pessoa;
    grava lápide sem conteúdo para não propor de novo) e `correct <afirmação> --text …` para "Corrigir…".
N2. **[falta]** **Fato confirmado sem número.** `show` manda `confianca: 0` num fato confirmado; o app mostra "—" (a
    premissa é a ação da pessoa, como no desenho). Pedido: `confianca: null` quando `estado = confirmado`.
N3. **[falta]** **Relação com uma nota.** `relacoes[]` traz `{"no":"document:8","tipo":"deriva_de"}`, mas `show
    document:8` não abre. A linha mostra "nota nº 8 do cofre" sem clique. Pedido: o caminho da nota no lugar do id
    (`show` já abre caminhos) ou `show document:<id>`.
