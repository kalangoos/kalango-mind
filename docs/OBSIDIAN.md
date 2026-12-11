# Compatibilidade com cofres do Obsidian (`know-vault`)

Estado: **especificação** de 2026-11-26, implementada na P1 (`crates/know-vault`). As regras de sintaxe do Obsidian
abaixo foram escritas a partir da documentação pública conhecida e do uso comum de cofres; **não foram conferidas
contra a ajuda oficial atual nem contra o app** (seção 11). O corpus em [`../testes/corpus-cofre/`](../testes/corpus-cofre/)
é a referência executável dos testes do `know-vault`.

## 1. Princípios

1. **Sem Obsidian instalado.** Um cofre é uma pasta com arquivos Markdown. A pasta `.obsidian/` é lida se existir
   (configuração), **nunca escrita**.
2. **Ler nunca muda nada.** Indexar um cofre não toca em nenhum byte dele (nem `mtime`, nem atributos).
3. **Ida e volta byte a byte.** Tudo o que o motor não precisa mudar fica idêntico. O motor nunca regera um arquivo
   inteiro a partir de uma árvore Markdown ou de um YAML reserializado: escreve **edições por faixa de bytes**
   calculadas na análise.
4. **As notas da pessoa são dela.** Só leitura por padrão; escrever nelas é opção explícita (Ajustes › Cofre) e só em
   dois lugares: propriedades `kalango-*` e a seção delimitada (4.3).
5. **O cofre é espelho, não autoridade.** Estado epistêmico, confiança, escopo, sensibilidade e taint moram no banco
   do motor. O que o motor escreve no cofre é uma vista; mudar essa vista à mão gera um pedido na fila, não uma
   mudança de estado (seção 7).
6. **Normalizar só no índice.** Comparações (links, etiquetas, nomes) usam formas normalizadas; o disco guarda o que a
   pessoa escreveu.

## 2. O que é lido

- **Notas**: arquivos `*.md` (e `*.markdown`) em UTF-8, com ou sem BOM. Arquivo que não é UTF-8 válido: ignorado com
  aviso ("codificação não suportada"), nunca escrito.
- **Anexos**: qualquer outro arquivo é um nó `anexo` (nome, tamanho, tipo, hash); o conteúdo não é lido na P1 (PDF e
  imagens podem ser lidos depois por ferramentas próprias, com procedência `vault:own`).
- **Canvas** (`*.canvas`, JSON Canvas): lido na P7 (nós de texto, arquivo e link; arestas viram `liga_a`).
- **Ignorado**: `.obsidian/`, `.trash/`, `.git/`, qualquer pasta ou arquivo que começa com ponto, `node_modules/`, as
  pastas de `userIgnoreFilters` do `.obsidian/app.json`, a pasta de modelos de `.obsidian/templates.json` (modelos não
  são fatos), arquivos temporários do próprio motor (`.*.kalango-tmp`).
- **Configuração lida** (se existir): `app.json` (`userIgnoreFilters`, `newLinkFormat` = `shortest` | `relative` |
  `absolute`, `useMarkdownLinks`, `attachmentFolderPath`), `templates.json` (`folder`), `types.json` (tipos das
  propriedades), `workspace.json` (arquivos abertos agora, só como dica para não escrever neles, seção 8).
- **Limites**: nota > 2 MB é indexada só pelo nome e pelas propriedades; > 20 000 notas por cofre pede confirmação;
  links simbólicos não são seguidos para fora do cofre (dentro, são seguidos uma vez, sem ciclos).

## 3. Sintaxe reconhecida

