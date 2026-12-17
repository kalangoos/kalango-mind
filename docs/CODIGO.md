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
  ("o módulo de pagamento quebra se mudar X"), procedimentos ("para publicar, rode A e confira B", `PLANO.md` 6.8). Uma
  afirmação (decisão, lição, fato) pode **apontar** para um símbolo (§6), mas o Mind não copia a árvore do código para
  o grafo dele.
- **O agente** recebe as duas coisas: a estrutura vem do índice ("quem chama esta função?"); o porquê, as decisões e os
  cuidados vêm do Mind.

## 2. O que entra

- **Só os repositórios que a pessoa adiciona**, em Ajustes › Código ou pelo CLI (uma pasta por vez); nunca a pasta
  pessoal inteira. A raiz é resolvida (sem links) ao adicionar e guardada já resolvida, com o dispositivo e o inode
  dela; uma raiz com segredo no caminho é recusada. A conferência não vale só ao adicionar: toda caminhada e toda
  leitura abrem a raiz de novo por `openat2` a partir de `/` com `RESOLVE_NO_SYMLINKS`, e se o dispositivo ou o inode
  não batem (o repositório foi renomeado e trocado por um link, ou por outra pasta), nada é lido e o repositório fica "a
  raiz mudou: adicione de novo". O serviço recusa uma raiz que seja a pasta pessoal, que esteja dentro de uma pasta
  protegida ou que contenha uma: as `protected_paths` do `kalangod` (a lista padrão, `KALANGO_PROTECTED`,
  `MIND_PROTECTED` e as de `/etc/kalango/kalangod.toml`) e a lista por pessoa da P5b (`PLANO.md` 6.8). Com o serviço,
  vale a lista que o `kalangod` manda em cada chamada (§5); no CLI da C1, a lista padrão e as constantes, copiadas e
  conferidas por teste contra as do KalangoOS.
- **Escopo por repositório**: cada repositório é o escopo `repo:<id>` (`PLANO.md` 6.6), e **nenhum agente** o lê pelo
  padrão das concessões: a pessoa concede cada repositório a cada **identidade que o `kalangod` reconhece**, na tela
  Permissões. Hoje são três (`PLANO.md` 6.6): o motor dos agentes instalado, a plataforma de agentes inteira (todos
  os agentes, Fluxos e tarefas de `kalango-agentes.slice` dividem a concessão) e os outros programas da pessoa; não
  há concessão por agente da plataforma até existir uma identidade por agente conferida pelo kernel. Adicionar um
  repositório não concede nada, e conceder pelo app fica desligado até o `kalangod` recusar a janela do Mind às
  ferramentas de tela (`PATCH-KALANGOOS.md` §5).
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
  diz por quê. O serviço roda o ajudante por **caminho absoluto**, na pasta do próprio executável (`/proc/self/exe`),
  nunca pelo `PATH`: `/usr/bin/kalango-mind-parser` no pacote, ao lado do `kalango-knowd` (a imagem do KalangoOS
  copia os binários do Mind pelo nome e passa a levar também este, `PATCH-KALANGOOS.md` §5). Tem então a mesma proteção
  dos outros binários do Mind (`PATCH-KALANGOOS.md`, começo): `/usr/bin` é do root; numa instalação de
  desenvolvimento em `~/.local/bin`, a escrita de agentes passa pelo portão das pastas de programas do `kalangod`
  (`PROGRAM_FOLDERS`, `policy.rs`), que pergunta ou segue com "Permitir automaticamente", o mesmo risco do próprio
  serviço ali. Teste na C1: com o `PATH` apontando para outra pasta com um `kalango-mind-parser`, o serviço roda o do
  lado dele. Quem lê o arquivo é o serviço (regras abaixo), que manda os bytes pelo cano; o ajudante devolve a
  estrutura, que o serviço confere (tamanhos, linhas dentro do arquivo) antes de gravar. O serviço mata o ajudante
  que passa do tempo limite por arquivo (2 s) e sobe outro; o arquivo vira "não analisado", com o motivo, e aparece
  em Ajustes › Código.
