# Mudanças a fazer no KalangoOS para a P1 do Kalango Mind

Nota para um pull request no repositório do KalangoOS (`kalangoos/kalangoos`). Este repositório **não edita** o do
sistema; o texto abaixo diz o que mudar, onde e por quê. Lido no `main` local do KalangoOS em f5e031f
(`crates/kalangod/src/policy.rs`).

## 1. Pasta do banco em `KALANGO_PROTECTED` (PLANO §5.2, §14.10)

Em `crates/kalangod/src/policy.rs`, na constante `KALANGO_PROTECTED`, ao lado das linhas da memória do agente
(`memoria.json`, `memoria.bin`):

```rust
    // Kalango Mind: the knowledge database (graph, text index, evidence). Agents reach it only through the
    // conhecimento.* tools; a file tool that could read it would bypass scopes and grants, one that could write
    // it could plant "confirmed" knowledge
    "~/.local/share/kalango/mind",
    // the service and the CLI themselves: an agent that could swap them would answer every query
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

## 2. Unidades do serviço

`dist/systemd/kalango-knowd.socket` e `kalango-knowd.service` deste repositório vão para
`/usr/lib/systemd/user/` no pacote, com `systemctl --user enable kalango-knowd.socket` na preparação da sessão
(onde o KalangoOS já habilita os outros serviços de usuário). O serviço declara `Slice=app.slice`: ele não pode
viver em `kalango-agentes.slice`.

## 3. O que fica para a P2

As ferramentas `conhecimento.*` no kalangod (com o escopo do chamador) e os nomes antigos `memoria.*` servidos pelo
Mind. Até lá o `kalango-agente` continua lendo a `memoria.json` sozinho; o Mind a importa como registros
(`kalango-mind memoria importar`).
