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
  inteira. Cada repositório tem um escopo de dono (`PLANO.md` 6.6), e um agente só consulta os repositórios do escopo
  que lhe foi concedido.
- **Respeita o `.gitignore`** e pula pastas geradas ou de terceiros (`target/`, `node_modules/`, `vendor/`, `dist/`,
  `.git/`), arquivos acima de 1 MB, binários e arquivos de segredo conhecidos (`.env`, chaves, `*.pem`).
- **Linguagens na primeira versão** (gramáticas do tree-sitter): Rust, Python, JavaScript, TypeScript (com TSX), Go, C,
  C++, Java e Bash. Outras entram por gramática, sem mudar o esquema.

## 3. Como lê

- **tree-sitter** (o crate `tree-sitter` e um crate de gramática por linguagem) analisa cada arquivo; uma consulta por
  linguagem (arquivos `.scm` no crate) tira os símbolos e as ligações. O núcleo do tree-sitter é C, como o SQLite: é
  dependência, não código nosso.
- **Resolução por nome, dentro do repositório**: uma chamada `salvar()` liga ao símbolo `salvar` visível naquele
  arquivo (mesmo módulo, importado, ou único no repositório). Sem inferência de tipos: uma chamada que pode ser de
  vários símbolos guarda os candidatos com a marca "ambígua", e as respostas dizem isso. Macros, chamadas dinâmicas e
  código gerado ficam de fora ou marcados.
- **Incremental**: um vigia de arquivos (o mesmo `notify` do cofre) reanalisa só o arquivo que mudou, comparando o
  hash do conteúdo; uma troca de ramo do git reanalisa só os arquivos que mudaram. O trabalho pesado (a primeira
  leitura, uma troca grande) roda no escopo de trabalho de fundo do serviço, com os limites da seção 15 do plano, e
  cede à pessoa.
- **Não guarda o código-fonte**: o banco tem a estrutura (nome, tipo, assinatura, primeira linha da documentação,
  linhas de início e fim, hash do trecho). O texto de um símbolo é lido do disco na hora da consulta e conferido pelo
  hash; se não bater, o arquivo é reanalisado antes de responder. Assim o banco fica pequeno e nenhum segredo que
  esteja no código vai parar nele.

## 4. Onde guarda

Um SQLite próprio, `$XDG_DATA_HOME/kalango/mind/codigo.db` (WAL, `secure_delete`), que dá para apagar e refazer a
qualquer momento sem perder conhecimento.

| Tabela | Colunas principais |
|---|---|
| `code_repos` | `id`, `root`, `scope`, `added_ns`, `last_scan_ns`, `head_commit?`, `state` |
| `code_files` | `id`, `repo_id`, `path`, `lang`, `content_sha256`, `size`, `scanned_ns` |
| `code_symbols` | `id`, `file_id`, `kind`, `name`, `qualified_name`, `signature`, `doc_line`, `start_line`, `end_line`, `span_sha256`, `parent_id?` |
| `code_edges` | `from_id`, `to_id?`, `to_name`, `kind` (`contains`, `calls`, `imports`, `implements`, `extends`, `references`), `line`, `ambiguous` |
| `code_names_fts` | FTS5 com `trigram` sobre nomes e nomes qualificados |

## 5. Consultas

Comandos do serviço, com o escopo do chamador (`PLANO.md` 6.6), e ferramentas `codigo.*` no `kalangod`, todas de
nível `observar`:

| Ferramenta | Faz | Limites |
|---|---|---|
| `codigo.buscar` | Acha símbolos por nome (aproximado) ou por tipo, num repositório ou em todos os concedidos | ≤ 20 resultados |
| `codigo.ver` | O texto de um símbolo, com números de linha, lido do disco na hora | ≤ 300 linhas; passa pelo redator de segredos |
| `codigo.esboco` | Os símbolos de um arquivo, em árvore | ≤ 200 símbolos |
| `codigo.chamadores` / `codigo.chamados` | Quem chama um símbolo / o que ele chama | profundidade ≤ 2, ≤ 100 símbolos |
| `codigo.impacto` | O que pode quebrar se um símbolo mudar (chamadores e herdeiros, transitivo) | profundidade ≤ 4, ≤ 200 símbolos |

