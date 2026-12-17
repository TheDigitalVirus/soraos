//! Conformance U1 "CLI text" na Linux Edition: os mesmos casos de
//! `libs/appvm/tests/conformance_u1.rs`, com os apps reais (`apps/<nome>`).
//! (`env` fica de fora: o ambiente do sorad inclui `SORA_EDITION`.)

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use sora_host_common::Manifest;
use sorad::Runtime;
use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

static BUILD: Mutex<()> = Mutex::new(());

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

fn run_tool(name: &str, args: &[&str], stdin: &[&str]) -> (Result<(), String>, String) {
    let manifest = Manifest::parse(&format!(
        "name = \"{name}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\"]"
    ))
    .unwrap();
    let home = std::env::temp_dir().join(format!("sorad-u1-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = home;
    rt.args = args.iter().map(|s| s.to_string()).collect();
    rt.term_input = Some(stdin.iter().map(|s| s.to_string()).collect());
    let out = rt.run_bytes(manifest, &app(name)).unwrap();
    (out.result, out.term_output)
}

fn ok(name: &str, args: &[&str], stdin: &[&str], want: &str) {
    let (r, out) = run_tool(name, args, stdin);
    assert_eq!(r, Ok(()), "{name} {args:?}");
    assert_eq!(out, want, "{name} {args:?}");
}

#[test]
fn exit_codes() {
    assert_eq!(run_tool("true", &[], &[]).0, Ok(()));
    let (r, _) = run_tool("false", &[], &[]);
    assert!(r.unwrap_err().contains("código 1"));
}

#[test]
fn head_and_tail() {
    let t = ["1", "2", "3", "4", "5"];
    ok("head", &["-n", "2"], &t, "1\n2\n");
    ok("tail", &["-n", "2"], &t, "4\n5\n");
}

#[test]
fn wc_cut_tr() {
    ok("wc", &[], &["um dois", "tres"], " 2  3 13\n");
    ok("cut", &["-d:", "-f2"], &["a:b:c", "d:e:f"], "b\ne\n");
    ok("tr", &["a-z", "A-Z"], &["ola"], "OLA\n");
}

#[test]
fn sort_uniq_cksum() {
    ok("sort", &["-u"], &["b", "a", "b"], "a\nb\n");
    ok("sort", &["-nr"], &["9", "10", "100"], "100\n10\n9\n");
    ok("uniq", &["-c"], &["a", "a", "b"], "      2 a\n      1 b\n");
    ok("cksum", &[], &["123456789"], "1552147931 10\n");
}

#[test]
fn grep_cases() {
    ok("grep", &["-n", "gato"], &["um gato", "dois cães", "gatos"], "1:um gato\n3:gatos\n");
    ok("grep", &["-c", "-E", "^(a|b)"], &["ab", "ca", "b"], "2\n");
    ok("grep", &["-o", "[0-9]+"], &["a 12 b 345"], "12\n345\n");
    let (r, _) = run_tool("grep", &["zebra"], &["gato"]);
    assert!(r.unwrap_err().contains("código 1"));
}

/// Roda `sh -c script` na Linux Edition, com as ferramentas de texto instaladas num diretório de apps.
fn run_sh(script: &str) -> (Result<(), String>, String) {
    run_sh_files(script, &[])
}

fn run_sh_files(script: &str, files: &[(&str, &[u8])]) -> (Result<(), String>, String) {
    let dir = std::env::temp_dir().join(format!("sorad-u1-apps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for t in ["head", "tail", "sort", "uniq", "grep", "wc", "tr", "cut", "cksum", "cat", "ls", "put", "hexdump", "mkdir", "rm", "sed", "diff", "patch", "gzip", "gunzip", "zcat", "tar", "unzip", "ping", "host", "ifconfig", "nc", "curl", "wget", "poweroff", "sh"] {
        let d = dir.join(t);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("{t}.wasm")), app(t)).unwrap();
        let caps = match t {
            "sh" => "\"term\", \"fs\", \"proc\", \"ipc\"",
            "tar" | "unzip" => "\"term\", \"fs\", \"sysinfo\"",
            "poweroff" => "\"term\", \"power\"",
            "ping" | "host" | "ifconfig" | "nc" | "curl" | "wget" => "\"term\", \"fs\", \"net\"",
            _ => "\"term\", \"fs\"",
        };
        std::fs::write(
            d.join("app.toml"),
            format!("name = \"{t}\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [{caps}]\n"),
        )
        .unwrap();
    }
    let manifest = Manifest::parse(
        "name = \"sh\"\nversion = \"0.1.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"fs\", \"proc\", \"ipc\"]",
    )
    .unwrap();
    let home = std::env::temp_dir().join(format!("sorad-u1-sh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    for (name, data) in files {
        std::fs::write(home.join(name), data).unwrap();
    }
    let mut rt = Runtime::new().unwrap();
    rt.echo_logs = false;
    rt.echo_term = false;
    rt.home = home;
    rt.apps_dirs = vec![dir];
    rt.args = vec!["-c".into(), script.into()];
    rt.term_input = Some(Vec::new());
    let out = rt.run_bytes(manifest, &app("sh")).unwrap();
    (out.result, out.term_output)
}

#[test]
fn sh_gate_scripts() {
    let (r, out) = run_sh(
        "echo banana > lista.txt; echo maca >> lista.txt; echo banana >> lista.txt; echo uva >> lista.txt; \
         echo banana >> lista.txt; sort lista.txt | uniq -c | sort -nr | head -n 1; \
         grep -c a lista.txt; tr a-z A-Z < lista.txt | head -n 2",
    );
    assert_eq!(r, Ok(()));
    assert_eq!(out, "      3 banana\n5\nBANANA\nMACA\n");
    let (r, out) = run_sh(
        "dobra() { echo $1$1; }; \
         for w in a b c; do dobra $w; done; \
         n=a; while [ $n != aaa ]; do n=${n}a; done; echo $n; \
         x=$(dobra z); echo \"[$x]\"; \
         case $x in zz) echo caso;; *) echo outro;; esac; \
         if grep -q nada /sys/nada 2>/dev/null; then echo sim; else echo status=$?; fi; exit 3",
    );
    assert!(r.unwrap_err().contains("código 3"));
    assert_eq!(out, "aa\nbb\ncc\naaa\n[zz]\ncaso\nstatus=2\n");
}

/// Os apps antigos (`cat`, `ls`, `put`, `hexdump`...) agora usam os fluxos padrão e entram em pipes.
#[test]
fn sh_with_migrated_apps() {
    let (r, out) = run_sh(
        "echo conteudo | put p.txt; echo outro | put q.txt; cat p.txt q.txt | sort -r | head -n 1; \
         ls | grep -c txt; echo oi | cat | hexdump; mkdir d; ls | grep d; rm d; cat nada",
    );
    assert!(r.unwrap_err().contains("código 1"));
    assert_eq!(
        out,
        "outro\n2\n00000000  6f 69 0a                                        |oi.|\nd/\ncat: não existe: nada\n"
    );
}

#[test]
fn sh_cd_is_inherited() {
    let (r, out) = run_sh(
        "mkdir d; cd d; pwd; echo oi > a.txt; ls; cat a.txt; cd ..; pwd; ls d; cat d/a.txt; \
         cd d; echo $PWD; cd /; pwd; cat nada.txt",
    );
    assert!(r.unwrap_err().contains("código 1"));
    assert_eq!(
        out,
        "/d\na.txt                 3\noi\n/\na.txt                 3\noi\n/d\n/\ncat: não existe: nada.txt\n"
    );
}

/// `poweroff` (capability `power`, ADR-042): a Linux Edition recusa com a mensagem combinada, e o
/// `sh` (sem a capability) só roda o app.
#[test]
fn poweroff_is_refused_on_linux_edition() {
    let (r, out) = run_sh("poweroff");
    assert!(r.unwrap_err().contains("código 1"));
    assert!(out.contains("a Linux Edition não desliga o computador"), "{out}");
}

#[test]
fn sed_cases() {
    ok("sed", &["s/a/X/g"], &["banana"], "bXnXnX\n");
    ok("sed", &["s/\\(an\\)/[\\1]/g"], &["banana"], "b[an][an]a\n");
    ok("sed", &["-E", "s/[0-9]+/<&>/g"], &["a12b345"], "a<12>b<345>\n");
    ok("sed", &["-n", "2,3p"], &["1", "2", "3", "4"], "2\n3\n");
    ok("sed", &["2d;$d"], &["1", "2", "3", "4"], "1\n3\n");
    ok("sed", &["-e", "y/abc/xyz/", "-e", "2q"], &["abc", "cab", "bca"], "xyz\nzxy\n");
    let (r, _) = run_tool("sed", &["s/a/b"], &["x"]);
    assert!(r.unwrap_err().contains("código 1"));
}

/// `diff` gera, `patch` aplica, confere e desfaz; bloco que não casa não grava nada (mesmo roteiro do gate).
#[test]
fn diff_patch_gate_script() {
    let (r, out) = run_sh(
        "echo um > pa; echo dois >> pa; echo tres >> pa; echo um > pb; echo DOIS >> pb; echo tres >> pb; \
         diff pa pb > pd.diff; echo rc=$?; patch pa < pd.diff; diff pa pb; echo rc=$?; cat pa; \
         patch -R pa < pd.diff; cat pa; echo rc=$?; \
         echo x > pa; patch pa < pd.diff; echo rc=$?; cat pa; rm pa pb pd.diff",
    );
    assert_eq!(r, Ok(()));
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
        let (_r, out) = run_sh_files(script, &[("z.zip", PY_ZIP), ("unsafe.tar", UNSAFE_TAR)]);
        assert_eq!(out, want, "{script}");
    }
}

/// Mesmo roteiro de `net_gate_scripts` do appvm, em sockets reais de loopback.
#[test]
fn net_gate_scripts() {
    let (r, out) = run_sh_files(
        "host localhost; ifconfig | grep -c 'rede: ativa'; ping -c 2 127.0.0.1 | tail -n 1; \\
         echo x | nc 127.0.0.1 9 2>/dev/null; echo rc=$?; curl -s http://127.0.0.1:9/ 2>/dev/null; echo rc=$?",
        &[],
    );
    assert_eq!(r, Ok(()));
    assert_eq!(
        out,
        "localhost tem o endereço 127.0.0.1\n1\n--- 127.0.0.1: 2 enviados, 2 recebidos, 0% de perda\nrc=1\nrc=7\n"
    );
}

/// `nc`, `curl` e `wget` contra um servidor de verdade (thread com `std::net`).
#[test]
fn net_tools_over_real_sockets() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let mut conn = conn;
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                let n = conn.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if req.starts_with("GET /ola") {
                    let body = "ola da rede\n";
                    let _ = write!(conn, "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                } else if req.starts_with("GET /vai") {
                    let _ = write!(conn, "HTTP/1.0 302 Found\r\nLocation: /ola\r\n\r\n");
                } else if req.starts_with("GET ") {
                    let _ = write!(conn, "HTTP/1.0 404 Not Found\r\n\r\nnada");
                } else {
                    let _ = conn.write_all(&buf[..n]); // eco para o nc
                }
            });
        }
    });
    let script = format!(
        "curl -s http://127.0.0.1:{port}/ola; curl -sL http://127.0.0.1:{port}/vai; \\
         curl -sf http://127.0.0.1:{port}/x 2>/dev/null; echo rc=$?; \\
         wget -q -O - http://127.0.0.1:{port}/ola; wget -q http://127.0.0.1:{port}/ola; cat ola; \\
         echo SORAOS-NC | nc -w 2 127.0.0.1 {port}"
    );
    let (r, out) = run_sh_files(&script, &[]);
    assert_eq!(r, Ok(()));
    assert_eq!(out, "ola da rede\nola da rede\nrc=22\nola da rede\nola da rede\nSORAOS-NC\n");
}
