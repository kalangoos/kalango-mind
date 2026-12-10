#!/usr/bin/env python3 -I
"""A sondagem periodica funciona sem clique: a janela abre com o motor parado, o motor liga 4 s depois e, sem ninguem
tocar em nada, a faixa "motor parado" some e entra o estado vazio (o objeto principal da janela segue vivo, os
callbacks fracos dele respondem). Falha se a captura final estiver mais perto do ouro "motor desligado" que do "vazio".
Uso: xvfb-run -a scripts/testar-sondagem.py  (precisa do app, do kalango-knowd e do kalango-mind compilados)"""
import json, os, subprocess, sys, tempfile

AQUI = os.path.dirname(os.path.abspath(__file__))
ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP = os.path.join(ALVO, "kalango-mind-app")
out = tempfile.mkdtemp(prefix="sond")
png = os.path.join(out, "religa.png")
subprocess.run([sys.executable, "-I", os.path.join(AQUI, "capturar.py"), "religa", "largo", "escuro", png,
                "--display", os.environ.get("DISPLAY", ":0")], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

def medir(ouro):
    r = subprocess.run([APP, "--comparar", png, os.path.join(AQUI, "..", "testes", "design", ouro + ".png"),
                        os.path.join(out, "m.png")], capture_output=True, text=True)
    return json.loads(r.stdout)["different"]

vazio, parado = medir("estado-vazio-largo"), medir("estado-motor-desligado-largo")
print(f"diferente do ouro vazio: {vazio*100:.2f}%  do ouro motor desligado: {parado*100:.2f}%")
sys.exit(0 if vazio < 0.03 and vazio < parado else 1)
