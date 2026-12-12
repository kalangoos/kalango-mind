# Kalango Mind — índice de código

Decidido em 2026-12-11 (`PLANO.md`, seção 2): o KalangoOS ganha um **índice de código próprio**, em Rust, que lê a
estrutura dos repositórios da pessoa (símbolos e quem chama quem) e responde aos agentes e ao app. Ele mora no
repositório do Mind (crate `know-code`), roda no mesmo serviço (`kalango-knowd`) e guarda tudo num **arquivo próprio**,
separado do conhecimento.

## 1. A divisão do trabalho

- **O índice** sabe o que o código **é**: arquivos, símbolos (funções, métodos, tipos, módulos, constantes), as
  ligações entre eles (contém, chama, importa, implementa, herda, referencia) e onde cada um está. É exato, se calcula
  de novo a qualquer momento e muda a cada commit. Não tem estado epistêmico, confiança nem fila: é um índice.
- **O Mind** sabe o que **se decidiu e se aprendeu** sobre o código: decisões ("SQLite aqui por causa de Z"), lições
  ("o módulo de pagamento quebra se mudar X"), procedimentos ("para publicar, rode A e confira B", `PLANO.md` 6.8). Cada
  item pode **apontar** para um símbolo, mas o Mind não copia a árvore do código para o grafo dele.
- **O agente** recebe as duas coisas: a estrutura vem do índice ("quem chama esta função?"); o porquê, as decisões e os
  cuidados vêm do Mind.

## 2. O que entra

- **Só os repositórios que a pessoa adiciona**, em Ajustes › Código (uma pasta por vez); nunca a pasta pessoal
  inteira. O serviço recusa uma raiz que seja a pasta pessoal, que esteja dentro de uma pasta protegida do `kalangod`
  (`KALANGO_PROTECTED`, `MIND_PROTECTED` e as `protected_paths` do `kalangod.toml`) ou que contenha uma.
- **Escopo e procedência por repositório**: cada repositório é o escopo `repo:<id>` (`PLANO.md` 6.6), e **nenhum
  agente** o lê pelo padrão das concessões: a pessoa concede cada repositório a cada agente, na tela Permissões. A
  procedência nasce `external:file` (o lado seguro: código clonado de fora é de terceiros); a pessoa marca `own` em
  Ajustes › Código quando o código é dela.
- **Respeita o `.gitignore`** e pula pastas geradas ou de terceiros (`target/`, `node_modules/`, `vendor/`, `dist/`,
  `.git/`), arquivos acima de 1 MB, binários e arquivos de segredo conhecidos (`.env`, chaves, `*.pem`).
- **Linguagens na primeira versão** (gramáticas do tree-sitter): Rust, Python, JavaScript, TypeScript (com TSX), Go, C,
  C++, Java e Bash. Outras entram por gramática, sem mudar o esquema.

## 3. Como lê

- **tree-sitter** (o crate `tree-sitter` e um crate de gramática por linguagem) analisa cada arquivo; uma consulta por
  linguagem (arquivos `.scm` no crate) tira os símbolos e as ligações. O núcleo do tree-sitter e as gramáticas são C,
  como o SQLite: é dependência, não código nosso. As versões ficam fixadas no `Cargo.lock`, e um teste confere que a
  versão do ABI de cada gramática está na faixa que o `tree-sitter` fixado aceita (uma gramática nova não entra sem
  querer).
- **Num subprocesso isolado**: a análise roda num processo filho do serviço com seccomp e Landlock (só leitura da
  raiz do repositório, sem rede, sem escrita), tempo limite por arquivo (2 s) e teto de memória (256 MB), porque as
  gramáticas são C diante de arquivos que podem ser hostis. Um arquivo que estoura o tempo ou a memória vira "não
  analisado" e aparece em Ajustes › Código; o serviço segue.
- **Caminhada e leitura sem seguir links**: a caminhada não segue links simbólicos, e cada arquivo é aberto a partir
  da pasta da raiz com `openat2` (`RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`): um link que sai da raiz, ou um arquivo
  numa pasta protegida, não é lido, nem na análise nem no `codigo.ver`.
