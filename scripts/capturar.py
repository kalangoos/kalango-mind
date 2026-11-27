#!/usr/bin/env python3 -I
"""Captura a janela do Kalango Mind contra um serviço de teste, em pastas temporárias (nunca o home real).

Uso: scripts/capturar.py <cenario> <largo|estreito> <escuro|claro> <saida.png> [--geometria saida.json] [--display :N]
Cenários: vazio, desligado (ninguém ouve), travado (ouve e não responde), erro (responde erro), dados.
O serviço é o `kalango-knowd` de verdade (vazio, dados) ou um soquete de mentira que só finge o ERRO e o silêncio
(sem modelo falso: não há modelo na P1). Mesmos tamanhos do ouro: largo 1640x930, estreito 480x860.
"""
import json, os, shutil, socket, subprocess, sys, tempfile, threading, time

ALVO = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/kalango-targets/kalango-mind-app")) + "/debug"
APP, KNOWD, CLI = (os.path.join(ALVO, n) for n in ("kalango-mind-app", "kalango-knowd", "kalango-mind"))
ERRO = "SQLITE_BUSY · ~/.local/share/kalango/conhecimento/conhecimento.db · pid 48211"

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
    env = dict(os.environ, XDG_RUNTIME_DIR=run, XDG_DATA_HOME=data, XDG_STATE_HOME=state, HOME=base,
               KALANGO_KNOWD_WATCH="0", KALANGO_KNOWD_IDLE_SECS="3600", KALANGO_MIND_NON_UNIQUE="1",
               KALANGO_MIND_KNOWD=KNOWD, DISPLAY=display, GSK_RENDERER="cairo", GDK_SCALE="1",
               KALANGO_MIND_TAMANHO="1640x930" if forma == "largo" else "480x860",
               KALANGO_MIND_TEMA=tema, KALANGO_MIND_CAPTURA=saida, KALANGO_MIND_CAPTURA_MS="1800",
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
            for i in range(24):
                open(os.path.join(base, "Notas", f"nota-{i}.md"), "w").write("# Marina Duarte\nEm Orla, Maré Alta.\n")
            os.makedirs(os.path.join(base, "Documentos", "Cofre"))
            for i in range(9):
                open(os.path.join(base, "Documentos", "Cofre", f"n{i}.md"), "w").write("# Orla\n")
            os.makedirs(os.path.join(data, "kalango"))
            json.dump({"lembrancas": [{"id": i} for i in range(37)]}, open(os.path.join(data, "kalango", "memoria.json"), "w"))
        if cenario in ("vazio", "dados", "primeiro"):
            subprocess.run([CLI, "init", "--vault", os.path.join(base, "cofre")], env=env, check=True, stdout=subprocess.DEVNULL)
            if cenario == "dados":
                corpus = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "testes", "corpus-cofre")
                subprocess.run([CLI, "vault", "import", corpus], env=env, check=True, stdout=subprocess.DEVNULL)
            procs.append(subprocess.Popen([KNOWD], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            for _ in range(50):
                if os.path.exists(sock_path):
                    break
                time.sleep(0.1)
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
        r = subprocess.run([APP], env=env, timeout=60)
        sys.exit(r.returncode)
    finally:
        stop.set()
        for p in procs:
            p.terminate()
        time.sleep(0.2)
        shutil.rmtree(base, ignore_errors=True)

main()
