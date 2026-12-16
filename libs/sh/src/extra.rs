//! Comandos pequenos embutidos no `sh` (ficam no próprio interpretador, sem um app WASM cada):
//! `seq`, `printf`, `basename`, `dirname`, `clear`, `touch`, `cp`, `mv`, `rmdir`, `tee`, `mktemp`
//! e `sleep`. Usam só o [`Host`] (arquivos, listagem, pastas, remover, esperar).

use crate::interp::Host;

/// Resultado de um comando embutido.
pub struct Outcome {
    pub code: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    /// Consumiu toda a entrada (o `tee`).
    pub ate_stdin: bool,
}

impl Outcome {
    fn new() -> Self {
        Outcome { code: 0, out: Vec::new(), err: Vec::new(), ate_stdin: false }
    }
    fn say(&mut self, s: &str) {
        self.out.extend_from_slice(s.as_bytes());
    }
    fn fail(&mut self, name: &str, msg: &str) {
        self.err.extend_from_slice(format!("{name}: {msg}\n").as_bytes());
        self.code = 1;
    }
}

/// Nomes tratados aqui.
pub const NAMES: &[&str] = &["seq", "printf", "basename", "dirname", "clear", "touch", "cp", "mv", "rmdir", "tee", "mktemp", "sleep"];

/// Roda `argv[0]` se for um dos comandos acima. `stdin`: o que resta da entrada (`None` = terminal).
pub fn run(host: &mut dyn Host, argv: &[String], stdin: Option<&[u8]>) -> Option<Outcome> {
    let name = argv.first()?.as_str();
    if !NAMES.contains(&name) {
        return None;
    }
    let args = &argv[1..];
    let mut o = Outcome::new();
    match name {
        "seq" => seq(args, &mut o),
        "printf" => printf(args, &mut o),
        "basename" => basename(args, &mut o),
        "dirname" => dirname(args, &mut o),
        "clear" => o.say("\x1b[2J\x1b[H"),
        "touch" => touch(host, args, &mut o),
        "cp" => cp(host, args, &mut o),
        "mv" => mv(host, args, &mut o),
        "rmdir" => rmdir(host, args, &mut o),
        "tee" => tee(host, args, stdin, &mut o),
        "mktemp" => mktemp(host, args, &mut o),
        "sleep" => sleep(host, args, &mut o),
        _ => return None,
    }
    Some(o)
}

fn usage(o: &mut Outcome, name: &str, text: &str) {
    o.err.extend_from_slice(format!("uso: {name} {text}\n").as_bytes());
    o.code = 2;
}

// --- seq ---------------------------------------------------------------------------------------

fn seq(args: &[String], o: &mut Outcome) {
    let mut sep = "\n".to_string();
    let mut nums: Vec<&String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-s" && i + 1 < args.len() {
            sep = unescape(&args[i + 1]);
            i += 2;
        } else {
            nums.push(&args[i]);
            i += 1;
        }
    }
    let parse = |s: &String| s.parse::<i64>().ok();
    let (first, inc, last) = match nums.as_slice() {
        [l] => (Some(1), Some(1), parse(l)),
        [f, l] => (parse(f), Some(1), parse(l)),
        [f, i, l] => (parse(f), parse(i), parse(l)),
        _ => return usage(o, "seq", "[-s sep] [início [passo]] fim"),
    };
    let (Some(first), Some(inc), Some(last)) = (first, inc, last) else {
        return o.fail("seq", "número inválido");
    };
    if inc == 0 {
        return o.fail("seq", "o passo não pode ser zero");
    }
    let mut n = first;
    let mut count = 0usize;
    while (inc > 0 && n <= last) || (inc < 0 && n >= last) {
        if count > 0 {
            o.say(&sep);
        }
        o.say(&n.to_string());
        count += 1;
        if count > 1_000_000 {
            return o.fail("seq", "sequência longa demais");
        }
        match n.checked_add(inc) {
            Some(v) => n = v,
            None => break,
        }
    }
    if count > 0 {
        o.say("\n");
    }
}

// --- printf ------------------------------------------------------------------------------------

