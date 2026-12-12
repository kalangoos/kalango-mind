# Kalango Mind — índice de código

Decidido em 2026-12-11 (`PLANO.md`, seção 2): o KalangoOS ganha um **índice de código próprio**, em Rust, que lê a
estrutura dos repositórios da pessoa (símbolos e quem chama quem) e responde aos agentes e ao app. Ele mora no
repositório do Mind (crates `know-code` e `know-code-parser`), roda no mesmo serviço (`kalango-knowd`) e guarda tudo
num **arquivo próprio**, separado do conhecimento.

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

- **Só os repositórios que a pessoa adiciona**, em Ajustes › Código ou pelo CLI (uma pasta por vez); nunca a pasta
  pessoal inteira. A raiz é resolvida (sem links) ao adicionar e guardada já resolvida. O serviço recusa uma raiz que
  seja a pasta pessoal, que esteja dentro de uma pasta protegida ou que contenha uma: as `protected_paths` do
  `kalangod` (a lista padrão, `KALANGO_PROTECTED`, `MIND_PROTECTED` e as de `/etc/kalango/kalangod.toml`) e a lista
  por pessoa da P5b (`PLANO.md` 6.8). Com o serviço, vale a lista que o `kalangod` manda em cada chamada (§5); no CLI
  da C1, a lista padrão e as constantes, copiadas e conferidas por teste contra as do KalangoOS.
- **Escopo por repositório**: cada repositório é o escopo `repo:<id>` (`PLANO.md` 6.6), e **nenhum agente** o lê pelo
  padrão das concessões: a pessoa concede cada repositório a cada agente, na tela Permissões.
- **Procedência sempre `external:file`** (`PLANO.md` 6.5), seja o código de quem for: código é dado, e um repositório
  da pessoa pode ter código de terceiros dentro. Nada muda essa procedência, e não há marca de "meu".
- **Respeita o `.gitignore`** e pula pastas geradas ou de terceiros (`target/`, `node_modules/`, `vendor/`, `dist/`,
  `.git/`), arquivos acima de 1 MB, binários e arquivos de segredo conhecidos (`.env`, chaves, `*.pem`).
- **Linguagens na primeira versão** (gramáticas do tree-sitter): Rust, Python, JavaScript, TypeScript (com TSX), Go, C,
  C++, Java e Bash. Outras entram por gramática, sem mudar o esquema.

## 3. Como lê

- **tree-sitter, num ajudante isolado.** A análise roda no `kalango-mind-parser` (crate `know-code-parser`), um
  binário próprio que liga o crate `tree-sitter`, um crate de gramática por linguagem e as consultas (arquivos `.scm`)
  que tiram os símbolos e as ligações. O núcleo do tree-sitter e as gramáticas são C, como o SQLite: é dependência,
  não código nosso. O `kalango-knowd` e o CLI não ligam gramáticas. As versões ficam fixadas no `Cargo.lock`, e um
  teste confere que a versão do ABI de cada gramática está na faixa que o `tree-sitter` fixado aceita (uma gramática
  nova não entra sem querer).
- **O isolamento**: o ajudante, ao começar e antes de ler o primeiro byte, aplica a si mesmo o teto de memória
  (`setrlimit`, 256 MB), o Landlock sem nenhuma regra de acesso (não abre nenhum arquivo) e o seccomp (só ler e
  escrever nos canos que herdou, pedir e soltar memória, e sair), pelos crates `rustix`, `landlock` e `seccompiler`,
  sem `pre_exec` e sem `unsafe` nosso (`AGENTS.md`). Num kernel sem Landlock, o ajudante não roda e Ajustes › Código
  diz por quê. Quem lê o arquivo é o serviço (regras abaixo), que manda os bytes pelo cano; o ajudante devolve a
  estrutura, que o serviço confere (tamanhos, linhas dentro do arquivo) antes de gravar. O serviço mata o ajudante
  que passa do tempo limite por arquivo (2 s) e sobe outro; o arquivo vira "não analisado", com o motivo, e aparece
  em Ajustes › Código.