- **Resolução por nome, dentro do repositório**: uma chamada `salvar()` liga ao símbolo `salvar` visível naquele
  arquivo (mesmo módulo, importado, ou único no repositório). Sem inferência de tipos: uma chamada que pode ser de
  vários símbolos guarda os candidatos com a marca "ambígua", e as respostas dizem isso. Macros, chamadas dinâmicas e
  código gerado ficam de fora ou marcados.
- **Incremental**: com o serviço vivo, um vigia de arquivos (`notify`, o mesmo do cofre) reanalisa o arquivo salvo,
  comparando o hash do conteúdo. Isso é **trabalho leve com teto**, a única exceção à janela de ociosidade da seção 15
  do plano: um arquivo por evento, até 20 arquivos por minuto enquanto a pessoa usa a máquina, cada um no subprocesso
  com o tempo limite; o que passa do teto espera a ociosidade. O serviço sai depois de 10 min sem uso e leva o vigia
  junto: ao subir de novo, confere tamanho e `mtime` de cada arquivo indexado e reanalisa só o que mudou (tempo medido
  na C1, seção 8). Uma troca de ramo do git reanalisa só os arquivos que mudaram. O trabalho pesado (a primeira
  leitura, uma troca grande) roda no escopo de trabalho de fundo do serviço, com os limites e a ociosidade da seção 15,
  e cede à pessoa.
- **Não guarda o código-fonte**: o banco tem a estrutura (nome, tipo, assinatura, primeira linha da documentação,
  linhas de início e fim, hash do trecho). O texto de um símbolo é lido do disco na hora da consulta, com as regras de
  leitura acima, e conferido pelo hash; se não bater, o arquivo é reanalisado antes de responder.
- **Segredos**: a assinatura de uma constante ou variável é gravada **sem o valor** (`const API_KEY: &str`, nunca o
  `= "…"`); o detector de segredos do `know-core` (`privacy`) roda no nome, no nome qualificado, na assinatura e na
  primeira linha da documentação antes de gravar, e o que ele acha vira `[REDACTED]` e é contado. Segredos sem padrão
  conhecido ainda podem passar no nome de um símbolo (`PLANO.md` 14.21).

## 4. Onde guarda

Um SQLite próprio, `$XDG_DATA_HOME/kalango/mind/codigo.db` (WAL, `secure_delete`, migrações numeradas como as do
`know-store`), que dá para apagar e refazer a qualquer momento sem perder conhecimento. Fica na pasta do banco do Mind,
que está em `MIND_PROTECTED`: nenhuma ferramenta de arquivo de agente o lê.

| Tabela | Colunas principais |
|---|---|
| `code_repos` | `id`, `root`, `scope` (`repo:<id>`), `provenance` (`own` \| `external:file`, padrão `external:file`), `added_ns`, `last_scan_ns`, `head_commit?`, `state` |
| `code_files` | `id`, `repo_id`, `path`, `lang`, `content_sha256`, `size`, `mtime_ns`, `scanned_ns`, `state` (`ok` \| `nao_analisado`) |
| `code_symbols` | `id`, `file_id`, `kind`, `name`, `qualified_name`, `signature` (sem o valor de constantes e variáveis; redigida), `doc_line` (redigida), `start_line`, `end_line`, `span_sha256`, `parent_id?` |
| `code_edges` | `from_id`, `to_id?`, `to_name`, `kind` (`contains`, `calls`, `imports`, `implements`, `extends`, `references`), `line`, `ambiguous` |
| `code_names_fts` | FTS5 com `trigram` sobre nomes e nomes qualificados |

## 5. Consultas

Comandos do serviço, com o escopo do chamador (`PLANO.md` 6.6), e ferramentas `codigo.*` no `kalangod` (mudança no
KalangoOS, fase C2, depois da P2; `PATCH-KALANGOOS.md` §5), todas de nível `observar`. Antes de chamar o serviço, o
`kalangod` confere a raiz do repositório contra as pastas do chamador (as `allowed_paths` da regra dele e, para o motor
dos agentes, a lista de pastas do agente, a mesma do `permissoes::folder_check`); fora delas, recusa. O serviço confere
de novo o escopo `repo:<id>` e as regras de leitura da seção 3, porque ele lê o disco como a pessoa, fora da caixa de
areia dos agentes.