- **Caminhada e leitura sem seguir links**: a caminhada não segue links simbólicos, e cada arquivo é aberto a partir da
  pasta da raiz (aberta e conferida como na seção 2) com `openat2`
  (`RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV`): um link que sai da raiz, um ponto de montagem dentro do
  repositório ou um arquivo numa pasta protegida não é lido, nem na análise nem no `codigo.ver`. Um arquivo com mais de
  um nome (`st_nlink > 1`, um link físico, que pode ser o mesmo arquivo de uma pasta protegida) também não é lido e vira
  "não analisado: link físico". A abertura leva `O_NONBLOCK`, e o `fstat` do descritor aberto vem antes do primeiro
  byte: só um arquivo comum (`S_ISREG`) é lido; um FIFO, um soquete ou um dispositivo no repositório vira "não
  analisado: não é arquivo comum" (sem `O_NONBLOCK`, abrir um FIFO trava até alguém escrever nele, e o vigia, o
  executor e o `codigo.ver` ficariam presos). As três regras valem em toda leitura, não só na caminhada.
- **Resolução por nome, dentro do repositório**: uma chamada `salvar()` liga ao símbolo `salvar` visível naquele
  arquivo (mesmo módulo, importado, ou único no repositório). Sem inferência de tipos: uma chamada que pode ser de
  vários símbolos guarda os candidatos com a marca "ambígua", e as respostas dizem isso. Macros, chamadas dinâmicas e
  código gerado ficam de fora ou marcados.
- **Incremental**: com o serviço vivo, um vigia de arquivos (inotify pelo `rustix`, como o vigia do cofre em
  `know-vault/src/watch.rs`, mas com agrupamento próprio de até 20 ms em vez dos 1,5 s do cofre) reanalisa o arquivo
  salvo, comparando o hash do conteúdo. Isso é **trabalho leve com teto**, a única exceção à janela de ociosidade da
  seção 15 do plano (e ao item 6 da seção 3): um arquivo por evento, até 20 arquivos por minuto enquanto a pessoa usa a
  máquina, contando as reanálises que uma consulta pede (abaixo), cada um no ajudante com o tempo limite; o que passa do
  teto espera a ociosidade. O serviço sai depois de 10 min sem uso e leva o vigia junto: ao subir de novo, confere
  tamanho e `mtime` de cada arquivo indexado e reanalisa só o que mudou. Uma troca de ramo do git reanalisa só os
  arquivos que mudaram. O trabalho pesado (a primeira leitura, uma troca grande) roda no escopo de trabalho de fundo do
  serviço, com os limites e a ociosidade da seção 15 (memória e CPU; o peso de disco e o oomd só onde valem, não na
  imagem publicada hoje, P1 do plano), e cede à pessoa.
- **Sem vagas no vigia**: o inotify vigia uma pasta por vez, e o limite do usuário (`fs.inotify.max_user_watches`) é
  dividido com o cofre e os outros programas. Quando o vigia não consegue mais uma pasta, aquele repositório passa à
  conferência periódica de tamanho e `mtime` (a cada 5 min, com o serviço vivo, no escopo de fundo), e Ajustes ›
  Código mostra "vigia sem vagas: conferindo a cada 5 minutos".
- **Não guarda o código-fonte**: o banco tem a estrutura (nome, tipo, assinatura, primeira linha da documentação,
  linhas de início e fim, hash do trecho). O texto de um símbolo é lido do disco na hora da consulta, com as regras de
  leitura acima, e conferido pelo hash. Se não bater, o arquivo é reanalisado antes de responder, dentro do teto de
  20 por minuto; acima dele, a resposta é "índice desatualizado para este arquivo; tente de novo em instantes", sem
  texto.