- **Caminhada e leitura sem seguir links**: a caminhada não segue links simbólicos, e cada arquivo é aberto a partir
  da pasta da raiz com `openat2` (`RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV`): um link que sai da
  raiz, um ponto de montagem dentro do repositório ou um arquivo numa pasta protegida não é lido, nem na análise nem
  no `codigo.ver`. Um arquivo com mais de um nome (`st_nlink > 1`, um link físico, que pode ser o mesmo arquivo de
  uma pasta protegida) também não é lido e vira "não analisado: link físico".
- **Resolução por nome, dentro do repositório**: uma chamada `salvar()` liga ao símbolo `salvar` visível naquele
  arquivo (mesmo módulo, importado, ou único no repositório). Sem inferência de tipos: uma chamada que pode ser de
  vários símbolos guarda os candidatos com a marca "ambígua", e as respostas dizem isso. Macros, chamadas dinâmicas e
  código gerado ficam de fora ou marcados.
- **Incremental**: com o serviço vivo, um vigia de arquivos (`notify`, o mesmo do cofre) reanalisa o arquivo salvo,
  comparando o hash do conteúdo. Isso é **trabalho leve com teto**, a única exceção à janela de ociosidade da seção 15
  do plano (e ao item 6 da seção 3): um arquivo por evento, até 20 arquivos por minuto enquanto a pessoa usa a
  máquina, contando as reanálises que uma consulta pede (abaixo), cada um no ajudante com o tempo limite; o que passa
  do teto espera a ociosidade. O serviço sai depois de 10 min sem uso e leva o vigia junto: ao subir de novo, confere
  tamanho e `mtime` de cada arquivo indexado e reanalisa só o que mudou. Uma troca de ramo do git reanalisa só os
  arquivos que mudaram. O trabalho pesado (a primeira leitura, uma troca grande) roda no escopo de trabalho de fundo
  do serviço, com os limites e a ociosidade da seção 15, e cede à pessoa.
- **Sem vagas no vigia**: o inotify vigia uma pasta por vez, e o limite do usuário (`fs.inotify.max_user_watches`) é
  dividido com o cofre e os outros programas. Quando o vigia não consegue mais uma pasta, aquele repositório passa à
  conferência periódica de tamanho e `mtime` (a cada 5 min, com o serviço vivo, no escopo de fundo), e Ajustes ›
  Código mostra "vigia sem vagas: conferindo a cada 5 minutos".
- **Não guarda o código-fonte**: o banco tem a estrutura (nome, tipo, assinatura, primeira linha da documentação,
  linhas de início e fim, hash do trecho). O texto de um símbolo é lido do disco na hora da consulta, com as regras de
  leitura acima, e conferido pelo hash. Se não bater, o arquivo é reanalisado antes de responder, dentro do teto de
  20 por minuto; acima dele, a resposta é "índice desatualizado para este arquivo; tente de novo em instantes", sem
  texto.
- **Segredos**: a assinatura de uma constante ou variável é gravada **sem o valor** (`const API_KEY: &str`, nunca o
  `= "…"`), e a de uma função **sem os valores padrão** dos parâmetros (`def f(token=…)` vira `def f(token)`); o
  detector de segredos do `know-core` (`privacy`) roda no nome, no nome qualificado, na assinatura, na primeira linha
  da documentação e no nome de destino das ligações (`to_name`) antes de gravar, e o que ele acha vira `[REDACTED]` e
  é contado; um arquivo cujo caminho tem um segredo não é indexado (o caminho é preciso para ler o arquivo, então não
  se redige). Segredos sem padrão conhecido ainda podem passar no nome de um símbolo (`PLANO.md` 14.21).

## 4. Onde guarda

Um SQLite próprio, `$XDG_DATA_HOME/kalango/mind/code.db` (WAL, `secure_delete`, migrações numeradas como as do
`know-store`), que dá para apagar e refazer a qualquer momento sem perder conhecimento. Fica na pasta do banco do Mind,
que está em `MIND_PROTECTED`: nenhuma ferramenta de arquivo de agente o lê, e o CLI chamado de dentro da caixa de
areia de um agente nem o abre.

