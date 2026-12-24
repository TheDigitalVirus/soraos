"""Mesa do SORAOS: o portão. Código comum, sem IA.

Roda os gates, anota toda rodada (as que falham também) e diz o que falta para um commit.

  python3 .claude/mesa/mesa.py estado
  python3 .claude/mesa/mesa.py portao          (roda o que falta; para no primeiro vermelho)
  python3 .claude/mesa/mesa.py portao aarch64  (roda só esse, uma vez)
  python3 .claude/mesa/mesa.py rodar -- cargo xtask test --arch x86_64 --append "test=sched:: utest=nenhum"
  python3 .claude/mesa/mesa.py copia
  python3 .claude/mesa/mesa.py placar
  python3 .claude/mesa/mesa.py veredito aceito|rejeitado --nota "..."     (só o agent cetico)
  python3 .claude/mesa/mesa.py assinar --motivo "..."                     (só você)
"""

import argparse
import csv
import datetime
import filecmp
import os
import pathlib
import platform
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import tomllib

RAIZ = pathlib.Path(__file__).resolve().parents[2]
CONFIG = pathlib.Path(__file__).resolve().with_name("config.toml")
DOCS = RAIZ / "docs" / "mesa"
SAIDA = RAIZ / "target" / "mesa"
CACHE = pathlib.Path(os.environ.get("XDG_CACHE_HOME") or pathlib.Path.home() / ".cache") / "soraos-mesa"

RODADAS = ["quando", "onde", "commit", "arvore", "portao", "resultado", "segundos", "testes", "falha", "comando", "log"]
VEREDITOS = ["quando", "commit", "arvore", "veredito", "nota"]
ASSINATURAS = ["quando", "commit", "arvore", "motivo"]

CONTAGEM = re.compile(r"\b\w+-[KU]?TEST: PASS \((\d+)/(\d+)\)")
# Em ordem de utilidade: a linha que diz qual teste falhou vale mais que a do pânico, que vem antes no log.
FALHAS = [re.compile(r, re.M) for r in (
    r"\butest FAIL.*", r"\b\w+-[KU]?TEST: FAIL.*", r".*KERNEL PANIC.*", r"^error(?:\[E\d+\])?:.*", r".*\bTIMEOUT\b.*")]


class Erro(Exception):
    pass


def config():
    return tomllib.loads(CONFIG.read_text(encoding="utf-8"))


# ---- git --------------------------------------------------------------------------------------


