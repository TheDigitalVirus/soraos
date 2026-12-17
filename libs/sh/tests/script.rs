//! Testes do interpretador do `sh` com um `Host` simulado.

use std::collections::BTreeMap;

use sora_sh::{Host, Run, Shell};

#[derive(Default)]
struct Mock {
    files: BTreeMap<String, Vec<u8>>,
    dirs: Vec<String>,
    term_lines: Vec<String>,
    calls: Vec<Vec<String>>,
    last_env: Vec<(String, String)>,
    cwd: String,
}

impl Host for Mock {
    fn exec(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        stdin: Option<&[u8]>,
        out: &mut dyn FnMut(u8, &[u8]),
    ) -> i32 {
        self.calls.push(argv.to_vec());
        self.last_env = env.to_vec();
        let input = stdin.unwrap_or(b"");
        match argv[0].as_str() {
            "echo" => {
                out(1, format!("{}\n", argv[1..].join(" ")).as_bytes());
                0
            }
            "printf" => {
                out(1, argv[1..].join("").as_bytes());
                0
            }
            "cat" => {
                if argv.len() == 1 {
                    out(1, input);
                } else {
                    for f in &argv[1..] {
                        match self.files.get(f) {
                            Some(d) => out(1, d),
                            None => {
                                out(2, format!("cat: não existe: {f}\n").as_bytes());
                                return 1;
                            }
                        }
                    }
                }
                0
            }
            "upper" => {
                out(1, String::from_utf8_lossy(input).to_uppercase().as_bytes());
                0
            }
            "count" => {
                let n = input.iter().filter(|&&b| b == b'\n').count();
                out(1, format!("{n}\n").as_bytes());
                0
            }
            "env1" => {
                let v = self.last_env.iter().find(|(k, _)| k == "V").map(|(_, v)| v.clone()).unwrap_or("-".into());
                out(1, format!("V={v}\n").as_bytes());
                0
            }
            "warn" => {
                out(2, b"aviso\n");
                out(1, b"fim\n");
                0
            }
            "fail" => 3,
            "true" => 0,
            "false" => 1,
            _ => 127,
        }
    }

    fn read_file(&mut self, path: &str) -> Result<Vec<u8>, String> {
        self.files.get(path).cloned().ok_or_else(|| "não existe".into())
    }

    fn write_file(&mut self, path: &str, data: &[u8], append: bool) -> Result<(), String> {
        let e = self.files.entry(path.to_string()).or_default();
        if !append {
            e.clear();
        }
        e.extend_from_slice(data);
        Ok(())
    }

    fn list_dir(&mut self, path: &str) -> Result<Vec<(String, bool)>, String> {
        let pre = if path.is_empty() || path == "." { String::new() } else { format!("{}/", path.trim_end_matches('/')) };
        if !pre.is_empty() && !self.dirs.iter().any(|d| d == path.trim_end_matches('/')) {
            return Err("não existe".into());
        }
        let mut names: BTreeMap<String, bool> = BTreeMap::new();
        for k in self.files.keys() {
            if let Some(rest) = k.strip_prefix(&pre) {
                match rest.split_once('/') {
                    Some((d, _)) => {
                        names.insert(d.to_string(), true);
                    }
                    None => {
                        names.insert(rest.to_string(), false);
                    }
                }
            }
        }
        Ok(names.into_iter().collect())
    }

    fn chdir(&mut self, path: &str) -> Result<(), String> {
        let target = if path == ".." { String::new() } else { path.trim_matches('/').to_string() };
        if target.is_empty() || self.dirs.contains(&target) {
            self.cwd = target;
            Ok(())
        } else {
            Err("não existe".into())
        }
    }

    fn getcwd(&mut self) -> String {
        format!("/{}", self.cwd)
    }

    fn remove(&mut self, path: &str) -> Result<(), String> {
        let p = path.trim_end_matches('/');
        if self.files.remove(p).is_some() {
            return Ok(());
        }
        match self.dirs.iter().position(|d| d == p) {
            Some(i) => {
                self.dirs.remove(i);
                Ok(())
            }
            None => Err("não existe".into()),
        }
    }

    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        self.dirs.push(path.trim_end_matches('/').to_string());
        Ok(())
    }

    fn now_ms(&mut self) -> u64 {
        12345
    }

    fn read_line(&mut self) -> Option<String> {
        if self.term_lines.is_empty() { None } else { Some(self.term_lines.remove(0)) }
    }
}

