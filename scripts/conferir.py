#!/usr/bin/env python3 -I
"""Captura cada tela contra o serviço de teste e compara com o ouro (testes/design), imprimindo o resultado.
Uso: scripts/conferir.py [filtro] [--display :99] [--saida pasta]  (sai com 1 se alguma passar do limite)"""
import json, os, subprocess, sys

AQUI = os.path.dirname(os.path.abspath(__file__))
ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP = os.path.join(ALVO, "kalango-mind-app")
# (cenario, ouro) por forma e tema; "travado" e o motor que nao responde (design: "Estado · motor desligado")
TELAS = [("vazio", "estado-vazio"), ("travado", "estado-motor-desligado"), ("erro", "estado-erro")]
FORMAS = [("largo", "largo"), ("estreito", "estreito-480")]
TEMAS = [("escuro", ""), ("claro", "claro-")]

def main():
    a = sys.argv[1:]
    flt = a[0] if a and not a[0].startswith("--") else ""
    display = a[a.index("--display") + 1] if "--display" in a else ":99"
    saida = a[a.index("--saida") + 1] if "--saida" in a else "/tmp/mind-conferir"
    os.makedirs(saida, exist_ok=True)
    ruim = 0
    for cenario, base in TELAS:
        for forma, sufixo in FORMAS:
            for tema, meio in TEMAS:
                nome = base + "-" + meio + sufixo
                if flt not in nome:
                    continue
                png = os.path.join(saida, nome + ".png")
                ouro = os.path.join(AQUI, "..", "testes", "design", nome + ".png")
                subprocess.run([sys.executable, "-I", os.path.join(AQUI, "capturar.py"), cenario, forma, tema, png,
                                "--geometria", os.path.join(saida, nome + ".json"), "--display", display],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
                r = subprocess.run([APP, "--comparar", png, ouro, os.path.join(saida, nome + "-mapa.png")], capture_output=True, text=True)
                d = json.loads(r.stdout)
                ok = "ok   " if d["ok"] else "FALHA"
                ruim += 0 if d["ok"] else 1
                print(f'{ok} {nome:48} diferentes {d["different"]*100:5.2f}%  pior bloco {d["worst_block"]*100:5.1f}% em {d["worst_at"]}'
                      + (f' tamanho {d["size_mismatch"]}' if d["size_mismatch"] else ""))
    sys.exit(1 if ruim else 0)

main()
