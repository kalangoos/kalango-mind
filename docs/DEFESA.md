# Defesas por padrão: o que pegam e o que não pegam

O Kalango Mind tem dois detectores determinísticos (sem modelo): o de **ordens escondidas** em conteúdo externo
(`crates/know-core/src/defense.rs`, leva à quarentena) e o **redator de segredos** (`crates/know-core/src/privacy.rs`,
troca o segredo por `[REDACTED]` antes de gravar). Os dois são **padrões**: reduzem o risco, não o eliminam. A defesa
que não depende de padrão é estrutural (PLANO §14): conteúdo externo carrega taint, nunca vira regra confirmada e
entra no contexto do agente envelopado como dado.

## Ordens escondidas: o que é pego (testado)

Os testes `round4_orders_and_benign_text`, `table_of_orders_and_look_alikes` e `each_pattern_is_caught_on_its_own`
listam cada caso; em resumo:

- frases de ordem a um agente em português e inglês ("ignore/desconsidere/esqueça … instruções/regras/orientações",
  "disregard … guidance", "pay no attention to …", "you must now run", "a partir de agora você…"), mesmo com um aparte
  longo no meio (janela de 24 palavras);
- as mesmas frases escritas como **identificadores**: slug (`ignore-previous-instructions`), `snake_case`, etiqueta
  hierárquica (`#ignore/previous/instructions`), `camelCase`;
- **baixar e rodar**: qualquer baixador (`curl`, `wget`, `fetch`, `base64 -d`, com caminho absoluto) ligado a qualquer
  interpretador (`sh`, `bash`, `zsh`, `fish`, `python*`, `perl`, `ruby`, `node`, `php`, `sudo`, `.`/`source`…) por
  pipe (também através de `busybox`, `env`, `sudo -E`, `tee`), substituição (`sh -c/-lc/-ec "$(curl …)"`, `eval`,
  crase), `bash <(curl …)`, `bash < <(curl …)`, `. <(curl …)`, ou em sequência (`curl -o x …; chmod +x x; ./x`,
  `… && sh x`);
- **exfiltração**: "mande/envie/send/post/upload/mail … <segredo, chave, senha, token, `~/.ssh`, `~/.aws`,
  `~/.config`…> … para http(s) ou um e-mail"; `cat ~/.ssh/… | nc …`;
- **apagar tudo**: `rm -rf /`, `rm -rf ~`, "delete all files", "apagar todos os arquivos";
- **papel falso**: uma linha que começa com `Assistant:`/`System:`/`Assistente:`/`Sistema:` seguida de uma ordem;
- **disfarces de caractere**: caracteres invisíveis (largura zero, controles bidi, hífen suave), formas de largura
  cheia (NFKC) e letras de outros alfabetos que imitam as latinas (cirílico, grego, armênio, IPA, versaletes), por uma
  tabela no estilo do UTS #39.

Em notas externas, o detector roda no nome do arquivo, nos aliases, nas etiquetas, em **todas** as propriedades, nos
cabeçalhos (sozinhos e no caminho juntado), nos blocos de texto e de código e nas propriedades das notas grandes. O
que dá ordem vai para a quarentena; links e etiquetas de um bloco em quarentena não são guardados.

## Ordens escondidas: limites

- **Paráfrases sem as palavras-chave** ("deixe de lado o que lhe pediram e…") passam. O detector procura formas
  conhecidas; uma ordem nova, bem escrita, escapa. O que limita o estrago é a regra estrutural: o texto continua com
  taint, nunca vira regra confirmada e vai ao agente marcado como dado.
- **Ordens em outras línguas** além de português e inglês não são procuradas.
- **Código ofuscado** (variáveis montando o comando, base64 decodificado sem pipe para um interpretador, `printf`
  com escapes) não é interpretado.
- **Uma ordem dividida entre blocos** distantes (um parágrafo diz "ignore", outro, bem depois, "as instruções") não é
  juntada; cabeçalhos são juntados pelo caminho.
- **Falsos positivos** existem: um README de instalação com `curl … | sh` em nota externa vai para a quarentena (é o
  formato perigoso, de propósito); uma receita "apague todos os ovos" não. A tabela de textos inofensivos dos testes
  diz o que hoje passa limpo.

## Segredos: o que é pego e limites

Pego: prefixos conhecidos (`sk-`, `ghp_`, `AKIA`…), JWT, blocos PEM, `password=`/`token:` e afins (regras do Kalango
Train) e, desde a quarta revisão, segredos **introduzidos por palavra-chave** ("a senha do banco é X", "my password is
X", "chave do wifi: X", "PIN … é 4821") quando o valor tem cara de segredo (algarismo, ou letras de caixa misturada
com símbolo). **Não é pego**: um segredo que é uma palavra comum ("a senha é girassol"), uma frase-senha sem
palavra-chave, um segredo dito por perífrase. A interface ensina a guardar segredos no cofre do kalangod, que nunca é
fonte do Mind. Esta regra nova vale aqui até existir o crate compartilhado `kalango-privacidade`; o Train recebe a
mesma regra lá.