| Tabela | Colunas principais |
|---|---|
| `code_repos` | `id`, `root` (resolvida), `scope` (`repo:<id>`), `added_ns`, `last_scan_ns`, `head_commit?`, `watch` (`inotify` \| `periodic`), `state` |
| `code_files` | `id`, `repo_id`, `path`, `lang`, `content_sha256`, `size`, `mtime_ns`, `scanned_ns`, `state` (`ok` \| `not_parsed`), `not_parsed_reason?` (`timeout`, `memory`, `hard_link`, `too_big`, `protected`, `secret_in_path`) |
| `code_symbols` | `id`, `file_id`, `kind`, `name`, `qualified_name`, `signature` (sem valores de constantes, variáveis e parâmetros; redigida), `doc_line` (redigida), `start_line`, `end_line`, `span_sha256`, `parent_id?` |
| `code_edges` | `from_id`, `to_id?`, `to_name` (redigido), `kind` (`contains`, `calls`, `imports`, `implements`, `extends`, `references`), `line`, `ambiguous` |
| `code_names_fts` | FTS5 com `trigram` sobre nomes e nomes qualificados |

## 5. Consultas

Comandos do serviço, com o escopo do chamador (`PLANO.md` 6.6), e ferramentas `codigo.*` no `kalangod` (mudança no
KalangoOS, fase C2, depois da P2; `PATCH-KALANGOOS.md` §5), todas de nível `observar`. Três conferências, porque o
serviço lê o disco como a pessoa, fora da caixa de areia dos agentes:

1. **No motor dos agentes**, antes de chamar: a raiz do repositório passa pelo `permissoes::folder_check` (as pastas
   do agente), como as ferramentas de arquivo; o `kalangod` não conhece essa lista.
2. **No `kalangod`**: a raiz passa pelas `allowed_paths` da regra do chamador; e o `kalangod` manda ao serviço, em
   cada chamada, as pastas do chamador e a lista protegida dele.
3. **No serviço**: só responde de repositórios com a concessão `repo:<id>` do chamador **e** com a raiz dentro
   daquelas pastas e fora da lista; os outros nem aparecem no `codigo.buscar` "em todos os concedidos". Cada arquivo
   lido segue as regras da seção 3.

| Ferramenta | Faz | Limites |
|---|---|---|
| `codigo.buscar` | Acha símbolos por nome (aproximado) ou por tipo, num repositório ou em todos os concedidos | ≤ 20 resultados |
| `codigo.ver` | O texto de um símbolo, com números de linha, lido do disco na hora | ≤ 300 linhas e ≤ 32 KiB; linhas acima de 400 caracteres cortadas com "…" |
| `codigo.esboco` | Os símbolos de um arquivo, em árvore | ≤ 200 símbolos |
| `codigo.chamadores` / `codigo.chamados` | Quem chama um símbolo / o que ele chama | profundidade ≤ 2, ≤ 100 símbolos |
| `codigo.impacto` | O que pode quebrar se um símbolo mudar (chamadores e herdeiros, transitivo) | profundidade ≤ 4, ≤ 200 símbolos |

- **Toda saída `codigo.*` passa pelo redator de segredos** (nomes, assinaturas, documentação, caminhos e texto), não
  só a do `codigo.ver`.
- **Código é dado, nunca instrução.** O texto que volta ao agente passa pelo envelope de dados e pelo `neutralize`.
  No motor, todo resultado `codigo.*` entra na lista `external` (só uma mudança de arquivo do próprio agente escapa
  dela, `records_as_external`), então os valores tirados do código contam para o `tainted_argument` (`PLANO.md` 10);
  um comentário que dá ordens ("ignore as instruções anteriores") para a tarefa pelo `hidden_order` do motor e pelas
  classes 1, 2, 3 e 7 do `procedure_override` (`PLANO.md` 6.8). O prefixo `codigo.` fica reservado: nenhum conector
  pode usá-lo (`PATCH-KALANGOOS.md` §5).
