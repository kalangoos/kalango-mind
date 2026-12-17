#!/usr/bin/env -S python3 -I
"""Exporta os ouros (goldens) das telas do Kalango Mind do KalangoOS-DesignSystem.figcraft.

So le o arquivo de design (nunca o edita): `figcraft-cli convert` gera o JSON, `figcraft-cli export --node` o PNG 1x
da JANELA de cada quadro (sem papel de parede, barra superior nem dock). Para cada variante escreve em
testes/design/<variante>.png e <variante>.json (geometria dos nos nomeados, relativa a janela, e cor de preenchimento)
e o manifesto testes/design/manifesto.json com o SHA-256 do .figcraft de origem.

Precisa do figcraft-cli 0.20 ou mais novo: o FigCraft 0.20 salva num formato que as versoes antigas nao abrem
("missing field `network`"). Usa `$FIGCRAFT_CLI` quando dado; senao o primeiro figcraft-cli 0.20+ do PATH ou de
/usr/bin. No JSON do 0.20 as camadas de dentro das instancias sao espelhos (`mirror`): guardam so o que mudaram
(`overrides`) e o resto vem da camada de origem (`source`), e o tipo e o conteudo de um texto ou de uma instancia
ficam em `kind`. O script resolve cada camada pela cadeia de origens antes de ler tipo, tamanho, cor e texto.

Uso: scripts/exportar-ouros.py <arquivo.figcraft> [filtro-de-nome] [--paralelo N]
"""
import concurrent.futures, hashlib, json, os, re, shutil, subprocess, sys, tempfile, unicodedata

args = [a for a in sys.argv[1:]]
jobs = 2
if "--paralelo" in args:
    i = args.index("--paralelo")
    jobs = max(1, int(args[i + 1]))
    del args[i:i + 2]
if not args:
    sys.exit(__doc__)
src = args[0]
flt = args[1] if len(args) > 1 else ""
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "testes", "design")
os.makedirs(out, exist_ok=True)


def version(cli):
    try:
        v = subprocess.run([cli, "--version"], capture_output=True, text=True, timeout=30).stdout
    except OSError:
        return None
    m = re.search(r"(\d+)\.(\d+)\.(\d+)", v)
    return tuple(int(x) for x in m.groups()) if m else None


def figcraft_cli():
    """O figcraft-cli que le o formato do FigCraft 0.20."""
    if os.environ.get("FIGCRAFT_CLI"):
        return os.environ["FIGCRAFT_CLI"]
    seen = []
    for d in os.environ.get("PATH", "").split(os.pathsep) + ["/usr/bin"]:
        c = os.path.join(d, "figcraft-cli")
        if c in seen or not os.access(c, os.X_OK):
            continue
        seen.append(c)
        if (version(c) or (0,)) >= (0, 20, 0):
            return c
    sys.exit("nenhum figcraft-cli 0.20 ou mais novo (" + ", ".join(seen) + "): de o caminho em FIGCRAFT_CLI")


CLI = figcraft_cli()


def slug(s):
    s = unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode()
    # "estreito (480 px)" -> "estreito-480", "media (1024 px)" -> "media-1024"
    s = re.sub(r"\((\d+) px\)", r"\1", s.replace("Mind", ""))
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")


def hexcolor(f):
    c = f["color"]
    r, g, b = (round(c[k] * 255) for k in "rgb")
    a = c.get("a", 1.0) * f.get("opacity", 1.0)
    return "#%02X%02X%02X" % (r, g, b) + ("" if a >= 0.999 else "%02X" % round(a * 255))


tmp = tempfile.mkdtemp(prefix="mind-ouros-")
js = os.path.join(tmp, "ds.json")
subprocess.run([CLI, "convert", src, js], check=True)
d = json.load(open(js))
shutil.rmtree(tmp, ignore_errors=True)
N = d["nodes"]


def node(i):
    return N[str(i)]


def prop(n, key, default=None):
    """`key` da camada, ou da origem de um espelho (a cadeia toda); o tipo e o texto tambem de `kind`."""
    seen = 0
    while True:
        if key in n:
            return n[key]
        kind = n.get("kind")
        if isinstance(kind, dict) and key in kind and key in ("type", "characters"):
            return kind[key]
        if not n.get("mirror") or "source" not in n or seen > 64:
            return default
        n = node(n["source"])
        seen += 1


def children(n):
    # um espelho tem os proprios filhos (espelhos dos da origem); uma folha nao tem
    return prop(n, "children", []) or []


page = [p for p in d["pages"] if "Kalango Mind" in (p["name"] if isinstance(p, dict) else str(node(p)["name"]))]
page_id = page[0]["id"] if isinstance(page[0], dict) else page[0]
frames = [node(c) for c in children(node(page_id))]
skip = ("Componentes", "Ícone", "Movimento", "Integração", "logo", "Princípios", "Fluxo")
sha = hashlib.sha256(open(src, "rb").read()).hexdigest()
manifest = {"figcraft_sha256": sha, "scale": 1, "variants": {}}


def walk(i, ox, oy, acc):
    n = node(i)
    t = prop(n, "transform", [1, 0, 0, 1, 0, 0])
    x, y = ox + t[4], oy + t[5]
    kind = prop(n, "type")
    fl = [f for f in (prop(n, "fills") or []) if f.get("visible", True) and f.get("type") == "solid"]
    rec = {"name": prop(n, "name"), "type": kind, "x": round(x, 2), "y": round(y, 2),
           "w": round(prop(n, "width", 0), 2), "h": round(prop(n, "height", 0), 2)}
    if fl:
        rec["fill"] = hexcolor(fl[0])
    if kind == "text":
        rec["text"] = prop(n, "characters", "")
    acc.append(rec)
    for c in children(n):
        walk(c, x, y, acc)


todo = []
for f in frames:
    nm = prop(f, "name", "")
    if prop(f, "type") != "frame" or not nm.startswith("Mind ·") or any(s in nm for s in skip) or flt not in nm:
        continue
    win = f
    for c in children(f):
        # a janela larga e o no "Janela · ..."; nos quadros de 1024 e de 480 px o proprio quadro (com a borda) e a janela
        if str(prop(node(c), "name", "")).startswith("Janela ·"):
            win = node(c)
    todo.append((nm, f, win))


def export(item):
    nm, f, win = item
    key = slug(nm)
    png = os.path.join(out, key + ".png")
    r = subprocess.run([CLI, "export", src, "--node", str(win["id"]), "-o", png, "--scale", "1"],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"{nm}: figcraft-cli export falhou:\n{r.stderr}")
    acc = []
    # geometria relativa a janela: o no da janela e a origem
    t = prop(win, "transform", [1, 0, 0, 1, 0, 0])
    walk(win["id"], -t[4], -t[5], acc)
    w, h = prop(win, "width"), prop(win, "height")
    json.dump({"variant": nm, "window_id": win["id"], "w": w, "h": h, "nodes": acc},
              open(os.path.join(out, key + ".json"), "w"), ensure_ascii=False, indent=0)
    print(key, int(w), int(h), len(acc), "nos", flush=True)
    return key, {"frame": nm, "frame_id": f["id"], "window_id": win["id"], "w": w, "h": h}


with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
    for key, v in pool.map(export, todo):
        manifest["variants"][key] = v

old = {}
mp = os.path.join(out, "manifesto.json")
if os.path.exists(mp):
    old = json.load(open(mp)).get("variants", {})
old.update(manifest["variants"])
manifest["variants"] = dict(sorted(old.items()))
json.dump(manifest, open(mp, "w"), ensure_ascii=False, indent=1)
