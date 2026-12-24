"""Mesa do SORAOS: o muro. Hook PreToolUse do Claude Code, sem IA.

Bloqueia push, commit de código que não passou no portão, veredito dado por quem não é o cético e
escrita fora da pasta de cada agent. Protege contra engano, não contra um agent malicioso: um
script qualquer ainda pode escrever em disco. Se o próprio muro falhar, a ação é bloqueada.
"""

import json
import os
import pathlib
import re
import shlex
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
sys.dont_write_bytecode = True
import mesa  # noqa: E402

PROTEGIDOS = (".claude/mesa/", ".claude/settings.json", "docs/legacy/",
              "docs/mesa/rodadas.csv", "docs/mesa/vereditos.csv", "docs/mesa/assinaturas.csv")
SEPARADORES = set(";&|()\n")
GIT_COM_VALOR = {"-C", "-c", "--git-dir", "--work-tree", "--namespace", "--exec-path", "--config-env"}
ESCREVEM = {"tee", "rm", "mv", "cp", "truncate", "dd", "ln", "install", "rsync"}
COMMIT_COM_VALOR = {"--message", "--file", "--author", "--date", "--template", "--reuse-message", "--reedit-message",
                    "--fixup", "--squash", "--trailer", "--cleanup"}
CRIAM_COMMIT = {"merge", "cherry-pick", "revert", "am", "pull"}
MEXEM_NO_INDICE = {"add", "rm", "mv", "stage", "restore", "reset", "stash", "apply", "checkout", "read-tree"}
RESERVADAS = {"if", "then", "else", "elif", "do", "while", "until", "!", "{", "}", "time", "nohup", "sudo", "exec", "command", "env"}


class Nega(Exception):
    pass


def relativo(caminho, cwd):
    """Caminho relativo à raiz do repositório, ou None se ficar fora dela."""
    p = pathlib.Path(os.path.normpath(os.path.join(cwd, os.path.expanduser(caminho))))
    for candidato in (p, pathlib.Path(os.path.realpath(p))):
        try:
            return candidato.relative_to(mesa.RAIZ).as_posix()
        except ValueError:
            continue
    return None


def protegido(caminho, cwd):
    r = relativo(caminho, cwd)
    return r is not None and (r + "/").startswith(tuple(p if p.endswith("/") else p + "/" for p in PROTEGIDOS))


def sem_heredoc(texto):
    """Tira o corpo dos heredocs, que é texto e não comando (menos quando vai para um shell)."""
    def troca(m):
        return m.group(0) if re.search(r"\b(ba|z|da)?sh\b", m.group("linha")) else m.group("linha") + "\n"
    return re.sub(r"(?P<linha>[^\n]*<<-?[ \t]*(['\"]?)(?P<fim>\w+)\2[^\n]*)\n(?:.*?\n)??[ \t]*(?P=fim)(?=\n|$|\))",
                  troca, texto, flags=re.S)


def comandos(texto):
    """Quebra uma linha de shell em comandos simples (listas de palavras)."""
    lex = shlex.shlex(texto.replace("\\\n", " "), posix=True, punctuation_chars=";&|()<>\n")
    lex.whitespace = " \t\r"
    lex.whitespace_split = True
    lex.commenters = ""
    atual = []
    for t in lex:
        if t and set(t) <= SEPARADORES:
            if atual:
                yield atual
            atual = []
        else:
            atual.append(t)
    if atual:
        yield atual


def sem_prefixo(c):
    i = 0
    while i < len(c):
        if c[i] in RESERVADAS or re.fullmatch(r"\w+=.*", c[i], re.S):
            i += 1
        elif c[i] == "timeout":
            i += 1
            while i < len(c) and c[i].startswith("-"):
                i += 1
            i += 1
        else:
            break
    return c[i:]


def subcomando_git(c):
    i = 1
    while i < len(c) and c[i].startswith("-"):
        i += 2 if c[i] in GIT_COM_VALOR else 1
    return (c[i], c[i + 1:]) if i < len(c) else ("", [])


def checar_commit(args, mexeu_no_indice):
    i, caminhos, tudo = 0, "--" in args, False
    while i < len(args):
        a = args[i]
        if a in ("--all", "-a") or re.fullmatch(r"-[a-zA-Z]*a[a-zA-Z]*", a):
            tudo = True
        if a in COMMIT_COM_VALOR or re.fullmatch(r"-[a-zA-Z]*[mFCct]", a):
            i += 1
        elif not a.startswith("-") and not set(a) & set("<>") and not args[i - 1].endswith((">", "<", "&")):
            caminhos = caminhos or not a.isdigit()
        i += 1
    if caminhos:
        raise Nega("commit de caminhos avulsos não é o código testado: use `git add` e depois `git commit` sem caminhos")
    mesa.conferir_fim_de_linha()
    indice, pasta = mesa.arvore("indice"), mesa.arvore("pasta")
    if (tudo or mexeu_no_indice) and indice != pasta:
        raise Nega("rode `git add` num comando separado e depois `git commit` sem -a: o muro confere o índice "
                   "antes de o comando rodar")
    faltas = mesa.pendencias(indice)
    if not faltas:
        return
    extra = ""
    if indice != pasta:
        extra = "\nO índice não é igual à pasta, e o portão testa a pasta: adicione tudo o que foi testado."
    raise Nega("commit bloqueado pelo portão. Falta:\n" + "\n".join(f"- {f}" for f in faltas) + extra)


