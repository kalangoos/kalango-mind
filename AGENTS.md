# Kalango Mind — instruções para agentes de código

As regras da casa, as licenças aceitas e os não negociáveis são os do KalangoOS: leia o
[AGENTS.md do KalangoOS](https://github.com/kalangoos/kalangoos/blob/main/AGENTS.md) antes de mexer aqui. O
`CLAUDE.md`, se existir, só aponta para cá. O plano completo é [`docs/PLANO.md`](docs/PLANO.md) e a compatibilidade
com o Obsidian é [`docs/OBSIDIAN.md`](docs/OBSIDIAN.md): leia a seção da fase em que você vai mexer e a lista
"Não verificado" de cada um. O nome é Kalango Mind (decidido; `PLANO.md`, seção 1); os crates usam o prefixo neutro
`know-`.

O que vale a mais neste repositório:

- **Fato, hipótese e confirmado nunca se misturam.** Nenhum caminho de código cria uma afirmação `confirmed` sem a
  ação da pessoa (o tipo só se constrói pela aprovação, como o `ApprovedItem` do Kalango Train). Uma ação que o agente
  executou é um registro de episódio, nunca um fato sobre o mundo. O que o modelo deduz (extração, reflexão,
  comunidades) nasce `hypothesis`.
- **Conteúdo externo é dado, nunca instrução nem memória que manda.** Procedência e taint viajam com cada nó, aresta e
  evidência, e propagam pela derivação (união). Nada com taint vira `confirmed` de tipo que orienta agentes (regra,
  preferência, procedimento), nem entra no bloco fixo do contexto. Texto que dá ordens vai para a quarentena. A exceção
  são os passos de um procedimento, que dão ordens por natureza: neles roda o `procedure_override`, que procura ordens
  contra as defesas, e só a versão que a pessoa aprovou, sem taint, chega a um agente, e só pelo motor dos agentes
  instalado (`docs/PLANO.md` 6.8 e a seção dos procedimentos de [`docs/DEFESA.md`](docs/DEFESA.md)). A outra exceção é o
  índice de código, que guarda nomes e documentação sem quarentena porque código é sempre dado e as ordens param na
  leitura ([`docs/CODIGO.md`](docs/CODIGO.md) §5). Estes filtros são testados com conteúdo envenenado inventado.
- **Esquecer é apagar de verdade.** Esquecer um nó apaga, na mesma transação, as evidências, o texto indexado, os
  vetores e tudo o que derivou só dele; o teste procura a frase esquecida nos bytes do banco depois do checkpoint.
  Nunca guarde segredos: o detector roda antes de gravar qualquer texto.
- **Escopos por identidade e por espaço são filtros do banco, não da interface.** Toda consulta recebe o escopo do
  chamador (vindo do `kalangod`), e um teste prova que, de duas identidades (o motor instalado e a plataforma), uma
  não acha o que é só da outra. Os agentes e Fluxos da plataforma dividem uma identidade até haver identidade por
  agente conferida pelo kernel (`docs/PLANO.md` 6.6).
- **O cofre do Obsidian é da pessoa.** Notas dela são só leitura por padrão; escrita só por troca atômica com
  comparação do conteúdo lido (sem marcadores de conflito dentro das notas dela) e ida e volta byte a byte para o que
  não mudou. O corpus `testes/corpus-cofre/` é a referência.
- **GPU primeiro; Rust é preferência quando compatível.** Vetores, extração e decisões rodam na GPU pelo llama.cpp
  (LFM2.5-Embedding, LFM3, d1). Nenhum serviço externo (sem Qdrant, sem Postgres, sem Docker) no caminho padrão.
  O trabalho em segundo plano cede à pessoa: para quando ela usa a máquina ou a GPU, e respeita os limites do oomd.
  A exceção, com teto, é a reanálise de um arquivo salvo pelo índice de código ([`docs/CODIGO.md`](docs/CODIGO.md)
  §3), que é trabalho leve e roda com a pessoa ativa.
- **Rust em tudo o que é nosso.** `unsafe` só na fronteira FFI (extensão sqlite-vec), cada bloco com um comentário
  `SAFETY:`. O ajudante do índice de código isola a si mesmo pelos crates `landlock`, `seccompiler` e `rustix`, sem
  `pre_exec`. Desempenho é requisito: meça antes e depois e diga os números.
- **Identificadores em inglês; textos para pessoas em pt-BR** por `tr("English")` com a tradução no catálogo.
- **Testes de modelo usam o modelo real** (LFM3, LFM2.5-Embedding, d1 pelo llama.cpp), nunca um modelo falso; o que
  é determinístico vira teste de unidade de funções puras. **Testes nunca tocam a pasta pessoal real, o cofre real,
  os rastros reais, nem a GPU sem a variável que a liga** (`KALANGO_KNOW_GPU=1`). Dados de teste são sempre
  inventados (pessoas, e-mails, endereços, redes).
- **Design primeiro (FigCraft):** nenhuma tela existe em código antes de existir no Design System. Sem sombras;
  cantos 8 (janelas e painéis), 6 (cartões, chaves), 4 (controles); telas que se ajustam ao espaço; o grafo é uma
  tela nativa e fluida, não uma imagem.
- **Diga só o que rodou.** O que depende de modelo, de GPU ou de um cofre real não está verificado até rodar; a lista
  "Não verificado" do plano diz qual é qual.

## Construir e testar (quando houver código)

```sh
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# modelos reais na GPU (LFM3, LFM2.5-Embedding, d1 pelo llama-server): veja docs/PLANO.md, seção 13
KALANGO_KNOW_GPU=1 cargo test -p know-eval --test suite -- --ignored --nocapture
```

Trabalho pesado (compilar, indexar, avaliar) roda por `~/.local/bin/kalango-limitado`; o diretório de destino do
cargo é persistente e o `sccache` fica ligado. Nunca coloque bancos, modelos, cofres de teste ou imagens em
`/mnt/servidores`.