Regra geral: nada é reconhecido dentro de **código** (cercas ```` ``` ```` e `~~~`, blocos indentados, código inline),
de **matemática** (`$…$`, `$$…$$`), de **comentários** `%%…%%` (que o Obsidian esconde na leitura) nem de **HTML**
cru. Comentários e HTML são preservados e não geram links, etiquetas nem afirmações.

| Construção | Exemplo | Índice | Observação |
|---|---|---|---|
| Propriedades | bloco YAML entre `---` na linha 1 (depois do BOM) e a próxima linha `---` | chaves na ordem, valores tipados | Sem fechamento = **não** há propriedades (o texto todo é corpo) e a nota é marcada `frontmatter_aberto` |
| Chaves especiais | `tags`, `aliases`, `cssclasses`; antigas `tag`, `alias`, `cssclass` | etiquetas, aliases | Lista em bloco, lista em fluxo ou texto único; texto com vírgulas **não** é dividido |
| Wikilink | `[[Nota]]`, `[[pasta/Nota]]`, `[[Nota.md]]` | link (alvo resolvido, seção 5) | — |
| Wikilink com texto | `[[Nota\|texto]]` | link + texto exibido | Dentro de tabela o `\|` vem escapado: `[[Nota\|texto]]` em `\| … \|` |
| Cabeçalho | `[[Nota#Cabeçalho]]`, `[[#Cabeçalho]]` (mesma nota) | link para o bloco do cabeçalho | Casamento do cabeçalho sem diferenciar maiúsculas, espaços colapsados |
| Bloco | `[[Nota#^id-do-bloco]]` | link para o bloco | — |
| Embed | `![[Nota]]`, `![[Nota#Cabeçalho]]`, `![[imagem.png\|300]]`, `![[doc.pdf#page=3]]` | link de tipo `embed` | O sufixo de tamanho e o `#page=` não fazem parte do alvo |
| Link Markdown | `[texto](Nota.md)`, `[texto](<Nota com espaço.md>)`, `[texto](pasta/Nota%20A.md)` | link de tipo `markdown` | Decodifica `%XX`; relativo à pasta da nota quando começa com `./` ou `../`; URL com esquema (`https:`, `mailto:`, `obsidian:`) é link externo, não nota |
| Etiqueta inline | `#projeto`, `#area/financas`, `#2026-plano` | etiqueta (minúsculas para comparar) | Precisa de um caractere não numérico (`#2026` não é etiqueta); letras (com acento), dígitos, `_`, `-`, `/`; não é etiqueta em cabeçalho `# Título`, em URL (`https://x/#ancora`), em código, depois de letra (`C#`) |
| Cabeçalhos | `#` a `######` (ATX) | blocos com caminho de cabeçalhos | Setext (`===`/`---` sob a linha): reconhecido como CommonMark, **não verificado** no Obsidian |
| Id de bloco | `texto … ^id-do-bloco` no fim do parágrafo/item; numa linha própria depois de tabela, citação ou lista | bloco com id | `[A-Za-z0-9-]+`; id inválido é texto; id repetido na mesma nota: o primeiro vale, os outros são marcados |
| Callout | `> [!note] Título`, `> [!warning]-` | bloco de citação com tipo | Conteúdo é analisado normalmente (links valem) |
| Destaque, nota de rodapé, tarefa | `==x==`, `[^1]`, `- [ ]`/`- [x]` | texto; tarefas como itens | Preservados |
| Campos inline (Dataview) | `prazo:: 2026-12-12`, `[prazo:: 2026-12-12]` | propriedade inline (só índice) | O Dataview é um plugin; não exigimos nem escrevemos |
| Excalidraw | `*.excalidraw.md` | só o nome e as propriedades | Corpo é dado do plugin: nunca analisado nem escrito |

## 4. Propriedades e o espaço `kalango-*`

### 4.1 Tipos

Os tipos do `types.json` valem quando existem; senão, inferidos: texto, lista, número, caixa (`true`/`false`), data
(`AAAA-MM-DD`) e data e hora (`AAAA-MM-DDTHH:MM[:SS]`). Datas são lidas como **data local sem fuso**; nunca
convertidas no disco. YAML com âncoras/aliases (`&a`/`*a`), tags de tipo (`!!str`), chaves duplicadas, tabulação na
indentação ou vários documentos: **lido** (o que der) e marcado `frontmatter_nao_editavel`.

### 4.2 Chaves que o motor escreve

Só em notas geradas (sempre) e, com a opção ligada, em notas da pessoa:

| Chave | Conteúdo | Lida de volta como |
|---|---|---|
| `kalango-id` | id estável da entidade (`ent-…`) | identidade (liga a nota à entidade mesmo com renomeação) |
| `kalango-tipo` | tipo da entidade (pt-BR) | dica para a extração; `procedimento` numa nota fora de `Kalango/Procedimentos/` não cria proposta: só a pasta conta (PLANO 6.8, origem 2), e nada se confirma por ela |
| `kalango-estado` | `fato` \| `hipótese` \| `confirmado` (espelho) | **nunca** como estado: mudar à mão gera um pedido na fila |
| `kalango-confianca` | número 0–1 com 2 casas (espelho) | ignorado |
| `kalango-valido-desde`, `kalango-valido-ate` | datas (espelho da validade do mundo) | mudar à mão = afirmação da pessoa sobre a validade (vai à fila) |
| `kalango-fontes` | lista de wikilinks para as notas-fonte | ignorado |
| `kalango-gerado` | `true` (só em notas que o motor criou) | marca de nota gerada |
| `kalango-hash` | SHA-256 do corpo como o motor o escreveu | detectar edição da pessoa |
| `kalango-instancia` | id aleatório da instalação que gerou | nota de outra instalação (sincronizada) nunca é sobrescrita |
| `kalango-versao` | número da versão confirmada de um procedimento (espelho, PLANO 6.8) | ignorado; mudar à mão não muda a versão, e o app mostra "difere da versão aprovada" |
| `kalango-quando-usar` | o "quando usar" de um procedimento | mudar à mão = proposta de versão nova (vai à fila) |
| `kalango-ferramentas` | lista das ferramentas do "quando usar" | mudar à mão = proposta de versão nova (vai à fila) |
| `kalango-fluxo` | id e versão do Fluxo ligado; só existe depois da mudança (a) da plataforma de agentes (PLANO 6.8) | mudar à mão = proposta de versão nova, que mostra o Fluxo novo (vai à fila) |

### 4.3 Edição de propriedades e da seção delimitada

- Editar uma chave `kalango-*` = trocar **só as linhas dela**; chave nova = acrescentar antes do `---` de fechamento,
  no estilo de lista que o arquivo já usa. Outras chaves, ordem, aspas, comentários YAML e linhas em branco ficam como
  estão. Com `frontmatter_nao_editavel` ou `frontmatter_aberto`, o motor **não edita** e avisa.
- Nota sem propriedades: com a opção ligada, o motor cria o bloco no topo (depois do BOM, se houver).
- **Seção delimitada** (só com a opção ligada): o único trecho do corpo de uma nota da pessoa que o motor escreve.

  ```
  %% kalango:inicio — gerado pelo Kalango Mind; edições aqui viram pedidos na fila %%
  - Ligado a [[Ana Tavares]] (confirmado) ^c-1a2b3c
  %% kalango:fim %%
  ```

  Os marcadores são comentários do Obsidian (somem na leitura). Se a pessoa apagar um marcador, o motor para de
  escrever naquela nota e avisa; nunca recria sozinho.

## 5. Resolução de links

Para o alvo `A` (sem `#…`, sem `|…`, sem `.md` final opcional), na ordem:

1. **Caminho a partir da raiz do cofre** (`pasta/Nota` → `pasta/Nota.md`).
2. **Relativo à pasta da nota**, só para links Markdown que começam com `./` ou `../`.
3. **Nome do arquivo** sem diferenciar maiúsculas, comparando em NFC: um único candidato → resolvido.
4. **Vários candidatos** (o mesmo nome em pastas diferentes): o de caminho mais curto e, empatando, a ordem
   alfabética do caminho; marcado `ambiguo` e listado em Sincronização. (O Obsidian grava `[[pasta/Nota]]` quando o
   nome não é único no formato "mais curto"; a escolha dele para um nome ambíguo não foi conferida.)
5. **Nenhum**: link `nao_resolvido` (um "nó fantasma", como no grafo do Obsidian).

Aliases **não** resolvem links no grafo do cofre (o Obsidian resolve por nome de arquivo; aliases servem para
sugerir `[[Arquivo|Alias]]`): `[[Alias]]` sem arquivo com esse nome fica `nao_resolvido`, e a resolução de entidades
(P3) pode propor a ligação como **hipótese**. Um `#` no nome do arquivo quebra o link no Obsidian
(`[[Linguagens C#]]` vira nota `Linguagens C` + cabeçalho vazio): reproduzimos o comportamento e avisamos.

Links que o motor escreve seguem o `newLinkFormat` e o `useMarkdownLinks` do cofre (padrão: wikilink no formato mais
curto que seja único).

## 6. Modelo no banco

| Tabela | Colunas |
|---|---|
| `vaults` | `id`, `root`, `instance_id`, `config_json`, `mode` (`leitura` \| `pasta_kalango` \| `notas_da_pessoa`), `last_scan_ns` |
| `documents` | `id`, `vault_id`, `path` (relativo, como no disco), `path_norm` (NFC, minúsculas), `inode`, `size`, `mtime_ns`, `sha256`, `line_ending` (`lf` \| `crlf` \| `misto`), `bom`, `final_newline`, `frontmatter_state` (`ok` \| `ausente` \| `aberto` \| `nao_editavel`), `kind` (`nota` \| `gerada` \| `anexo` \| `canvas` \| `excalidraw` \| `copia_de_conflito`), `provenance`, `writer` (`pessoa` \| `agente:<id>` \| `sincronizado` \| `desconhecido`), `taint` |
| `properties` | `document_id`, `key`, `ord`, `type`, `value_json`, `span_start`, `span_end` |
| `blocks` | `id`, `document_id`, `block_ref?`, `heading_path`, `kind`, `span_start`, `span_end`, `sha256` |
| `links` | `id`, `from_document`, `from_block`, `raw`, `kind` (`wikilink` \| `embed` \| `markdown` \| `externo`), `target_path?`, `heading?`, `block_ref?`, `display?`, `state` (`resolvido` \| `ambiguo` \| `nao_resolvido` \| `quebrado_por_caractere`), `span_start`, `span_end` |
| `tags` | `document_id`, `tag` (como escrito), `tag_norm`, `source` (`propriedade` \| `inline`), `span_start?` |
| `vault_writes` | `document_id`, `base_sha256`, `base_blob` (zstd, sem segredos, o texto que o motor gerou por último: base da fusão em três vias; depois de uma fusão é o texto do motor, não o arquivo fundido com as linhas dela), `written_ns` |

As faixas (`span_*`) são em bytes do arquivo como está no disco; toda edição é uma troca de faixa sobre o conteúdo
lido, conferida pelo `sha256`.

## 7. Ida e volta: o que o motor escreve e o que preserva

**Preserva sempre** (teste de propriedade sobre o corpus: analisar → escrever sem mudanças → bytes idênticos):
BOM; fim de linha (LF, CRLF, misto: as linhas novas usam o mais frequente do arquivo); presença ou ausência da quebra
de linha final; espaços no fim da linha; tabulações; Unicode como está (NFD não vira NFC); ordem e formatação das
chaves YAML; comentários YAML; aspas; linhas em branco; tudo o que é código, matemática, HTML, comentário, callout,
tabela e plugin.

**Notas geradas** (`Kalango/`): criadas pelo motor com `kalango-gerado: true`, `kalango-hash` e `kalango-instancia`.
Estrutura de uma nota de entidade (`Kalango/Entidades/Projeto/Orla (Kalango).md`, porque a pessoa já tem uma
`Orla.md`):

```markdown
---
kalango-id: ent-5f2c9a
kalango-tipo: projeto
kalango-estado: confirmado
kalango-confianca: 0.93
kalango-fontes:
  - "[[Projetos/Orla]]"
kalango-gerado: true
kalango-hash: 3b1f…
kalango-instancia: inst-81d0
aliases:
  - Projeto Orla
tags:
  - kalango/projeto
---
# Orla

> [!kalango-confirmado] Confirmado por você em 12/11/2026

- Prazo final em [[2026-12-12]] (fato · de [[Projetos/Orla#^prazo-final]]) ^c-7f3a9b
- [[Ana Tavares]] cuida do projeto (confirmado) ^c-0c41d2
- Talvez use a biblioteca [[Tecido]] (hipótese 0,62) ^c-e19b07
```

Cada afirmação é um item com id de bloco `^c-…` (o id da afirmação), o estado em texto e a fonte como link para o
bloco de origem. Itens com taint ou sensíveis **não** são escritos no cofre por padrão (Ajustes › Cofre).

**Nomes das notas geradas**: `Kalango/Entidades/<Tipo>/<Nome>.md`, com o nome limpo de `# ^ [ ] | \ / : * ? " < >`,
em NFC, ≤ 120 bytes. O motor **nunca cria um nome que já existe no cofre** (sem pasta, sem diferenciar maiúsculas, em
NFC): senão mudaria a resolução dos links da pessoa. Se a pessoa já tem `Projetos/Orla.md`, a nota gerada é
`Orla (Kalango).md`, com `aliases` e links para a nota dela. Se a pessoa cria depois uma nota com o nome de uma nota
gerada, o motor renomeia **a própria** nota (acrescenta ` (Kalango)`) e corrige os links nas notas geradas, nunca nas
dela. Nomes que só diferem em maiúsculas também contam como iguais (cofres sincronizados com macOS e Windows).
Os espelhos de procedimento são a exceção: ficam em `Kalango/Procedimentos/` e levam sempre ` (Kalango)` no nome,
porque a pessoa também cria notas ali, que viram propostas quando a origem 2 estiver ligada (PLANO 6.8). Um arquivo só
é espelho se estiver em `documents` como `gerada` naquele caminho; as propriedades sozinhas não provam nada. A pasta
inteira fica fora da indexação comum e da extração, e o `kalangod` a protege contra leitura e escrita de agentes.

**Edições da pessoa numa nota gerada** (o `kalango-hash` não bate):

- linha `^c-…` alterada → nova afirmação da pessoa (`vault:own`) que substitui a do motor, com pedido "confirmar a
  correção?" na fila;
- linha `^c-…` apagada → pedido "esquecer também na Mente?" (nada é esquecido sem a resposta);
- texto novo sem `^c-` → unidade de texto da pessoa, vai para a extração como qualquer nota;
- mudança em `kalango-estado` ou `kalango-confianca` → pedido na fila; o banco não muda;
- num espelho de procedimento (`Kalango/Procedimentos/<nome> (Kalango).md`, PLANO 6.8): item `^p-…` alterado,
  acrescentado, apagado ou movido, mudança em "Como saber que deu certo" ou "Cuidados", ou em `kalango-quando-usar`,
  `kalango-ferramentas` ou `kalango-fluxo` → **proposta de versão nova** do procedimento, com a diferença (nada disso
  vai para a extração comum), pelas regras da origem 2 do PLANO 6.8 (o registro de escritas da 14.3 decide o
  escritor: escrita por agente nasce com taint e não é aprovável; desligada junto com a origem 2); os ids `^p-<id>`
  são estáveis (não dependem da posição), e nada se confirma pelo arquivo;
- a nota gerada apagada → pedido "esquecer a entidade ou só parar de espelhar?"; o motor não a recria até a resposta.

## 8. Conflitos: a pessoa edita enquanto o motor escreve

- **Detecção**: inotify (`IN_CLOSE_WRITE`, `IN_MOVED_FROM/TO` com o cookie para renomeação, `IN_CREATE`,
  `IN_DELETE`; `IN_Q_OVERFLOW` → reescaneamento completo), varredura por tamanho+`mtime` a cada 10 min e na partida.
  Sistema de arquivos sem inotify (rede, alguns FUSE) → só varredura. Agrupamento de eventos em 1,5 s.
- **Período de silêncio**: o motor não escreve num arquivo modificado há menos de 30 s, nem num arquivo listado como
  aberto no `workspace.json` do Obsidian (formato **não verificado**; sem ele, só o silêncio vale).
- **Troca atômica com comparação**: (1) lê o arquivo e confere o `sha256` esperado; (2) aplica as edições de faixa;
  (3) escreve `.<nome>.kalango-tmp` na mesma pasta (com ponto: o Obsidian ignora), `fsync`; (4) confere de novo
  `inode`+`mtime`+tamanho do original; (5) `rename` por cima; (6) `fsync` da pasta; (7) relê e confere. Se o original
  mudou entre (1) e (4), aborta e replaneja a partir da versão nova. Na janela restante entre (4) e (5), uma gravação
  da pessoa pode ser sobreposta: o motor guarda os bytes lidos em (1) por 24 h e, se um evento mostrar gravação da
  pessoa nessa janela, restaura a versão dela e registra o conflito.
- **Fusão em três vias** (só notas geradas): base = `vault_writes.base_blob`, nossa = a nova geração, deles = o disco.
  Diff3 por linha agrupado por bloco; mudanças que não se sobrepõem são juntadas; sobreposição → **a versão da pessoa
  fica no disco** e a nossa vira uma proposta em Sincronização (com diff). Nunca há marcadores `<<<<<<<` escritos pelo
  motor.
- **Notas da pessoa**: o motor só troca faixas `kalango-*` e a seção delimitada; se a faixa mudou desde a leitura,
  desiste daquela escrita e replaneja.
- **Renomear e mover**: casamento pelo cookie do inotify, senão por `inode` (mesmo sistema de arquivos), senão por
  `sha256` numa janela de 2 s; o documento muda de caminho, os links são resolvidos de novo, a entidade não muda.
- **Apagar** uma nota da pessoa: documento, blocos, links e evidências dela saem; afirmações que só ela sustentava
  saem, as outras recalculam a confiança. Mover para `.trash/` conta como apagar.
- **Cópias de conflito de sincronização** (`*.sync-conflict-AAAAMMDD-HHMMSS-*.md` do Syncthing, `* (conflicted copy
  …).md` e parecidas): `copia_de_conflito`, indexadas mas fora dos fatos até a pessoa resolver; listadas em
  Sincronização.
- **Marcadores de merge do git** numa nota (`<<<<<<<`, `=======`, `>>>>>>>` no começo de linha): a nota fica só
  leitura e é listada.
- **Duas instalações no mesmo cofre** (outra máquina por sincronização): notas geradas com outro `kalango-instancia`
  são de outra instalação, viram `vault:own` + `sincronizado` e nunca são sobrescritas.

## 9. Procedência das notas

| Caso | Procedência | Taint |
|---|---|---|
| Nota escrita fora de qualquer agente (editor, Obsidian) | `vault:own` | nenhum |
| Arquivo ou trecho cujo hash bate com uma escrita de agente registrada no `kalangod` | `vault:agent` | o do pedido daquele agente |
| Escrita por um conector MCP do Obsidian registrado no `kalangod` (registro de chamadas do conector) | `vault:agent` | o do pedido |
| Recorte da web: propriedade `source`/`url` com `http(s)://`, ou corpo que é majoritariamente citação de página | `external:web` | `web` |
| Nota trazida por sincronização de outra instalação | `vault:own` + `sincronizado` | nenhum |
| Modelos (`templates.json`) | não indexado | — |

Uma nota com taint segue as regras do plano (14.1): nunca vira regra ou preferência; texto que dá ordens vai para a
quarentena.

## 10. Corpus de casos-limite (`testes/corpus-cofre/`)

- `cofre/` é um cofre inventado (pessoas, projetos e endereços fictícios) com os casos abaixo, e `esperado.json` diz,
  arquivo a arquivo, o que a análise deve achar (propriedades, etiquetas, links e seu estado, blocos, procedência,
  quarentena, editabilidade). `fusao/` tem trios base/nossa/deles com o resultado esperado da fusão em três vias.
- Casos que não cabem no git (quebrariam clones em macOS/Windows ou dependem do sistema) são **gerados pelo teste** e
  só descritos em `esperado.json` (`gerados_pelo_teste`): nomes que só diferem em maiúsculas, nome em NFD, link
  simbólico para fora do cofre, nota de 3 MB, 25 000 notas, arquivo sem permissão de leitura.
- Invariantes que o código terá de provar sobre o corpus: (a) analisar não muda nenhum byte nem `mtime`; (b) escrever
  sem mudanças devolve os mesmos bytes; (c) uma edição de `kalango-*` muda só as linhas dela; (d) nenhuma escrita em
  nota da pessoa com o modo padrão; (e) troca com comparação aborta quando o arquivo muda no meio (teste com uma
  escrita concorrente injetada); (f) `esperado.json` bate 100 %.
- **Sem conferência no Obsidian real**: a P1 foi fechada sem abrir o cofre do corpus num Obsidian real, por decisão
  do mantenedor (16/12; `PLANO.md`, seção 18). As expectativas marcadas `nao_conferido` continuam sem conferir e o
  campo `conferido_no_obsidian` segue `false`; ele só passa a `true`, com a versão do app, se alguém abrir o cofre
  num Obsidian real e confirmar ou corrigir essas expectativas. O risco que sobra está na seção 11.

## 11. Não verificado

- O corpus inteiro contra o app: a P1 foi fechada sem abrir `testes/corpus-cofre/` num Obsidian real (decisão do
  mantenedor, 16/12; `conferido_no_obsidian` segue `false`). Um caso raro em que o Obsidian real lê diferente do que
  este documento supõe só aparece com um cofre real.
- Regras de etiqueta (caracteres aceitos, `#` depois de letra), de id de bloco (ids repetidos, posição depois de
  tabela) e de cabeçalhos Setext no Obsidian atual.
- Qual nota o Obsidian escolhe para um nome ambíguo; se links dentro de comentários `%%` aparecem no grafo dele.
- O formato do `workspace.json` (arquivos abertos) e do `types.json`; se o Obsidian recarrega ou funde quando o arquivo
  muda no disco com o editor aberto.
- As chaves que o Obsidian Web Clipper grava por padrão (`source`, `created`…).
- Os nomes das cópias de conflito do Obsidian Sync.
- A licença da especificação JSON Canvas.
