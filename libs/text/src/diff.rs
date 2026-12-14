//! Diferença entre dois textos, linha a linha (Myers), e saída no formato unificado.
//!
//! Trabalha em bytes: as linhas guardam o `\n` do fim, então `"a"` e `"a\n"` são linhas diferentes
//! (como no `diff` do GNU, que então escreve `\ No newline at end of file`).

use alloc::string::String;
use alloc::vec::Vec;

/// Maior distância de edição que o algoritmo explora (a memória cresce com o quadrado dela).
/// Acima disso o miolo vira "apaga tudo, insere tudo": ainda é um diff correto, só não é mínimo.
const MAX_D: usize = 2500;

/// Divide em linhas mantendo o `\n` de cada uma.
pub fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            out.push(&data[start..=i]);
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Equal,
    Delete,
    Insert,
}

/// Uma linha do roteiro de edição: `a` e `b` são os índices (0-based) no texto velho e no novo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub op: Op,
    pub a: usize,
    pub b: usize,
}

/// Roteiro mínimo (em geral) que leva `a` a `b`.
pub fn diff(a: &[&[u8]], b: &[&[u8]]) -> Vec<Edit> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut out: Vec<Edit> = (0..pre).map(|i| Edit { op: Op::Equal, a: i, b: i }).collect();
    for e in myers(ma, mb) {
        out.push(Edit { op: e.op, a: e.a + pre, b: e.b + pre });
    }
    for k in 0..suf {
        out.push(Edit { op: Op::Equal, a: a.len() - suf + k, b: b.len() - suf + k });
    }
    out
}

fn myers(a: &[&[u8]], b: &[&[u8]]) -> Vec<Edit> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return replace_all(n, m);
    }
    let max = (n + m).min(MAX_D);
    let off = max as isize + 1;
    let mut v = alloc::vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found = None;
    'outer: for d in 0..=max as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]) {
                v[(off + k + 1) as usize]
            } else {
                v[(off + k - 1) as usize] + 1
            };
            let mut y = x - k;
            while (x as usize) < n && (y as usize) < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x as usize >= n && y as usize >= m {
                found = Some(d);
                break 'outer;
            }
            k += 2;
        }
    }
    let Some(dmax) = found else { return replace_all(n, m) };
    // Volta pelo rastro montando o roteiro de trás para frente.
    let mut edits = Vec::new();
    let (mut x, mut y) = (n as isize, m as isize);
    for d in (0..=dmax).rev() {
        let v = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]) { k + 1 } else { k - 1 };
        let prev_x = v[(off + prev_k) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            edits.push(Edit { op: Op::Equal, a: x as usize, b: y as usize });
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                edits.push(Edit { op: Op::Insert, a: x as usize, b: y as usize });
            } else {
                x -= 1;
                edits.push(Edit { op: Op::Delete, a: x as usize, b: y as usize });
            }
        }
    }
    edits.reverse();
    edits
}

fn replace_all(n: usize, m: usize) -> Vec<Edit> {
    let mut out: Vec<Edit> = (0..n).map(|i| Edit { op: Op::Delete, a: i, b: 0 }).collect();
    out.extend((0..m).map(|j| Edit { op: Op::Insert, a: n, b: j }));
    out
}

/// Há diferença entre os dois?
pub fn differs(edits: &[Edit]) -> bool {
    edits.iter().any(|e| e.op != Op::Equal)
}

