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
- o `AppChooser` do portal do shell e o botão "Abrir o Kalango Mind" nas Configurações precisam de desenho antes do
  código;
- na imagem publicada, até o KalangoOS levar este repositório para ela com as mudanças dele (um pull request de lá,
  ainda por abrir): o `IOWeight` e o `ManagedOOMMemoryPressure` do Mind não valem (o gerenciador da pessoa não recebe
  o controlador `io` e a imagem não traz o `systemd-oomd`), o portal avisa no diário ao subir (o primeiro pedido de
  `Settings` não espera o shell), "Salvar a exportação" pelo portal não é conferido pelos testes da ISO, e o Remote e o
  Audio não foram abertos no novo ambiente da sessão.

Do próprio Mind, este repositório fez a sua parte: "Ver o registro" abre o diário da pessoa quando o serviço subiu
pelo soquete, com o registro na pasta protegida do Mind (`TELAS.md`, seção 5.4); o trabalho pesado, e a sincronização
dos cofres vigiados, roda num processo próprio, num escopo `kalango-conhecimento-<pid>-<n>.scope` por trabalho
(`PLANO.md`, seção 15); e a ação `export-json` deixa os testes da ISO pedirem a exportação pelo barramento. A prova
disso na imagem, junto com as mudanças do KalangoOS acima, é do pull request do KalangoOS que levar este repositório:
uma ISO dele numa VM, com `imagem/testar-iso.py`. Até ele ser mesclado, nada disto está na imagem publicada.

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

## 4. Ferramentas `conhecimento.*` no kalangod

`conhecimento.buscar`, `conhecimento.ver` e `conhecimento.propor` (PLANO §11) falam com o socket do serviço como a
pessoa da sessão (o kalangod roda como root: a conexão sai com o uid e o gid do chamador) e mandam o agente em cada
pedido (`{"args": [...], "agent": "<id>"}`): o serviço aplica a concessão do agente e recusa o que não é de agente.
Não há ferramenta de confirmar, esquecer ou exportar. A origem da proposta (`--external`) é a palavra do kalangod: a
do motor dos agentes, que sabe o que a conversa leu; para outro chamador, `tool` (com taint). Um pedido que sai do
cgroup do kalangod sem `agent` é recusado pelo serviço. O `kalango-agente` lê o que é relevante antes de responder
(contexto marcado como dado, com limite de tamanho), propõe o que aprende sobre a pessoa e deixa de escrever a
`memoria.json`, que fica só de leitura até a P5 (o conteúdo antigo é proposto uma vez à fila). Com o serviço fora do
ar, o agente segue sem memória e diz isso. Os nomes antigos `memoria.*` e `vizinhos`, `caminho`, `porque`,
`linha_do_tempo` ficam para a P2.

## 5. O que fica para a P5b (procedimentos) e para o índice de código (C1 a C4)

Lido em 2026-12-11 no `main` do KalangoOS (`35462fd`) e no ramo `agentes-no-mind` (`15249e1`, ainda não mesclado).
Nada disto existe ainda; cada item é pré-requisito da fase dita (`PLANO.md` 6.8, P5b e P5b-Fluxo, `CODIGO.md` §9).
Toda mudança que mexe numa tela (o botão, o plano de até 20 passos) é desenhada antes no FigCraft.

