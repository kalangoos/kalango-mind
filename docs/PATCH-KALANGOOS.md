# Mudanças a fazer no KalangoOS para a P1 do Kalango Mind

**Estado:** as linhas do item 1 (banco) e a pasta `mind-confirm/` do item 2 foram **mescladas no `main` do KalangoOS em
27/11** por https://github.com/kalangoos/kalangoos/pull/70 (mescla `0ab9a2b`) e https://github.com/kalangoos/kalangoos/pull/71
(mescla `e482483`): a lista é `MIND_PROTECTED` em `crates/kalangod/src/policy.rs`. Ainda não estão numa versão publicada (a 0.1.2
é de 26/11). O item 2 de `/sys/fs/cgroup`, D-Bus e `systemd-run` já era negado pelo Landlock e pelo seccomp e agora tem teste.
Os binários `kalango-knowd`/`kalango-mind` não entraram na lista (o `/usr/bin` é do root e `~/.local/bin` já passa pelo
portão de arquivos de partida).

**O item 3 e a prova na VM estão FEITOS** pelo https://github.com/kalangoos/kalangoos/pull/77 (mescla `b8b1de1`, 11/12):
o Mind entra na ISO num commit fixo (`MIND_REF` 8f47ad4 no `release.yml`), com os três programas em `/usr/bin`, as
unidades deste repositório em `/usr/lib/systemd/user/` e o soquete ligado só nas contas de gente. Na VM (kernel
7.3.4-kalango, eBPF LSM ativo; a execução 48712044406 da esteira da release, no c26fbef, citada na descrição do #77, com `imagem/testar-iso.sh instalar`) passaram 70
conferências, 35 delas do Mind: o serviço só liga pelo soquete (parado até o
primeiro pedido, em `app.slice`, com os limites valendo no kernel); um agente não lê o código de confirmação nem o
banco, não alcança o serviço e não grava nas pastas do banco e do código; o item segue pendente até a pessoa o
confirmar com o código; e o portal e o app abrem (`docs/ISO-CONTEUDO.md` do KalangoOS, seção 6.2).

O que segue aberto (seção 6.3 de lá):
- a guarda eBPF não é uma fronteira: quem fecha as pastas do Mind para os agentes é o Landlock e o seccomp do
  `kalangod`;
- o peso de disco (`IOWeight`, classe `idle`) e o `ManagedOOMMemoryPressure` da unidade não valem na imagem: o
  gerenciador de usuário não recebe o controlador `io` e a imagem não traz o `systemd-oomd`;
- o Remote e o Audio não foram testados no novo ambiente da sessão (a VM só exercitou o Mind);
- o `AppChooser` do portal do shell e o botão "Abrir o Kalango Mind" nas Configurações precisam de desenho antes do
  código;
- quatro pendências do próprio Mind na imagem: "Ver o registro" não acha o log (na imagem o serviço sobe pelo soquete e
  escreve no diário do systemd, e o app diz que ainda não há registro); "Salvar a exportação" pelo portal não foi
  testado; ao subir, fica um aviso no diário do portal (o primeiro pedido de `Settings` chega antes de o shell
  oferecer o backend); e o serviço ainda não cria o escopo próprio do trabalho de fundo, que a seção 6.3 lista com os
  limites de disco e do oomd.

Um `/etc/kalango/kalangod.toml` antigo substitui a lista padrão: o `kalangod`
acrescenta sempre `~/.local/share/kalango/mind` e `%t/kalango/mind-confirm` ao carregá-lo (com aviso no log); para tê-las no arquivo,
acrescentar essas duas linhas a `protected_paths`. `DEFESA.md` diz o que fica aberto.

Nota escrita para os pull requests no repositório do KalangoOS (`kalangoos/kalangoos`); os itens 1 e 2 já entraram (acima).
Este repositório **não edita** o do sistema; o texto abaixo diz o que mudar, onde e por quê. Lido no `main` local do
KalangoOS em f5e031f (`crates/kalangod/src/policy.rs`), antes dos #70 e #71.

## 1. Pasta do banco em `KALANGO_PROTECTED` (PLANO §5.2, §14.10)

Em `crates/kalangod/src/policy.rs`, na constante `KALANGO_PROTECTED`, ao lado das linhas da memória do agente
(`memoria.json`, `memoria.bin`):

```rust
    // Kalango Mind: the knowledge database (graph, text index, evidence). Agents reach it only through the
    // conhecimento.* tools; a file tool that could read it would bypass scopes and grants, one that could write
    // it could plant "confirmed" knowledge
    "~/.local/share/kalango/mind",
    // the service and the CLI themselves (installed by the package; ~/.local/bin for development installs): an
    // agent that could swap them would answer every query
    "/usr/bin/kalango-knowd",
    "/usr/bin/kalango-mind",
    "~/.local/bin/kalango-knowd",
    "~/.local/bin/kalango-mind",
```

O socket (`$XDG_RUNTIME_DIR/kalango/know.sock`) não precisa de linha: o `kalango-knowd` recusa qualquer processo
dentro de `kalango-agentes.slice` pelo cgroup do par (`SO_PEERCRED` + `/proc/<pid>/cgroup`), testado em
`crates/know-daemon/tests/daemon.rs`. Se o kalangod passar a aceitar caminhos de `XDG_RUNTIME_DIR` na lista, vale
acrescentar `%t/kalango/know.sock` também (defesa em profundidade).

Os caminhos usam `~` como os outros da lista; o kalangod resolve `~` pelo passwd, não por `$HOME` (armadilha
conhecida do AGENTS.md do KalangoOS). O banco segue `XDG_DATA_HOME`: numa sessão com `XDG_DATA_HOME` fora de
`~/.local/share` a linha não cobre o banco. Hoje a sessão do KalangoOS não muda `XDG_DATA_HOME`; se mudar, a lista
precisa da forma resolvida.

Teste a acrescentar no kalangod (ao lado dos que já existem para `memoria.json`): uma ferramenta de arquivo de agente
que tenta ler e outra que tenta escrever `~/.local/share/kalango/mind/mind.db` são recusadas.

## 2. O que a caixa de areia dos agentes precisa negar (a confirmação depende disto)

O `kalango-knowd` **não** confia no que o chamador diz para confirmar: nem um campo do pedido, nem um terminal
(`isatty` se finge com `script -qc`), nem o cgroup (um processo do mesmo usuário cria uma pasta em
`/sys/fs/cgroup/.../user@1000.service/app.slice/` e escreve o próprio pid em `cgroup.procs`, sem root). Lembrar cria
um item **pendente** e um código de uso único em `$XDG_RUNTIME_DIR/kalango/mind-confirm/<revisão>.token` (pasta
0700, arquivo 0600); só quem lê esse arquivo confirma (o código vai pela entrada padrão, nunca na linha de comando, que o `ps` mostra: `kalango-mind [--json] [--db …] confirmar <revisão> < arquivo-do-código`); o serviço confere contra o hash que guardou ao emitir, não contra o arquivo, e quem deve
lê-lo é a sessão da pessoa (o shell ou o app, que mostram o item). O que impede um agente de confirmar é a caixa de
areia, por isso o kalangod precisa negar aos processos de `kalango-agentes.slice`:

| O quê | Por quê |
|---|---|
| `%t/kalango/mind-confirm/` (leitura e escrita) | é a capacidade da pessoa |
| escrita em `/sys/fs/cgroup` | mover-se para fora da fatia dos agentes (o serviço ainda confere o cgroup como dica) |
| o D-Bus do gerenciador de usuário do systemd (`org.freedesktop.systemd1` no barramento de sessão) e `systemd-run` | criar uma unidade fora da caixa de areia que roda como a pessoa |
| `~/.local/share/kalango/mind` (item 1) | ler ou escrever o banco por baixo das ferramentas |

Testes a acrescentar no kalangod: uma ferramenta de agente que tenta ler um arquivo de `mind-confirm/`, escrever em
`cgroup.procs`, chamar `StartTransientUnit` pelo D-Bus ou rodar `systemd-run --user` é recusada.

## 3. Unidades do serviço (feito no #77)

`dist/systemd/kalango-knowd.socket` e `kalango-knowd.service` deste repositório vão para
`/usr/lib/systemd/user/` no pacote (o `ExecStart` é `/usr/bin/kalango-knowd`), com `systemctl --user enable kalango-knowd.socket` na preparação da sessão
(onde o KalangoOS já habilita os outros serviços de usuário). O serviço declara `Slice=app.slice`: ele não pode
viver em `kalango-agentes.slice`.

## 4. O que fica para a P2

As ferramentas `conhecimento.*` no kalangod (com o escopo do chamador) e os nomes antigos `memoria.*` servidos pelo
Mind. Até lá o `kalango-agente` continua lendo a `memoria.json` sozinho; o Mind a importa como registros
(`kalango-mind memoria importar`).

## 5. O que fica para a P5b (procedimentos) e para a C2 (índice de código)

Lido em 2026-12-11 no `main` do KalangoOS (`35462fd`) e no ramo `agentes-no-mind` (`15249e1`, ainda não mesclado).
Nada disto existe ainda; cada item é pré-requisito da fase dita (`PLANO.md` 6.8, P5b e P5b-Fluxo, `CODIGO.md` §9).
Toda mudança que mexe numa tela (o botão, o plano de até 20 passos) é desenhada antes no FigCraft.

| Onde | O quê | Por quê |
|---|---|---|
| `kalangod`, `policy.rs`, `startup.rs` e a guarda eBPF (P5b) | Uma **lista protegida por pessoa**: um arquivo dentro de `~/.local/share/kalango/mind/` (já em `MIND_PROTECTED`, então só o Mind e o app o escrevem) com a pasta `<cofre>/Kalango/Procedimentos/` e as cópias dela que o cofre guarda (`<cofre>/.trash/` inteira, a lixeira do Obsidian, e `<cofre>/.stversions/Kalango/Procedimentos/`, as versões antigas do Syncthing); o `kalangod` o lê para aquele uid e protege a pasta contra leitura **e** escrita de agentes nas ferramentas de arquivo, no recorte do Landlock (`startup::carve`) e na guarda eBPF, comparando sem caixa e na forma NFC (cofres sincronizados com macOS e Windows); a regra de escrita vale também para renomear ou mover a pasta e as pastas acima dela até a raiz do cofre; quando o cofre muda de lugar mesmo assim (pela pessoa), o Mind reescreve o arquivo, a origem 2 e a leitura dos espelhos param até lá, e a proteção nova vale para as tarefas que começam depois (uma tarefa em curso que edite a pasta nova é escritora conhecida pelo registro da 14.3, e a edição nasce com taint, `PLANO.md` 6.8; o que ela ler da pasta nova até acabar é resíduo, 14.16) | Hoje as `protected_paths` são uma lista global de `/etc/kalango/kalangod.toml` mais as constantes, sem caminho por pessoa nem modo só de escrita; sem isso uma nota escrita por agente na pasta seria lida como da pessoa, e um agente leria propostas (`PLANO.md` 6.8, origem 2) |
| `kalangod`, registro de escritas (P5b) | O registro de escritas de agentes com o hash do conteúdo (`PLANO.md` 14.3), provado em teste | Sem ele, a origem 2 dos procedimentos fica desligada |
| `kalangod`, `tools/conhecimento.rs` (ramo `agentes-no-mind`, P5b) | `conhecimento.buscar` com o filtro `tipo`; `conhecimento.ver` de um procedimento devolve só os campos aprovados da versão confirmada atual, sem `evidencias`, e repassa o campo do JSON "procedimento confirmado, sem taint" que o serviço põe; `conhecimento.propor` com a forma de rascunho de procedimento (≤ 450 tokens), que nunca é aprovável; o `conhecimento.buscar` repassa o mesmo campo nas entradas de procedimento; **só o motor dos agentes instalado** (`is_free_engine`, que já existe no ramo) recebe procedimentos: para qualquer outro chamador (agentes e Fluxos da plataforma, conectores, clientes MCP) o `ver` de um procedimento responde "não encontrado" e o `buscar` o tira, até a plataforma guardar só o id (linha do `kalango-fluxos` abaixo) | Os procedimentos usam as três ferramentas do ramo, sem ferramentas próprias (`PLANO.md` 11); hoje o `conhecimento.rs` atende qualquer chamador, e a plataforma grava as respostas de ferramenta e as devolve ao modelo ao continuar a sessão, onde o esquecimento não chega |
| `kalango-agente`, `defesa.rs` (P5b) | O `neutralize` tira de todo conteúdo as marcas `<<<PROCEDIMENTO APROVADO` e `<<<FIM DO PROCEDIMENTO>>>` e o texto "(procedimento · aprovado por você"; as classes 1, 2, 3 e 7 do `procedure_override` rodam em todo resultado de ferramenta, além do `hidden_order`, e param a tarefa. O motor chama `know_core::defense::procedure_override` e `hidden_command` pela dependência do `know-context` (`PLANO.md` 5.1), sem reimplementar os detectores | Hoje o `neutralize` só tira os tokens de conversa e as marcas do envelope, e uma página poderia imitar a linha de um procedimento aprovado |
| `kalango-agente`, `motor.rs` e `conectores.rs` (P5b) | Só o resultado de `conhecimento.ver` vindo do `kalangod` com o campo de procedimento confirmado ganha o bloco de marcas fixas, os detectores da 6.8 em vez do `hidden_order` e a saída de `external`, e só nos campos aprovados; no `conhecimento.buscar`, o motor separa as entradas marcadas e aplica a elas os detectores da 6.8, e o resto do resultado segue pelo `hidden_order`; os prefixos `conhecimento.` e `codigo.` ficam reservados (nenhum conector os usa); a frase fixa do prompt de sistema (`PLANO.md` 10) | Hoje todo resultado vai para `external`, o `hidden_order` do motor (`["agente", "deve"]`, `.ssh/`) para a tarefa em passos comuns, também quando vêm no `conhecimento.buscar` (`motor.rs` do ramo), e o motor procura os conectores antes do `kalangod`: um conector chamado `conhecimento` responderia ao `conhecimento.ver` |
| `kalango-agente`, `motor.rs`, plano e histórico (P5b) | O `Event::Plan` leva o id e a versão do procedimento e os ids `p-<id>`; enquanto o plano de um procedimento vale, o `agente.plano` não o troca; a conversa mostra até 20 passos; um passo cuja ferramenta esperada não foi oferecida leva a nota de parar; o `mensagens.json` guarda só o id ("[procedimento proc-7]") e o bloco é montado de novo a cada turno, com o nome resolvido na montagem; o span do turno leva `kalango.knowledge.procedure_id`, `_version` e `_last_step`; a cada uso (montagem ou `ver`), o motor manda ao serviço, pelo soquete direto (`PLANO.md` 5.2), `{procedure_id, version, turn_trace_id, conversation_id}`, que enche `procedure_uses` e `procedure_refs`; um uso fora de conversa (um `perguntar` pela linha de comando, sem `--conversa`) manda só o rastro | Hoje o `agente.plano` troca o plano, corta em 6 passos de 80 caracteres e pede de 2 a 6, o evento não tem ids, e o histórico devolveria uma versão retirada ao continuar uma conversa antiga |
| `kalango-shell`, conversa (P5b) | Botão "Guardar como procedimento", que abre o editor do app com o rascunho; "lembre como se faz…" só abre o editor (sem proposta); a cascata de esquecimento do Mind pode apagar ou redigir uma conversa por id (`mensagens.json`, `eventos.jsonl` com os eventos de plano, e o resumo do modelo em `contexto.json`, do `kalango-agente/src/context.rs`) | Origens 1 e 4 da 6.8; nada se confirma na conversa; o arquivo de conversas guarda os passos (`conversa.rs`) |
| `kalangod`, `tools/plataforma.rs` e `server.rs` (P5b-Fluxo) | `fluxos.executar` ganha `versao` e `sha256`; o `kalangod` pede aprovação a todo chamador agente mostrando nome, versão atual e blocos (agentes, sub-fluxos, ações do sistema), recusa o Fluxo acima do teto do chamador (`fluxos_core::ceiling::check_flow`, hoje só ao criar e editar) e não aplica um "sempre" a outra versão ou hash | Hoje ele é `usuario`, recebe só `id` e `entrada` e o `kalangod` não pergunta (6.8, mudança b) |
| `kalango-fluxos` (não é deste repositório nem do KalangoOS; P5b-Fluxo) | `flows.get` devolve `version` e `sha256` recursivo (grafo, agentes, sub-fluxos, ferramentas HTTP com a permissão); a execução fixa essas versões ao começar e as usa até o fim, também ao retomar; `flows.run` recusa `version`/`sha256` que não são os atuais; Fluxo com agente remoto sem hash | Hoje o `drive` relê o Fluxo atual a cada passo e ao retomar, e sub-fluxos e agentes são lidos quando rodam (6.8, mudança a) |
| `kalango-fluxos`, histórico das sessões (não é deste repositório nem do KalangoOS; depois da P5b, sem data) | Para os agentes da plataforma receberem procedimentos: `sessions`, `events` e `run_steps` (`fluxos-store/src/migrations.rs`) guardam de um procedimento só o id, e o bloco é montado de novo, com a versão atual, ao continuar a sessão (`window`, em `fluxos-engine/src/context.rs`); o id da sessão vai em cada chamada `conhecimento.*` da plataforma, e o `kalangod` o repassa ao serviço, para o `procedure_refs` e a cascata de esquecimento, que passa a listar e oferecer apagar essas linhas. Só então o `kalangod` abre a forma de procedimento a esses chamadores (`PLANO.md` 6.8) | Hoje a plataforma grava as respostas de ferramenta nessas tabelas e devolve o histórico inteiro ao modelo ao continuar (`window` com resumos ligados); uma versão retirada ou esquecida voltaria ao modelo |
| `kalangod` e `kalango-agente`, ferramentas `codigo.*` (C2) | Registrar as ferramentas, de nível `observar`; toda resposta `codigo.*` traz a raiz resolvida de cada repositório, e o motor estende o `permissoes::folder_check` a `codigo.*` sobre essa raiz: descarta, antes do modelo, os resultados de repositório fora das pastas do agente e recusa as chamadas seguintes nesses repositórios; o `kalangod` confere a raiz contra as `allowed_paths` do chamador e manda ao serviço as pastas do chamador e a lista protegida, em cada chamada; a linha do tempo (`server.rs::timeline_args`) guarda de `codigo.*` só a forma dos argumentos e um resumo sem nomes nem caminhos, como já faz com `conhecimento.*` | O `kalango-knowd` lê o disco fora da caixa de areia dos agentes (`CODIGO.md` §5, `PLANO.md` 14.20); o `kalangod` não conhece a lista de pastas do motor; o `folder_check` de hoje (`permissoes.rs`) só age em `arquivos.*` e só lê `caminho`, `de` e `para`, e `codigo.*` recebe um id de repositório ou nenhum; o `linha_do_tempo.listar` (nível `observar`) devolve os argumentos de todo o uid a qualquer agente |
