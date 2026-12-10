#!/usr/bin/env python3 -I
"""Captura a janela do Kalango Mind contra um serviço de teste, em pastas temporárias (nunca o home real).

Uso: scripts/capturar.py <cenario> <largo|estreito> <escuro|claro> <saida.png> [--geometria saida.json] [--display :N]
Cenários: vazio, desligado (ninguém ouve), travado (ouve e não responde), erro (responde erro), dados, primeiro,
esquecer-previa, esquecer-confirmando, esquecer-esquecido, esquecer-indisponivel, esquecer-exportar (a tela Esquecer e
exportar, guiada por cliques de verdade do xdotool; "confirmando" segura a chamada `forget --yes` num intermediário).
O serviço é o `kalango-knowd` de verdade (vazio, dados) ou um soquete de mentira que só finge o ERRO e o silêncio
(sem modelo falso: não há modelo na P1). Mesmos tamanhos do ouro: largo 1640x930, estreito 480x860.
"""
import json, os, shutil, socket, subprocess, sys, tempfile, threading, time

ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP, KNOWD, CLI = (os.path.join(ALVO, n) for n in ("kalango-mind-app", "kalango-knowd", "kalango-mind"))
ERRO = "SQLITE_BUSY · ~/.local/share/kalango/conhecimento/conhecimento.db · pid 48211"

ALVO_ESQUECER = "cofre/Pessoas/Bruno Siqueira.md"
PASSOS = {
    "esquecer-previa": [("clique", "forget-entry"), ("tipo", ALVO_ESQUECER), ("tecla", "Return"), ("espera", 2.0)],
    "esquecer-confirmando": [("clique", "forget-entry"), ("tipo", ALVO_ESQUECER), ("tecla", "Return"), ("espera", 1.5),
                             ("clique", "btn-forget"), ("espera", 1.0)],
    "esquecer-esquecido": [("clique", "forget-entry"), ("tipo", ALVO_ESQUECER), ("tecla", "Return"), ("espera", 1.5),
                           ("clique", "btn-forget"), ("espera", 2.5)],
    "esquecer-indisponivel": [("clique", "tab-person"), ("espera", 1.0)],
    "esquecer-exportar": [("clique", "btn-export"), ("espera", 3.0)],
}
BUSCA = lambda texto: [("clique", "search-entry"), ("tipo", texto), ("espera", 3.0)]
PASSOS.update({
    "explorar-vazio": [("espera", 1.0)],
    "explorar": BUSCA("Orla"),
    "explorar-taint": BUSCA("atalhos"),
    "explorar-sem-resultado": BUSCA("zzqx"),
    "explorar-grafo": BUSCA("Orla") + [("clique", "tab-graph"), ("espera", 1.0)],
    "explorar-detalhe": BUSCA("Orla") + [("clique", "btn-detail"), ("espera", 2.0)],
    "explorar-fato": BUSCA("Orla") + [("clique", "assertion-0"), ("espera", 2.0)],
    "explorar-por-que": BUSCA("Orla") + [("clique", "btn-why"), ("espera", 2.0)],
    "explorar-esquecer": BUSCA("Orla") + [("clique", "btn-forget-node"), ("espera", 2.5)],
})


# Respostas de um serviço FUTURO (stand-in só na captura, nunca nos testes do app): o comando `vaults` do pedido C1 ainda
# não existe; as capturas "-standin" mostram como a tela fica quando ele existir. As evidências levam esse nome.
STANDIN = {
    "cofre-pausado-standin": {'"vaults"': [{"raiz": "~/Notas", "modo": "pasta_kalango", "estado": "pausado", "ultima_leitura": "02:00", "conflitos": 0}]},
    "cofre-conflito-standin": {'"vaults"': [{"raiz": "~/Notas", "modo": "pasta_kalango", "estado": "conflito", "ultima_leitura": "02:00", "conflitos": 3}]},
}