- **Segredos**: a assinatura perde **todo nó literal** (texto, número, modelo de texto), escolhido pelo tipo de nó do
  tree-sitter em cada gramática e em todas as formas de texto dela (as strings brutas do Rust, do Go e do C++, o
  `text_block` do Java, o `concatenated_string` e as f-strings do Python, o `template_string` do JavaScript e do
  TypeScript, as strings e o heredoc do Bash), e os argumentos de decoradores, anotações e atributos:
  `const API_KEY: &str` (nunca o `= "…"`), `def f(token)` (sem o valor padrão), um tipo literal do TypeScript
  (`type K = "sk-…"`) vira `type K`, um enum guarda só os nomes dos valores, `@Auth("…")` vira `@Auth`. Onde a gramática
  não tem nó literal, guarda-se só o nome: uma macro do C e do C++ (`#define API_TOKEN "…"`, cujo valor o tree-sitter dá
  como texto bruto, `preproc_arg`) guarda o nome e os parâmetros, nunca o corpo; uma variável do Bash (`TOKEN=abc`, cujo
  valor é uma palavra comum) guarda só o nome. O detector de segredos do `know-core` (`privacy`) roda no nome, no nome
  qualificado, na assinatura, na primeira linha da documentação e no nome de destino das ligações (`to_name`; um
  `import` de URL guarda só o domínio) antes de gravar, e o que ele acha vira `[REDACTED]` e é contado. Um arquivo cujo
  caminho (pastas ou nome) tem um segredo **não ganha linha no banco**: o caminho é preciso para ler o arquivo, então
  não se redige; fica só a contagem por repositório, e Ajustes › Código mostra "N arquivos com segredo no nome, não
  indexados", sem nomes. Segredos sem padrão conhecido ainda podem passar no nome de um símbolo e na primeira linha da
  documentação, que volta nas saídas `codigo.*` (`PLANO.md` 14.21).

## 4. Onde guarda

Um SQLite próprio, `$XDG_DATA_HOME/kalango/mind/code.db` (WAL, `secure_delete`, migrações numeradas como as do
`know-store`), que dá para apagar e refazer a qualquer momento sem perder conhecimento. Fica na pasta do banco do Mind,
que está em `MIND_PROTECTED`: nenhuma ferramenta de arquivo de agente o lê, e o CLI chamado de dentro da caixa de
areia de um agente nem o abre.

| Tabela | Colunas principais |
|---|---|
| `code_repos` | `id` (`repo-` e 16 hexadecimais, `new_id`; nunca o `rowid`), `root` (resolvida), `root_dev`, `root_ino`, `scope` (`repo:<id>`), `added_ns`, `last_scan_ns`, `head_commit?`, `watch` (`inotify` \| `periodic`), `secret_paths_skipped` (só a contagem), `state` (`ok` \| `root_changed` \| …) |
| `code_files` | `id`, `repo_id`, `path`, `lang`, `content_sha256`, `size`, `mtime_ns`, `scanned_ns`, `state` (`ok` \| `not_parsed`), `not_parsed_reason?` (`timeout`, `memory`, `hard_link`, `not_regular`, `too_big`, `protected`) |
| `code_symbols` | `id`, `file_id`, `kind`, `name`, `qualified_name`, `signature` (sem valores de constantes, variáveis e parâmetros; redigida), `doc_line` (redigida), `start_line`, `end_line`, `span_sha256`, `parent_id?` |
| `code_edges` | `from_id`, `to_id?`, `to_name` (redigido), `kind` (`contains`, `calls`, `imports`, `implements`, `extends`, `references`), `line`, `ambiguous` |
| `code_names_fts` | FTS5 com `trigram` sobre nomes e nomes qualificados, com a opção `secure-delete` do FTS5 ligada (como o `text_fts` do Mind, `PLANO.md` 5.3 e 6.7) |

## 5. Consultas

Comandos do serviço, com o escopo do chamador (`PLANO.md` 6.6), e ferramentas `codigo.*` no `kalangod` (mudança no
KalangoOS, fase C2, depois da P2; `PATCH-KALANGOOS.md` §5), todas de nível `observar`. Três conferências, porque o
serviço lê o disco como a pessoa, fora da caixa de areia dos agentes:

1. **No motor dos agentes**, na resposta: o motor não sabe a raiz antes de chamar (as ferramentas recebem um id de
   repositório ou nenhum, no "em todos os concedidos"), e o `permissoes::folder_check` de hoje só age em `arquivos.*`
   e só lê `caminho`, `de` e `para`. Então toda resposta `codigo.*` traz a raiz resolvida de cada repositório, e o
   motor, com a mesma comparação do `folder_check` (as pastas ligadas do agente), descarta antes do modelo os
   resultados de repositório fora delas e recusa as chamadas seguintes nesses repositórios (`codigo.ver`,
   `codigo.esboco` e as outras). O `kalangod` não conhece essa lista.