struct Out {
    out: String,
    err: String,
    status: i32,
}

fn run_in(host: &mut Mock, src: &str) -> Out {
    let (mut o, mut e) = (Vec::new(), Vec::new());
    let mut console = |fd: u8, b: &[u8]| if fd == 2 { e.extend_from_slice(b) } else { o.extend_from_slice(b) };
    let mut sh = Shell::new("sh", vec!["a1".into(), "a2".into()], vec![("HOME".into(), "/h".into())]);
    let status = {
        let mut run = Run { host, console: &mut console };
        sh.run(&mut run, src)
    };
    Out { out: String::from_utf8(o).unwrap(), err: String::from_utf8(e).unwrap(), status }
}

fn sh(src: &str) -> Out {
    run_in(&mut Mock::default(), src)
}

fn out(src: &str) -> String {
    let r = sh(src);
    assert_eq!(r.err, "", "{src}");
    r.out
}

#[test]
fn comandos_e_status() {
    assert_eq!(out("echo oi mundo"), "oi mundo\n");
    assert_eq!(sh("fail").status, 3);
    assert_eq!(out("fail; echo $?"), "3\n");
    assert_eq!(out("true && echo sim || echo nao"), "sim\n");
    assert_eq!(out("false && echo sim || echo nao"), "nao\n");
    assert_eq!(out("! false && echo ok"), "ok\n");
    let r = sh("nada");
    assert_eq!((r.status, r.err.as_str()), (127, "sh: nada: comando não encontrado\n"));
}

#[test]
fn variaveis_e_aspas() {
    assert_eq!(out("X=ola; echo $X ${X}!"), "ola ola!\n");
    assert_eq!(out("X='a  b'; echo $X"), "a b\n"); // divide em brancos
    assert_eq!(out("X='a  b'; echo \"$X\""), "a  b\n");
    assert_eq!(out("echo '$X' \"\\$X\""), "$X $X\n");
    assert_eq!(out("echo ${U:-padrao} ${U-x} ${H:+tem}"), "padrao x\n");
    assert_eq!(out("U=; echo [${U:-padrao}] [${U-x}]"), "[padrao] []\n");
    assert_eq!(out("echo ${N:=novo} $N"), "novo novo\n");
    assert_eq!(out("X=abcd; echo ${#X}"), "4\n");
    assert_eq!(out("echo $HOME $0 $1 $2 $# $@"), "/h sh a1 a2 2 a1 a2\n");
    assert_eq!(out("for a in \"$@\"; do echo \"<$a>\"; done"), "<a1>\n<a2>\n");
    assert_eq!(out("echo a\"\"b '' x"), "ab  x\n");
}

#[test]
fn atribuicao_temporaria_e_export() {
    assert_eq!(out("V=1 env1; env1"), "V=1\nV=-\n");
    assert_eq!(out("V=2; env1; export V; env1"), "V=-\nV=2\n");
}

#[test]
fn pipes_e_substituicao() {
    assert_eq!(out("echo abc | upper"), "ABC\n");
    assert_eq!(out("echo abc | upper | upper | cat"), "ABC\n");
    assert_eq!(out("printf 'a\\nb\\n' | count"), "2\n"); // printf embutido interpreta \n
    assert_eq!(out("X=$(echo oi); echo \"[$X]\""), "[oi]\n");
    assert_eq!(out("echo `echo a` $(echo b c)"), "a b c\n");
    assert_eq!(out("echo $(echo $(echo fundo))"), "fundo\n");
    assert_eq!(out("echo \"$(echo a; echo b)\""), "a\nb\n");
    assert_eq!(out("fail | cat; echo $?"), "0\n"); // status do último
    assert_eq!(out("cat | upper; echo $?"), "0\n");
}