# cenario -> (secao, com_dados, passos, segurar)
CENARIOS = {
    "cofre-pausado-standin": ("vault", True, [("espera", 1.5)], None),
    "cofre-conflito-standin": ("vault", True, [("espera", 1.5)], None),
    "cofre-vazio": ("vault", False, [("espera", 1.0)], None),
    "cofre-importado": ("vault", True, [("espera", 1.5)], None),
    "cofre-em-dia": ("vault", True, [("clique", "btn-sync"), ("espera", 3.0)], None),
    "cofre-lendo": ("vault", True, [("clique", "btn-sync"), ("espera", 1.5)], '"sync"'),
    "ajustes": ("settings", True, [("espera", 2.0)], None),
    "ajustes-vazio": ("settings", False, [("espera", 2.0)], None),
    "revisao": ("review", True, [("espera", 2.0)], None),
    "revisao-vazia": ("review", False, [("espera", 2.0)], None),
    "quarentena": ("quarantine", True, [("espera", 2.0)], None),
    "linha-do-tempo": ("timeline", True, [("espera", 2.0)], None),
    "por-que": ("why", True, [("espera", 2.0)], None),
    "permissoes": ("permissions", True, [("espera", 2.0)], None),
    "contexto": ("context", True, [("espera", 2.0)], None),
    "navegar": ("review", True, [("clique", "nav-quarantine"), ("espera", 1.5), ("clique", "nav-context"), ("espera", 1.5), ("clique", "nav-permissions"), ("espera", 1.5), ("clique", "nav-timeline"), ("espera", 1.5)], None),
}

# as telas do 2o construtor entram no mesmo harness: passos, secao, dados e o pedaco de pedido que fica sem resposta
SECAO, SEM_DADOS, SEGURAR = {}, set(), {"esquecer-confirmando": '"--yes"'}
for _c, (_secao, _dados, _passos, _segurar) in CENARIOS.items():
    PASSOS[_c], SECAO[_c] = _passos, _secao
    if not _dados:
        SEM_DADOS.add(_c)
    if _segurar:
        SEGURAR[_c] = _segurar


def xdo(*a):
    subprocess.run(["xdotool", *a], check=False, env=ENV_X)


def janela():
    ids = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "Kalango Mind"], capture_output=True, text=True,
                         env=ENV_X).stdout.split()
    if not ids:
        return None
    g = subprocess.run(["xdotool", "getwindowgeometry", "--shell", ids[0]], capture_output=True, text=True, env=ENV_X).stdout
    d = dict(l.split("=") for l in g.split())
    return int(d["X"]), int(d["Y"])


def guiar(passos, geo_viva, parar):
    """Faz os passos com o mouse e o teclado de verdade (xdotool), lendo onde cada widget está."""
    def retangulo(nome):
        for _ in range(80):
            if parar.is_set():
                return None
            try:
                r = json.load(open(geo_viva)).get(nome)
                if r:
                    return r
            except (OSError, ValueError):
                pass
            time.sleep(0.25)
    time.sleep(4.5)
    for passo, arg in passos:
        if parar.is_set():
            return
        if passo == "espera":
            time.sleep(arg)
        elif passo == "tipo":
            xdo("type", "--delay", "30", arg)
        elif passo == "tecla":
            xdo("key", arg)
        elif passo == "clique":
            r, o = retangulo(arg), janela()
            if r and o:
                xdo("mousemove", str(int(o[0] + r["x"] + r["w"] / 2)), str(int(o[1] + r["y"] + r["h"] / 2)))
                time.sleep(0.15)
                xdo("click", "1")
            else:
                print(f"capturar: nao achei {arg}", file=sys.stderr)


ENV_X = dict(os.environ)


