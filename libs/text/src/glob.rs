//! Padrões de nome de arquivo (`* ? [abc] [a-z] [!x]`, `\\` escapa).

extern crate alloc;
use alloc::vec::Vec;

/// Casa `name` com o padrão `pat` (sem `/`).
pub fn matches(pat: &str, name: &str, icase: bool) -> bool {
    let fold = |c: char| if icase { c.to_lowercase().next().unwrap_or(c) } else { c };
    let p: alloc::vec::Vec<char> = pat.chars().map(fold).collect();
    let t: alloc::vec::Vec<char> = name.chars().map(fold).collect();
    // programação dinâmica: m[j] = o padrão consumido até aqui casa t[..j]
    let mut cur = alloc::vec![false; t.len() + 1];
    cur[0] = true;
    let mut i = 0;
    while i < p.len() {
        let mut next = alloc::vec![false; t.len() + 1];
        match p[i] {
            '*' => {
                let mut any = false;
                for j in 0..=t.len() {
                    any |= cur[j];
                    next[j] = any;
                }
                i += 1;
            }
            '?' => {
                for j in 0..t.len() {
                    next[j + 1] = cur[j];
                }
                i += 1;
            }
            '[' => {
                let mut k = i + 1;
                let neg = matches!(p.get(k), Some('!' | '^'));
                if neg { k += 1; }
                let start = k;
                let mut set: Vec<(char, char)> = Vec::new();
                while k < p.len() && (p[k] != ']' || k == start) {
                    if k + 2 < p.len() && p[k + 1] == '-' && p[k + 2] != ']' {
                        set.push((p[k], p[k + 2]));
                        k += 3;
                    } else {
                        set.push((p[k], p[k]));
                        k += 1;
                    }
                }
                if k >= p.len() {
                    // colchete sem fim: `[` literal
                    for j in 0..t.len() {
                        next[j + 1] = cur[j] && t[j] == '[';
                    }
                    i += 1;
                } else {
                    for j in 0..t.len() {
                        next[j + 1] = cur[j] && (set.iter().any(|&(a, b)| t[j] >= a && t[j] <= b) != neg);
                    }
                    i = k + 1;
                }
            }
            '\\' if i + 1 < p.len() => {
                for j in 0..t.len() {
                    next[j + 1] = cur[j] && t[j] == p[i + 1];
                }
                i += 2;
            }
            c => {
                for j in 0..t.len() {
                    next[j + 1] = cur[j] && t[j] == c;
                }
                i += 1;
            }
        }
        cur = next;
    }
    cur[t.len()]
}


/// O padrão tem algum metacaractere ativo?
pub fn has_magic(pat: &str) -> bool {
    let mut esc = false;
    for c in pat.chars() {
        if esc {
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if matches!(c, '*' | '?' | '[') {
            return true;
        }
    }
    false
}
