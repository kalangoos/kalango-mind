#!/usr/bin/env python3 -I
"""Exporta os ouros (goldens) das telas do Kalango Mind do KalangoOS-DesignSystem.figcraft.

So le o arquivo de design (nunca o edita): `figcraft-cli convert` gera o JSON, `figcraft-cli export --node` o PNG 1x
da JANELA de cada quadro (sem papel de parede, barra superior nem dock). Para cada variante escreve em
testes/design/<variante>.png e <variante>.json (geometria dos nos nomeados, relativa a janela, e cor de preenchimento)
e o manifesto testes/design/manifesto.json com o SHA-256 do .figcraft de origem.

Uso: scripts/exportar-ouros.py <arquivo.figcraft> [filtro-de-nome]
"""
import hashlib, json, os, re, subprocess, sys, tempfile, unicodedata

src = sys.argv[1]
flt = sys.argv[2] if len(sys.argv) > 2 else ""
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "testes", "design")
os.makedirs(out, exist_ok=True)

def slug(s):
    s = unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode()
    s = s.replace("Mind", "").replace("(480 px)", "480")
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")

def hexcolor(f):
    c = f["color"]
    r, g, b = (round(c[k] * 255) for k in "rgb")
    a = c.get("a", 1.0) * f.get("opacity", 1.0)
    return "#%02X%02X%02X" % (r, g, b) + ("" if a >= 0.999 else "%02X" % round(a * 255))

tmp = tempfile.mkdtemp(prefix="mind-ouros-")
js = os.path.join(tmp, "ds.json")
subprocess.run(["figcraft-cli", "convert", src, js], check=True)
d = json.load(open(js))
N = d["nodes"]
page = [p for p in d["pages"] if "Kalango Mind" in (p["name"] if isinstance(p, dict) else str(N[str(p)]["name"]))]
page_id = page[0]["id"] if isinstance(page[0], dict) else page[0]
frames = [N[str(c)] for c in N[str(page_id)]["children"]]
skip = ("Componentes", "Ícone", "Movimento", "Integração", "logo", "Princípios", "Fluxo")
sha = hashlib.sha256(open(src, "rb").read()).hexdigest()
manifest = {"figcraft_sha256": sha, "scale": 1, "variants": {}}

def walk(i, ox, oy, acc, depth=0):
    n = N[str(i)]
    t = n.get("transform", [1, 0, 0, 1, 0, 0])
    x, y = ox + t[4], oy + t[5]
    fl = [f for f in (n.get("fills") or []) if f.get("visible", True) and f.get("type") == "solid"]
    rec = {"name": n.get("name"), "type": n["type"], "x": round(x, 2), "y": round(y, 2),
           "w": round(n.get("width", 0), 2), "h": round(n.get("height", 0), 2)}
    if fl:
        rec["fill"] = hexcolor(fl[0])
    if n["type"] == "text":
        rec["text"] = n.get("characters", "")
    acc.append(rec)
    for c in n.get("children", []):
        walk(c, x, y, acc, depth + 1)

for f in frames:
    nm = f.get("name", "")
    if f.get("type") != "frame" or not nm.startswith("Mind ·") or any(s in nm for s in skip) or flt not in nm:
        continue
    win = f
    for c in f.get("children", []):
        # a janela larga e o no "Janela · ..."; no quadro estreito o proprio quadro (480 x 860, com a borda) e a janela
        if str(N[str(c)].get("name", "")).startswith("Janela ·"):
            win = N[str(c)]
    key = slug(nm)
    png = os.path.join(out, key + ".png")
    subprocess.run(["figcraft-cli", "export", src, "--node", str(win["id"]), "-o", png, "--scale", "1"], check=True)
    acc = []
    # geometria relativa a janela: o no da janela e a origem
    walk(win["id"], -win["transform"][4], -win["transform"][5], acc)
    json.dump({"variant": nm, "window_id": win["id"], "w": win["width"], "h": win["height"], "nodes": acc},
              open(os.path.join(out, key + ".json"), "w"), ensure_ascii=False, indent=0)
    manifest["variants"][key] = {"frame": nm, "frame_id": f["id"], "window_id": win["id"], "w": win["width"], "h": win["height"]}
    print(key, int(win["width"]), int(win["height"]), len(acc), "nos")

old = {}
mp = os.path.join(out, "manifesto.json")
if os.path.exists(mp):
    old = json.load(open(mp)).get("variants", {})
old.update(manifest["variants"])
manifest["variants"] = dict(sorted(old.items()))
json.dump(manifest, open(mp, "w"), ensure_ascii=False, indent=1)
