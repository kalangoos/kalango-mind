#!/usr/bin/env python3 -I
"""Captura das telas do 2o construtor (cofre, ajustes, cascas honestas), contra o serviço de verdade em pastas temporárias.

Uso: scripts/capturar_b.py <cenario> <largo|estreito> <escuro|claro> <saida.png> [--geometria saida.json] [--display :N]
Cenarios: veja CENARIOS abaixo: (secao, dados, passos, segurar). "dados" importa o corpus de teste; "segurar" e um pedaco
de pedido que um intermediario nao responde (o estado "lendo" de verdade). Mesmos tamanhos do ouro: largo 1640x930, estreito 480x860.
"""
import json, os, shutil, socket, subprocess, sys, tempfile, threading, time

ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP, KNOWD, CLI = (os.path.join(ALVO, n) for n in ("kalango-mind-app", "kalango-knowd", "kalango-mind"))
ERRO = "SQLITE_BUSY · ~/.local/share/kalango/conhecimento/conhecimento.db · pid 48211"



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


def main():
    a = sys.argv[1:]
    cenario, forma, tema, saida = a[0], a[1], a[2], os.path.abspath(a[3])
    geo = a[a.index("--geometria") + 1] if "--geometria" in a else None
    display = a[a.index("--display") + 1] if "--display" in a else os.environ.get("DISPLAY", ":0")
    secao, dados, passos, segurar = CENARIOS[cenario]
    base = tempfile.mkdtemp(prefix="mk", dir="/tmp")
    os.chmod(base, 0o700)
    run, data, state = (os.path.join(base, d) for d in ("r", "d", "s"))
    for d in (run, data, state):
        os.makedirs(d, mode=0o700)
    # HOME temporario com as fontes do usuario (a Inter e a JetBrains Mono) e texto sem hinting, como o FigCraft desenha
    fontes = os.path.join(os.path.expanduser("~"), ".local", "share", "fonts")
    fc = os.path.join(base, "fonts.conf")
    open(fc, "w").write('<?xml version="1.0"?><fontconfig><include ignore_missing="yes">/etc/fonts/fonts.conf</include>'
                        f'<dir>{fontes}</dir><selectfont><rejectfont><glob>*/InterVariable*</glob></rejectfont></selectfont><cachedir>{os.path.expanduser("~/.cache/kalango-mind-capturas/fontconfig")}</cachedir></fontconfig>')
    os.makedirs(os.path.join(base, ".config", "gtk-4.0"))
    open(os.path.join(base, ".config", "gtk-4.0", "settings.ini"), "w").write(
        "[Settings]\ngtk-xft-hinting=1\ngtk-xft-hintstyle=hintnone\ngtk-xft-antialias=1\ngtk-xft-rgba=none\ngtk-xft-dpi=98304\ngtk-hint-font-metrics=0\n")
    espera = sum(a for p, a in passos if p == "espera")
    env = dict(os.environ, KALANGO_MIND_SEM_HINTING="1", FONTCONFIG_FILE=fc, XDG_RUNTIME_DIR=run, XDG_DATA_HOME=data, XDG_STATE_HOME=state, HOME=base,
               KALANGO_KNOWD_WATCH="0", KALANGO_KNOWD_IDLE_SECS="3600", KALANGO_MIND_NON_UNIQUE="1",
               KALANGO_MIND_KNOWD=KNOWD, DISPLAY=display, GSK_RENDERER="cairo", GDK_SCALE="1",
               KALANGO_MIND_TAMANHO="1640x930" if forma == "largo" else "480x860",
               KALANGO_MIND_TEMA=tema, KALANGO_MIND_CAPTURA=saida, KALANGO_MIND_CAPTURA_MS=str(int((11 + espera) * 1000)),
               KALANGO_MIND_TIMEOUT_MS="600", KALANGO_MIND_SONDA_S="3600", LANG="pt_BR.UTF-8", LANGUAGE="pt_BR")
    if geo:
        env["KALANGO_MIND_GEOMETRIA"] = os.path.abspath(geo)
    procs, stop = [], threading.Event()
    sock_dir = os.path.join(run, "kalango")
    os.makedirs(sock_dir, mode=0o700, exist_ok=True)
    sock_path = os.path.join(sock_dir, "know.sock")
    try:
        subprocess.run([CLI, "init", "--vault", os.path.join(base, "cofre")], env=env, check=True, stdout=subprocess.DEVNULL)
        if dados:
            corpus = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "testes", "corpus-cofre")
            subprocess.run([CLI, "vault", "import", corpus], env=env, check=True, stdout=subprocess.DEVNULL)
        procs.append(subprocess.Popen([KNOWD], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        for _ in range(50):
            if os.path.exists(sock_path):
                break
            time.sleep(0.1)
        if segurar or cenario in STANDIN:
            # o servico de verdade responde a tudo, menos ao pedido que contem o texto de `segurar`: esse fica sem resposta
            real = sock_path + ".real"
            os.rename(sock_path, real)
            srv = socket.socket(socket.AF_UNIX)
            srv.bind(sock_path)
            srv.listen(8)
            srv.settimeout(0.2)

            def atender(c):
                pedido = c.makefile("rb").readline()
                if segurar and segurar.encode() in pedido:
                    stop.wait()
                    return
                for trecho, dado in STANDIN.get(cenario, {}).items():
                    if trecho.encode() in pedido:
                        c.sendall((json.dumps({"ok": True, "out": json.dumps(dado), "err": ""}) + "\n").encode())
                        c.close()
                        return
                u = socket.socket(socket.AF_UNIX)
                u.connect(real)
                u.sendall(pedido)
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
        geo_viva = os.path.join(base, "viva.json")
        env["KALANGO_MIND_GEOMETRIA_VIVA"] = geo_viva
        ENV_X.update(DISPLAY=display)
        threading.Thread(target=guiar, args=(passos, geo_viva, stop), daemon=True).start()
        r = subprocess.run([APP, "--section", secao], env=env, timeout=90)
        sys.exit(r.returncode)
    finally:
        stop.set()
        for p in procs:
            p.terminate()
        time.sleep(0.2)
        shutil.rmtree(base, ignore_errors=True)


main()