/// Interpreta `\n`, `\t`, `\\`, `\r`, `\a`, `\e`, `\0NNN` (octal) e `\xHH`.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b[i] {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'a' => out.push(7),
            b'e' => out.push(27),
            b'\\' => out.push(b'\\'),
            b'0'..=b'7' => {
                let mut v = 0u32;
                let mut n = 0;
                while i < b.len() && n < 3 && (b'0'..=b'7').contains(&b[i]) {
                    v = v * 8 + u32::from(b[i] - b'0');
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
                continue;
            }
            b'x' => {
                let mut v = 0u32;
                let mut n = 0;
                i += 1;
                while i < b.len() && n < 2 && b[i].is_ascii_hexdigit() {
                    v = v * 16 + (b[i] as char).to_digit(16).unwrap_or(0);
                    i += 1;
                    n += 1;
                }
                if n == 0 {
                    out.extend_from_slice(b"\\x");
                } else {
                    out.push(v as u8);
                }
                continue;
            }
            c => {
                out.push(b'\\');
                out.push(c);
            }
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pad(s: String, width: usize, left: bool, zero: bool) -> String {
    let len = s.chars().count();
    if len >= width {
        return s;
    }
    let fill = width - len;
    if left {
        format!("{s}{}", " ".repeat(fill))
    } else if zero {
        // zeros depois do sinal
        match s.strip_prefix('-') {
            Some(rest) => format!("-{}{rest}", "0".repeat(fill)),
            None => format!("{}{s}", "0".repeat(fill)),
        }
    } else {
        format!("{}{s}", " ".repeat(fill))
    }
}

fn num_arg(a: &str, bad: &mut bool) -> i64 {
    if a.is_empty() {
        return 0;
    }
    if let Some(c) = a.strip_prefix('\'').or_else(|| a.strip_prefix('"')) {
        return c.chars().next().map_or(0, |c| c as i64);
    }
    if let Some(h) = a.strip_prefix("0x").or_else(|| a.strip_prefix("0X")) {
        if let Ok(v) = i64::from_str_radix(h, 16) {
            return v;
        }
    }
    match a.parse::<i64>() {
        Ok(v) => v,
        Err(_) => {
            *bad = true;
            0
        }
    }
}

fn printf(args: &[String], o: &mut Outcome) {
    let Some(fmt) = args.first() else {
        return usage(o, "printf", "formato [argumentos...]");
    };
    let rest = &args[1..];
    let f: Vec<char> = fmt.chars().collect();
    let mut used = 0usize;
    let mut bad = false;
    let mut text = String::new();
    loop {
        let before = used;
        let mut i = 0;
        let mut consumed_spec = false;
        while i < f.len() {
            let c = f[i];
            if c == '\\' && i + 1 < f.len() {
                // monta a sequência de escape inteira e interpreta
                let mut j = i + 1;
                if matches!(f[j], '0'..='7') {
                    let mut n = 0;
                    while j < f.len() && n < 3 && matches!(f[j], '0'..='7') {
                        j += 1;
                        n += 1;
                    }
                } else if f[j] == 'x' {
                    j += 1;
                    let mut n = 0;
                    while j < f.len() && n < 2 && f[j].is_ascii_hexdigit() {
                        j += 1;
                        n += 1;
                    }
                } else {
                    j += 1;
                }
                let seq: String = f[i..j].iter().collect();
                text.push_str(&unescape(&seq));
                i = j;
                continue;
            }
            if c != '%' {
                text.push(c);
                i += 1;
                continue;
            }
            i += 1;
            if i >= f.len() {
                text.push('%');
                break;
            }
            if f[i] == '%' {
                text.push('%');
                i += 1;
                continue;
            }
            let (mut left, mut zero, mut plus) = (false, false, false);
            while i < f.len() && matches!(f[i], '-' | '0' | '+' | ' ' | '#') {
                match f[i] {
                    '-' => left = true,
                    '0' => zero = true,
                    '+' => plus = true,
                    _ => {}
                }
                i += 1;
            }
            let mut width = 0usize;
            while i < f.len() && f[i].is_ascii_digit() {
                width = width * 10 + f[i].to_digit(10).unwrap_or(0) as usize;
                i += 1;
            }
            let mut prec: Option<usize> = None;
            if i < f.len() && f[i] == '.' {
                i += 1;
                let mut p = 0usize;
                while i < f.len() && f[i].is_ascii_digit() {
                    p = p * 10 + f[i].to_digit(10).unwrap_or(0) as usize;
                    i += 1;
                }
                prec = Some(p);
            }
            let Some(&conv) = f.get(i) else {
                break;
            };
            i += 1;
            consumed_spec = true;
            let arg = rest.get(used).map(String::as_str);
            used += 1;
            let piece = match conv {
                's' => {
                    let s = arg.unwrap_or("").to_string();
                    let s = match prec {
                        Some(p) => s.chars().take(p).collect(),
                        None => s,
                    };
                    pad(s, width, left, false)
                }
                'b' => pad(unescape(arg.unwrap_or("")), width, left, false),
                'c' => pad(arg.unwrap_or("").chars().next().map(String::from).unwrap_or_default(), width, left, false),
                'd' | 'i' => {
                    let v = num_arg(arg.unwrap_or("0"), &mut bad);
                    let s = if plus && v >= 0 { format!("+{v}") } else { v.to_string() };
                    pad(s, width, left, zero)
                }
                'u' => pad((num_arg(arg.unwrap_or("0"), &mut bad) as u64).to_string(), width, left, zero),
                'x' => pad(format!("{:x}", num_arg(arg.unwrap_or("0"), &mut bad)), width, left, zero),
                'X' => pad(format!("{:X}", num_arg(arg.unwrap_or("0"), &mut bad)), width, left, zero),
                'o' => pad(format!("{:o}", num_arg(arg.unwrap_or("0"), &mut bad)), width, left, zero),
                other => {
                    o.fail("printf", &format!("conversão desconhecida: %{other}"));
                    return;
                }
            };
            text.push_str(&piece);
        }
        // repete o formato enquanto sobrarem argumentos (e ele consome algum)
        if !consumed_spec || used >= rest.len() || used == before {
            break;
        }
    }
    o.say(&text);
    if bad {
        o.err.extend_from_slice(b"printf: n\xc3\xbamero inv\xc3\xa1lido\n");
        o.code = 1;
    }
}

// --- basename / dirname ------------------------------------------------------------------------

fn base_of(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.is_empty() { String::new() } else { "/".to_string() };
    }
    t.rsplit('/').next().unwrap_or(t).to_string()
}