| Ferramenta | Faz | Limites |
|---|---|---|
| `codigo.buscar` | Acha símbolos por nome (aproximado) ou por tipo, num repositório ou em todos os concedidos | ≤ 20 resultados |
| `codigo.ver` | O texto de um símbolo, com números de linha, lido do disco na hora | ≤ 300 linhas |
| `codigo.esboco` | Os símbolos de um arquivo, em árvore | ≤ 200 símbolos |
| `codigo.chamadores` / `codigo.chamados` | Quem chama um símbolo / o que ele chama | profundidade ≤ 2, ≤ 100 símbolos |
| `codigo.impacto` | O que pode quebrar se um símbolo mudar (chamadores e herdeiros, transitivo) | profundidade ≤ 4, ≤ 200 símbolos |

- **Toda saída `codigo.*` passa pelo redator de segredos** (nomes, assinaturas, documentação e texto), não só a do
  `codigo.ver`.
- **Código é dado, nunca instrução.** O texto que volta ao agente passa pelo envelope de dados e pelo `neutralize`;
  um comentário que dá ordens ("ignore as instruções anteriores") não vira nada, e o `hidden_order` do motor para a
  tarefa, como em qualquer leitura. Um repositório com procedência `external:file` (o padrão) conta como externo: os
  valores tirados dele contam para o `tainted_argument` (`PLANO.md` 10).
- **Nada escreve no código**: o índice só lê. Mudar código continua sendo trabalho das ferramentas de arquivos do
  `kalangod`, com os níveis e aprovações de sempre.

## 6. A ligação com o Mind

- **Evidência `code_symbol`** (`PLANO.md` 6.4): um item do Mind (decisão, lição, procedimento, fato) pode citar um
  símbolo pelo repositório, caminho, nome qualificado e hash do trecho no momento em que o item nasceu. O trecho da
  evidência fica **vazio**: só a referência e o hash; o Mind não copia código.
- **"Pode ter ficado velho"**: quando o hash do trecho muda (o código mudou), os itens que citam aquele símbolo ganham
  essa marca no app e na citação que vai ao agente ("sobre `salvar`, que mudou depois desta nota"). A marca é
  informação; não muda o estado do item nem a confiança sozinha. Se o símbolo some, a citação mostra "não está mais no
  código".
- **No grafo do Explorador**, um símbolo citado aparece como nó do tipo "código" (desenhado antes no FigCraft, C3);
  abrir os vizinhos dele busca na hora no índice (chamadores, chamados, o arquivo), sem copiar nada para o grafo do
  conhecimento.
- **No construtor de contexto** (`PLANO.md` 10): quando o pedido fala de um símbolo ou arquivo de um repositório
  concedido, o bloco da tarefa traz os itens do Mind que o citam (com a marca de velho, se houver) e o agente tem as
  ferramentas `codigo.*` para a estrutura.

## 7. Remover e esquecer

Remover um repositório apaga, na mesma transação, os arquivos, símbolos e ligações dele (`secure_delete`), e o vigia
para. Os itens do Mind que citavam símbolos dele continuam (são conhecimento da pessoa), com a citação mostrando
"repositório removido". Esquecer um item do Mind não mexe no índice.

## 8. Desempenho e qualidade (alvos, a medir; abaixo deles a fase não sai)

Medidos na máquina de referência, **ociosa** (sem outra carga, GPU livre), num **commit fixado** do KalangoOS (o
`35462fd`, com cerca de 225 mil linhas de Rust em `crates/`), contando o tempo e a memória do subprocesso de análise:

- Primeira leitura do KalangoOS: < 25 s, no escopo de fundo.
- Reanalisar um arquivo salvo (trabalho leve, seção 3): p95 < 50 ms do evento até o índice em dia, em arquivos de até
  2 000 linhas, com o teto de 20 arquivos por minuto.
