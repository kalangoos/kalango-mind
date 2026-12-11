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