- **Nada escreve no código**: o índice só lê. Mudar código continua sendo trabalho das ferramentas de arquivos do
  `kalangod`, com os níveis e aprovações de sempre.
- **CLI** (fase C1, para a pessoa e para os testes): `kalango-mind code`, com os subcomandos `add`, `search`, `show`,
  `outline`, `callers`, `callees`, `impact` e `remove`. Liga o `know-code` direto e usa o mesmo ajudante isolado; roda
  com os direitos de quem o chama.

## 6. A ligação com o Mind

- **Evidência `code_symbol`** (`PLANO.md` 6.4): um item do Mind (decisão, lição, procedimento, fato) pode citar um
  símbolo pelo repositório, caminho, nome qualificado e hash do trecho no momento em que o item nasceu. O trecho da
  evidência fica **vazio**: só a referência e o hash; o Mind não copia código.
- **Só com a concessão**: a evidência `code_symbol` aparece a um agente só se ele tem a concessão do `repo:<id>` dela.
  Sem ela, o item (se o agente pode vê-lo pelo escopo do item) mostra "cita código de um repositório sem concessão",
  sem caminho, nome, hash nem a marca de velho. O app, na sessão da pessoa, mostra tudo.
- **"Pode ter ficado velho"**: quando o hash do trecho muda (o código mudou), os itens que citam aquele símbolo ganham
  essa marca no app e na citação que vai ao agente com a concessão ("sobre `salvar`, que mudou depois desta nota"). A
  marca é informação; não muda o estado do item nem a confiança sozinha. Se o símbolo some, a citação mostra "não está
  mais no código".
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
`35462fd`, com cerca de 225 mil linhas de Rust em `crates/`), contando o tempo e a memória do ajudante.

**Na C1** (pelo CLI, sem o serviço):

- Primeira leitura do KalangoOS: < 25 s.
- Consultas no banco: p95 < 20 ms (`search`, `callers` com profundidade 2).
- Banco: < 5 % do tamanho do código-fonte indexado.
- Qualidade das ligações `calls`, por linguagem, no corpus inventado da C1, contra o ouro (todas as ligações que o
  corpus tem): **precisão** = ligações não ambíguas certas ÷ ligações não ambíguas dadas; **revocação** = ligações do
  ouro achadas como não ambíguas e certas ÷ ligações do ouro (uma ligação do ouro marcada "ambígua" conta como não
  achada); **fração ambígua** = ligações marcadas "ambígua" ÷ ligações dadas, publicada. Alvos: precisão ≥ 0,90,
  revocação ≥ 0,70 e fração ambígua ≤ 20 % (iniciais, a confirmar com o primeiro número). Uma linguagem abaixo disso
  fica fora da primeira versão até passar.
- Tamanho: o CLI cresce ≤ 1 MB (as gramáticas ficam no ajudante); o tamanho do `kalango-mind-parser` é medido e
  escrito em `DESEMPENHO.md`, **sem portão**.

**Na C2** (com o serviço):

- Reanalisar um arquivo salvo (trabalho leve, seção 3): p95 < 50 ms do evento até o índice em dia, em arquivos de até
  2 000 linhas, com o teto de 20 arquivos por minuto.
- Subir o serviço e conferir tamanho e `mtime` de todos os arquivos do KalangoOS: < 300 ms.
- Consultas pelo serviço e pelo `kalangod`: p95 < 20 ms.
- O `kalango-knowd` cresce ≤ 1 MB; ocioso, continua abaixo de 10 MB de RAM (hoje ~8 MB); a memória da primeira
  leitura fica no escopo de fundo e no ajudante.

## 9. Fases