def main():
    a = sys.argv[1:]
    cenario, forma, tema, saida = a[0], a[1], a[2], os.path.abspath(a[3])
    geo = a[a.index("--geometria") + 1] if "--geometria" in a else None
    display = a[a.index("--display") + 1] if "--display" in a else os.environ.get("DISPLAY", ":0")
    base = tempfile.mkdtemp(prefix="mk", dir="/tmp")
    os.chmod(base, 0o700)
    run, data, state = (os.path.join(base, d) for d in ("r", "d", "s"))
    for d in (run, data, state):
        os.makedirs(d, mode=0o700)
    # o HOME e temporario: sem isto o fontconfig nao acharia a Inter e a JetBrains Mono do usuario e o texto sairia noutra fonte
    fontes = os.path.join(os.path.expanduser("~"), ".local", "share", "fonts")
    fc = os.path.join(base, "fonts.conf")
    open(fc, "w").write('<?xml version="1.0"?><fontconfig><include ignore_missing="yes">/etc/fonts/fonts.conf</include>'
                        f'<dir>{fontes}</dir><selectfont><rejectfont><glob>*/InterVariable*</glob></rejectfont></selectfont><cachedir>{os.path.expanduser("~/.cache/kalango-mind-capturas/fontconfig")}</cachedir></fontconfig>')
    # texto sem hinting (como o FigCraft desenha): larguras de letra sem arredondar ao pixel
    os.makedirs(os.path.join(base, ".config", "gtk-4.0"))
    open(os.path.join(base, ".config", "gtk-4.0", "settings.ini"), "w").write(
        "[Settings]\ngtk-xft-hinting=1\ngtk-xft-hintstyle=hintnone\ngtk-xft-antialias=1\ngtk-xft-rgba=none\ngtk-xft-dpi=98304\ngtk-hint-font-metrics=0\n")
    env = dict(os.environ, KALANGO_MIND_SEM_HINTING=os.environ.get("KALANGO_MIND_SEM_HINTING", "1"), FONTCONFIG_FILE=fc, XDG_RUNTIME_DIR=run, XDG_DATA_HOME=data, XDG_STATE_HOME=state, HOME=base,
               KALANGO_KNOWD_WATCH="0", KALANGO_KNOWD_IDLE_SECS="3600", KALANGO_MIND_NON_UNIQUE="1",
               KALANGO_MIND_KNOWD=KNOWD, DISPLAY=display, GSK_RENDERER=os.environ.get("GSK_RENDERER", "cairo"), GDK_SCALE="1",
               KALANGO_MIND_TAMANHO="1640x930" if forma == "largo" else "480x860",
               KALANGO_MIND_TEMA=tema, KALANGO_MIND_CAPTURA=saida, KALANGO_MIND_CAPTURA_MS="2500",
               KALANGO_MIND_TIMEOUT_MS="600", KALANGO_MIND_SONDA_S="3600", LANG="pt_BR.UTF-8", LANGUAGE="pt_BR")
    if geo:
        env["KALANGO_MIND_GEOMETRIA"] = os.path.abspath(geo)
    procs, stop = [], threading.Event()
    sock_dir = os.path.join(run, "kalango")
    os.makedirs(sock_dir, mode=0o700, exist_ok=True)
    sock_path = os.path.join(sock_dir, "know.sock")
    try:
        if cenario == "primeiro":
            # o que a tela de primeiro uso encontra: dados 100 % inventados, no HOME temporario
            env["KALANGO_MIND_PRIMEIRO_USO"] = "1"
            os.makedirs(os.path.join(base, "Notas", ".obsidian"))
            open(os.path.join(base, "Notas", ".obsidian", "app.json"), "w").write("{}")
            for i in range(1284):
                open(os.path.join(base, "Notas", f"nota-{i}.md"), "w").write("# Marina Duarte\nEm Orla, Maré Alta.\n")
            os.makedirs(os.path.join(base, "Documentos", "Cofre"))
            for i in range(212):
                open(os.path.join(base, "Documentos", "Cofre", f"n{i}.md"), "w").write("# Orla\n")
            os.makedirs(os.path.join(data, "kalango"))
            json.dump({"lembrancas": [{"id": i} for i in range(37)]}, open(os.path.join(data, "kalango", "memoria.json"), "w"))
        esquecer = cenario.startswith("esquecer-")
        guiado = cenario in PASSOS
        if cenario in ("vazio", "dados", "primeiro", "religa") or guiado:
            subprocess.run([CLI, "init", "--vault", os.path.join(base, "cofre")], env=env, check=True, stdout=subprocess.DEVNULL)
            if (cenario == "dados" or guiado) and cenario not in SEM_DADOS:
                corpus = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "testes", "corpus-cofre")
                subprocess.run([CLI, "vault", "import", corpus], env=env, check=True, stdout=subprocess.DEVNULL)
            if cenario == "religa":
                # o motor liga 4 s DEPOIS da janela abrir: so a sondagem periodica (1 s) pode tirar a faixa "motor parado"
                env["KALANGO_MIND_SONDA_S"] = "1"
                env["KALANGO_MIND_CAPTURA_MS"] = "14000"
                threading.Timer(4.0, lambda: procs.append(subprocess.Popen(
                    [KNOWD], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))).start()
            else:
                procs.append(subprocess.Popen([KNOWD], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            for _ in range(0 if cenario == "religa" else 50):
                if os.path.exists(sock_path):
                    break
                time.sleep(0.1)
            if SEGURAR.get(cenario) or cenario in STANDIN:
                # o serviço de verdade responde a tudo, menos ao `--yes`: esse fica sem resposta, e a tela mostra
                # "esquecendo…" de verdade (um soquete na frente, sem modelo falso)
                real = sock_path + ".real"
                os.rename(sock_path, real)
                srv = socket.socket(socket.AF_UNIX)
                srv.bind(sock_path)
                srv.listen(8)
                srv.settimeout(0.2)
                def atender(c):
                    dados = c.makefile("rb").readline()
                    if SEGURAR.get(cenario) and SEGURAR[cenario].encode() in dados:
                        stop.wait()
                        return
                    for trecho, resposta in STANDIN.get(cenario, {}).items():
                        # resposta de um servico FUTURO (so na captura, nunca nos testes do app)
                        if trecho.encode() in dados:
                            c.sendall((json.dumps({"ok": True, "out": json.dumps(resposta), "err": ""}) + "\n").encode())
                            c.close()
                            return
                    u = socket.socket(socket.AF_UNIX)
                    u.connect(real)
                    u.sendall(dados)
                    c.sendall(u.makefile("rb").readline())
                    c.close()
                def servir():
                    while not stop.is_set():
                        try:
                            c, _ = srv.accept()
                        except OSError:
                            continue
                        threading.Thread(target=atender, args=(c,), daemon=True).start()
                threading.Thread(target=servir, daemon=True).start()
        elif cenario in ("travado", "erro"):
            srv = socket.socket(socket.AF_UNIX)
            srv.bind(sock_path)
            srv.listen(8)
            srv.settimeout(0.2)
            def serve():
                while not stop.is_set():
                    try:
                        c, _ = srv.accept()
                    except OSError:
                        continue
                    if cenario == "erro":
                        c.recv(4096)
                        c.sendall((json.dumps({"ok": False, "out": "", "err": ERRO}) + "\n").encode())
                        c.close()
                    # "travado": segura a conexão aberta sem responder
            threading.Thread(target=serve, daemon=True).start()
        if guiado:
            geo_viva = os.path.join(base, "viva.json")
            env["KALANGO_MIND_GEOMETRIA_VIVA"] = geo_viva
            env["KALANGO_MIND_CAPTURA_MS"] = str(int((11 + sum(a for p, a in PASSOS[cenario] if p == "espera")) * 1000))
            ENV_X.update(DISPLAY=display)
            threading.Thread(target=guiar, args=(PASSOS[cenario], geo_viva, stop), daemon=True).start()
        secao = SECAO.get(cenario) or ("forget" if esquecer else None)
        r = subprocess.run([APP] + (["--section", secao] if secao else []), env=env, timeout=90)
        sys.exit(r.returncode)
    finally:
        stop.set()
        for p in procs:
            p.terminate()
        time.sleep(0.2)
        shutil.rmtree(base, ignore_errors=True)

main()
