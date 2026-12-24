"""Testes do portão e do muro. Rode com: python3 .claude/mesa/testes.py

Cria um repositório descartável com um `cargo` falso; não toca neste repositório nem roda o QEMU.
"""

import importlib.util
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

AQUI = pathlib.Path(__file__).resolve().parent
sys.dont_write_bytecode = True

# Regras fixas para os testes: mudar o config.toml de verdade não os quebra.
CONFIG = """
ignorar = ["docs", ".claude", "CLAUDE.md"]
verdes_apos_vermelho = 2
[portoes]
x86_64 = ["cargo xtask test --arch x86_64"]
aarch64 = ["cargo xtask test --arch aarch64"]
e2e = ["cargo xtask e2e"]
[exigencias]
x86_64 = ["", "!.gitignore"]
aarch64 = ["", "!.gitignore"]
e2e = ["user/", "!user/tests/src/t_"]
[donos]
cetico = []
"""

CARGO = """#!/bin/sh
echo "$@" >> "$MESA_CHAMADAS"
[ -f "$MESA_LENTO" ] && sleep 2
n=$(cat "$MESA_TESTES"); echo "VIBEOS-KTEST: PASS (14/14) in 1 ms"
if grep -q quebrado kernel/a.rs; then echo "!!! KERNEL PANIC on cpu0"; echo "VIBEOS-TEST: FAIL (panic in sched::x)"; exit 1; fi
if [ -f "$MESA_VERMELHO" ]; then echo "utest FAIL net::y"; exit 1; fi
echo "VIBEOS-UTEST: PASS ($n/$n) in 2 ms"
"""