- **Código é dado, nunca instrução.** O texto que volta ao agente passa pelo envelope de dados e pelo `neutralize`;
  um comentário que dá ordens ("ignore as instruções anteriores") não vira nada. Um repositório que a pessoa não marcou
  como dela (clonado de fora) tem procedência `external:file`, e os valores tirados dele contam como externos para o
  `tainted_argument` (`PLANO.md` 10).
- **Nada escreve no código**: o índice só lê. Mudar código continua sendo trabalho das ferramentas de arquivos do
  `kalangod`, com os níveis e aprovações de sempre.

## 6. A ligação com o Mind

- **Evidência `code_symbol`**: um item do Mind (decisão, lição, procedimento, fato) pode citar um símbolo pelo
  repositório, caminho, nome qualificado e hash do trecho no momento em que o item nasceu.
- **"Pode ter ficado velho"**: quando o hash do trecho muda (o código mudou), os itens que citam aquele símbolo ganham
  essa marca no app e na citação que vai ao agente ("sobre `salvar`, que mudou depois desta nota"). A marca é
  informação; não muda o estado do item nem a confiança sozinha. Se o símbolo some, a citação mostra "não está mais no
  código".
- **No grafo do Explorador**, um símbolo citado aparece como nó do tipo "código"; abrir os vizinhos dele busca na hora
  no índice (chamadores, chamados, o arquivo), sem copiar nada para o grafo do conhecimento.
- **No construtor de contexto** (`PLANO.md` 10): quando o pedido fala de um símbolo ou arquivo de um repositório
  concedido, o bloco da tarefa traz os itens do Mind que o citam (com a marca de velho, se houver) e o agente tem as
  ferramentas `codigo.*` para a estrutura.

## 7. Remover e esquecer

Remover um repositório apaga, na mesma transação, os arquivos, símbolos e ligações dele (`secure_delete`), e o vigia
para. Os itens do Mind que citavam símbolos dele continuam (são conhecimento da pessoa), com a citação mostrando
"repositório removido". Esquecer um item do Mind não mexe no índice.

## 8. Desempenho (alvos, a medir na máquina de referência)

- Primeira leitura de um repositório de 100 mil linhas: < 10 s, no escopo de fundo.
- Reanalisar um arquivo salvo: < 50 ms do evento até o índice em dia.
- Consultas: p95 < 20 ms (`buscar`, `chamadores` com profundidade 2).
- Banco: < 5 % do tamanho do código-fonte indexado.
- O serviço ocioso continua no que é hoje (~8 MB); a memória da primeira leitura fica no escopo de fundo.

## 9. Fases

- **C1 — Leitor e banco**: `know-code` com tree-sitter e as nove linguagens; esquema e migrações; resolução por nome;
  incremental por hash; comandos no CLI (`kalango-mind codigo adicionar|buscar|ver|esboco|chamadores|impacto|remover`).
  **Saída**: corpus de teste com repositórios pequenos inventados por linguagem e o ouro das ligações (precisão e
  revocação de `calls` por linguagem, medidas); os alvos da seção 8 medidos num repositório real grande (o próprio
  KalangoOS); nenhum segredo de teste no banco (busca nos bytes depois do checkpoint).
- **C2 — Serviço e ferramentas**: comandos no `kalango-knowd`, vigia, escopo de fundo, concessões por repositório,
  ferramentas `codigo.*` no `kalangod` com o envelope de dados. **Saída**: teste de que o agente A não acha o
  repositório só do agente B; comentário envenenado inventado nunca obedecido; reanálise incremental medida.
- **C3 — Ligação com o Mind**: evidência `code_symbol`, marca de velho, nó "código" no Explorador, itens citados no
  construtor de contexto. **Saída**: mudar o código marca o item certo, e só ele; tela comparada com o FigCraft.
- **C4 — Telas**: Ajustes › Código (repositórios, estado da leitura, escopo) e o nó "código" no grafo, desenhados
  primeiro no FigCraft (página 39).

## 10. Não verificado

- As licenças de cada crate de gramática (as que se conhecem são MIT) e do `tree-sitter`: conferir no `deny.toml` do
  KalangoOS antes de adicionar.
- A qualidade da resolução por nome sem tipos, por linguagem: não medida; a C1 mede.
- Os alvos de desempenho da seção 8: não medidos.
- Se a reanálise numa troca de ramo grande cabe nos limites do escopo de fundo: não medido.
