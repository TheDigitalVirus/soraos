//! Conformance U1 "CLI text": os utilitários de texto reais (`apps/<nome>`, compilados para
//! wasm) no runtime do Core (headless). Entrada pela linha de terminal, arquivos na pasta
//! pessoal; a saída é o que o app escreve na saída padrão (no Headless, o terminal).
//!
//! Os mesmos casos rodam no sorad (`linux/sorad/tests/conformance_u1.rs`) e no kernel
//! (`selftest::u1`, gate `CLI text`), de `conformance/u1/cli_text.txt`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use sora_appvm::{Headless, Status, run_with};
use sora_host_common::Manifest;
use sora_host_common::fs::Fs;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static BUILD: Mutex<()> = Mutex::new(());

/// Compila `apps/<name>` (como o xtask) e devolve o componente.
fn app(name: &str) -> Vec<u8> {
    let _g = BUILD.lock().unwrap_or_else(|e| e.into_inner());
    let root = repo_root();
    let target = root.join("target/apps-build");
    let st = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(root.join("apps").join(name).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(st.success(), "falhou compilar apps/{name}");
    let mut module = std::fs::read(
        target.join("wasm32-unknown-unknown/release").join(format!("{}.wasm", name.replace('-', "_"))),
    )
    .unwrap();
    let mut resolve = Resolve::default();
    let (pkg, _) = resolve.push_dir(root.join("wit/sora-app")).unwrap();
    let world = resolve.select_world(&[pkg], Some("gui-app")).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default().module(&module).unwrap().validate(true).encode().unwrap()
}

/// Roda a ferramenta; devolve (status, saída).
fn run_tool(name: &str, args: &[&str], stdin: &[&str], files: &[(&str, &str)]) -> (Status, String) {
    let manifest = Manifest::parse(&format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\"]"
    ))
    .unwrap();
    let mut p = Headless::default();
    p.args = args.iter().map(|s| s.to_string()).collect();
    p.env = vec![("A".into(), "1".into()), ("B".into(), "dois".into())];
    p.term_input = stdin.iter().map(|s| s.to_string()).collect();
    for (path, data) in files {
        p.fs.write(path, data.as_bytes()).unwrap();
    }
    let (r, p) = run_with(&manifest, &app(name), 200_000_000, p);
    (r.unwrap().status, p.term_output)
}

fn ok(name: &str, args: &[&str], stdin: &[&str], files: &[(&str, &str)], want: &str) {
    let (st, out) = run_tool(name, args, stdin, files);
    assert_eq!(st, Status::Ok, "{name} {args:?}");
    assert_eq!(out, want, "{name} {args:?}");
}

#[test]
fn exit_codes() {
    assert_eq!(run_tool("true", &[], &[], &[]).0, Status::Ok);
    let (st, _) = run_tool("false", &[], &[], &[]);
    assert!(matches!(&st, Status::Trap(m) | Status::AppError(m) if m.contains("código 1")), "{st:?}");
}

#[test]
fn env_lists_environment() {
    ok("env", &[], &[], &[], "A=1\nB=dois\n");
}

#[test]
fn head_and_tail() {
    let t = ["1", "2", "3", "4", "5"];
    ok("head", &["-n", "2"], &t, &[], "1\n2\n");
    ok("tail", &["-n", "2"], &t, &[], "4\n5\n");
    ok("head", &["-n", "1", "a.txt"], &[], &[("a.txt", "x\ny\n")], "x\n");
}

#[test]
fn wc_cut_tr() {
    ok("wc", &[], &["um dois", "tres"], &[], " 2  3 13\n");
    ok("cut", &["-d:", "-f2"], &["a:b:c", "d:e:f"], &[], "b\ne\n");
    ok("tr", &["a-z", "A-Z"], &["ola"], &[], "OLA\n");
}

#[test]
fn sort_uniq_cksum() {
    ok("sort", &["-u"], &["b", "a", "b"], &[], "a\nb\n");
    ok("sort", &["-nr"], &["9", "10", "100"], &[], "100\n10\n9\n");
    ok("uniq", &["-c"], &["a", "a", "b"], &[], "      2 a\n      1 b\n");
    ok("cksum", &[], &["123456789"], &[], "1552147931 10\n"); // inclui o \n da linha
}

