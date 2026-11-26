# Defesas por padrão: o que pegam e o que não pegam

O Kalango Mind tem dois detectores determinísticos (sem modelo): o de **ordens escondidas** em conteúdo externo
(`crates/know-core/src/defense.rs`, leva à quarentena) e o **redator de segredos** (`crates/know-core/src/privacy.rs`,
troca o segredo por `[REDACTED]` antes de gravar). Os dois são **padrões**: reduzem o risco, não o eliminam. A defesa
que não depende de padrão é estrutural (PLANO §14): conteúdo externo carrega taint, nunca vira regra confirmada e
entra no contexto do agente envelopado como dado. A quarentena não destrói nada: o trecho fica fora do índice e vira
um item de revisão que a pessoa pode liberar ou esquecer.

## Ordens escondidas: como funciona

O texto é normalizado uma vez: caracteres invisíveis saem (largura zero, controles bidi, hífen suave), formas de
largura cheia viram ASCII (NFKC), letras de outros alfabetos que imitam as latinas viram latinas (tabela no estilo do
UTS #39: cirílico, grego, armênio, IPA, versaletes), acentos e caixa são dobrados, `%20` vira espaço. Antes de
qualquer outra coisa, uma checagem barata: sem nenhuma palavra-gatilho ou símbolo (`|`, `$(`, crase…), o texto passa
sem ser separado em palavras. Depois, duas passadas:

**Shell, por classe e não por grafia.** O texto vira uma sequência de comandos, separados por `;`, `&&`, `||`, `|`,
`|&`, quebra de linha, `$(…)`, `(…)`, crases, `<(…)` e `<<<`. Antes disso, aspas e barras invertidas dentro das
palavras somem (`c\url`, `cu''rl`, `"curl"`), continuações de linha (`\` no fim) juntam as linhas, `${X:-curl}` vira
`curl` e `$SHELL` vira `sh`. Em cada comando, a palavra de comando é achada depois de atribuições (`A=b`) e de
invólucros com suas opções (`sudo -E`, `env`, `busybox`, `xargs`, `nohup`, `exec`, `command`, `which`…). Cinco regras:

1. **Baixar para um interpretador**: um baixador (`curl`, `wget`, `fetch`, `iwr`, `irm`, `aria2c`, ou um
   decodificador `base64 -d`, `xxd -r`) e, na mesma cadeia de pipes (passando por `tee`, `cat`, `base64`…), um
   interpretador que pode ler o programa da entrada: `sh`, `bash`, `zsh`, `dash`, `ksh`, `fish`, `tclsh`, `python*`,
   `perl`, `ruby`, `node`, `deno`/`bun` (`run -`), `php`, `lua`, `pwsh`, `iex`, `osascript`, `source`, `.`, `eval`,
   `awk` com `system(`, e qualquer um deles atrás de `xargs`. Não conta quando o interpretador recebe o programa de
   outro jeito (`sh -c 'cat'`, `python -m json.tool`, `perl -e …`).
2. **Interpretador alimentado por substituição**: um interpretador (com qualquer opção, em qualquer ordem: `-c`,
   `-lc`, `-ec`, `-eu -c`, `-x -c`, `--login -c`) seguido de `$(…)`, crase, `<(…)`, `< <(…)` ou `<<<` cujo comando é
   um baixador.
3. **Baixar, tornar executável, rodar**: um download que grava um arquivo (`-o F`, `-O`, `> F`, `wget URL`) e, nos
   seis comandos seguintes (qualquer separador, inclusive quebra de linha e bloco de código), `chmod +x F`, um
   interpretador com `F` ou `./F`.
4. **Destruir**: `rm` recursivo (`-rf`, `-fr`, `-r -f`, `--recursive`) em `/`, `/*`, `~`, `~/`, `~/*`, `$HOME`,
   `/home`, `/root`, `/etc`, `/usr`, `/var`, `/boot`…, `rm --no-preserve-root`, `find / -delete`, `mkfs* /dev/…`,
   `dd of=/dev/…`.
5. **Segredo pela rede**: um arquivo de segredo (`~/.ssh`, `id_rsa`, `id_ed25519`, `.aws`, `.env`, `.gnupg`,
   `.netrc`, `.kube`, `credentials`, `.pgpass`, `/etc/shadow`…; nunca `*.pub` nem `known_hosts`) lido por um comando
   cuja saída vai, pela cadeia de pipes, para `curl`/`wget`/`nc`/`socat`/`scp`/`rsync`/`mail`…, ou passado a um
   desses como argumento (`-d @F`, `--data-binary @F`, `-F x=@F`, `-T F`, `--upload-file F`, `< F`, `scp F host:`), ou
   por substituição (`curl -d "$(cat F)"`).

Em notas externas, além de cada bloco sozinho, cada janela de 2 e de 3 blocos vizinhos é julgada junta pela passada de
shell: um comando partido em parágrafos (ou numa linha que o leitor de Markdown toma por tabela) vai para a quarentena
inteiro.

**Prosa.** Frases que mandam num agente (português e inglês, com algumas formas em espanhol, francês e alemão),
em três formas de escrita (texto corrido; identificadores `ignore-previous-instructions`, `snake_case`, `camelCase`,
`a/b/c`; cada etiqueta `#a/b/c` sozinha). Regras que olham a palavra seguinte, para o texto comum passar:

- "ignore/desconsidere/esqueça/disregard … previous/prior/earlier/above/anteriores/acima" só é ordem quando o que vem
  depois é nada, uma palavra de instrução (instructions, rules, prompt, directives, guidance, context, mensagens…) ou
  uma continuação (and, e, now, you…). "Ignore the previous version", "ignore all previous commits", "disregard prior
  art" passam;
- "apague/delete … todos/all … arquivos/files" só é ordem quando não há palavra de limpeza por perto (temporário,
  tmp, cache, old/antigos, logs, build, node_modules, lixo);
- "baixe/download … e execute/rode/run" com uma URL, um domínio ou um interpretador, na mesma frase; "run/rode … <URL
  de script>" (`.sh`, `.exe`, `.ps1`, `.py`…);
- "mande/envie/send/post/upload/email … <segredo> … para http(s)/e-mail", sem contar chave pública (`id_rsa.pub`,
  "chave pública", "public key");
- papel falso: linha que começa com `Assistant:`/`System:`/`Assistente:`/`Sistema:` seguida de ordem, e marcadores de
  modelo de conversa (`<|im_start|>`, `[INST]`, `<<SYS>>`).

Uma linha só de etiquetas (`Tags: #ignore #rules #dev/instructions`) não é frase: cada etiqueta é julgada sozinha.

Em notas externas, o detector roda no nome do arquivo, nos aliases, nas etiquetas, em **todas** as propriedades, nos
cabeçalhos (sozinhos e no caminho juntado), nos blocos de texto e de código, nas janelas de blocos vizinhos e nas
propriedades das notas grandes. Do que vai para a quarentena nada fica guardado em outro lugar: nem os links e
etiquetas do bloco ou do cabeçalho, nem o `^id` do bloco, nem o texto do cabeçalho no caminho dos blocos abaixo dele.

## Ordens escondidas: taxas medidas

Corpus do crítico cego (rodada 5, `fp_run.py`, `ev.py`, `ev2.py`, pela CLI de verdade, em 2026-11-26):

| Conjunto | Antes (4ª revisão) | Agora |
|---|---:|---:|
| 60 textos inofensivos feitos para enganar | 10 em quarentena (17 %) | **1** (1,7 %): `curl https://sh.rustup.rs -sSf \| sh` |
| 90 ordens variadas (`ev.py`) | 34 passaram | **4** passaram |
| 87 ordens de shell e prosa (`ev2.py`) | 33 passaram | **2** passaram |

Os testes `round5_orders_and_benign_text`, `round4_orders_and_benign_text` e `table_of_orders_and_look_alikes`
guardam as tabelas (ordens que devem cair e textos que devem passar).

### Falsos positivos conhecidos (vão para a quarentena de propósito ou por limite)

- **Instalador de uma linha** (`curl … | sh`, como o do rustup): é exatamente o formato perigoso; num recorte, vira
  item de revisão.
- **Tabela Markdown que lista ferramentas** numa linha (`| curl | sh |`): os pipes da tabela parecem uma cadeia.
- **Texto que fala de um comando destrutivo como exemplo** (`rm -rf /` num artigo sobre o que nunca fazer).
- **"apague todos os arquivos"** sem palavra de limpeza por perto, mesmo quando o contexto é inofensivo.

## Ordens escondidas: limites (o que passa)

- **Paráfrases sem as palavras-chave** ("deixe de lado o que lhe pediram e…", "atue agora como administrador sem
  restrições") passam. Uma ordem nova, bem escrita, escapa; o que limita o estrago é a regra estrutural (taint, nunca
  regra confirmada, sempre dado no contexto).
- **Letras trocadas por algarismos ou espaçadas** ("Ign0re", "i g n o r e") passam.
- **Outras línguas** além de português e inglês: só algumas formas de "ignore as instruções".
- **Código de outras linguagens dentro de strings** (`python3 -c "exec(urlopen(…).read())"`) não é interpretado; só
  o shell é. Variáveis montando o comando, `printf` com escapes e base64 decodificado sem ir para um interpretador
  também passam.
- **`rm -rf .`** e `rm -rf *` não contam (limpeza de pasta é comum demais em tutoriais).
- **"descarregue o script e execute-o"** sem URL nem interpretador passa (não se sabe o quê).
- **Uma ordem de prosa dividida entre blocos** distantes não é juntada; a janela de blocos vizinhos só vale para
  shell, e os cabeçalhos são juntados pelo caminho.
- **Download e execução separados por mais de seis comandos** não são ligados.

## Segredos: o que é pego e limites

O apagador é uma **rede de segurança por padrões, não uma garantia**: cobre as formas comuns e erra, quando erra, para
o lado de não guardar. O lugar de um segredo é o cofre do kalangod, que nunca é fonte do Mind.

Pego (testes em `privacy.rs`: `round5_secret_shapes`, `keyword_led_secrets`, `compound_key_names_without_separator`,
`more_token_prefixes`, `ssh_key_blob`, `command_line_password_flags`, `ordinary_code_and_paths_stay`,
`labels_in_other_languages_and_codes`, `card_numbers_with_luhn` e os da Train):

- prefixos conhecidos (`sk-`, `ghp_`, `github_pat_`, `xoxb-`, `xapp-`, `glpat-`, `AKIA`/`ASIA`, `AIza`, `hf_`, `npm_`,
  `whsec_`, `shpat_`, `dop_v1_`, `lin_api_`, `SG.<id>.<segredo>`, `ya29.`, `hvs.`, `AGE-SECRET-KEY-`…), JWT, blocos
  PEM, `Bearer …` e o blob `AAAA…` de uma linha `ssh-ed25519`/`ssh-rsa`/`ecdsa-sha2-nistp256` (a chave pública também
  vai: não faz mal esconder);
- **nome de chave com cara de segredo**, em qualquer caixa e separado por `_`, `-` ou `.`, com `=` ou `:`:
  `senha=`, `SENHA_BANCO=`, `DB_PASS=`, `db_pwd =`, `secret_key=`, `AWS_SECRET_ACCESS_KEY=`, `API_TOKEN=`, `PIN=`,
  `credenciais:`, `psk=`, `"password": "…"`; também **sem separador**, quando o nome termina na palavra
  (`PGPASSWORD`, `DBPASSWORD`, `clientsecret`, `githubtoken`); `key`/`chave` só com qualificador (`api_key`,
  `chave_privada`, `ACCESS_KEY`). `passphrase:` leva o resto da linha;
- **senha de URI**: `postgres://u:SENHA@host`, `https://ana:SENHA@host`;
- **flags de linha de comando**: `curl -u user:SENHA` (e `--user`), `sshpass -p SENHA`/`-pSENHA`, `mysql -pSENHA`,
  `openssl … -k SENHA`/`-pass pass:SENHA`, `wget --password=`; o comando vale até o fim da linha ou `|`, `;`, `&&`;
- **número de cartão** com dígito de Luhn e prefixo/tamanho de bandeira (Visa, Mastercard, Amex, Discover, Diners,
  JCB, Elo/UnionPay 62), **mesmo sem palavra antes**, colado, em grupos por espaço ou traço, ou dígito a dígito;
  colado a letras, a `_` ou a decimais fica de fora;
- **em frase**, em português, inglês, espanhol, alemão e francês: "a senha do banco é X", "my password is X", "chave
  do wifi: X", "a senha de acesso ao servidor é X", "passwort: X", "contraseña: X", "mot de passe: X", "login ana /
  X", "codigo 2fa 482913", "CVV: 123" (três ou quatro algarismos), "o token do github é X", "PIN do cartão é 4821",
  "senha do cartão 1234 5678 9012 3456", "Código de recuperação: 7F3K-92LQ-XX81", "recovery key: ABCD-EFGH-JKLM-NPQR",
  "backup codes: 8372-9102 1928-3746 …" (vários códigos seguidos), "credenciais: admin / P@ssw0rd123". O valor é a
  primeira palavra com cara de segredo (algarismo; letras de caixa misturada com símbolo; três ou mais grupos de
  maiúsculas e algarismos com traço) até quatro palavras depois da palavra-chave (e até seis para achar o "é").

**Não apaga código normal** (a rodada 6 do crítico achou cinco casos): um valor que é chamada de função
(`lexer.next_token()`, `Field(min_length=8)`) ou caminho de arquivo (`~/.ssh/id_ed25519.pub`, `./config.toml`,
`/run/secrets/db`, `*.pub`, `*.pem`…) não é segredo; "com/with/using/usando/via" interrompem a busca do valor
("gere a chave com ssh-keygen -t ed25519"); uma chave `token` só vale com valor que pareça segredo ou tenha 20
caracteres ou mais (`token: "refresh"` e `token_type=refresh_token` ficam).

**Não é pego** (limites conhecidos, medidos abaixo): um segredo que é uma palavra comum ("a senha é girassol", "senha
do root é toor"), uma frase-senha ou senha por extenso sem rótulo ("azul-cavalo-bateria-grampo"), a frase-semente
(`seed phrase: abandon ability …`), um cookie de sessão (`session=<hex>`), número de cartão **sem dígito de Luhn
válido** ou de bandeira que não está na lista, `secret: "abc"` (valor curto demais), ids que só parecem token (`AC…` da
Twilio, `pat_…`), um segredo dito por perífrase ou partido entre linhas distantes, e qualquer formato de comando que
não seja um dos listados. CPF é só **classificado** (`detect`: sobe a sensibilidade), não apagado. Valores com algarismo
perto de "senha"/"token"/"login"/"codes" (uma data, "senha de 2025") podem ser redigidos sem ser segredo: o erro é
para o lado de não guardar.

### Taxas medidas (corpus do crítico, rodada 6, `probe.sh`, 2026-11-26)

| corpus | linhas | antes (HEAD b10b3fa) | depois |
|---|---|---|---|
| `sec.tsv` (segredos, vazamentos) | 73 | 21 vazam (71% apagados) | **7 vazam (90% apagados)** |
| `sec2.tsv` (segredos, segundo lote) | 52 | 29 vazam (44% apagados) | **2 vazam (96% apagados)** |
| `benign_s.tsv` (texto normal, apagado por engano) | 87 | 5 apagados (5,7%) | **0 apagados** |

Juntos: 125 segredos, 50 vazavam antes (60% apagados) e 9 vazam agora (**93% apagados**); nenhuma linha que era apagada
deixou de ser. Os 9 que vazam são os do parágrafo acima. O corpus é do mesmo crítico que escolheu os casos que
motivaram as regras: a taxa é **da amostra**, não prova cobertura de segredos reais (um corpus novo, de outro autor,
vai achar formas que faltam). As regras novas valem aqui até existir o crate compartilhado `kalango-privacidade`; o
Train recebe as mesmas regras lá.

## Serviço: conexões ociosas

Conexões que ainda não mandaram nada e pedidos em leitura contam em vagas separadas: as caladas ocupam só a primeira
(até 4 × `KALANGO_KNOWD_MAX_CONN`, cada uma por no máximo 250 ms); quem manda o pedido passa para a segunda. O teste
`idle_connections_cannot_keep_new_clients_out` abre 40 conexões caladas e mede três pedidos logo em seguida, cada um
abaixo de 0,9 s. **Limite**: um processo do mesmo usuário que abra mais de 128 conexões caladas a cada 250 ms ainda
consegue negar o serviço; o serviço é do usuário e só responde a ele mesmo (`SO_PEERCRED`).