| Onde | O quê | Por quê |
|---|---|---|
| `kalangod`, `policy.rs`, `startup.rs` e a guarda eBPF (P5b) | Uma **lista protegida por pessoa**: um arquivo dentro de `~/.local/share/kalango/mind/` (já em `MIND_PROTECTED`, então só o Mind e o app o escrevem) com a pasta `<cofre>/Kalango/Procedimentos/` e as cópias dela que o cofre guarda (`<cofre>/.trash/` inteira, a lixeira do Obsidian, e `<cofre>/.stversions/Kalango/Procedimentos/`, as versões antigas do Syncthing, e, na lixeira do sistema, os arquivos de `~/.local/share/Trash/files/` cujo `info/<nome>.trashinfo` (`Path=`) aponta para dentro da pasta, conferidos pelas ferramentas de arquivo a cada chamada; o Landlock e a guarda eBPF não leem o `.trashinfo`, então o processo de uma tarefa que leia a lixeira por conta própria é resíduo, `PLANO.md` 14.16); o `kalangod` o lê para aquele uid e protege a pasta contra leitura **e** escrita de agentes nas ferramentas de arquivo, no recorte do Landlock (`startup::carve`) e na guarda eBPF, comparando sem caixa e na forma NFC (cofres sincronizados com macOS e Windows); a regra de escrita vale também para renomear ou mover a pasta e **todas** as pastas acima dela, até `/` (por exemplo `~/Documentos`), como o `kalangod` já faz com toda pasta protegida (`check_change_path`, `sandbox.rs:78-91` em `15249e1`), então nenhum agente move o cofre; quando o cofre muda de lugar mesmo assim (pela pessoa ou por uma sincronização), o Mind percebe pelo vigia da raiz (a P5b acrescenta `IN_MOVE_SELF` e a conferência por `dev`/`ino` ao `know-vault/src/watch.rs`, que hoje para sem perceber) e o app pede à pessoa o lugar novo; até ela indicar e o Mind reescrever o arquivo, a origem 2 e a leitura dos espelhos param e a pasta no lugar novo fica sem a proteção por pessoa (resíduo, `PLANO.md` 14.16); depois, a proteção nova vale para as tarefas que começam depois (uma tarefa em curso que edite a pasta nova é escritora conhecida pelo registro da 14.3, e a edição nasce com taint, `PLANO.md` 6.8; o que ela ler da pasta nova até acabar é resíduo, 14.16) | Hoje as `protected_paths` são uma lista global de `/etc/kalango/kalangod.toml` mais as constantes, sem caminho por pessoa nem modo só de escrita; sem isso uma nota escrita por agente na pasta seria lida como da pessoa, e um agente leria propostas (`PLANO.md` 6.8, origem 2) |
| `kalangod`, `screen.rs` e `tools/tela.rs` (pré-requisito da P5b e da C4) | O `protected_window` recusa a janela do Mind (`app_id` `os.kalango.Mind`, de `know-app/src/main.rs`, e o título "Kalango Mind" traduzido), como já recusa os terminais, as janelas de senha e aprovação e a central de agentes; o `tela.ver` não devolve a imagem dessa janela (hoje ele não chama o `protected_window`); testes: as sete ações do `is_action` (`tela.controlar`, `tela.clicar`, `tela.digitar`, `tela.teclas`, `tela.rolar`, `tela.arrastar` e `tela.mover`) recusadas na janela do Mind (no editor de procedimentos, em Permissões e em Ajustes › Código), e o `tela.ver` sem ela | Hoje (`15249e1`, `screen.rs:189-208`) a lista não tem o Mind, as ferramentas de tela são de nível `usuario`, e o app lê o código de uso único sozinho no clique (`know-app/src/confirm.rs`): um agente confirmaria, esqueceria, aprovaria um procedimento e daria concessões a si mesmo (`PLANO.md` 14.10). Até esta mudança, o editor e o "Aprovar" de procedimento e a mudança de concessões ficam desligados no app |
| `kalangod`, registro de escritas (P5b) | O registro de escritas de agentes com o hash do conteúdo (`PLANO.md` 14.3), provado em teste | Sem ele, a origem 2 dos procedimentos fica desligada |
| `kalangod`, `tools/conhecimento.rs` (ramo `agentes-no-mind`, P5b; as pastas do chamador, C4) | `conhecimento.buscar` com o filtro `tipo`; `conhecimento.ver` de um procedimento devolve só os campos aprovados da versão confirmada atual, sem `evidencias`, e repassa o campo `"confirmed_procedure": true` que o serviço põe; `conhecimento.propor` com a forma de rascunho de procedimento (≤ 450 tokens), que nunca é aprovável; o `conhecimento.buscar` repassa o mesmo `confirmed_procedure` nas entradas de procedimento; **só o motor dos agentes instalado** (`is_free_engine`, que já existe no ramo) recebe procedimentos: para qualquer outro chamador (agentes e Fluxos da plataforma, conectores, clientes MCP) o `kalangod` passa ao serviço quem chama, e o serviço tira toda entidade e versão de procedimento de **toda** saída `conhecimento.*`, inclusive a do `propor`, a do `esquecer` (a resposta e a prévia da cascata) e a dos nomes antigos `memoria.lembrar` e `memoria.esquecer`: o `ver` e o `esquecer` respondem "não encontrado" ao id de um procedimento, o `buscar`, o `vizinhos`, o `caminho`, o `porque`, o `linha_do_tempo` (P2) e a prévia da cascata não mostram nós, arestas, caminhos nem derivações que passem por um procedimento, e o `propor` não diz que o texto repete um procedimento (nem o estado nem o id dele); um teste por ferramenta, também para o `propor`, o `esquecer` e os `memoria.*`; o `kalangod` manda ao serviço as pastas do chamador e a lista protegida em toda chamada `conhecimento.*`, para as citações `code_symbol` (`CODIGO.md` §6, C4); até a plataforma guardar só o id (linha do `kalango-fluxos` abaixo) | Os procedimentos usam as três ferramentas do ramo, sem ferramentas próprias (`PLANO.md` 11); hoje o `conhecimento.rs` atende qualquer chamador, e a plataforma grava as respostas de ferramenta e as devolve ao modelo ao continuar a sessão, onde o esquecimento não chega |
| `kalango-agente`, `defesa.rs` (P5b) | O `neutralize` tira de todo conteúdo, inclusive das mensagens do próprio modelo ao gravá-las e ao montar a janela de cada turno, as marcas `<<<PROCEDIMENTO APROVADO` e `<<<FIM DO PROCEDIMENTO>>>` e o texto "(procedimento · aprovado por você"; as classes 1, 2, 3 e 7 do `procedure_override` rodam em todo resultado de ferramenta, além do `hidden_order`, e param a tarefa, menos a classe 1 nas mensagens da própria pessoa numa conversa lida e nos itens de procedência `user` dela (`DEFESA.md`). O motor chama `know_core::defense::procedure_override` e `hidden_command` pela dependência do `know-assembly` (`PLANO.md` 5.1), sem reimplementar os detectores | Hoje o `neutralize` só tira os tokens de conversa e as marcas do envelope, e uma página poderia imitar a linha de um procedimento aprovado |
| `kalango-agente`, `motor.rs` e `conectores.rs` (P5b) | Só o resultado de `conhecimento.ver` vindo do `kalangod` com o campo `"confirmed_procedure": true` ganha o bloco de marcas fixas, os detectores da 6.8 em vez do `hidden_order` e a saída de `external`, e só nos campos aprovados; no `conhecimento.buscar`, o motor separa as entradas marcadas com `confirmed_procedure` e aplica a elas os detectores da 6.8, e o resto do resultado segue pelo `hidden_order`; os prefixos `conhecimento.` e `codigo.` ficam reservados (nenhum conector os usa); a frase fixa do prompt de sistema (`PLANO.md` 10) | Hoje todo resultado vai para `external`, o `hidden_order` do motor (`["agente", "deve"]`, `.ssh/`) para a tarefa em passos comuns, também quando vêm no `conhecimento.buscar` (`motor.rs` do ramo), e o motor procura os conectores antes do `kalangod`: um conector chamado `conhecimento` responderia ao `conhecimento.ver` |
| `kalango-agente`, `motor.rs`, plano e histórico (P5b) | O `Event::Plan` leva o id e a versão do procedimento e os ids `p-<id>`; enquanto o plano de um procedimento vale, o `agente.plano` não o troca; a conversa mostra até 20 passos; um passo cuja ferramenta esperada não foi oferecida leva a nota de parar; o `mensagens.json` guarda só o id ("[procedimento proc-7]") e o bloco é montado de novo a cada turno, com o nome resolvido na montagem; o `mind_external` e o `notas-lidas.json` (relido ao retomar, `motor.rs:340-344` e `mind.rs:411-431` em `15249e1`) também guardam de um procedimento só o id; o span do turno leva `kalango.knowledge.procedure_id`, `_version` e `_last_step`; a cada uso (montagem ou `ver`), o motor manda ao serviço, pelo soquete direto (`PLANO.md` 5.2), `{procedure_id, version, turn_trace_id, conversation_id}`, que enche `procedure_uses` e `procedure_refs`; um uso fora de conversa (um `perguntar` pela linha de comando, sem `--conversa`) manda só o rastro; quando os detectores do motor marcam um procedimento que o serviço passou, ou a contagem real passa do limite (`PLANO.md` 6.8), o motor manda ao serviço, pelo mesmo soquete, `{procedure_id, version, class, checked_with}` (na contagem real, a classe é `over_limit`), e o serviço grava `needs_reapproval` com esse motivo, que o app mostra como "precisa de nova aprovação" | Hoje o `agente.plano` troca o plano, corta em 6 passos de 80 caracteres e pede de 2 a 6, o evento não tem ids, e o histórico devolveria uma versão retirada ao continuar uma conversa antiga |
| `kalango-shell`, conversa (P5b) | Botão "Guardar como procedimento", que abre o editor do app com o rascunho; "lembre como se faz…" só abre o editor (sem proposta); a cascata de esquecimento do Mind pode apagar ou redigir uma conversa por id (`mensagens.json`; `eventos.jsonl`, com o resultado inteiro de cada ferramenta e os eventos de plano; o resumo do modelo em `contexto.json`, do `kalango-agente/src/context.rs`; e `notas-lidas.json`) e o `ultima.resumo` de uma rotina em `~/.config/kalango/rotinas.json` | Origens 1 e 4 da 6.8; nada se confirma na conversa; o arquivo de conversas guarda os passos (`conversa.rs`) |
| `kalangod`, `tools/plataforma.rs` e `server.rs` (P5b-Fluxo) | `fluxos.executar` ganha `versao` e `sha256`; o `kalangod` pede aprovação a todo chamador agente mostrando nome, versão atual e blocos (agentes, sub-fluxos, ações do sistema), recusa o Fluxo acima do teto do chamador (`fluxos_core::ceiling::check_flow`, hoje só ao criar e editar) e não aplica um "sempre" a outra versão ou hash | Hoje ele é `usuario`, recebe só `id` e `entrada` e o `kalangod` não pergunta (6.8, mudança b) |
| `kalango-fluxos` (não é deste repositório nem do KalangoOS; P5b-Fluxo) | `flows.get` devolve `version` e `sha256` recursivo (grafo, agentes, sub-fluxos, ferramentas HTTP com a permissão); a execução fixa essas versões ao começar e as usa até o fim, também ao retomar; `flows.run` recusa `version`/`sha256` que não são os atuais; Fluxo com agente remoto sem hash | Hoje o `drive` relê o Fluxo atual a cada passo e ao retomar, e sub-fluxos e agentes são lidos quando rodam (6.8, mudança a) |
| `kalango-fluxos`, histórico e registros (não é deste repositório nem do KalangoOS; depois da P5b, sem data) | Para os agentes da plataforma receberem procedimentos: a sessão em memória (`InMemorySessionService`, `fluxos-engine/src/runtime.rs`), `runs.output` e `run_steps.output` (`fluxos-store/src/migrations.rs`) e o que vai ao vivo para `events.subscribe` guardam de um procedimento só o id, e o bloco é montado de novo, com a versão atual, ao continuar a sessão (`window`, em `fluxos-engine/src/context.rs`); cada chamada `tools/call` da plataforma ao `kalangod` leva o id da execução (hoje leva só `name` e `arguments`, `fluxos-engine/src/kalangod.rs`), e o `kalangod` o repassa ao serviço, para o `procedure_refs` e a cascata de esquecimento, que passa a listar e oferecer apagar essas linhas. Só então o `kalangod` abre a forma de procedimento a esses chamadores (`PLANO.md` 6.8) | Hoje a sessão vive em memória e volta inteira ao modelo ao continuar (`window` com resumos ligados); a resposta final de cada execução e o resultado inteiro de cada ação do sistema de um Fluxo ficam no banco; uma versão retirada ou esquecida voltaria ao modelo ou ficaria ali |
| `kalangod` e `kalango-agente`, ferramentas `codigo.*` (C2; as citações `code_symbol`, C4) | Registrar as ferramentas, de nível `observar`; toda resposta `codigo.*` traz a raiz resolvida de cada repositório, e o motor estende o `permissoes::folder_check` a `codigo.*` sobre essa raiz: descarta, antes do modelo, os resultados de repositório fora das pastas do agente e recusa as chamadas seguintes nesses repositórios; na C4, o motor estende o mesmo `folder_check` às citações `code_symbol` de todo resultado `conhecimento.*`, que também trazem a raiz resolvida, pelo `kalangod` e pelo soquete direto (o construtor de contexto), e troca a de um repositório fora das pastas por "cita código de um repositório sem concessão"; o `kalangod` confere a raiz contra as `allowed_paths` do chamador e manda ao serviço as pastas do chamador e a lista protegida, em cada chamada; a linha do tempo (`server.rs::timeline_args`) guarda de `codigo.*` só a forma dos argumentos e um resumo sem nomes nem caminhos, como já faz com `conhecimento.*` | O `kalango-knowd` lê o disco fora da caixa de areia dos agentes (`CODIGO.md` §5, `PLANO.md` 14.20); o `kalangod` não conhece a lista de pastas do motor; o `folder_check` de hoje (`permissoes.rs`) só age em `arquivos.*` e só lê `caminho`, `de` e `para`, e `codigo.*` recebe um id de repositório ou nenhum; o `linha_do_tempo.listar` (nível `observar`) devolve os argumentos de todo o uid a qualquer agente |
| `release.yml`, `imagem/construir.sh` e `imagem/manifesto-pecas.sh` (C1 e C2: antes de a imagem levar um Mind com o índice de código) | O `kalango-mind-parser` vai para `/usr/bin` junto com os três programas do Mind, em todo lugar onde eles são citados pelo nome: na compilação, acrescentar `-p know-code-parser` ao `cargo build` do `release.yml` (linha 451) e à dica do `imagem/construir.sh` (linha 285); na cópia para `/usr/bin`, o laço do `imagem/construir.sh` (linha 341); no `release.yml`, o cache salvo e o restaurado, o `manifesto-pecas.sh gravar mind` e o `chmod +x`; e no `construir.sh`, a conferência de que os executáveis existem. O `imagem/testar-iso.sh` confere na VM que o serviço roda o ajudante de `/usr/bin` (um repositório pequeno adicionado termina com símbolos no índice) | Hoje (`b8b1de1`) a imagem copia três binários do Mind pelo nome (`release.yml`, linhas 433, 456, 628 e 654; `imagem/construir.sh`, linhas 281, a conferência, e 341, a cópia); o serviço roda o ajudante por caminho absoluto, na pasta do próprio executável (`CODIGO.md` §3), e sem ele na imagem não indexa nada |