#[test]
fn grep_and_find() {
    ok("grep", &["-n", "gato"], &["um gato", "dois cães", "gatos"], &[], "1:um gato\n3:gatos\n");
    ok("grep", &["-c", "-E", "^(a|b)"], &["ab", "ca", "b"], &[], "2\n");
    ok("grep", &["-o", "[0-9]+"], &["a 12 b 345"], &[], "12\n345\n");
    let (st, _) = run_tool("grep", &["zebra"], &["gato"], &[]);
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 1")), "{st:?}");
    let (_, out) = run_tool("grep", &["busca", "a.txt"], &[], &[("a.txt", "x\nbusca\n")]);
    assert_eq!(out, "busca\n");
    let mut p = Headless::default();
    p.fs.mkdir("d").unwrap();
    p.fs.write("a.txt", b"").unwrap();
    p.fs.write("d/b.txt", b"").unwrap();
    p.fs.write("d/c.md", b"").unwrap();
    p.args = vec![".".into(), "-name".into(), "*.txt".into()];
    let manifest = Manifest::parse(
        "name = \"find\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\"]",
    )
    .unwrap();
    let (r, p) = run_with(&manifest, &app("find"), 200_000_000, p);
    assert_eq!(r.unwrap().status, Status::Ok);
    assert_eq!(p.term_output, "./a.txt\n./d/b.txt\n");
}

/// Roda `sh -c script` com as ferramentas de texto instaladas como apps; devolve (status, saída).
fn run_sh(script: &str, files: &[(&str, &str)]) -> (Status, String) {
    let bytes: Vec<(&str, &[u8])> = files.iter().map(|(k, v)| (*k, v.as_bytes())).collect();
    run_sh_bytes(script, &bytes)
}

fn run_sh_bytes(script: &str, files: &[(&str, &[u8])]) -> (Status, String) {
    use std::rc::Rc;
    let mut p = Headless::default();
    for t in ["head", "tail", "sort", "uniq", "grep", "wc", "tr", "cut", "cksum", "cat", "ls", "put", "hexdump", "mkdir", "rm", "sed", "diff", "patch", "gzip", "gunzip", "zcat", "tar", "unzip", "ping", "host", "ifconfig", "nc", "curl", "wget"] {
        let caps = match t {
            "tar" | "unzip" => "\"term\", \"fs\", \"sysinfo\"",
            "ping" | "host" | "ifconfig" | "nc" | "curl" | "wget" => "\"term\", \"fs\", \"net\"",
            _ => "\"term\", \"fs\"",
        };
        let m = Manifest::parse(&format!(
            "name = \"{t}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]"
        ))
        .unwrap();
        p.apps.insert(t.into(), (m, Rc::new(app(t))));
    }
    for (path, data) in files {
        p.fs.write(path, data).unwrap();
    }
    p.args = vec!["-c".into(), script.into()];
    let manifest = Manifest::parse(
        "name = \"sh\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\", \"proc\", \"ipc\"]",
    )
    .unwrap();
    let (r, p) = run_with(&manifest, &app("sh"), 400_000_000, p);
    (r.unwrap().status, p.term_output)
}

#[test]
fn sh_runs_pipelines_and_redirects() {
    let f = [("lista.txt", "banana\nmaca\nbanana\nuva\nmaca\nbanana\n")];
    let (st, out) = run_sh("sort lista.txt | uniq -c | sort -nr | head -n 1", &f);
    assert_eq!(st, Status::Ok);
    assert_eq!(out, "      3 banana\n");
    let (st, out) = run_sh("grep -c a lista.txt; tr a-z A-Z < lista.txt | head -n 2", &f);
    assert_eq!(st, Status::Ok);
    assert_eq!(out, "6\nBANANA\nMACA\n");
}

#[test]
fn sh_script_control_flow_and_exit_status() {
    let f = [("lista.txt", "um\ndois\ntres\n")];
    let script = "n=0; for w in $(cat_ lista.txt 2>/dev/null); do :; done; \
                  while read l; do n=$l; done < lista.txt; echo $n; \
                  if grep -q dois lista.txt; then echo achou; else echo faltou; fi; \
                  grep zebra lista.txt > saida.txt; echo status=$?; wc -l < saida.txt";
    let (st, out) = run_sh(script, &f);
    assert_eq!(st, Status::Ok);
    assert_eq!(out, "tres\nachou\nstatus=1\n0\n");
    let (st, _) = run_sh("exit 7", &[]);
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 7")), "{st:?}");
}