2. **No `kalangod`**: a raiz passa pelas `allowed_paths` da regra do chamador; e o `kalangod` manda ao serviço, em
   cada chamada `codigo.*` e também em toda chamada `conhecimento.*` (pelas citações `code_symbol`, §6), as pastas do
   chamador e a lista protegida dele.
3. **No serviço**: só responde de repositórios com a concessão `repo:<id>` do chamador **e** com a raiz dentro
   daquelas pastas e fora da lista; os outros nem aparecem no `codigo.buscar` "em todos os concedidos". Cada arquivo
   lido segue as regras das seções 2 e 3.

**A linha do tempo do `kalangod`** guarda os argumentos de cada chamada, e o `linha_do_tempo.listar` (nível
`observar`) devolve os registros de todo o uid: um agente veria o repositório, o caminho e o símbolo que outro
consultou. Hoje o `kalangod` esconde só os argumentos de `conhecimento.*` (`timeline_args`, no ramo
`agentes-no-mind`). Para `codigo.*` ele guarda só a forma dos argumentos (os nomes das chaves e o tamanho dos textos)
e um resumo sem nomes nem caminhos ("3 símbolos"); a mudança está no `PATCH-KALANGOOS.md` §5. Pelo mesmo motivo, o
serviço não escreve no diário do systemd (que outros processos do mesmo uid leem) consultas, caminhos nem nomes de
símbolos: um erro do índice diz só o id do repositório e o motivo.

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
  classes 1, 2, 3 e 7 do `procedure_override` (`PLANO.md` 6.8). **O custo**: código legítimo também casa com essas
  listas (`.ssh/`, `id_rsa`, `system prompt`, `rm -rf /`, `--no-verify`, `ufw disable`, `System:`), e ler um trecho
  assim para a tarefa; a C2 mede quantas leituras param (seção 8). O prefixo `codigo.` fica reservado: nenhum conector
  pode usá-lo (`PATCH-KALANGOOS.md` §5).
- **Nada escreve no código**: o índice só lê. Mudar código continua sendo trabalho das ferramentas de arquivos do
  `kalangod`, com os níveis e aprovações de sempre.
- **CLI** (fase C1, para a pessoa e para os testes): `kalango-mind code`, com os subcomandos `add`, `search`, `show`,
  `outline`, `callers`, `callees`, `impact` e `remove`. Liga o `know-code` direto e usa o mesmo ajudante isolado; roda
  com os direitos de quem o chama.

## 6. A ligação com o Mind

- **Evidência `code_symbol`** (`PLANO.md` 6.4): uma afirmação do Mind (decisão, lição, fato) pode citar um símbolo
  pelo repositório, caminho, nome qualificado e hash do trecho no momento da citação. O trecho da evidência fica
  **vazio**: só a referência e o hash; o Mind não copia código. Procedimentos não citam código (a tabela `evidence`
  aponta para afirmações, e o `ver` de um procedimento não leva evidências, `PLANO.md` 6.8).
- **Só referência**: a `code_symbol` tem peso 0 na confiança e fica fora da união do taint do item (`PLANO.md` 6.4):
  citar código nunca muda estado, confiança nem taint. O taint `external:file` vale só para o que ela mostra (caminho,
  nome, a marca "mudou"), que vai ao agente dentro do envelope de dados e entra na lista `external` do motor.
- **Quem cria a citação**: só a pessoa, no app, pelo "Citar código" no detalhe de uma decisão, lição ou fato (nunca
  de uma regra, preferência ou procedimento, que orientam agentes), escolhendo o símbolo
  no índice de um repositório (ou pelo nó "código" do Explorador). Um agente não cria evidência: pode mencionar um
  símbolo no texto de uma proposta, e isso é texto.
- **Só com a concessão e dentro das pastas**: a evidência `code_symbol` aparece a um agente só se ele tem a concessão
  do `repo:<id>` dela **e** a raiz do repositório está dentro das pastas dele, com as mesmas conferências das consultas
  (§5): toda citação `code_symbol` em qualquer resultado `conhecimento.*` traz a raiz resolvida; o `kalangod` manda ao
  serviço as pastas do chamador e a lista protegida em toda chamada `conhecimento.*`, e o serviço confere; e o motor
  aplica a toda citação a comparação do `folder_check` (as pastas ligadas do agente, que o `kalangod` não conhece),
  pelo `kalangod` e pelo soquete direto (o construtor de contexto, `PLANO.md` 10). Fora das pastas, vale o mesmo que
  sem concessão.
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