fn dir_of(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.is_empty() { ".".to_string() } else { "/".to_string() };
    }
    match t.rfind('/') {
        None => ".".to_string(),
        Some(i) => {
            let d = t[..i].trim_end_matches('/');
            if d.is_empty() { "/".to_string() } else { d.to_string() }
        }
    }
}

fn basename(args: &[String], o: &mut Outcome) {
    let (Some(p), None | Some(_)) = (args.first(), args.get(1)) else {
        return usage(o, "basename", "caminho [sufixo]");
    };
    if args.len() > 2 {
        return usage(o, "basename", "caminho [sufixo]");
    }
    let mut b = base_of(p);
    if let Some(suf) = args.get(1) {
        if !suf.is_empty() && b.len() > suf.len() && b.ends_with(suf.as_str()) {
            b.truncate(b.len() - suf.len());
        }
    }
    o.say(&format!("{b}\n"));
}

fn dirname(args: &[String], o: &mut Outcome) {
    if args.is_empty() {
        return usage(o, "dirname", "caminho...");
    }
    for p in args {
        o.say(&format!("{}\n", dir_of(p)));
    }
}

// --- arquivos ----------------------------------------------------------------------------------

fn exists(host: &mut dyn Host, path: &str) -> bool {
    host.list_dir(path).is_ok() || host.read_file(path).is_ok()
}

