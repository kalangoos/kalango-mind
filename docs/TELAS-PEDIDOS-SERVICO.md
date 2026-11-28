# Pedidos do app ao serviço (trilha S)

O app do Kalango Mind é cliente fino: só mostra o que o `kalango-knowd` responde. Onde o P1 **não** oferece o dado, a
tela mostra o estado vazio verdadeiro ou omite o controle, e o pedido fica aqui, com o formato que a tela espera.
Nada abaixo foi inventado no app. Cada item diz o que a tela faz **hoje** e o que passa a fazer quando o serviço
entregar.

Formato atual lido (testado contra o serviço real em `crates/know-app/src/service_tests.rs`):

- `search <texto> --limit N --json` → `{"entidades":[{entity_id,name,kind}], "trechos":[{unit_id, document_path,
  block_ref, title, snippet, score, provenance, taint_kinds[], in_facts, ranking}]}`
- `show <alvo> --json` → uma de três formas: nota (`caminho, tipo, procedencia, taint[], marcas[], entidade,
  afirmacoes[]`), entidade (`id, nome, tipo, aliases[], afirmacoes[]`), afirmação (`id, texto, estado, confianca,
  taint[], evidencias[]`, evidências só como `caminho#^bloco`).

## Explorador (busca, lista, inspetor)

1. **Listar sem texto.** `search ""` devolve vazio. A tela começa em "Busque para começar" porque não há como listar
   os nós recentes. Pedido: `list [--kind K] [--status S] [--limit N] [--after CURSOR]`, ordenado por atualização,
   no mesmo formato de `entidades`/`trechos` (ou um array único `itens` com `tipo_do_item`).
2. **Filtros de tipo, estado, fonte, tempo e escopo.** Hoje a tela só avisa, em uma linha, que eles aparecem quando
   o serviço os oferecer. Pedido: `search ... --kind pessoa,projeto --status hypothesis,fact --source vault:own,external:web
   --since 2026-11-01 --scope Trabalho`, com os valores aceitos listados por `facets --json`
   (`{"tipos":[{"valor","contagem"}], "estados":[...], "fontes":[...], "escopos":[...]}`).
3. **Paginação.** A tela pede 20 e, quando vêm 20, diz que o serviço não pagina. Pedido: `--offset N` ou cursor, e
   `total` na resposta (`{"total": 14, ...}`) para o "Resultados · 14".
4. **Destaque do trecho.** O `snippet` marca o termo com `[colchetes]`, que se confunde com os colchetes das notas.
   Pedido: `destaques: [[inicio, fim], ...]` (deslocamentos em caracteres do `snippet`) em cada trecho.
5. **Trecho sem arquivo.** Um trecho sem `document_path` (memória, quarentena) aparece na lista mas não abre.
   Pedido: `show unit:<unit_id>` (e `forget unit:<id>`), ou `alvo` pronto para `show` em cada trecho e entidade.
6. **Resumo do nó.** `show` não traz resumo. Hoje a tela mostra a afirmação (texto) ou, para entidade e nota,
   apenas a lista de afirmações. Pedido: `resumo` (texto curto) em entidade e nota, com `resumo_origem`
   (`modelo` ou `pessoa`) para o selo "gerado pelo modelo · hipótese" do desenho.
7. **Taint da entidade.** Só a nota e a afirmação trazem `taint`; a entidade herda por união das afirmações, que a
   tela calcula. Pedido: `taint[]` e `procedencia[]` já agregados na entidade.

## Detalhe do fato

8. **Evidência completa.** Hoje cada evidência é só `caminho#^bloco`. O desenho mostra trecho literal, SHA-256,
   procedência própria, peso e taint por evidência. Pedido em `afirmacoes[].evidencias[]`:
   `{"ref":"caminho#^bloco","trecho":"…","sha256":"…","procedencia":"vault:own|trace|external:mail","peso":0.8,
   "taint":["mail"],"capturado_em":"2026-11-18T16:05:00-03:00","atalho_hash":"…"}`.
9. **Validade no tempo.** O serviço guarda versões (PLANO), mas o `show` não as devolve. A tela diz "o serviço ainda
   não informa". Pedido: `validade: {"mundo":{"de":"…","ate":null}, "registro":{"de":"…","ate":null}}` e
   `versoes[]` (`{id, de, ate, texto, motivo}`).
10. **Conta da confiança.** A tela mostra o número do serviço e diz que a conta não aparece. Pedido:
    `confianca_conta: {"prior":…, "fontes":[{"ref","prior","suporte","decaimento","peso"}], "independentes":0.945,
    "contradicao":…, "formula":"…"}`.
11. **Relações do fato.** O desenho lista sujeito, substitui, contradiz e deriva. Pedido: `relacoes: [{"tipo":
    "sujeito|substitui|contradiz|deriva", "id", "texto", "estado", "confianca", "taint"}]`.
12. **Quem lê este fato.** O desenho mostra, por agente, se pode ler. Pedido: `leitores: [{"agente","acesso":
    "le|sem_acesso"}]` respeitando o escopo de quem pergunta.
13. **Quem confirmou.** `estado: confirmed` vem sem a pessoa e a data. Pedido: `confirmado_por`, `confirmado_em`.
14. **Fonte da nota com taint.** O desenho mostra endereço, data de captura e SHA-256 da fonte de uma nota da web.
    Pedido: `fonte: {"endereco","capturado_em","sha256"}` na nota; e o trecho em quarentena ligado ao nó
    (`quarentena: [{"id","trecho"}]`).
15. **Confirmar com token.** O app não oferece "Confirmar" no Explorador nem no detalhe: confirmar é o fluxo da fila
    de revisão (com o token da seção 6 do TELAS). Quando a fila existir, o `show` deve dizer `pode_confirmar: false`
    para qualquer coisa com taint, e o app mostra o botão só quando for verdadeiro.
