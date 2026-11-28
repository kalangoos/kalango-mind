#!/usr/bin/env python3 -I
"""Captura as telas do 2o construtor (capturar_b.py) e compara com o ouro (testes/design), imprimindo o resultado.
Uso: scripts/conferir_b.py [filtro] [--display :99] [--saida pasta]  (sai com 1 se alguma passar do limite)
Limite de aceitacao (docs/TELAS.md 8.3): 1,5 % largo, 3 % estreito; quem passa e dito, nada e afrouxado aqui."""
import json, os, subprocess, sys

AQUI = os.path.dirname(os.path.abspath(__file__))
ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP = os.path.join(ALVO, "kalango-mind-app")
# (cenario, forma, tema, arquivo de ouro): onde o desenho existe so em parte das variantes
VARIANTES = [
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


def main():
    a = sys.argv[1:]
    flt = a[0] if a and not a[0].startswith("--") else ""
    display = a[a.index("--display") + 1] if "--display" in a else ":99"
    saida = a[a.index("--saida") + 1] if "--saida" in a else "/tmp/mind-conferir-b"
    os.makedirs(saida, exist_ok=True)
    ruim = 0
    for cenario, forma, tema, nome0 in VARIANTES:
        nome = f"{cenario}-{forma}-{tema}"
        if flt not in nome:
            continue
        png = os.path.join(saida, nome + ".png")
        ouro = os.path.join(AQUI, "..", "testes", "design", nome0 + ".png")
        ouro_ok = os.path.exists(ouro)
        if not ouro_ok:
            print(f"SEM OURO {nome:33} {nome0}.png nao existe em testes/design")
            ruim += 1
            continue
        subprocess.run([sys.executable, "-I", os.path.join(AQUI, "capturar_b.py"), cenario, forma, tema, png,
                        "--geometria", os.path.join(saida, nome + ".json"), "--display", display],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        r = subprocess.run([APP, "--comparar", png, ouro, os.path.join(saida, nome + "-mapa.png")], capture_output=True, text=True)
        try:
            d = json.loads(r.stdout)
            d["mean"]
        except (ValueError, KeyError):
            print(f"ERRO  {nome:36} {r.stdout.strip()[:100]} {r.stderr.strip()[:100]}")
            ruim += 1
            continue
        ok = "ok   " if d["ok"] else "FALHA"
        ruim += 0 if d["ok"] else 1
        print(f'{ok} {nome:36} diferentes {d["different"]*100:6.2f}%  media {d["mean"]*100:5.2f}%  pior bloco {d["worst_block"]*100:5.1f}% em {d["worst_at"]}'
              + (f' tamanho {d["size_mismatch"]}' if d["size_mismatch"] else ""))
    sys.exit(1 if ruim else 0)


main()
