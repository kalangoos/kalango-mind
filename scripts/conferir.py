#!/usr/bin/env python3 -I
"""Captura cada tela contra o serviço de teste e compara com o ouro (testes/design), imprimindo o resultado.
Uso: scripts/conferir.py [filtro] [--display :99] [--saida pasta]  (sai com 1 se alguma passar do limite)"""
import json, os, subprocess, sys

AQUI = os.path.dirname(os.path.abspath(__file__))
ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP = os.path.join(ALVO, "kalango-mind-app")
# (cenario, ouro-base, formas) com os arquivos de ouro que existem em testes/design; "travado" e o motor que nao
# responde (design: "Estado · motor desligado"). Nome do ouro = base + "-" + ("claro-" se claro) + sufixo da forma.
ESTADOS = [("vazio", "estado-vazio"), ("travado", "estado-motor-desligado"), ("erro", "estado-erro")]
FORMAS = [("largo", "largo"), ("estreito", "estreito-480")]
TEMAS = [("escuro", ""), ("claro", "claro-")]
# (cenario, forma, tema, arquivo de ouro): onde o desenho existe so em parte das variantes
OUTROS = [
    ("primeiro", "largo", "escuro", "primeiro-uso-largo"),
    ("primeiro", "estreito", "escuro", "primeiro-uso-estreito-480"),
    ("esquecer-previa", "largo", "escuro", "esquecer-e-exportar-largo"),
    ("esquecer-previa", "largo", "claro", "esquecer-e-exportar-claro-largo"),
    ("esquecer-previa", "estreito", "escuro", "esquecer-estreito-480"),
    # o desenho do Explorador e do Detalhe mostra o grafo e dados de exemplo (Orla, Maré Alta) que este app nao tem:
    # os numeros abaixo medem so o que as duas telas tem em comum, nao sao um alvo de 1,5 %
    ("explorar", "largo", "escuro", "explorador-largo"),
    ("explorar", "largo", "claro", "explorador-claro-largo"),
    ("explorar", "estreito", "escuro", "explorador-estreito-480"),
    ("explorar", "estreito", "claro", "explorador-claro-estreito-480"),
    ("explorar-taint", "largo", "escuro", "explorador-no-com-taint-largo"),
    ("explorar-taint", "estreito", "escuro", "explorador-no-com-taint-estreito-480"),
    ("explorar-fato", "largo", "escuro", "detalhe-do-fato-largo"),
    ("explorar-fato", "largo", "claro", "detalhe-do-fato-claro-largo"),
    ("explorar-fato", "estreito", "escuro", "detalhe-do-fato-estreito-480"),
    ("explorar-fato", "estreito", "claro", "detalhe-do-fato-claro-estreito-480"),
]

# regioes do ouro (x, y, largura, altura, relativas a janela) para as quais o P1 nao tem o dado: ficam fora da comparacao
MASCARAS = {
    # o grafo e a faixa de filtros (o grafo e a fatia V6; filtros o servico nao oferece)
    "explorador-largo": [(357, 49, 902, 870)], "explorador-claro-largo": [(357, 49, 902, 870)],
    "explorador-no-com-taint-largo": [(357, 49, 902, 870)],
    "explorador-estreito-480": [(11, 91, 458, 508)], "explorador-claro-estreito-480": [(11, 91, 458, 508)],
    "explorador-no-com-taint-estreito-480": [(11, 91, 458, 508)],
    # esquecer: o desenho mostra "Uma pessoa" com a cascata de Tiago Ramos; o P1 nao esquece pessoa (so item), entao
    # o corpo da coluna principal fica fora e a comparacao mede o cabecalho, o seletor e o painel de exportar
    "esquecer-e-exportar-largo": [(79, 118, 1176, 810)], "esquecer-e-exportar-claro-largo": [(79, 118, 1176, 810)],
    # detalhe: validade e estado com a conta, relacoes, conta da confianca e quem le (o servico nao devolve)
    "detalhe-do-fato-largo": [(79, 180, 1174, 220), (79, 595, 1174, 257), (1269, 340, 360, 417)],
    "detalhe-do-fato-claro-largo": [(79, 180, 1174, 220), (79, 595, 1174, 257), (1269, 340, 360, 417)],
    "detalhe-do-fato-estreito-480": [(13, 415, 454, 204), (13, 907, 454, 208)],
    "detalhe-do-fato-claro-estreito-480": [(13, 415, 454, 204), (13, 907, 454, 208)],
}