fn is_dir(host: &mut dyn Host, path: &str) -> bool {
    host.list_dir(path).is_ok()
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

fn touch(host: &mut dyn Host, args: &[String], o: &mut Outcome) {
    if args.is_empty() {
        return usage(o, "touch", "arquivo...");
    }
    for p in args {
        if exists(host, p) {
            continue; // sem horário de modificação no sistema de arquivos: nada a atualizar
        }
        if let Err(e) = host.write_file(p, b"", false) {
            o.fail("touch", &format!("{p}: {e}"));
        }
    }
}

fn copy_tree(host: &mut dyn Host, from: &str, to: &str, recursive: bool, o: &mut Outcome, depth: u32) {
    if is_dir(host, from) {
        if !recursive {
            return o.fail("cp", &format!("{from} é uma pasta (use -r)"));
        }
        if depth > 32 {
            return o.fail("cp", "pastas aninhadas demais");
        }
        if !is_dir(host, to) {
            if let Err(e) = host.mkdir(to) {
                return o.fail("cp", &format!("{to}: {e}"));
            }
        }
        match host.list_dir(from) {
            Ok(entries) => {
                for (n, _) in entries {
                    copy_tree(host, &join(from, &n), &join(to, &n), recursive, o, depth + 1);
                }
            }
            Err(e) => o.fail("cp", &format!("{from}: {e}")),
        }
        return;
    }
    match host.read_file(from) {
        Ok(d) => {
            if let Err(e) = host.write_file(to, &d, false) {
                o.fail("cp", &format!("{to}: {e}"));
            }
        }
        Err(e) => o.fail("cp", &format!("{from}: {e}")),
    }
}

fn cp(host: &mut dyn Host, args: &[String], o: &mut Outcome) {
    let recursive = args.iter().any(|a| a == "-r" || a == "-R");
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-') || a.as_str() == "-").collect();
    if paths.len() < 2 {
        return usage(o, "cp", "[-r] origem... destino");
    }
    let (dst, srcs) = paths.split_last().map(|(d, s)| (d.as_str(), s)).unwrap_or(("", &[]));
    let dst_dir = is_dir(host, dst);
    if srcs.len() > 1 && !dst_dir {
        return o.fail("cp", &format!("{dst}: o destino precisa ser uma pasta"));
    }
    for s in srcs {
        let s = s.as_str();
        let to = if dst_dir { join(dst, &base_of(s)) } else { dst.to_string() };
        if to.trim_end_matches('/') == s.trim_end_matches('/') {
            o.fail("cp", &format!("{s}: origem e destino são o mesmo"));
            continue;
        }
        copy_tree(host, s, &to, recursive, o, 0);
    }
}

fn mv(host: &mut dyn Host, args: &[String], o: &mut Outcome) {
    let paths: Vec<&String> = args.iter().filter(|a| !a.starts_with('-') || a.as_str() == "-").collect();
    if paths.len() < 2 {
        return usage(o, "mv", "origem... destino");
    }
    let (dst, srcs) = paths.split_last().map(|(d, s)| (d.as_str(), s)).unwrap_or(("", &[]));
    let dst_dir = is_dir(host, dst);
    if srcs.len() > 1 && !dst_dir {
        return o.fail("mv", &format!("{dst}: o destino precisa ser uma pasta"));
    }
    for s in srcs {
        let s = s.as_str();
        if !exists(host, s) {
            o.fail("mv", &format!("{s}: não existe"));
            continue;
        }
        let to = if dst_dir { join(dst, &base_of(s)) } else { dst.to_string() };
        if to.trim_end_matches('/') == s.trim_end_matches('/') {
            o.fail("mv", &format!("{s}: origem e destino são o mesmo"));
            continue;
        }
        // Sem `rename` no `fs` comum (ele exige a capability `sysinfo`): copia e apaga a origem.
        let before = o.code;
        copy_tree(host, s, &to, true, o, 0);
        if o.code != before {
            continue; // a cópia falhou: a origem fica
        }
        if let Err(e) = remove_tree(host, s, 0) {
            o.fail("mv", &format!("{s}: {e}"));
        }
    }
}

fn remove_tree(host: &mut dyn Host, path: &str, depth: u32) -> Result<(), String> {
    if is_dir(host, path) {
        if depth > 32 {
            return Err("pastas aninhadas demais".to_string());
        }
        for (n, _) in host.list_dir(path)? {
            remove_tree(host, &join(path, &n), depth + 1)?;
        }
    }
    host.remove(path)
}

fn rmdir(host: &mut dyn Host, args: &[String], o: &mut Outcome) {
    if args.is_empty() {
        return usage(o, "rmdir", "pasta...");
    }
    for p in args {
        match host.list_dir(p) {
            Err(_) => o.fail("rmdir", &format!("{p}: não é uma pasta")),
            Ok(v) if !v.is_empty() => o.fail("rmdir", &format!("{p}: a pasta não está vazia")),
            Ok(_) => {
                if let Err(e) = host.remove(p) {
                    o.fail("rmdir", &format!("{p}: {e}"));
                }
            }
        }
    }
}

fn tee(host: &mut dyn Host, args: &[String], stdin: Option<&[u8]>, o: &mut Outcome) {
    let append = args.iter().any(|a| a == "-a");
    let files: Vec<&String> = args.iter().filter(|a| a.as_str() != "-a").collect();
    let data: Vec<u8> = match stdin {
        Some(d) => d.to_vec(),
        None => {
            let mut v = Vec::new();
            while let Some(l) = host.read_line() {
                v.extend_from_slice(l.as_bytes());
                v.push(b'\n');
            }
            v
        }
    };
    o.out.extend_from_slice(&data);
    o.ate_stdin = true;
    for f in files {
        if let Err(e) = host.write_file(f, &data, append) {
            o.fail("tee", &format!("{f}: {e}"));
        }
    }
}

fn mktemp(host: &mut dyn Host, args: &[String], o: &mut Outcome) {
    let dir = args.iter().any(|a| a == "-d");
    let template = args.iter().find(|a| !a.starts_with('-')).cloned().unwrap_or_else(|| "tmp.XXXXXX".to_string());
    let Some(at) = template.rfind("XXXXXX") else {
        return o.fail("mktemp", "o modelo precisa terminar em XXXXXX");
    };
    const ALPHA: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut seed = host.now_ms() ^ 0x9E37_79B9_7F4A_7C15;
    for _ in 0..64 {
        let mut name = template.clone();
        let mut tail = String::new();
        for _ in 0..6 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            tail.push(ALPHA[((seed >> 33) % ALPHA.len() as u64) as usize] as char);
        }
        name.replace_range(at..at + 6, &tail);
        if exists(host, &name) {
            continue;
        }
        let made = if dir { host.mkdir(&name) } else { host.write_file(&name, b"", false) };
        match made {
            Ok(()) => return o.say(&format!("{name}\n")),
            Err(e) => return o.fail("mktemp", &format!("{name}: {e}")),
        }
    }
    o.fail("mktemp", "não achou um nome livre");
}