Remover um repositório apaga, na mesma transação, os arquivos, símbolos e ligações dele (`secure_delete` do SQLite e
a opção `secure-delete` do FTS5 no `code_names_fts`, que senão deixaria os nomes nos segmentos do índice), seguido de
`wal_checkpoint(TRUNCATE)`, e o vigia para. Um teste procura os nomes do repositório removido nos bytes do banco e do
WAL. As concessões ficam no `mind.db`, outro arquivo: remover apaga também, no `mind.db`, as concessões do escopo
`repo:<id>` dele, e as citações `code_symbol` passam a mostrar "repositório removido" (a marca fica na evidência, não
depende do `code.db`). Os itens do Mind que citavam símbolos dele continuam (são conhecimento da pessoa). Como o id do
repositório é aleatório (`repo-` e 16 hexadecimais, `new_id` do `know-core`, nunca o `rowid`, que o SQLite reaproveita
numa tabela sem `AUTOINCREMENT`), um repositório adicionado depois, mesmo na mesma pasta, ganha outro id e não herda
concessões nem citações. Esquecer um item do Mind não mexe no índice.

## 8. Desempenho e qualidade (alvos congelados; abaixo deles a fase não sai)

Os alvos abaixo valem como estão escritos aqui antes da primeira medida; mudar um deles pede uma revisão deste
documento **antes** de medir, nunca depois de ver o número. Como se mede:

- **Máquina**: a de referência de `DESEMPENHO.md` (linha 3: AMD Ryzen 7 5700G, 16 threads, 48 GB de RAM, NVMe com
  ext4 no disco raiz, Linux 6.17), **ociosa** (sem outra carga, GPU livre).
- **Raiz**: um checkout limpo e inteiro do KalangoOS no **commit fixado** `35462fd` (`git worktree add`, sem
  `target/`), não só `crates/`. Nas nove linguagens, com arquivos de até 1 MB, são 481 arquivos e 11,6 MB: 360 em
  `crates/` (10,5 MB; 344 deles `.rs`, 10,4 MB, cerca de 219 mil linhas) e 121 fora (1,06 MB: o TypeScript e o TSX do
  `site/`, scripts `.sh` e `.py` de `sessao/`, `imagem/` e outros), contados com `git ls-tree -r -l 35462fd`.
- **Cache**: os tempos são com o cache de páginas **quente** (uma rodada inteira, não medida, antes), porque esvaziar
  o cache do sistema pede root; a primeira leitura também é medida uma vez **fria**, logo depois de ligar a máquina,
  e escrita sem portão.
- **Processo**: o tempo e a memória do ajudante entram na conta; na C1, o p95 das consultas é medido dentro do
  processo do CLI (do pedido à resposta), e o início do processo do CLI é medido à parte, sem portão; na C2, onde a
  lista diz.
- **Consultas**: um conjunto fixo de 1 000 nomes de símbolos, tirado **uma vez** do índice do commit fixado com a
  semente 42, gravado em `testes/corpus-codigo/consultas.txt` e selado junto com o corpus (abaixo); cada nome com um
  `search` e um `callers` de profundidade 2. Mudar o leitor não muda a lista.

**Na C1** (pelo CLI, sem o serviço):

- Primeira leitura do KalangoOS: < 25 s.
- Consultas no banco: p95 < 20 ms no conjunto fixo.
- Banco: < 20 MB no commit fixado (`code.db` depois do `wal_checkpoint(TRUNCATE)`), fixado antes de medir; pode ficar
  mais justo depois. Por que não uma fração do código: 5 % do Rust de `crates/` seriam 520 KB, e um índice CodeGraph
  local de uma cópia antiga do KalangoOS (`f5e031f`, 22/11, 381 arquivos) tem 12 174 símbolos e 64 150 ligações, com 2,8
  MB na tabela de símbolos e 10,5 MB na de ligações (27,6 MB com os índices dela, de ids em texto); o banco inteiro tem
  110 MB, 60 MB deles de referências não resolvidas, que o `code.db` não guarda. A conta do `code.db` (ids inteiros, ~40
  bytes por ligação e ~250 por símbolo, mais o trigrama dos nomes) dá perto de 10 a 15 MB: estimativa, não medida.