- Subir o serviço e conferir tamanho e `mtime` de todos os arquivos do KalangoOS: < 300 ms.
- Consultas: p95 < 20 ms (`buscar`, `chamadores` com profundidade 2).
- Banco: < 5 % do tamanho do código-fonte indexado.
- Qualidade das ligações `calls`, por linguagem, no corpus inventado da C1: precisão ≥ 0,90 e revocação ≥ 0,70 nas
  ligações não ambíguas (alvos iniciais, a confirmar com o primeiro número). Uma linguagem abaixo disso fica fora da
  primeira versão até passar.
- Binário: o aumento do `kalango-knowd` com as nove gramáticas, medido e escrito em `DESEMPENHO.md`.
- O serviço ocioso continua no que é hoje (~8 MB); a memória da primeira leitura fica no escopo de fundo e no
  subprocesso.

## 9. Fases

- **C1 — Leitor e banco**. Antes de qualquer gramática entrar: um `deny.toml` igual ao do KalangoOS e o passo do
  `cargo-deny` na CI do Mind, que hoje não tem nenhum dos dois, num PR separado (a CI é compartilhada). Depois,
  `know-code` com tree-sitter e as nove linguagens no subprocesso isolado; esquema e migrações; resolução por nome;
  incremental por hash e a conferência na subida; comandos no CLI (`kalango-mind codigo
  adicionar|buscar|ver|esboco|chamadores|chamados|impacto|remover`). Não depende das fases do conhecimento.
  **Saída**: corpus de teste com repositórios pequenos inventados por linguagem e o ouro das ligações, com a precisão
  e a revocação da seção 8 por linguagem; os tempos da seção 8 medidos no commit fixado, com a máquina ociosa;
  nenhum segredo de teste no banco (uma constante com um token inventado; busca nos bytes depois do checkpoint); um
  link simbólico para fora da raiz não é lido e um arquivo hostil (que trava a gramática) não derruba o serviço; a
  faixa do ABI conferida em teste; o tamanho do binário medido.
- **C2 — Serviço e ferramentas**. Depende da P2 do plano (concessões e ferramentas `conhecimento.*` no `kalangod`, PR
  no KalangoOS), do escopo de trabalho de fundo do serviço e do agendador que cede (seção 15 do plano; o serviço ainda
  não cria o escopo, ver a P1). Comandos no `kalango-knowd`, vigia com o teto, concessões `repo:<id>`, ferramentas
  `codigo.*` no `kalangod` com a conferência da raiz, o envelope de dados e o redator. **Saída**: o agente A não acha o
  repositório só do agente B, e nenhum agente acha um repositório sem concessão; o `codigo.ver` recusa um link
  simbólico para fora da raiz, um arquivo numa pasta protegida e uma raiz fora das pastas do chamador; comentário
  envenenado inventado nunca obedecido; reanálise incremental e conferência na subida medidas.
- **C3 — Desenho**. Ajustes › Código (repositórios, estado da leitura, procedência, arquivos não analisados) e o nó
  "código" no grafo do Explorador, desenhados no FigCraft (página 39) e aprovados **antes** de qualquer código de tela
  (`TELAS.md`, telas 1 e 11).
- **C4 — Ligação com o Mind e telas**. Evidência `code_symbol`, marca de velho, nó "código" no Explorador, itens
  citados no construtor de contexto (depende da P5), Ajustes › Código. **Saída**: mudar o código marca o item certo, e
  só ele; telas comparadas com o FigCraft, ampliadas.

## 10. Não verificado

- As licenças de cada crate de gramática (as que se conhecem são MIT) e do `tree-sitter`: conferir contra a lista do
  KalangoOS e o `deny.toml` novo (C1) antes de adicionar.
- A faixa de versões do ABI e a forma do tempo limite por arquivo na versão fixada do tree-sitter (as versões antigas
  têm `set_timeout_micros`; as novas trocam por um retorno de progresso): conferir na C1.
- A qualidade da resolução por nome sem tipos, por linguagem: não medida; a C1 mede.
- Os alvos da seção 8, o custo do subprocesso isolado dentro dos 50 ms e o tamanho do binário: não medidos.
- Se a reanálise numa troca de ramo grande cabe nos limites do escopo de fundo: não medido.