def git(*args, env=None, ok=True):
    r = subprocess.run(["git", *args], cwd=RAIZ, env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if ok and r.returncode != 0:
        raise Erro(f"git {' '.join(args[:2])}: {r.stderr.strip()}")
    return r.stdout.strip()


def arvore(origem="pasta"):
    """Id (tree do git) do código em `origem`: "pasta", "indice" ou uma revisão. O que está em `ignorar` fica
    de fora e nem é lido: em `docs/` pode haver uma referência enorme."""
    ignorar = config()["ignorar"]
    with tempfile.TemporaryDirectory(prefix="mesa-") as d:
        indice = os.path.join(d, "index")
        env = dict(os.environ, GIT_INDEX_FILE=indice, GIT_LITERAL_PATHSPECS="1")
        real = pathlib.Path(git("rev-parse", "--absolute-git-dir")) / "index"
        if origem in ("pasta", "indice"):
            if real.exists():
                shutil.copy2(real, indice)
            if origem == "pasta":
                novos = git("ls-files", "-z", "-o", "--exclude-standard", "--directory", "--no-empty-directory")
                codigo = {c.split("/")[0] for c in f"{git('ls-files', '-z')}\0{novos}".split("\0") if c} - set(ignorar)
                git("add", "-A", "--", *sorted(codigo), env=env)
        else:
            git("read-tree", origem, env=env)
        git("rm", "-r", "-q", "-f", "--cached", "--ignore-unmatch", "--", *ignorar, env=env)
        return git("write-tree", env=env)


def conferir_fim_de_linha():
    """No WSL2, a pasta clonada pelo git do Windows tem CRLF. Sem core.autocrlf, o git daqui vê arquivos
    intactos como alterados, e a mesa exigiria todos os portões para qualquer mudança."""
    if git("config", "--get", "core.autocrlf", ok=False) in ("true", "input"):
        return
    n = sum(l.startswith("i/lf") and " w/crlf" in l for l in git("ls-files", "--eol").splitlines())
    if n:
        raise Erro(f"{n} arquivos só têm outro fim de linha (CRLF do Windows) e contariam como alterados. "
                   "Rode uma vez nesta pasta: git config core.autocrlf true")


def alterados(origem_tree):
    """Caminhos de código que mudaram do HEAD até a árvore dada."""
    saida = git("diff", "--name-only", "-z", "--no-renames", arvore("HEAD"), origem_tree)
    return [p for p in saida.split("\0") if p]


# ---- registros --------------------------------------------------------------------------------


def ler(nome):
    f = DOCS / nome
    if not f.exists():
        return []
    with f.open(newline="", encoding="utf-8") as h:
        return list(csv.DictReader(h))


def anotar(nome, colunas, linha):
    f = DOCS / nome
    f.parent.mkdir(parents=True, exist_ok=True)
    novo = not f.exists() or f.stat().st_size == 0
    with f.open("a", newline="", encoding="utf-8") as h:
        w = csv.DictWriter(h, colunas, lineterminator="\n")
        if novo:
            w.writeheader()
        w.writerow(linha)


def base():
    """O commit sobre o qual o passo está sendo feito: é o que agrupa as rodadas de um passo."""
    return git("rev-parse", "--short=7", "HEAD")


def agora():
    return datetime.datetime.now().astimezone().isoformat(timespec="seconds")


# ---- rodar ------------------------------------------------------------------------------------


class Trava:
    """Um QEMU por vez na máquina: duas suítes juntas estouram os limites dos testes de tempo.
    Fica fora do repositório porque a pasta pode estar em /mnt/c, onde a trava não é garantida."""

    def __enter__(self):
        import fcntl

        CACHE.mkdir(parents=True, exist_ok=True)
        self.h = open(CACHE / "trava", "w")
        try:
            fcntl.flock(self.h, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Erro("já há uma rodada da mesa em andamento; duas ao mesmo tempo distorcem os testes de tempo")
        return self

    def __exit__(self, *_):
        self.h.close()


def so_cargo(cmd):
    if not cmd or cmd[0] != "cargo":
        raise Erro("a mesa só roda comandos que começam com `cargo`")
    return cmd


def executar(comandos, log):
    """Roda os comandos em sequência, para no primeiro erro. Devolve (código, segundos, texto)."""
    inicio = time.monotonic()
    codigo = 0
    with open(log, "wb") as h:
        for cmd in comandos:
            h.write(f"$ {shlex.join(cmd)}\n".encode())
            h.flush()
            try:
                codigo = subprocess.run(cmd, cwd=RAIZ, stdout=h, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL).returncode
            except FileNotFoundError:
                raise Erro(f"comando não encontrado: {cmd[0]}")
            if codigo:
                break
    texto = pathlib.Path(log).read_text(encoding="utf-8", errors="replace")
    if codigo:
        print("\n".join(texto.splitlines()[-40:]))
    return codigo, time.monotonic() - inicio, texto


def rodar(nome, comandos):
    with Trava():
        SAIDA.mkdir(parents=True, exist_ok=True)
        antes = arvore()
        log = SAIDA / f"{datetime.datetime.now():%Y%m%d-%H%M%S-%f}-{nome}.log"
        print(f"mesa: {nome}: {' && '.join(shlex.join(c) for c in comandos)}", flush=True)
        codigo, seg, texto = executar(comandos, log)
        mudou = arvore() != antes
    testes = sum(int(m.group(1)) for m in CONTAGEM.finditer(texto))
    falha = next((m for m in (r.search(texto) for r in FALHAS) if m), None) if codigo else None
    resultado = "vermelho" if codigo else ("invalido" if mudou else "verde")
    anotar("rodadas.csv", RODADAS, {
        "quando": agora(), "onde": os.environ.get("MESA_ONDE") or platform.node(), "commit": base(), "arvore": antes, "portao": nome,
        "resultado": resultado, "segundos": round(seg), "testes": testes or "",
        "falha": falha.group(0).strip()[:160] if falha else ("sem linha de falha reconhecida" if codigo else ""),
        "comando": " && ".join(shlex.join(c) for c in comandos), "log": str(log.relative_to(RAIZ)),
    })
    print(f"mesa: {nome}: {resultado.upper()} em {seg:.0f} s, {testes or 'nenhuma contagem de'} testes, log {log.relative_to(RAIZ)}")
    if resultado == "invalido":
        print("mesa: o código mudou durante a rodada; ela não vale")
    return 0 if resultado == "verde" else 1


# ---- o que falta ------------------------------------------------------------------------------


def verdes_seguidos(linhas):
    n = 0
    for l in reversed(linhas):
        if l["resultado"] != "verde":
            break
        n += 1
    return n


def exige(caminho, regras):
    """Vale a regra mais longa que casa com o caminho; as que começam com "!" dispensam."""
    casam = [r for r in regras if caminho.startswith(r.removeprefix("!"))]
    return bool(casam) and not max(casam, key=len).startswith("!")


def portoes(tree):
    """[(portão, verdes seguidos, verdes exigidos, vermelhos)] do que este código exige."""
    cfg, mudados = config(), alterados(tree)
    rodadas = [r for r in ler("rodadas.csv") if r["arvore"] == tree]
    saida = []
    for p, regras in cfg["exigencias"].items():
        if any(exige(m, regras) for m in mudados):
            minhas = [r for r in rodadas if r["portao"] == p]
            vermelhos = sum(r["resultado"] == "vermelho" for r in minhas)
            saida.append((p, verdes_seguidos(minhas), cfg["verdes_apos_vermelho"] if vermelhos else 1, vermelhos))
    return saida


def encolheu(tree):
    """[(portão, testes antes, testes agora)] onde a suíte ficou menor que a do último commit."""
    def ultimo(t, p):
        ns = [int(r["testes"]) for r in ler("rodadas.csv")
              if r["arvore"] == t and r["portao"] == p and r["resultado"] == "verde" and r["testes"]]
        return ns[-1] if ns else None

    antes = arvore("HEAD")
    pares = [(p, ultimo(antes, p), ultimo(tree, p)) for p in config()["portoes"]]
    return [(p, a, d) for p, a, d in pares if a and d and d < a]


def pendencias(tree):
    """Lista do que impede o commit deste código. Vazia = liberado. O que não exige portão também não exige cético."""
    exigidos = portoes(tree)
    if not exigidos or any(a["arvore"] == tree for a in ler("assinaturas.csv")):
        return []
    faltas = []
    for p, tem, precisa, vermelhos in exigidos:
        if tem < precisa:
            nota = f" (houve {vermelhos} vermelho(s) neste código)" if vermelhos else ""
            faltas.append(f"portão {p}: {tem} de {precisa} verde(s) seguido(s){nota}")
    faltas += [f"a suíte de {p} encolheu de {a} para {d} testes: precisa da sua assinatura" for p, a, d in encolheu(tree)]
    vs = [v for v in ler("vereditos.csv") if v["arvore"] == tree]
    if not vs:
        faltas.append("veredito do cético")
    elif vs[-1]["veredito"] != "aceito":
        faltas.append(f"o cético rejeitou este código: {vs[-1]['nota']}")
    return faltas


def portao(nome):
    """Sem nome, roda em ordem o que falta para este código e para no primeiro vermelho."""
    if nome:
        return rodar(nome, [so_cargo(shlex.split(c)) for c in config()["portoes"][nome]])
    while falta := [p for p, tem, precisa, _ in portoes(arvore()) if tem < precisa]:
        if portao(falta[0]):
            return 1
    print("mesa: nenhum portão pendente para este código")
    return 0


def estado():
    t = arvore()
    print(f"código {t[:12]}, sobre {git('log', '-1', '--format=%h %s')}")
    mudados = alterados(t)
    if not mudados:
        print("nenhuma mudança de código em relação ao HEAD")
        return 0
    print(f"{len(mudados)} arquivo(s) de código alterado(s)")
    for r in ler("rodadas.csv"):
        if r["arvore"] == t:
            print(f"  {r['quando'][:16]} {r['portao']}: {r['resultado']} ({r['segundos']} s, {r['testes'] or '-'} testes) {r['falha']}")
    faltas = pendencias(t)
    print("LIBERADO para commit" if not faltas else "FALTA:\n" + "\n".join(f"  - {f}" for f in faltas))
    return 0 if not faltas else 1


# ---- cópia, placar, linha de comando ----------------------------------------------------------


def copia():
    """Cópia do código atual, para o cético quebrar sem tocar na pasta real. Fica sempre no mesmo lugar e
    guarda o `target/`: só arquivo com conteúdo diferente é trocado, então só a primeira compila do zero."""
    destino = CACHE / "copia"
    destino.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=CACHE) as d:
        novo = pathlib.Path(d)
        tar = subprocess.Popen(["git", "archive", arvore()], cwd=RAIZ, stdout=subprocess.PIPE)
        subprocess.run(["tar", "-x", "-C", d], stdin=tar.stdout, check=True)
        if tar.wait() != 0:
            raise Erro("git archive falhou")
        arquivos = {p.relative_to(novo) for p in novo.rglob("*") if not p.is_dir()}
        for p in list(destino.rglob("*")):
            r = p.relative_to(destino)
            if r.parts[0] != "target" and not p.is_dir() and r not in arquivos:
                p.unlink()
        for r in arquivos:
            if not (destino / r).is_file() or not filecmp.cmp(novo / r, destino / r, shallow=False):
                (destino / r).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(novo / r, destino / r)
    print(destino)
    return 0


def placar():
    """Quanto cada passo custou em portão, o que o cético disse e o que mais deu vermelho."""
    rodadas = [r for r in ler("rodadas.csv") if r["resultado"] in ("verde", "vermelho")]
    vereditos = ler("vereditos.csv")
    for c in dict.fromkeys(x["commit"] for x in rodadas + vereditos):
        rs = [r for r in rodadas if r["commit"] == c]
        minutos = sum(int(r["segundos"]) for r in rs) / 60
        print(f"passo sobre {c} ({git('log', '-1', '--format=%s', c, ok=False)[:60]}): {len(rs)} rodadas, "
              f"{sum(r['resultado'] == 'vermelho' for r in rs)} vermelhas, {minutos:.0f} min")
        for v in vereditos:
            if v["commit"] == c:
                print(f"  cético: {v['veredito']}: {v['nota']}")
    print()
    for nome in dict.fromkeys(r["portao"] for r in rodadas):
        rs = [r for r in rodadas if r["portao"] == nome]
        v = sum(r["resultado"] == "vermelho" for r in rs)
        print(f"{nome}: {len(rs)} rodadas, {v} vermelhas ({100 * v / len(rs):.0f} %), "
              f"mediana {statistics.median(int(r['segundos']) for r in rs):.0f} s")
    causas = {}
    for r in rodadas:
        if r["resultado"] == "vermelho":
            causas[r["falha"]] = causas.get(r["falha"], 0) + 1
    for c, n in sorted(causas.items(), key=lambda x: -x[1])[:10]:
        print(f"  {n}x {c}")
    return 0


def main(argv):
    depois = []
    if "--" in argv:
        i = argv.index("--")
        argv, depois = argv[:i], argv[i + 1:]
    p = argparse.ArgumentParser(prog="mesa.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    s = p.add_subparsers(dest="acao", required=True)
    for nome in ("estado", "rodar", "copia", "placar"):
        s.add_parser(nome)
    s.add_parser("portao").add_argument("nome", nargs="?", choices=list(config()["portoes"]))
    x = s.add_parser("veredito")
    x.add_argument("valor", choices=["aceito", "rejeitado"])
    x.add_argument("--nota", required=True)
    s.add_parser("assinar").add_argument("--motivo", required=True)
    a = p.parse_args(argv)
    conferir_fim_de_linha()
    if a.acao == "estado":
        return estado()
    if a.acao == "portao":
        return portao(a.nome)
    if a.acao == "rodar":
        return rodar("parcial", [so_cargo(depois)])
    if a.acao == "copia":
        return copia()
    if a.acao == "placar":
        return placar()
    t = arvore()
    if a.acao == "veredito":
        anotar("vereditos.csv", VEREDITOS, {"quando": agora(), "commit": base(), "arvore": t, "veredito": a.valor, "nota": a.nota})
    else:
        anotar("assinaturas.csv", ASSINATURAS, {"quando": agora(), "commit": base(), "arvore": t, "motivo": a.motivo})
    print(f"mesa: anotado para o código {t[:12]}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Erro as e:
        print(f"mesa: {e}", file=sys.stderr)
        sys.exit(2)