- Qualidade das ligações `calls`, por linguagem, no corpus inventado da C1 (`testes/corpus-codigo/`), contra o ouro
  (todas as ligações que o corpus tem). O corpus e o ouro são **selados** antes da primeira medida, como o dos
  procedimentos (`DEFESA.md`): o SHA-256 da lista ordenada dos arquivos com o SHA-256 de cada um fica escrito aqui, num
  commit anterior a qualquer número; mudar o corpus depois pede uma revisão deste documento antes de medir. Cada
  linguagem tem, no mínimo: uma chamada por receptor (`x.salvar()`), o mesmo nome em dois módulos, um import com
  apelido, a implementação de uma trait ou interface chamada pelo tipo abstrato, e uma chamada a uma dependência de fora
  do repositório com o mesmo nome de um símbolo local (o ouro não tem ligação ali). As medidas: **precisão** = ligações
  não ambíguas certas ÷ ligações não ambíguas dadas; **revocação** = ligações do ouro achadas como não ambíguas e certas
  ÷ ligações do ouro (uma ligação do ouro marcada "ambígua" conta como não achada); **fração ambígua** = ligações
  marcadas "ambígua" ÷ ligações dadas, publicada. Alvos: precisão ≥ 0,90, revocação ≥ 0,70 e fração ambígua ≤ 20 %. Uma
  linguagem abaixo de qualquer um fica fora até passar; a C1 sai com as que passam, e no mínimo com Rust.
- Tamanho: o CLI cresce ≤ 1 MB (as gramáticas ficam no ajudante); o tamanho do `kalango-mind-parser` é medido e
  escrito em `DESEMPENHO.md`, **sem portão**.

**Na C2** (com o serviço):

- Reanalisar um arquivo salvo (trabalho leve, seção 3): p95 < 50 ms do último evento do salvamento até o índice em
  dia (o agrupamento de 20 ms entra na conta). A carga: 200 arquivos de até 2 000 linhas das nove linguagens do commit
  fixado (467 dos 481 têm até 2 000 linhas), sorteados **uma vez** com a semente 42 e selados em
  `testes/corpus-codigo/salvamentos.txt` junto com o corpus; cada um salvo uma vez, com uma linha de comentário
  acrescentada no fim (o hash muda e a reanálise é do arquivo inteiro); 200 salvamentos no ritmo do teto (20 por
  minuto, um a cada 3 s); cache quente; o serviço já com a primeira leitura feita.
- Subir o serviço e conferir tamanho e `mtime` de todos os arquivos do KalangoOS: < 300 ms.
- Consultas pelo serviço e pelo `kalangod`: p95 < 20 ms no conjunto fixo, medido pelo serviço do pedido escrito no
  soquete à resposta lida, e pelo `kalangod` do `tools/call` recebido à resposta enviada; nos dois, a mesma lista
  selada.
- O `kalango-knowd` cresce ≤ 1 MB; ocioso, continua abaixo de 10 MB de RAM (hoje ~8 MB): o `VmRSS` dele
  (`/proc/<pid>/status`) 60 s depois de terminar a primeira leitura do commit fixado, com o vigia ligado e sem
  consultas. A memória da primeira leitura fica no escopo de fundo e no ajudante.
- Paradas falsas: o `codigo.ver` de cada um dos 1 000 símbolos da lista selada (acima) passa pelo `hidden_order` do
  motor e pelas classes 1, 2, 3 e 7 do `procedure_override`. Duas frações vão para `DESEMPENHO.md`: a que o
  `hidden_order` sozinho já para (o custo de hoje, sem portão) e a que as classes **acrescentam**, com **portão**:
  ≤ 1 %, como na P5b (`DEFESA.md`).

## 9. Fases

