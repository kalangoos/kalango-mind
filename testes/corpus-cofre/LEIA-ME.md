# Corpus de casos-limite de cofres

Dados de teste do `know-vault` (ainda sem código que os leia). Tudo é inventado: pessoas, projetos, endereços,
páginas. A especificação é [`docs/OBSIDIAN.md`](../../docs/OBSIDIAN.md), seção 10.

- `cofre/`: um cofre do Obsidian com os casos (links difíceis, etiquetas, propriedades tipadas, YAML com âncoras,
  frontmatter sem fechamento, CRLF, BOM, NFD, ISO-8859-1, código, comentários, callouts, recorte da web envenenado,
  cópia de conflito, marcadores de merge, nota gerada editada, nota gerada de outra instalação, Excalidraw, Canvas).
- `esperado.json`: o que a análise deve achar em cada arquivo, os casos gerados pelo teste e os invariantes.
- `fusao/`: trios `base.md` / `nossa.md` / `deles.md` com `esperado.md` e `esperado.json` da fusão em três vias.

Os bytes importam (o `.gitattributes` desliga a conversão de fim de linha aqui). Não edite estes arquivos num editor
que normalize Unicode ou fins de linha. O campo `conferido_no_obsidian` só passa a `true` depois de abrir o cofre num
Obsidian real e conferir as expectativas marcadas `nao_conferido`. Essa conferência não foi feita: a P1 foi fechada
sem ela por decisão do mantenedor (16/12, `docs/PLANO.md`, seção 18), e o campo segue `false`.
