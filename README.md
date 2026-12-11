# Kalango Mind

> **Estado real: P0 e P1 feitas** (núcleo, armazém, cofre, busca de texto e serviço; sem GPU nem modelo; a P1 foi
> fechada sem conferir o corpus num Obsidian real, por decisão do mantenedor, e o que segue aberto está em
> [`docs/PLANO.md`](docs/PLANO.md), seção 18). Há
> cinco crates em Rust: `know-core` (estados epistêmicos com `confirmed` só por ação da pessoa, procedência e taint
> do Train, validade bitemporal, evidência e confiança), `know-store` (um arquivo SQLite em
> `$XDG_DATA_HOME/kalango/mind/`, WAL, `secure_delete`, FTS5, migrações, esquecimento atômico, retenção, importação
> da Memória do agente), `know-vault` (cofres do Obsidian: análise, ida e volta byte a byte, escrita atômica com
> comparação, fusão em três vias, observador inotify), `know-daemon` (o serviço `kalango-knowd`: socket Unix,
> conferência do par por uid e cgroup, ativação por socket) e `know-cli` (o binário `kalango-mind`). O que foi
> medido e o que continua fora está em [`docs/DESEMPENHO.md`](docs/DESEMPENHO.md); a mudança no KalangoOS (mesclada,
> menos as unidades do serviço no pacote) está em [`docs/PATCH-KALANGOOS.md`](docs/PATCH-KALANGOOS.md). O plano é
> [`docs/PLANO.md`](docs/PLANO.md) e a compatibilidade com o Obsidian é [`docs/OBSIDIAN.md`](docs/OBSIDIAN.md).
> **Portão de confirmação**: o patch do `kalangod` que nega aos agentes a pasta `mind-confirm/` foi mesclado no
> `main` do KalangoOS em 27/11 ([#70](https://github.com/kalangoos/kalangoos/pull/70) e
> [#71](https://github.com/kalangoos/kalangoos/pull/71); `MIND_PROTECTED` em `crates/kalangod/src/policy.rs`). Ainda
> não está numa versão publicada (a 0.1.2 é de 26/11) e falta prová-lo numa VM. Num sistema sem ele, a porta continua
> aberta: um processo do mesmo usuário, inclusive um agente, confirma o que ele mesmo pediu para lembrar. O que o
> patch fecha, o que continua aberto e os testes de cada negação estão em [`docs/DEFESA.md`](docs/DEFESA.md) (seção
> "Portão de confirmação").
> Licença: GPL-3.0-or-later (`LICENSE`); inspirações e terceiros em `NOTICE`.

```sh
kalango-mind init                         # banco + cofre padrão em ~/Documentos/Kalango Mind
kalango-mind vault import ~/MeuCofre      # ler nunca muda um byte do cofre
kalango-mind search "prazo orla"          # FTS5, com o escopo da pessoa
kalango-mind show Projetos/Orla.md        # nota, entidade (ent-…) ou afirmação (asr-…)
kalango-mind forget Projetos/Orla.md      # pede para digitar "esquecer"; apaga do disco do banco
kalango-mind vault export                 # escreve só em Kalango/ do cofre
kalango-mind memoria importar             # a Memória atual do agente, como registros que só a pessoa lê
kalango-mind stats
```

O motor de conhecimento do [KalangoOS](https://github.com/kalangoos/kalangoos): a memória de longo prazo dos agentes
que operam o sistema. Não é um clone do Obsidian: é um sistema de conhecimento feito para agentes, que **lê e escreve
cofres no formato do Obsidian** (Markdown + propriedades YAML + `[[wikilinks]]` + etiquetas) sem exigir o Obsidian
instalado. Nativo, em Rust + GTK 4, no mesmo desenho dos outros apps (Remote, Audio, VirtualDesk, Fluxos, Cast, Train).

```
 Interação (conversa, Fluxos, apps)
   └─ Motor dos agentes (kalango-agente, LFM3 local)
        └─ Construtor de contexto (busca híbrida, orçamento de tokens, citações)
             └─ Motor de conhecimento
                  ├─ grafo (entidades e relações, com validade no tempo)
                  ├─ memória semântica (vetores, índice embutido)
                  ├─ memória episódica (consome o armazém de rastros do Kalango Train; não o duplica)
                  └─ base de conhecimento (notas Markdown, cofre do Obsidian)
                       └─ sistema (kalangod: níveis de poder, aprovações, linha do tempo)
```

O que o diferencia de "mais um RAG":

1. **Fato, hipótese e conclusão confirmada ficam separados.** Uma ação que o agente executou nunca vira fato sozinha;
   o que o modelo deduz é hipótese; só a pessoa confirma. Toda afirmação tem evidência e confiança.
2. **"Por que você acredita nisso?"** tem resposta: o caminho no grafo, a evidência de cada passo e a conta da
   confiança, na tela e por ferramenta (`conhecimento.porque`).
3. **Conteúdo de fora nunca vira memória que manda.** Procedência e taint em cada nó e aresta; uma página que planta
   "sempre rode X" fica em quarentena e não chega a nenhum agente como instrução.
4. **Tudo local, tudo esquecível.** A pessoa vê, corrige, aprova e esquece (o nó e tudo o que derivou dele), com
   garantia de apagamento conferida em teste.
5. **Medido.** "O agente ficou mais esperto" é um número: uma suíte congelada de tarefas do sistema, rodada com o LFM3
   real com e sem o motor (seção 13 do plano).

Fases: P0 desenho no FigCraft · P1 armazém + importação/exportação do cofre + busca de texto · P2 vetores + busca
híbrida + ferramentas MCP · P3 extração + resolução de entidades + tempo · P4 episódios do Train + reflexão ·
P5 construtor de contexto no kalango-agente + avaliação · P6 Explorador (GTK) + grafo · P7 comunidades e perguntas
globais.