#[test]
fn redirecionamentos() {
    let mut h = Mock::default();
    let r = run_in(&mut h, "echo um > f; echo dois >> f; cat f; cat < f | upper");
    assert_eq!(r.out, "um\ndois\nUM\nDOIS\n");
    assert_eq!(h.files["f"], b"um\ndois\n");
    // 2>&1 e 2> arquivo
    let mut h = Mock::default();
    let r = run_in(&mut h, "warn 2> e; cat e");
    assert_eq!((r.out.as_str(), r.err.as_str()), ("fim\naviso\n", ""));
    let r = run_in(&mut Mock::default(), "warn 2>&1 | upper");
    assert_eq!(r.out, "AVISO\nFIM\n");
    let r = run_in(&mut Mock::default(), "warn >/dev/null 2>&1");
    assert_eq!((r.out.as_str(), r.err.as_str()), ("", ""));
    let r = run_in(&mut Mock::default(), "echo erro >&2");
    assert_eq!((r.out.as_str(), r.err.as_str()), ("", "erro\n"));
    let r = sh("cat < nada");
    assert_eq!(r.status, 1);
    assert!(r.err.contains("nada: não existe"), "{}", r.err);
    // trunca ao abrir, mesmo sem saída
    let mut h = Mock::default();
    h.files.insert("g".into(), b"velho".to_vec());
    run_in(&mut h, "true > g");
    assert_eq!(h.files["g"], b"");
}

#[test]
fn controle() {
    assert_eq!(out("if true; then echo a; else echo b; fi"), "a\n");
    assert_eq!(out("if false; then echo a; elif true; then echo c; else echo b; fi"), "c\n");
    assert_eq!(out("if false; then echo a; fi; echo $?"), "0\n");
    assert_eq!(out("for i in 1 2 3; do echo n$i; done"), "n1\nn2\nn3\n");
    assert_eq!(out("for i in a b c; do if [ $i = b ]; then continue; fi; echo $i; done"), "a\nc\n");
    assert_eq!(out("for i in 1 2 3; do echo $i; if [ $i -eq 2 ]; then break; fi; done"), "1\n2\n");
    assert_eq!(out("n=0; while [ $n -lt 3 ]; do echo $n; n=$(echo $n x | cat); break; done"), "0\n");
    assert_eq!(out("i=a; until [ $i = aaa ]; do i=${i}a; done; echo $i"), "aaa\n");
    assert_eq!(out("case b in a) echo A;; b|c) echo BC;; *) echo outro;; esac"), "BC\n");
    assert_eq!(out("case xyz in x*z) echo casou;; esac"), "casou\n");
    assert_eq!(out("case q in a) echo A;; *) echo outro;; esac"), "outro\n");
    assert_eq!(out("x='a*'; case abc in \"$x\") echo lit;; a*) echo glob;; esac"), "glob\n");
    assert_eq!(out("for i in 1 2; do for j in a b; do echo $i$j; if [ $j = a ]; then break 2; fi; done; done"), "1a\n");
}

#[test]
fn testes_builtin() {
    let mut h = Mock::default();
    h.files.insert("arq".into(), b"x".to_vec());
    h.files.insert("d/arq2".into(), b"".to_vec());
    h.dirs.push("d".into());
    let t = |h: &mut Mock, e: &str| run_in(h, &format!("if {e}; then echo V; else echo F; fi")).out;
    assert_eq!(t(&mut h, "[ -f arq ]"), "V\n");
    assert_eq!(t(&mut h, "[ -d d ]"), "V\n");
    assert_eq!(t(&mut h, "[ -d arq ]"), "F\n");
    assert_eq!(t(&mut h, "[ -e nada ]"), "F\n");
    assert_eq!(t(&mut h, "[ -s arq ]"), "V\n");
    assert_eq!(t(&mut h, "[ -z '' ]"), "V\n");
    assert_eq!(t(&mut h, "[ -n '' ]"), "F\n");
    assert_eq!(t(&mut h, "[ a = a ]"), "V\n");
    assert_eq!(t(&mut h, "[ a != a ]"), "F\n");
    assert_eq!(t(&mut h, "[ ! a = b ]"), "V\n");
    assert_eq!(t(&mut h, "test 3 -lt 10"), "V\n");
    assert_eq!(t(&mut h, "[ 3 -ge 10 ]"), "F\n");
    assert_eq!(run_in(&mut h, "[ a = a").status, 2);
}

#[test]
fn funcoes() {
    assert_eq!(out("f() { echo oi $1 $#; }; f a b"), "oi a 2\n");
    assert_eq!(out("f() { return 4; echo nao; }; f; echo $?"), "4\n");
    assert_eq!(out("soma() { echo $1$2; }; X=$(soma 1 2); echo $X"), "12\n");
    assert_eq!(out("f() { echo $1; shift; echo $1; }; f a b"), "a\nb\n");
    assert_eq!(out("f() { echo $1; }; f x; echo $1"), "x\na1\n");
    assert_eq!(out("fat() { if [ $1 -le 1 ]; then echo 1; else echo r; fi; }; fat 5"), "r\n");
    assert_eq!(sh("f() { f; }; f").status, 1); // recursão infinita é cortada
}