/// Escreve o diff unificado. `old_label`/`new_label` vão nas linhas `---`/`+++` (já com data, se
/// quiser). Devolve vazio se não há diferença.
pub fn unified(old_label: &str, new_label: &str, a: &[&[u8]], b: &[&[u8]], context: usize) -> Vec<u8> {
    let edits = diff(a, b);
    let mut out: Vec<u8> = Vec::new();
    // Índices (no roteiro) dos blocos de mudança agrupados por proximidade.
    let changes: Vec<usize> = edits.iter().enumerate().filter(|(_, e)| e.op != Op::Equal).map(|(i, _)| i).collect();
    if changes.is_empty() {
        return out;
    }
    out.extend_from_slice(alloc::format!("--- {old_label}\n+++ {new_label}\n").as_bytes());
    let mut groups: Vec<(usize, usize)> = Vec::new(); // [primeira mudança, última mudança] no roteiro
    for &c in &changes {
        match groups.last_mut() {
            // Menos de 2·contexto linhas iguais entre duas mudanças: ficam no mesmo bloco.
            Some((_, last)) if c - *last - 1 <= 2 * context => *last = c,
            _ => groups.push((c, c)),
        }
    }
    for (first, last) in groups {
        // Início: até `context` linhas iguais antes da primeira mudança.
        let mut s = first;
        let mut taken = 0;
        while s > 0 && taken < context && edits[s - 1].op == Op::Equal {
            s -= 1;
            taken += 1;
        }
        let mut e = last + 1;
        let mut taken = 0;
        while e < edits.len() && taken < context && edits[e].op == Op::Equal {
            e += 1;
            taken += 1;
        }
        let slice = &edits[s..e];
        let old_len = slice.iter().filter(|x| x.op != Op::Insert).count();
        let new_len = slice.iter().filter(|x| x.op != Op::Delete).count();
        let (a0, b0) = {
            let f = slice[0];
            (f.a, f.b)
        };
        let old_start = if old_len == 0 { a0 } else { a0 + 1 };
        let new_start = if new_len == 0 { b0 } else { b0 + 1 };
        let range = |start: usize, len: usize| -> String {
            if len == 1 { alloc::format!("{start}") } else { alloc::format!("{start},{len}") }
        };
        out.extend_from_slice(alloc::format!("@@ -{} +{} @@\n", range(old_start, old_len), range(new_start, new_len)).as_bytes());
        for x in slice {
            let (mark, line) = match x.op {
                Op::Equal => (b' ', a[x.a]),
                Op::Delete => (b'-', a[x.a]),
                Op::Insert => (b'+', b[x.b]),
            };
            out.push(mark);
            out.extend_from_slice(line);
            if !line.ends_with(b"\n") {
                out.extend_from_slice(b"\n\\ No newline at end of file\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::String;

    fn lines(s: &str) -> Vec<&[u8]> {
        split_lines(s.as_bytes())
    }

    fn apply(a: &[&[u8]], b: &[&[u8]], edits: &[Edit]) -> Vec<u8> {
        let mut out = Vec::new();
        for e in edits {
            match e.op {
                Op::Equal => {
                    assert_eq!(a[e.a], b[e.b]);
                    out.extend_from_slice(a[e.a])
                }
                Op::Insert => out.extend_from_slice(b[e.b]),
                Op::Delete => {}
            }
        }
        out
    }

    fn check(a: &str, b: &str) -> usize {
        let (la, lb) = (lines(a), lines(b));
        let ed = diff(&la, &lb);
        assert_eq!(apply(&la, &lb, &ed), b.as_bytes(), "{a:?} → {b:?}");
        ed.iter().filter(|e| e.op != Op::Equal).count()
    }

    #[test]
    fn minimal_scripts() {
        assert_eq!(check("", ""), 0);
        assert_eq!(check("a\nb\n", "a\nb\n"), 0);
        assert_eq!(check("", "a\nb\n"), 2);
        assert_eq!(check("a\nb\n", ""), 2);
        assert_eq!(check("a\nb\nc\n", "a\nx\nc\n"), 2);
        assert_eq!(check("a\nb\nc\nd\ne\n", "a\nc\nd\ne\nf\n"), 2);
        assert_eq!(check("abcabba", "cbabac"), check("abcabba", "cbabac")); // só confere a reconstrução
        // o exemplo clássico do artigo de Myers (linhas = letras): distância mínima 5
        let a: String = "ABCABBA".chars().map(|c| format!("{c}\n")).collect();
        let b: String = "CBABAC".chars().map(|c| format!("{c}\n")).collect();
        assert_eq!(check(&a, &b), 5);
    }

    #[test]
    fn unified_format() {
        let a = lines("1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n");
        let b = lines("1\n2\n3\n4\nX\n6\n7\n8\n9\n10\n");
        let u = String::from_utf8(unified("a", "b", &a, &b, 3)).unwrap();
        assert_eq!(u, "--- a\n+++ b\n@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+X\n 6\n 7\n 8\n");
        assert!(unified("a", "b", &a, &a, 3).is_empty());
    }

    #[test]
    fn hunks_merge_or_split_by_context() {
        let a: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let mut b = a.clone();
        b = b.replace("\n3\n", "\nX\n").replace("\n18\n", "\nY\n");
        let (la, lb) = (lines(&a), lines(&b));
        let u = String::from_utf8(unified("a", "b", &la, &lb, 3)).unwrap();
        assert_eq!(u.matches("@@ -").count(), 2, "{u}");
        let u = String::from_utf8(unified("a", "b", &la, &lb, 20)).unwrap();
        assert_eq!(u.matches("@@ -").count(), 1);
    }

    #[test]
    fn single_line_and_empty_ranges() {
        let u = String::from_utf8(unified("a", "b", &lines("x\n"), &lines("y\n"), 3)).unwrap();
        assert_eq!(u, "--- a\n+++ b\n@@ -1 +1 @@\n-x\n+y\n");
        let u = String::from_utf8(unified("a", "b", &lines(""), &lines("novo\n"), 3)).unwrap();
        assert_eq!(u, "--- a\n+++ b\n@@ -0,0 +1 @@\n+novo\n");
        let u = String::from_utf8(unified("a", "b", &lines("velho\n"), &lines(""), 3)).unwrap();
        assert_eq!(u, "--- a\n+++ b\n@@ -1 +0,0 @@\n-velho\n");
    }

    #[test]
    fn no_newline_at_end() {
        let u = String::from_utf8(unified("a", "b", &lines("x\ny"), &lines("x\ny\n"), 3)).unwrap();
        assert_eq!(u, "--- a\n+++ b\n@@ -1,2 +1,2 @@\n x\n-y\n\\ No newline at end of file\n+y\n");
    }

    #[test]
    fn huge_distance_falls_back_to_replace() {
        let a: String = (0..3000).map(|i| format!("a{i}\n")).collect();
        let b: String = (0..3000).map(|i| format!("b{i}\n")).collect();
        assert_eq!(check(&a, &b), 6000);
    }
}