fn sleep(host: &mut dyn Host, args: &[String], o: &mut Outcome) {
    let Some(a) = args.first() else {
        return usage(o, "sleep", "segundos");
    };
    let secs: f64 = match a.parse() {
        Ok(v) if v >= 0.0 && f64::is_finite(v) => v,
        _ => return o.fail("sleep", &format!("tempo inválido: {a}")),
    };
    host.sleep_ms((secs * 1000.0) as u64);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(base_of("/a/b.txt"), "b.txt");
        assert_eq!(base_of("/a/b/"), "b");
        assert_eq!(base_of("/"), "/");
        assert_eq!(dir_of("/a/b.txt"), "/a");
        assert_eq!(dir_of("b.txt"), ".");
        assert_eq!(dir_of("/b"), "/");
        assert_eq!(dir_of("a/b/"), "a");
        assert_eq!(unescape("a\\nb\\x41\\101\\\\"), "a\nbAA\\");
    }

    fn pf(args: &[&str]) -> String {
        let mut o = Outcome::new();
        printf(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &mut o);
        String::from_utf8(o.out).unwrap()
    }

    #[test]
    fn printf_formats() {
        assert_eq!(pf(&["%s=%d\\n", "a", "5"]), "a=5\n");
        assert_eq!(pf(&["%05d|%-4s|%4s|%x|%o|%c", "42", "ab", "cd", "255", "8", "zeta"]), "00042|ab  |  cd|ff|10|z");
        assert_eq!(pf(&["%s\\n", "a", "b", "c"]), "a\nb\nc\n");
        assert_eq!(pf(&["100%%\\n"]), "100%\n");
        assert_eq!(pf(&["%.2s\\n", "abcdef"]), "ab\n");
        assert_eq!(pf(&["%d\\n", "'A"]), "65\n");
    }

    #[test]
    fn seq_forms() {
        let run1 = |a: &[&str]| {
            let mut o = Outcome::new();
            seq(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &mut o);
            String::from_utf8(o.out).unwrap()
        };
        assert_eq!(run1(&["3"]), "1\n2\n3\n");
        assert_eq!(run1(&["2", "4"]), "2\n3\n4\n");
        assert_eq!(run1(&["10", "-4", "0"]), "10\n6\n2\n");
        assert_eq!(run1(&["-s", ",", "3"]), "1,2,3\n");
        assert_eq!(run1(&["5", "1"]), "");
    }
}
