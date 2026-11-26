# Kalango Mente (nome provisório)

> **Estado real: este repositório só tem o plano.** Não há código, não há crates, nada compila e nada foi executado.
> O que existe é [`docs/PLANO.md`](docs/PLANO.md) (comparação das referências, arquitetura, modelo de ameaças,
> política de recursos, avaliação, fases), [`docs/OBSIDIAN.md`](docs/OBSIDIAN.md) (a especificação de
> compatibilidade com cofres do Obsidian) e um corpus de casos-limite de cofres em
> [`testes/corpus-cofre/`](testes/corpus-cofre/) (arquivos de dados inventados, ainda sem teste que os leia).
> Licença: GPL-3.0-or-later (`LICENSE`); inspirações e terceiros em `NOTICE`.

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