class Mesa(unittest.TestCase):
    def setUp(self):
        self.d = pathlib.Path(tempfile.mkdtemp(prefix="mesa-teste-"))
        self.addCleanup(shutil.rmtree, self.d, True)
        self.r = self.d / "repo"
        for p in ("kernel", "user", "docs/mesa", ".claude/mesa"):
            (self.r / p).mkdir(parents=True)
        for f in ("mesa.py", "muro.py"):
            shutil.copy(AQUI / f, self.r / ".claude/mesa" / f)
        (self.r / ".claude/mesa/config.toml").write_text(CONFIG, encoding="utf-8")
        (self.r / "kernel/a.rs").write_text("a\n")
        (self.r / ".gitignore").write_text("/target\n")
        b = self.d / "bin"
        b.mkdir()
        (b / "cargo").write_text(CARGO)
        (b / "cargo").chmod(0o755)
        (self.d / "testes").write_text("291")
        self.env = {"PATH": f"{b}:{os.environ['PATH']}", "MESA_TESTES": str(self.d / "testes"),
                    "MESA_VERMELHO": str(self.d / "vermelho"), "MESA_CHAMADAS": str(self.d / "chamadas"),
                    "MESA_LENTO": str(self.d / "lento"), "XDG_CACHE_HOME": str(self.d / "cache")}
        antigo = dict(os.environ)
        self.addCleanup(lambda: (os.environ.clear(), os.environ.update(antigo)))
        os.environ.update(self.env)
        self.git("init", "-q")
        self.git("config", "user.name", "t")
        self.git("config", "user.email", "t@t")
        self.git("add", "-A")
        self.git("commit", "-qm", "base")
        for nome in ("mesa", "muro"):
            sys.modules.pop(nome, None)
        spec = importlib.util.spec_from_file_location("mesa", self.r / ".claude/mesa/mesa.py")
        self.mesa = importlib.util.module_from_spec(spec)
        sys.modules["mesa"] = self.mesa
        spec.loader.exec_module(self.mesa)
        spec = importlib.util.spec_from_file_location("muro", self.r / ".claude/mesa/muro.py")
        self.muro = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.muro)

    def git(self, *a):
        return subprocess.run(["git", *a], cwd=self.r, check=True, capture_output=True, text=True).stdout

    def m(self, *a):
        r = subprocess.run([sys.executable, ".claude/mesa/mesa.py", *a], cwd=self.r, capture_output=True, text=True)
        self.saida = r.stdout + r.stderr
        return r.returncode

    def bash(self, cmd, agente=None):
        return self.muro.decidir({"tool_name": "Bash", "tool_input": {"command": cmd}, "cwd": str(self.r), "agent_type": agente})

    def escreve(self, f, agente=None):
        return self.muro.decidir({"tool_name": "Edit", "tool_input": {"file_path": str(self.r / f)}, "cwd": str(self.r), "agent_type": agente})

    def muda(self, texto="b\n"):
        (self.r / "kernel/a.rs").write_text(texto)
        self.git("add", "-A")

    # -- portão

    def test_caminho_feliz(self):
        self.muda()
        self.assertIn("portão x86_64", self.bash("git commit -m x"))
        self.assertEqual(self.m("portao"), 0, self.saida)
        self.assertIn("305", self.saida)
        self.assertEqual([r["portao"] for r in self.mesa.ler("rodadas.csv")], ["x86_64", "aarch64"])
        self.assertIn("--arch x86_64", (self.d / "chamadas").read_text())
        self.assertIn("veredito do cético", self.bash("git commit -m x"))
        self.assertEqual(self.m("veredito", "aceito", "--nota", "ok"), 0)
        self.git("add", "-A")
        self.assertIsNone(self.bash("git commit -m x"))
        self.assertEqual(self.m("estado"), 0, self.saida)
        self.assertEqual(self.m("portao"), 0)
        self.assertEqual(len(self.mesa.ler("rodadas.csv")), 2, "nada pendente: não roda de novo")

    def test_mudar_depois_do_verde_invalida(self):
        self.muda()
        self.m("portao")
        self.m("veredito", "aceito", "--nota", "ok")
        self.muda("c\n")
        self.assertIn("0 de 1", self.bash("git commit -m x"))

    def test_vermelho_exige_dois_verdes_so_na_mesma_arquitetura(self):
        self.muda()
        self.assertEqual(self.m("portao", "x86_64"), 0)
        (self.d / "vermelho").touch()
        self.assertEqual(self.m("portao"), 1)
        (self.d / "vermelho").unlink()
        self.m("veredito", "aceito", "--nota", "ok")
        self.assertEqual(self.m("portao", "aarch64"), 0)
        falta = self.bash("git commit -m x")
        self.assertIn("portão aarch64: 1 de 2", falta)
        self.assertNotIn("x86_64", falta)
        self.assertEqual(self.m("portao"), 0)
        self.assertIsNone(self.bash("git commit -m x"))
        linhas = self.mesa.ler("rodadas.csv")
        self.assertEqual([(l["portao"], l["resultado"]) for l in linhas],
                         [("x86_64", "verde"), ("aarch64", "vermelho"), ("aarch64", "verde"), ("aarch64", "verde")])
        self.assertEqual(linhas[1]["falha"], "utest FAIL net::y")

    def test_portao_para_no_vermelho_e_diz_o_teste(self):
        self.muda("quebrado\n")
        self.assertEqual(self.m("portao"), 1)
        linhas = self.mesa.ler("rodadas.csv")
        self.assertEqual(len(linhas), 1)
        self.assertEqual(linhas[0]["falha"], "VIBEOS-TEST: FAIL (panic in sched::x)")

    def test_exigencias(self):
        (self.r / "docs/x.md").write_text("x")
        self.git("add", "-A")
        self.assertIsNone(self.bash("git commit -m docs"))
        (self.r / "user/tests/src").mkdir(parents=True)
        (self.r / "user/tests/src/t_a.rs").write_text("x")
        self.git("add", "-A")
        falta = self.bash("git commit -m x")
        self.assertIn("portão x86_64", falta)
        self.assertNotIn("e2e", falta)
        (self.r / "user/tests/src/child.rs").write_text("x")
        self.git("add", "-A")
        self.assertIn("portão e2e", self.bash("git commit -m x"))

    def test_gitignore_sozinho_nao_exige_nada(self):
        (self.r / ".gitignore").write_text("/target\n/docs/refs/\n")
        self.git("add", ".gitignore")
        self.assertIsNone(self.bash("git commit -m x"))
        self.muda()
        self.assertIn("portão x86_64", self.bash("git commit -m x"))

    def test_suite_menor_pede_assinatura(self):
        for p in ("x86_64", "aarch64"):
            self.m("portao", p)
        (self.d / "testes").write_text("290")
        self.muda()
        self.m("portao")
        self.m("veredito", "aceito", "--nota", "ok")
        self.assertIn("x86_64 encolheu de 305 para 304", self.bash("git commit -m x"))
        self.m("assinar", "--motivo", "teste removido de propósito")
        self.assertIsNone(self.bash("git commit -m x"))

    def test_rejeitado_bloqueia(self):
        self.muda()
        self.m("portao")
        self.m("veredito", "rejeitado", "--nota", "kernel/a.rs:1 sem SAFETY")
        self.assertIn("kernel/a.rs:1", self.bash("git commit -m x"))

    def test_indice_parcial(self):
        self.muda()
        (self.r / "user/b.rs").write_text("x")
        self.assertEqual(self.m("portao"), 0, self.saida)
        self.m("veredito", "aceito", "--nota", "ok")
        self.assertIn("índice não é igual", self.bash("git commit -m x"))
        self.git("add", "-A")
        self.assertIsNone(self.bash("git commit -m x"))

    def test_uma_rodada_por_vez(self):
        (self.d / "lento").touch()
        p = subprocess.Popen([sys.executable, ".claude/mesa/mesa.py", "portao", "x86_64"], cwd=self.r, stdout=subprocess.DEVNULL)
        import time
        time.sleep(1)
        self.assertEqual(self.m("portao", "x86_64"), 2)
        self.assertIn("em andamento", self.saida)
        self.assertEqual(p.wait(), 0)

    def test_mudanca_durante_a_rodada(self):
        (self.d / "lento").touch()
        p = subprocess.Popen([sys.executable, ".claude/mesa/mesa.py", "portao", "x86_64"], cwd=self.r, stdout=subprocess.DEVNULL)
        import time
        time.sleep(1)
        (self.r / "kernel/a.rs").write_text("z\n")
        self.assertEqual(p.wait(), 1)
        self.assertEqual(self.mesa.ler("rodadas.csv")[-1]["resultado"], "invalido")

    def test_so_cargo(self):
        self.assertEqual(self.m("rodar", "--", "rm", "-rf", "x"), 2)
        self.assertEqual(self.m("rodar", "--", "cargo", "xtask", "test", "--append", "test=sched:: utest=nenhum"), 0)
        self.assertIn("--append test=sched:: utest=nenhum", (self.d / "chamadas").read_text())

    def test_o_que_e_ignorado_nem_e_lido(self):
        self.muda()
        (self.r / "docs/refs").mkdir()
        (self.r / "docs/refs/kernel.c").write_text("referência externa enorme\n")
        (self.r / "novo.rs").write_text("arquivo novo na raiz\n")
        self.assertEqual(self.m("estado"), 1)
        self.assertIn("2 arquivo(s)", self.saida)

        def guardado(f):
            objeto = self.git("hash-object", f).strip()
            return subprocess.run(["git", "cat-file", "-e", objeto], cwd=self.r, capture_output=True).returncode == 0

        self.assertTrue(guardado("novo.rs"))
        self.assertFalse(guardado("docs/refs/kernel.c"), "o git guardou uma cópia do que está em docs/")
        self.m("copia")
        c = pathlib.Path(self.saida.strip())
        self.assertEqual(((c / "novo.rs").exists(), (c / "docs").exists()), (True, False))

    def test_sobras_que_o_git_nao_guarda_nao_contam(self):
        (self.r / "vazia/dentro").mkdir(parents=True)
        (self.r / "sobra/target").mkdir(parents=True)
        (self.r / "sobra/target/x").write_text("x")
        (self.r / ".gitignore").write_text("/target\ntarget/\n")
        self.git("add", ".gitignore")
        self.git("commit", "-qm", "ignora target")
        self.assertEqual(self.m("estado"), 0, self.saida)
        self.assertIn("nenhuma mudança", self.saida)

    def test_apagar_uma_pasta_inteira_conta(self):
        shutil.rmtree(self.r / "kernel")
        self.assertEqual(self.m("estado"), 1)
        self.assertIn("portão x86_64", self.saida)

    def test_fim_de_linha_do_windows(self):
        self.git("config", "core.autocrlf", "false")
        (self.r / "kernel/b.rs").write_bytes(b"um\ndois\n")
        self.git("add", "-A")
        self.git("commit", "-qm", "lf")
        (self.r / "kernel/b.rs").write_bytes(b"um\r\ndois\r\n")
        self.assertEqual(self.m("estado"), 2)
        self.assertIn("git config core.autocrlf true", self.saida)
        self.assertIn("git config core.autocrlf true", self.bash("git commit -m x"))
        self.git("config", "core.autocrlf", "true")
        self.assertEqual(self.m("estado"), 0, self.saida)
        self.assertIn("nenhuma mudança", self.saida)

    def test_placar(self):
        self.muda()
        (self.d / "vermelho").touch()
        self.m("portao")
        (self.d / "vermelho").unlink()
        self.m("veredito", "rejeitado", "--nota", "kernel/a.rs:1 sem SAFETY")
        self.assertEqual(self.m("placar"), 0, self.saida)
        self.assertIn("(base): 1 rodadas, 1 vermelhas", self.saida)
        self.assertIn("cético: rejeitado: kernel/a.rs:1 sem SAFETY", self.saida)
        self.assertIn("1x utest FAIL net::y", self.saida)

    def test_copia_leva_o_codigo_atual_e_guarda_o_target(self):
        self.muda("novo\n")
        self.assertEqual(self.m("copia"), 0, self.saida)
        c = pathlib.Path(self.saida.strip())
        self.assertEqual((c / "kernel/a.rs").read_text(), "novo\n")
        (c / "target").mkdir()
        (c / "target/cache").write_text("x")
        (c / "kernel/a.rs").write_text("mutação\n")
        (c / "kernel/sobra.rs").write_text("x")
        os.utime(c / ".gitignore", (1, 1))
        self.assertEqual(self.m("copia"), 0, self.saida)
        self.assertEqual(pathlib.Path(self.saida.strip()), c)
        self.assertEqual((c / "kernel/a.rs").read_text(), "novo\n")
        self.assertFalse((c / "kernel/sobra.rs").exists())
        self.assertTrue((c / "target/cache").exists())
        self.assertEqual((c / ".gitignore").stat().st_mtime, 1, "arquivo igual não é tocado: o cargo não recompila")

    # -- muro

    def test_push_e_destrutivos(self):
        for c in ("git push", "git -C . push origin x", "cd kernel && git push", "FOO=1 git push", "bash -c 'git push'",
                  "echo a; git push", "ls\ngit push", "timeout 5 git push", "x=\"$(git push)\"", "git --no-pager push",
                  "git reset --hard", "git clean -fdx", "git tag -d legacy-wasm-x86", "git branch -D x", "git stash drop",
                  "git rebase main", "git cherry-pick abc", "git merge x", "if true; then git push; fi",
                  "bash <<'EOF'\ngit push\nEOF"):
            self.assertIsNotNone(self.bash(c), c)

    def test_nao_atrapalha(self):
        for c in ("git status", "git log --oneline -5", "grep -rn 'git push' docs", "echo \"git push\"", "git stash list",
                  "git show legacy-wasm-x86:kernel/src/drivers/ahci.rs | head", "cargo clippy 2>&1 | tail -5",
                  "cat > docs/x.md <<'EOF'\nrode git push\ngit push\nit's\nEOF", "git diff > /tmp/x",
                  "python3 .claude/mesa/mesa.py portao > /tmp/log 2>&1", "cat .claude/mesa/mesa.py", "git revert --no-commit HEAD", "git tag -l", "git commit --dry-run"):
            self.assertIsNone(self.bash(c), c)

    def test_commit_nao_escapa(self):
        (self.r / "kernel/a.rs").write_text("b\n")
        msg = "git commit -m \"$(cat <<'EOF'\nP3 (5b): it's \"x\"\nEOF\n)\""
        for c in ("git add -A && git commit -m x", "git commit -am x", "git commit -a -m x", "git add -A && " + msg,
                  "git commit -m x kernel/a.rs", "git commit -m x -- kernel/a.rs"):
            self.assertIsNotNone(self.bash(c), c)
        self.git("add", "-A")
        self.assertIsNotNone(self.bash(msg))
        self.m("portao"); self.m("veredito", "aceito", "--nota", "ok")
        self.assertIsNone(self.bash(msg))
        self.assertIsNone(self.bash("git commit -q -m 'um dois' 2>&1 | tail -3"))
        self.assertIsNone(self.bash("git -c user.name=\"T\" -c user.email=t@t commit -m x"))

    def test_veredito_e_assinatura(self):
        v = "python3 .claude/mesa/mesa.py veredito aceito --nota ok"
        self.assertIsNone(self.bash(v, "cetico"))
        for a in (None, "general-purpose"):
            self.assertIsNotNone(self.bash(v, a), a)
        self.assertIsNotNone(self.bash("python3 .claude/mesa/mesa.py assinar --motivo x", "cetico"))
        self.assertIsNotNone(self.bash("python3 .claude/mesa/mesa.py assinar --motivo x"))

    def test_protegidos(self):
        for f in (".claude/mesa/config.toml", ".claude/settings.json", "docs/mesa/rodadas.csv", "docs/legacy/x.md"):
            self.assertIsNotNone(self.escreve(f), f)
            for c in (f"echo x >> {f}", f"echo x &> {f}", f"rm {f}", f"sed -i s/a/b/ {f}", f"cd docs && tee ../{f}"):
                self.assertIsNotNone(self.bash(c), c)

    def test_cetico_nao_escreve(self):
        self.assertIsNone(self.escreve("kernel/a.rs"))
        for f in ("kernel/a.rs", "docs/mesa/licoes.md"):
            self.assertIsNotNone(self.escreve(f, "cetico"), f)
        self.assertIsNone(self.muro.decidir({"tool_name": "Write", "tool_input": {"file_path": "/tmp/x"}, "agent_type": "cetico"}))

    def test_config_de_verdade(self):
        import tomllib
        c = tomllib.loads((AQUI / "config.toml").read_text(encoding="utf-8"))
        self.assertEqual(set(c["exigencias"]), set(c["portoes"]))
        self.assertGreaterEqual(c["verdes_apos_vermelho"], 1)
        self.assertEqual(c["donos"]["cetico"], [])
        pede = lambda f: {p for p, regras in c["exigencias"].items() if self.mesa.exige(f, regras)}
        suite, release = {"x86_64", "aarch64"}, {"release-x86_64", "release-aarch64"}
        e2e = {"e2e-x86_64", "e2e-aarch64"}
        self.assertEqual(pede(".gitignore"), set())
        self.assertEqual(pede("xtask/src/main.rs"), suite)
        self.assertEqual(pede("user/tests/src/t_basic.rs"), suite)
        self.assertEqual(pede("user/tests/src/child.rs"), suite | e2e)
        self.assertEqual(pede("kernel/src/mm/heap.rs"), suite | release)
        self.assertEqual(pede("kernel/src/arch/aarch64/mmu.rs"), suite | {"release-aarch64"})
        self.assertEqual(pede("kernel/src/arch/x86_64/input.rs"), suite | {"release-x86_64", "e2e-x86_64"})
        self.assertEqual(pede("kernel/src/drivers/nvme.rs"), suite | release | {"disco"})
        self.assertEqual(pede("libs/rt/src/thread.rs"), suite | release | e2e)

    def test_falha_fechado(self):
        r = subprocess.run([sys.executable, str(self.r / ".claude/mesa/muro.py")], input="isto não é json", capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)


if __name__ == "__main__":
    unittest.main()