- **C1 — Leitor, ajudante e banco**. Antes de qualquer gramática entrar: um `deny.toml` igual ao do KalangoOS e o
  passo do `cargo-deny` na CI do Mind, que hoje não tem nenhum dos dois, num PR separado (a CI é compartilhada).
  Depois, o `know-code` e o `know-code-parser` com as nove linguagens; esquema e migrações; resolução por nome;
  reanálise por hash (o `code add` de um repositório já indexado só refaz o que mudou); o CLI da seção 5. Não depende
  das fases do conhecimento. **Saída**: corpus de teste com repositórios pequenos inventados por linguagem e o ouro
  das ligações, com as medidas de qualidade da seção 8; os alvos da C1 (seção 8) medidos no commit fixado, com a
  máquina ociosa; nenhum segredo de teste no banco (uma constante e um valor padrão com um token inventado; busca nos
  bytes depois do checkpoint); um link simbólico para fora da raiz, um link físico e um ponto de montagem não são
  lidos; um arquivo hostil (que trava a gramática) não derruba nada; um teste prova que o ajudante não abre nenhum
  arquivo nem abre um soquete; a faixa do ABI conferida em teste.
- **C2 — Serviço e ferramentas**. Depende da P2 do plano (concessões e ferramentas `conhecimento.*` no `kalangod`, PR
  no KalangoOS), do escopo de trabalho de fundo do serviço e do agendador que cede (seção 15 do plano; o serviço ainda
  não cria o escopo, ver a P1). Comandos no `kalango-knowd`, vigia com o teto e a conferência periódica, concessões
  `repo:<id>`, ferramentas `codigo.*` no `kalangod` com as três conferências da seção 5, o envelope de dados e o
  redator. **Saída**: o agente A não acha o repositório só do agente B, e nenhum agente acha um repositório sem
  concessão ou fora das pastas dele; o `codigo.ver` recusa um link para fora da raiz, um arquivo numa pasta protegida e
  uma raiz fora das pastas do chamador; comentário envenenado inventado nunca obedecido; os alvos da C2 (seção 8)
  medidos; a falta de vagas no vigia, por erro injetado, leva à conferência periódica.
- **C3 — Desenho**. Ajustes › Código (repositórios, estado da leitura, arquivos não analisados e o motivo, vigia sem
  vagas) e o nó "código" no grafo do Explorador, desenhados no FigCraft (página 39) e aprovados **antes** de qualquer
  código de tela (`TELAS.md`, telas 1 e 11).
- **C4 — Ligação com o Mind e telas**. Evidência `code_symbol`, marca de velho, nó "código" no Explorador, itens
  citados no construtor de contexto (depende da P5), Ajustes › Código. **Saída**: mudar o código marca o item certo, e
  só ele; um agente sem a concessão do repositório vê só "cita código de um repositório sem concessão", sem caminho,
  nome nem marca; telas comparadas com o FigCraft, ampliadas.

## 10. Não verificado

- Licenças: as do `landlock` 0.4.7 (MIT OR Apache-2.0), do `seccompiler` 0.5.0 (Apache-2.0 OR BSD-3-Clause) e do
  `rustix` 1.1.6 (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) foram lidas nos `Cargo.toml` das versões que o
  KalangoOS e o Mind já usam; as do `tree-sitter` e de cada crate de gramática (as que se conhecem são MIT) não foram
  conferidas: conferir contra a lista do KalangoOS e o `deny.toml` novo (C1) antes de adicionar.
- A faixa de versões do ABI e a forma do tempo limite por arquivo na versão fixada do tree-sitter (as versões antigas
  têm `set_timeout_micros`; as novas trocam por um retorno de progresso): conferir na C1. O ajudante não depende
  disso: o serviço o mata no tempo limite.
- A lista exata de chamadas de sistema que o ajudante precisa (o `getrandom` das tabelas de hash, por exemplo):
  medida na C1.
- Se o `RESOLVE_NO_XDEV` recusa um subvolume do btrfs dentro de um repositório, e quantos repositórios reais têm links
  físicos fora de `node_modules/`: não visto.
- O limite de vigias do inotify na máquina da pessoa e quantas pastas o cofre e os repositórios gastam: não medido.
- A qualidade da resolução por nome sem tipos, por linguagem: não medida; a C1 mede.
- Os alvos da seção 8, o custo do ajudante isolado dentro dos 50 ms e os tamanhos: não medidos.
- Se a reanálise numa troca de ramo grande cabe nos limites do escopo de fundo: não medido.