def checar_git(sub, args, mexeu_no_indice=False):
    if sub == "push":
        raise Nega("push é só do dono do projeto")
    if sub == "commit" and "--dry-run" not in args:
        checar_commit(args, mexeu_no_indice)
    if sub in CRIAM_COMMIT and not {"-n", "--no-commit", "--abort", "--quit"} & set(args):
        raise Nega(f"`git {sub}` cria commit sem passar pelo portão: peça ao dono do projeto para rodar")
    destrutivo = (
        (sub == "reset" and "--hard" in args)
        or (sub == "clean" and any(re.fullmatch(r"-\w*f\w*|--force", a) for a in args))
        or (sub == "tag" and {"-d", "--delete", "-f", "--force"} & set(args))
        or (sub == "branch" and {"-D", "-M", "-f", "--force"} & set(args))
        or (sub == "stash" and args[:1] in (["drop"], ["clear"]))
        or sub in ("filter-branch", "update-ref", "rebase")
    )
    if destrutivo:
        raise Nega(f"`git {sub}` apaga trabalho ou reescreve histórico: peça ao dono do projeto para rodar")


def checar_shell(texto, cwd, agente, nivel=0):
    try:
        lista = list(comandos(sem_heredoc(texto)))
    except ValueError:  # aspas que o shlex não entende: procura por padrão, com o mesmo rigor
        for m in re.finditer(r"\bgit\b(?:\s+-\S+(?:\s+[^\s-]\S*)?)*?\s+(push|commit)\b", texto):
            checar_git(m.group(1), [], True)
        if re.search(r"mesa\.py[\"']?\s+(veredito|assinar)", texto):
            raise Nega("escreva o comando da mesa sozinho, sem aspas aninhadas")
        return
    mexeu = False
    for c in lista:
        for i, t in enumerate(c):
            if "$(" in t and nivel < 4:
                checar_shell(t[t.index("$(") + 2:].rstrip('")'), cwd, agente, nivel + 1)
            if i + 1 < len(c) and set(t) <= set("<>&|") and ">" in t and protegido(c[i + 1], cwd):
                raise Nega(f"{c[i + 1]} é protegido: só a mesa ou o dono do projeto escrevem nele")
        c = sem_prefixo(c)
        if not c:
            continue
        nome = os.path.basename(c[0])
        if nome == "cd" and len(c) > 1:
            cwd = os.path.join(cwd, os.path.expanduser(c[1]))
        elif nome == "git":
            sub, args = subcomando_git(c)
            checar_git(sub, args, mexeu)
            mexeu = mexeu or sub in MEXEM_NO_INDICE
        elif nome in ("bash", "sh", "zsh", "dash", "eval") and nivel < 4:
            interno = c[1:] if nome == "eval" else next(
                (c[i + 1:i + 2] for i, t in enumerate(c[:-1]) if re.fullmatch(r"-\w*c", t)), [])
            if interno:
                checar_shell(" ".join(interno), cwd, agente, nivel + 1)
        elif nome in ESCREVEM or (nome in ("sed", "perl") and any(a.startswith(("-i", "--in-place")) for a in c)):
            for a in c[1:]:
                if not a.startswith("-") and protegido(a, cwd):
                    raise Nega(f"{a} é protegido: só a mesa ou o dono do projeto escrevem nele")
        for i, t in enumerate(c):
            if os.path.basename(t) == "mesa.py":
                acao = c[i + 1] if i + 1 < len(c) else ""
                if acao == "assinar":
                    raise Nega("a assinatura é do dono do projeto: mostre a ele o comando e espere")
                if acao == "veredito" and agente != "cetico":
                    raise Nega("só o agent `cetico` dá veredito; ninguém aprova o próprio trabalho")
                break


def checar_escrita(caminho, cwd, agente):
    if protegido(caminho, cwd):
        raise Nega(f"{caminho} é protegido: só a mesa ou o dono do projeto escrevem nele")
    donos = mesa.config()["donos"]
    r = relativo(caminho, cwd)
    if r is not None and agente in donos and not r.startswith(tuple(donos[agente])):
        onde = ", ".join(donos[agente]) or "nenhuma pasta do repositório"
        raise Nega(f"o agent `{agente}` não escreve em {r} (pode: {onde}). Devolva essa parte ao líder.")


def decidir(e):
    """None = segue o fluxo normal de permissões; texto = bloqueado, com o motivo."""
    dados = e.get("tool_input") or {}
    cwd = e.get("cwd") or str(mesa.RAIZ)
    agente = e.get("agent_type")
    try:
        if e.get("tool_name") == "Bash":
            checar_shell(dados.get("command", ""), cwd, agente)
        else:
            caminho = dados.get("file_path") or dados.get("notebook_path")
            if caminho:
                checar_escrita(caminho, cwd, agente)
    except (Nega, mesa.Erro) as n:
        return str(n)
    return None


if __name__ == "__main__":
    try:
        motivo = decidir(json.load(sys.stdin))
    except Exception as erro:  # falha fechado
        print(f"muro da mesa: erro interno, ação bloqueada: {erro!r}", file=sys.stderr)
        sys.exit(2)
    if motivo:
        print(json.dumps({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny",
            "permissionDecisionReason": f"Muro da mesa: {motivo}"}}, ensure_ascii=False))