OUTROS_B = [
    ("cofre-importado", "largo", "escuro", "sincronizacao-do-cofre-largo"),
    ("cofre-importado", "largo", "claro", "sincronizacao-do-cofre-claro-largo"),
    ("cofre-importado", "estreito", "escuro", "sincronizacao-do-cofre-estreito-480"),
    ("cofre-em-dia", "largo", "escuro", "sincronizacao-do-cofre-largo"),
    ("cofre-lendo", "largo", "escuro", "sincronizacao-do-cofre-largo"),
    ("cofre-pausado-standin", "largo", "escuro", "sincronizacao-do-cofre-largo"),
    ("cofre-conflito-standin", "largo", "escuro", "sincronizacao-do-cofre-largo"),
    ("ajustes", "largo", "escuro", "ajustes-largo"),
    ("ajustes", "largo", "claro", "ajustes-claro-largo"),
    ("ajustes", "estreito", "escuro", "ajustes-estreito-480"),
    ("revisao", "largo", "escuro", "fila-de-revisao-largo"),
    ("revisao", "largo", "claro", "fila-de-revisao-claro-largo"),
    ("revisao", "estreito", "escuro", "fila-de-revisao-estreito-480"),
    ("quarentena", "largo", "escuro", "quarentena-largo"),
    ("quarentena", "estreito", "escuro", "quarentena-estreito-480"),
    ("linha-do-tempo", "largo", "escuro", "linha-do-tempo-de-um-fato-largo"),
    ("linha-do-tempo", "largo", "claro", "linha-do-tempo-de-um-fato-claro-largo"),
    ("linha-do-tempo", "estreito", "escuro", "linha-do-tempo-de-um-fato-estreito-480"),
    ("por-que", "largo", "escuro", "por-que-voce-acredita-nisso-largo"),
    ("por-que", "largo", "claro", "por-que-voce-acredita-nisso-claro-largo"),
    ("por-que", "estreito", "escuro", "por-que-passo-2-de-3-estreito-480"),
    ("permissoes", "largo", "escuro", "permissoes-por-agente-largo"),
    ("permissoes", "largo", "claro", "permissoes-por-agente-claro-largo"),
    ("permissoes", "estreito", "escuro", "permissoes-por-agente-estreito-480"),
    ("contexto", "largo", "escuro", "inspetor-de-contexto-largo"),
    ("contexto", "largo", "claro", "inspetor-de-contexto-claro-largo"),
    ("contexto", "estreito", "escuro", "inspetor-de-contexto-estreito-480"),
]


# telas do 2o construtor: o corpo mostra dados de exemplo do desenho (modelos carregados, trilhas, retencao, filas, agentes)
# que o servico nao devolve (as telas dizem "chega com P2" etc.), entao so o cabecalho da pagina, a barra e o trilho sao
# comparados; o resto fica fora: ver a lista abaixo e os pedidos em docs/TELAS-PEDIDOS-SERVICO.md
CORPO_LARGO = [(65, 112, 1574, 818)]
CORPO_ESTREITO = [(1, 130, 478, 729)]
for _, _forma, _, _ouro in OUTROS_B:
    MASCARAS.setdefault(_ouro, CORPO_ESTREITO if "estreito" in _forma else CORPO_LARGO)

def variantes():
    for cenario, base in ESTADOS:
        for forma, sufixo in FORMAS:
            for tema, meio in TEMAS:
                yield cenario, forma, tema, base + "-" + meio + sufixo
    yield from OUTROS
    yield from OUTROS_B

def main():
    a = sys.argv[1:]
    flt = a[0] if a and not a[0].startswith("--") else ""
    display = a[a.index("--display") + 1] if "--display" in a else os.environ.get("DISPLAY", ":99")
    saida = a[a.index("--saida") + 1] if "--saida" in a else os.path.expanduser("~/.cache/mind-app/evidencias/conferir")
    os.makedirs(saida, exist_ok=True)
    ruim = 0
    for cenario, forma, tema, nome0 in variantes():
        nome = f"{cenario}-{forma}-{tema}"
        if flt not in nome:
            continue
        png = os.path.join(saida, nome + ".png")
        ouro = os.path.join(AQUI, "..", "testes", "design", nome0 + ".png")
        subprocess.run([sys.executable, "-I", os.path.join(AQUI, "capturar.py"), cenario, forma, tema, png,
                        "--geometria", os.path.join(saida, nome + ".json"), "--display", display],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        mascaras = [",".join(map(str, m)) for m in MASCARAS.get(nome0, [])]
        r = subprocess.run([APP, "--comparar", png, ouro, os.path.join(saida, nome + "-mapa.png"), *mascaras], capture_output=True, text=True)
        d = json.loads(r.stdout)
        # o mesmo com raio 4: quanto da diferenca e so deriva de largura de letra entre o Pango e o FigCraft
        r4 = json.loads(subprocess.run([APP, "--comparar", png, ouro, os.path.join(saida, nome + "-mapa4.png"), *mascaras],
                                       capture_output=True, text=True, env=dict(os.environ, KALANGO_MIND_RAIO="4")).stdout)
        ok = "ok   " if d["ok"] else "FALHA"
        ruim += 0 if d["ok"] else 1
        print(f'{ok} {nome:36} diferentes {d["different"]*100:6.2f}%  media {d["mean"]*100:5.2f}%  pior bloco {d["worst_block"]*100:5.1f}% em {d["worst_at"]}  | raio 4: {r4["different"]*100:5.2f}% bloco {r4["worst_block"]*100:5.1f}%'
              + (f' tamanho {d["size_mismatch"]}' if d["size_mismatch"] else ""))
    sys.exit(1 if ruim else 0)

main()