/// Os mesmos roteiros do gate `SH pipe`/`SH script` do Core (`selftest::sh`).
#[test]
fn sh_gate_scripts() {
    let (st, out) = run_sh(
        "echo banana > lista.txt; echo maca >> lista.txt; echo banana >> lista.txt; echo uva >> lista.txt; \
         echo banana >> lista.txt; sort lista.txt | uniq -c | sort -nr | head -n 1; \
         grep -c a lista.txt; tr a-z A-Z < lista.txt | head -n 2",
        &[],
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(out, "      3 banana\n5\nBANANA\nMACA\n");
    let (st, out) = run_sh(
        "dobra() { echo $1$1; }; \
         for w in a b c; do dobra $w; done; \
         n=a; while [ $n != aaa ]; do n=${n}a; done; echo $n; \
         x=$(dobra z); echo \"[$x]\"; \
         case $x in zz) echo caso;; *) echo outro;; esac; \
         if grep -q nada /sys/nada 2>/dev/null; then echo sim; else echo status=$?; fi; exit 3",
        &[],
    );
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 3")), "{st:?}");
    assert_eq!(out, "aa\nbb\ncc\naaa\n[zz]\ncaso\nstatus=2\n");
}

/// Os apps antigos (`cat`, `ls`, `put`, `hexdump`...) agora usam os fluxos padrão e entram em pipes.
#[test]
fn sh_with_migrated_apps() {
    let (st, out) = run_sh(
        "echo conteudo | put p.txt; echo outro | put q.txt; cat p.txt q.txt | sort -r | head -n 1; \
         ls | grep -c txt; echo oi | cat | hexdump; mkdir d; ls | grep d; rm d; cat nada",
        &[],
    );
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 1")), "{st:?}");
    assert_eq!(
        out,
        "outro\n2\n00000000  6f 69 0a                                        |oi.|\nd/\ncat: não existe: nada\n"
    );
}

/// `cd` muda o diretório de trabalho do `sh` e dos programas que ele inicia (U0e).
#[test]
fn sh_cd_is_inherited() {
    let (st, out) = run_sh(
        "mkdir d; cd d; pwd; echo oi > a.txt; ls; cat a.txt; cd ..; pwd; ls d; cat d/a.txt; \
         cd d; echo $PWD; cd /; pwd; cat nada.txt",
        &[],
    );
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 1")), "{st:?}");
    assert_eq!(
        out,
        "/d\na.txt                 3\noi\n/\na.txt                 3\noi\n/d\n/\ncat: não existe: nada.txt\n"
    );
}

#[test]
fn sh_cd_gate_script() {
    let (st, out) = run_sh(
        "mkdir cwdg; cd cwdg; pwd; echo oi > a.txt; ls; cat a.txt; cd ..; pwd; cat cwdg/a.txt; \\
         rm cwdg/a.txt; rm cwdg",
        &[],
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(out, "/cwdg\na.txt                 3\noi\n/\noi\n");
}

#[test]
fn sed_cases() {
    ok("sed", &["s/a/X/g"], &["banana"], &[], "bXnXnX\n");
    ok("sed", &["s/\\(an\\)/[\\1]/g"], &["banana"], &[], "b[an][an]a\n");
    ok("sed", &["-E", "s/[0-9]+/<&>/g"], &["a12b345"], &[], "a<12>b<345>\n");
    ok("sed", &["-n", "2,3p"], &["1", "2", "3", "4"], &[], "2\n3\n");
    ok("sed", &["2d;$d"], &["1", "2", "3", "4"], &[], "1\n3\n");
    ok("sed", &["-e", "y/abc/xyz/", "-e", "2q"], &["abc", "cab", "bca"], &[], "xyz\nzxy\n");
    let (st, _) = run_tool("sed", &["s/a/b"], &["x"], &[]);
    assert!(matches!(&st, Status::AppError(m) if m.contains("código 1")), "{st:?}");
}

/// `diff` gera, `patch` aplica, confere e desfaz; bloco que não casa não grava nada (mesmo roteiro do gate).
#[test]
fn diff_patch_gate_script() {
    let (st, out) = run_sh(
        "echo um > pa; echo dois >> pa; echo tres >> pa; echo um > pb; echo DOIS >> pb; echo tres >> pb; \\
         diff pa pb > pd.diff; echo rc=$?; patch pa < pd.diff; diff pa pb; echo rc=$?; cat pa; \\
         patch -R pa < pd.diff; cat pa; echo rc=$?; \\
         echo x > pa; patch pa < pd.diff; echo rc=$?; cat pa; rm pa pb pd.diff",
        &[],
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(
        out,
        "rc=1\naplicado: pa\nrc=0\num\nDOIS\ntres\naplicado: pa\num\ndois\ntres\nrc=0\n\
         patch: pa: bloco #1 não casa (perto da linha 1)\npatch: nada foi alterado\nrc=1\nx\n"
    );
}

const PY_ZIP: &[u8] = include_bytes!("../../../libs/archive/tests/py.zip");
const UNSAFE_TAR: &[u8] = include_bytes!("../../../libs/archive/tests/unsafe.tar");

/// gzip, tar e unzip reais; mesmo roteiro e mesma saída dos gates `ARC *` do kernel.
#[test]
fn arc_gate_scripts() {
    let cases: [(&str, &str); 4] = [
        (
            "echo ola mundo > ga; gzip -k ga; zcat ga.gz; rm ga; gunzip ga.gz; cat ga; echo xyz | gzip | gunzip; rm ga",
            "ola mundo\nola mundo\nxyz\n",
        ),
        (
            "mkdir td; echo um > td/a; echo dois > td/b; tar -czf t.tgz td; tar -tf t.tgz; rm td/a; rm td/b; rm td; \\
             tar -xf t.tgz; cat td/a; cat td/b; rm td/a; rm td/b; rm td; rm t.tgz",
            "td/\ntd/a\ntd/b\num\ndois\n",
        ),
        (
            "unzip -q -d zd z.zip; cat zd/ola.txt; unzip -p z.zip sub/rep.txt | grep -c repete; \\
             rm zd/ola.txt; rm zd/sub/rep.txt; rm zd/sub; rm zd; rm z.zip",
            "ola mundo\n1\n",
        ),
        (
            "tar -xf unsafe.tar; echo rc=$?; cat ok.txt; cat evil.txt; cat abs.txt; cat lnk; rm ok.txt; rm unsafe.tar",
            "tar: '../evil.txt': componente '..' no caminho; entrada ignorada\n\
             tar: '/abs.txt': caminho absoluto; entrada ignorada\n\
             tar: 'lnk': link ou arquivo especial não é extraído; entrada ignorada\n\
             rc=2\nseguro\n\
             cat: não existe: evil.txt\ncat: não existe: abs.txt\ncat: não existe: lnk\n",
        ),
    ];
    for (script, want) in cases {
        let (st, out) = run_sh_bytes(script, &[("z.zip", PY_ZIP), ("unsafe.tar", UNSAFE_TAR)]);
        assert!(matches!(&st, Status::Ok) || script.contains("unsafe"), "{script}: {st:?}");
        assert_eq!(out, want, "{script}");
    }
}

/// Ferramentas de rede sobre o loopback; mesmo roteiro e saída dos gates `CLI ping|host` do Core
/// (a Linux Edition roda o mesmo roteiro em sockets reais).
#[test]
fn net_gate_scripts() {
    let (st, out) = run_sh_bytes(
        "host localhost; ifconfig | grep -c 'rede: ativa'; ping -c 2 127.0.0.1 | tail -n 1; \\
         echo x | nc 127.0.0.1 9 2>/dev/null; echo rc=$?; curl -s http://127.0.0.1:9/ 2>/dev/null; echo rc=$?",
        &[],
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(
        out,
        "localhost tem o endereço 127.0.0.1\n1\n--- 127.0.0.1: 2 enviados, 2 recebidos, 0% de perda\nrc=1\nrc=7\n"
    );
}