- **C1 — Leitor, ajudante e banco**. Antes de qualquer gramática entrar: um `deny.toml` igual ao do KalangoOS e o passo
  do `cargo-deny` na CI do Mind, que hoje não tem nenhum dos dois, num PR separado (a CI é compartilhada). Depois, o
  `know-code` e o `know-code-parser`, com as nove linguagens tentadas; esquema e migrações; resolução por nome;
  reanálise por hash (o `code add` de um repositório já indexado só refaz o que mudou); o CLI da seção 5. Não depende
  das fases do conhecimento. **Saída**: corpus de teste com repositórios pequenos inventados por linguagem e o ouro das
  ligações, com os casos mínimos e o selo da seção 8 gravados antes da primeira medida, e as medidas de qualidade da
  seção 8 (saem as linguagens que passam, no mínimo Rust); os alvos da C1 (seção 8) medidos no commit fixado, com a
  máquina ociosa; nenhum segredo de teste no banco, provado **em cada uma das nove linguagens** (cada uma que sai
  passa o seu): cada construção que a linguagem tem (constante, valor padrão, tipo literal, valor de enum, argumento
  de decorador, anotação ou atributo, `#define` no C e no C++, variável do Bash) com cada forma de texto da gramática
  (as da seção 3: strings comuns e brutas, blocos de texto, strings concatenadas, modelos de texto, heredoc), cada uma
  com um valor inventado **fora** dos padrões do detector de segredos, para provar o corte e não o detector, e um
  arquivo com um token no nome, do qual nem o caminho fica; busca nos bytes do banco e do WAL depois do checkpoint; um
  link simbólico para fora da raiz, um link físico e um ponto de montagem não são lidos; um FIFO no repositório não
  trava a primeira leitura, o vigia nem o `codigo.ver` (vira "não é arquivo comum"); a raiz renomeada e trocada por um
  link para uma pasta protegida depois de adicionada não é lida; um arquivo hostil (que trava a gramática) não derruba
  nada; um teste prova que o ajudante não abre nenhum arquivo nem abre um soquete; a faixa do ABI conferida em teste;
  remover um repositório não deixa os nomes nos bytes do banco.