#[test]
fn read_e_laco_com_entrada() {
    let mut h = Mock::default();
    h.files.insert("lista".into(), b"um\ndois\ntres".to_vec());
    let r = run_in(&mut h, "while read x; do echo \"[$x]\"; done < lista");
    assert_eq!(r.out, "[um]\n[dois]\n[tres]\n");
    let r = run_in(&mut h, "echo a b c | read x y; echo $x/$y");
    assert_eq!(r.out, "a/b c\n"); // estágios rodam no mesmo shell (diferente do POSIX)
    let mut h = Mock::default();
    h.term_lines = vec!["teclado".into()];
    assert_eq!(run_in(&mut h, "read L; echo $L").out, "teclado\n");
    assert_eq!(run_in(&mut h, "read L; echo $?").out, "1\n");
}

#[test]
fn glob_expande() {
    let mut h = Mock::default();
    for f in ["a.txt", "b.txt", "c.md", "d/e.txt"] {
        h.files.insert(f.into(), b"".to_vec());
    }
    h.dirs.push("d".into());
    assert_eq!(run_in(&mut h, "echo *.txt").out, "a.txt b.txt\n");
    assert_eq!(run_in(&mut h, "echo *.zip").out, "*.zip\n");
    assert_eq!(run_in(&mut h, "echo \"*.txt\" '*.md'").out, "*.txt *.md\n");
    assert_eq!(run_in(&mut h, "echo d/*.txt ?.md").out, "d/e.txt c.md\n");
    assert_eq!(run_in(&mut h, "echo */e.txt").out, "d/e.txt\n");
    assert_eq!(run_in(&mut h, "for f in *.txt; do echo $f; done").out, "a.txt\nb.txt\n");
}

#[test]
fn grupos_subshell_exit() {
    assert_eq!(out("{ echo a; echo b; } | upper"), "A\nB\n");
    assert_eq!(out("(X=1; echo $X); echo [$X]"), "1\n[]\n");
    assert_eq!(out("(exit 3); echo $?"), "3\n");
    let r = sh("echo a; exit 5; echo b");
    assert_eq!((r.out.as_str(), r.status), ("a\n", 5));
    assert_eq!(out("eval 'echo ev'"), "ev\n");
    let mut h = Mock::default();
    h.files.insert("lib.sh".into(), b"F=lib\nf() { echo f$F; }\n".to_vec());
    assert_eq!(run_in(&mut h, ". lib.sh; f").out, "flib\n");
}

#[test]
fn erros_de_sintaxe() {
    let r = sh("if true; then");
    assert_eq!(r.status, 2);
    assert!(r.err.starts_with("sh: erro de sintaxe"), "{}", r.err);
    assert_eq!(sh("cat <<<oi").status, 2);
    assert_eq!(sh("echo $((1+1)").status, 2);
}

#[test]
fn echo_interno_e_dev_null() {
    assert_eq!(out("echo -n a; echo b"), "ab\n");
    let r = run_in(&mut Mock::default(), "warn >/dev/null 2>/dev/null; echo $?; cat < /dev/null");
    assert_eq!((r.out.as_str(), r.err.as_str()), ("0\n", ""));
}

#[test]
fn cd_e_pwd() {
    let mut h = Mock::default();
    h.dirs.push("d".into());
    let r = run_in(&mut h, "pwd; cd d; pwd; echo $PWD $OLDPWD; cd ..; pwd; cd -; cd nada");
    assert_eq!(r.out, "/\n/d\n/d /\n/\n/d\n");
    assert_eq!(r.status, 1);
    assert!(r.err.contains("cd: nada: não existe"), "{}", r.err);
}

#[test]
fn comandos_embutidos_pequenos() {
    assert_eq!(out("seq 3"), "1\n2\n3\n");
    assert_eq!(out("printf '%s-%03d\\n' a 7 b 8"), "a-007\nb-008\n");
    assert_eq!(out("basename /a/b/c.txt .txt; dirname /a/b/c.txt"), "c\n/a/b\n");
    assert_eq!(out("clear"), "\x1b[2J\x1b[H");
    assert_eq!(out("echo oi | tee a.txt; cat a.txt"), "oi\noi\n");
    assert_eq!(out("echo oi | tee a.txt >/dev/null; echo mais | tee -a a.txt >/dev/null; cat a.txt"), "oi\nmais\n");
    assert_eq!(out("touch novo; cat novo; echo fim"), "fim\n");
    assert_eq!(out("echo x > f; cp f g; cat g; mv g h; cat h"), "x\nx\n");
    let r = sh("echo x > f; mv f h; cat f");
    assert_eq!((r.out.as_str(), r.status), ("", 1));
    assert_eq!(out("sleep 0; echo ok"), "ok\n");
    let t = out("mktemp");
    assert!(t.starts_with("tmp.") && t.len() == 11, "{t:?}");
    let t = out("mktemp -d dir.XXXXXX");
    assert!(t.starts_with("dir.") && t.len() == 11, "{t:?}");
}

