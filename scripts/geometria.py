#!/usr/bin/env python3 -I
"""Compara a geometria dos widgets nomeados (JSON do app) com a dos nos do ouro (JSON do FigCraft), ±1 px.
Uso: scripts/geometria.py <app.json> <ouro.json>   (os nomes do app ficam em MAPA; o app desenha dentro da borda de 1 px)"""
import json, sys

MAPA = {  # widget do app -> no do design (prefixo do nome)
    "rail": "Trilho", "nav-explorer": "Explorador", "nav-settings": "Ajustes", "search": "Buscar ou pedir", "kbd": "Atalho",
    "menu": "menu", "controls": "Controles da janela", "pagesel": "página", "banner": "aviso ·", "banner-icon": None,
    "state-area": "área do estado", "state": "estado", "state-icon": "ícone", "state-buttons": "linha",
    "btn-vault": "botão · Escolher o cofre", "btn-memory": "botão · Importar a Memória", "btn-retry": "botão · Tentar de novo",
    "btn-folder": "botão · Abrir a pasta", "btn-copy": "botão · Copiar o erro", "btn-start": "botão · Ligar o motor",
    "btn-log": "botão · Ver o registro", "error-detail": "detalhe",
}
app = json.load(open(sys.argv[1])); gold = json.load(open(sys.argv[2]))["nodes"]
worst = 0
for nome, alvo in MAPA.items():
    if alvo is None or nome not in app:
        continue
    g = next((n for n in gold if n["name"].startswith(alvo)), None)
    if not g:
        continue
    a = app[nome]
    ax, ay = a["x"] + 1, a["y"] + 1
    d = [round(ax - g["x"], 1), round(ay - g["y"], 1), round(a["w"] - g["w"], 1), round(a["h"] - g["h"], 1)]
    flag = "  " if max(abs(v) for v in d) <= 1 else "!!"
    worst = max(worst, max(abs(v) for v in d))
    print(f"{flag} {nome:14} dx {d[0]:5} dy {d[1]:5} dw {d[2]:5} dh {d[3]:5}")
sys.exit(1 if worst > 1 else 0)