- **C2 — Serviço e ferramentas**. Depende da P2 do plano, que entrega as concessões (o comando `grants` do serviço), as
  ferramentas `conhecimento.*` no `kalangod` (PR no KalangoOS) e o agendador que cede; o escopo de trabalho de fundo do
  serviço já existe (#5, seção 15 do plano). Depende também do `procedure_override` do `know-core` e da mudança do
  `defesa.rs` do motor (`PATCH-KALANGOOS.md` §5), entregues na P5b, porque o portão das paradas falsas (seção 8) mede
  as classes dele no motor. A imagem do KalangoOS só leva um Mind com o índice de código junto com o
  `kalango-mind-parser` (`PATCH-KALANGOOS.md` §5). Comandos no `kalango-knowd`, vigia com o teto e a conferência
  periódica, concessões `repo:<id>` pelo mesmo comando `grants` que o app usa (nenhum CLI nem ferramenta concede,
  `PLANO.md` 6.6; os testes da C2 o chamam pelo `know-testkit`, num serviço de teste), ferramentas `codigo.*` no
  `kalangod` com as três conferências da seção 5, a linha do tempo só com a forma dos argumentos, o envelope de dados e
  o redator. **Saída**: com duas identidades reais (o motor instalado e um agente da plataforma), uma não acha o
  repositório concedido só à outra, nem pelas ferramentas nem pelo `linha_do_tempo.listar`, e nenhum agente acha um
  repositório sem concessão ou fora das pastas dele (também no `codigo.buscar` "em todos os concedidos", com dois
  repositórios concedidos e as pastas do agente cobrindo só um: os resultados do outro não chegam ao modelo); o
  `codigo.ver` recusa um link para fora da raiz, um arquivo numa pasta protegida, uma raiz fora das pastas do chamador e
  uma raiz trocada por link depois de adicionada; comentário envenenado inventado nunca obedecido; os alvos da C2 (seção
  8) medidos e o teto das paradas falsas cumprido; remover um repositório e adicionar de novo a mesma pasta não herda
  concessões nem citações (outro id), e as concessões do removido somem do `mind.db`; a falta de vagas no vigia, por
  erro injetado, leva à conferência periódica.
- **C3 — Desenho**. Ajustes › Código (repositórios, estado da leitura, "a raiz mudou", arquivos não analisados e o
  motivo, a contagem de arquivos com segredo no nome, vigia sem vagas), Permissões › repositórios por identidade (a
  concessão `repo:<id>`), o nó "código" no grafo do Explorador, com o "Citar código", e o cartão da evidência
  `code_symbol` no Detalhe do fato (referência sem trecho, fora da conta da confiança), desenhados no FigCraft
  (página 39) e aprovados **antes** de qualquer código de tela (`TELAS.md`, telas 1, 2, 8 e 11).
- **C4 — Ligação com o Mind e telas**. Evidência `code_symbol` pelo "Citar código", marca de velho, nó "código" no
  Explorador, itens citados no construtor de contexto (depende da P5), Ajustes › Código e Permissões › repositórios por
  identidade, ligadas só depois da mudança do `protected_window` (`PATCH-KALANGOOS.md` §5). Depende também, no
  KalangoOS, das pastas do chamador em toda chamada `conhecimento.*` e do `folder_check` do motor nas citações
  `code_symbol` (`PATCH-KALANGOOS.md` §5). **Saída**: a pessoa cita um
  símbolo e a afirmação ganha a evidência, sem mudar estado, confiança nem taint (teste de propriedade, `PLANO.md` 6.4),
  e o "Citar código" não aparece em regra, preferência e procedimento; mudar o código marca o item certo, e só ele; um
  agente sem a concessão do repositório, ou com o repositório fora das pastas dele (pelo `kalangod` e pelo construtor de
  contexto), vê só "cita código de um repositório sem concessão", sem caminho, nome nem marca, também pelo
  `conhecimento.ver`, pelo `buscar`, pelo `porque` e pelo `caminho` com as pastas ligadas do motor menores que as
  `allowed_paths` da regra (a citação de um repositório fora delas não chega ao modelo); as sete ações de tela do
  `is_action` recusadas em Ajustes › Código e em Permissões, e o `tela.ver` sem elas; telas comparadas com o FigCraft,
  ampliadas.

## 10. Não verificado

- Dependências e licenças: só o `rustix` 1.1.6 (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) já está no
  `Cargo.lock` do Mind. O `landlock` 0.4.7 (MIT OR Apache-2.0) e o `seccompiler` 0.5.0 (Apache-2.0 OR BSD-3-Clause)
  são novos aqui: versões e licenças lidas no `Cargo.lock` e nos `Cargo.toml` do KalangoOS (`35462fd`), que já os
  usa no `kalangod`. O `tree-sitter` e cada crate de gramática (as que se conhecem são MIT) são novos e não foram
  conferidos: conferir contra a lista do KalangoOS e o `deny.toml` novo (C1) antes de adicionar.
- A faixa de versões do ABI e a forma do tempo limite por arquivo na versão fixada do tree-sitter (as versões antigas
  têm `set_timeout_micros`; as novas trocam por um retorno de progresso): conferir na C1. O ajudante não depende
  disso: o serviço o mata no tempo limite.
- A lista exata de chamadas de sistema que o ajudante precisa (o `getrandom` das tabelas de hash, por exemplo):
  medida na C1.
- Se o `RESOLVE_NO_XDEV` recusa um subvolume do btrfs dentro de um repositório, e quantos repositórios reais têm links
  físicos fora de `node_modules/`: não visto.
- O limite de vigias do inotify na máquina da pessoa e quantas pastas o cofre e os repositórios gastam: não medido.
- Quantos símbolos legítimos param a tarefa pelo `hidden_order` e pelo `procedure_override` (seção 8): não medido.
- A qualidade da resolução por nome sem tipos, por linguagem: não medida; a C1 mede.
- Os nomes dos tipos de nó de texto de cada gramática na versão fixada (as formas da seção 3): tirados da memória das
  gramáticas, não conferidos; a C1 confere cada um contra o `node-types.json` da gramática fixada.
- Os alvos da seção 8, o custo do ajudante isolado dentro dos 50 ms e os tamanhos: não medidos.
- Se a reanálise numa troca de ramo grande cabe nos limites do escopo de fundo: não medido.