#[test]
fn comandos_embutidos_erros() {
    let mut h = Mock::default();
    let o = run_in(&mut h, "cp nada outro");
    assert_eq!(o.status, 1);
    assert!(o.err.contains("cp: nada"), "{}", o.err);
    let o = run_in(&mut h, "mv nada outro");
    assert_eq!(o.status, 1);
    let o = run_in(&mut h, "rmdir nada");
    assert_eq!(o.status, 1);
    let o = run_in(&mut h, "seq 1 0 5");
    assert_eq!(o.status, 1);
    let o = run_in(&mut h, "sleep abc");
    assert_eq!(o.status, 1);
}

#[test]
fn aritmetica() {
    assert_eq!(out("echo $((1+1))"), "2\n");
    assert_eq!(out("x=5; echo $((x*2+1)) $(($x - 7))"), "11 -2\n");
    assert_eq!(out("i=0; while [ $i -lt 3 ]; do i=$((i+1)); done; echo $i"), "3\n");
    assert_eq!(out("echo \"$(( (2+3) * 4 ))\""), "20\n");
    assert_eq!(out("n=$(echo 6); echo $((n % 4)) $((n > 3))"), "2 1\n");
    assert_eq!(out("case $((2*3)) in 6) echo seis;; esac"), "seis\n");
    assert_eq!(out("for i in $(seq 3); do printf '%s,' $((i*i)); done"), "1,4,9,");
    let r = sh("echo $((1/0)); echo depois");
    assert_eq!((r.out.as_str(), r.status), ("0\ndepois\n", 0));
    assert!(r.err.contains("aritmética: divisão por zero"), "{}", r.err);
}

#[test]
fn heredocs() {
    assert_eq!(out("cat <<EOF\nolá\nmundo\nEOF\n"), "olá\nmundo\n");
    assert_eq!(out("n=3; cat <<EOF\nn=$n dobro=$((n*2)) $(echo cmd)\nEOF\n"), "n=3 dobro=6 cmd\n");
    assert_eq!(out("n=3; cat <<'EOF'\nn=$n $((1+1)) \\\nEOF\n"), "n=$n $((1+1)) \\\n");
    assert_eq!(out("n=3; cat <<\"EOF\"\n$n\nEOF\n"), "$n\n");
    assert_eq!(out("cat <<-EOF\n\t\tcom tabs\n\tEOF\n"), "com tabs\n");
    assert_eq!(out("cat <<EOF\n\\$n e \\\\ e \"aspas\"\nEOF\n"), "$n e \\ e \"aspas\"\n");
    assert_eq!(out("cat <<EOF | upper\nabc\nEOF\necho fim"), "ABC\nfim\n");
    assert_eq!(out("cat <<A; cat <<B\num\nA\ndois\nB\n"), "um\ndois\n");
    assert_eq!(out("while read l; do echo \"[$l]\"; done <<EOF\na\nb\nEOF\n"), "[a]\n[b]\n");
    assert_eq!(out("f() { cat; }\nf <<EOF\ndentro\nEOF\n"), "dentro\n");
    assert_eq!(out("cat > a.txt <<EOF\ngravado\nEOF\ncat a.txt"), "gravado\n");
    assert_eq!(out("x=$(cat <<EOF\ndentro de subst\nEOF\n); echo \"$x\""), "dentro de subst\n");
    assert_eq!(out("cat <<EOF\n\nEOF\necho ok"), "\nok\n");
}

#[test]
fn heredoc_incompleto_e_erros() {
    assert_eq!(sh("cat <<EOF\nsem fim\n").status, 2);
    assert!(sh("cat <<EOF").err.contains("erro de sintaxe") || sh("cat <<EOF").status == 2);
    assert_eq!(sh("cat <<\necho x").status, 2);
}
