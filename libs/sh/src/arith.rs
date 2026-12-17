//! Aritmética inteira de `$((..))`: `+ - * / %`, comparações, `&& || !`, bit a bit (`& | ^ ~ << >>`),
//! parênteses e nomes de variáveis (sem `$`). Números em decimal, `0x` hexa ou `0` octal; tudo em `i64`
//! com aritmética que dá a volta (sem pânico), e divisão por zero vira erro.

struct P<'a> {
    c: Vec<char>,
    i: usize,
    var: &'a mut dyn FnMut(&str) -> Option<String>,
}

/// Calcula `src` (já com `$var` e `$(..)` expandidos). `var` devolve o valor de uma variável.
pub fn eval(src: &str, var: &mut dyn FnMut(&str) -> Option<String>) -> Result<i64, String> {
    let mut p = P { c: src.chars().collect(), i: 0, var };
    p.ws();
    if p.i >= p.c.len() {
        return Ok(0);
    }
    let v = p.or()?;
    p.ws();
    match p.c.get(p.i) {
        None => Ok(v),
        Some(c) => Err(format!("símbolo inesperado '{c}' em: {src}")),
    }
}

/// Valor de uma variável usada na conta: número, ou 0 se vazia/ausente/não numérica.
fn number_of(text: &str) -> i64 {
    parse_int(text.trim()).unwrap_or(0)
}

fn parse_int(t: &str) -> Option<i64> {
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()?
    } else if t.len() > 1 && t.starts_with('0') {
        i64::from_str_radix(&t[1..], 8).ok()?
    } else {
        t.parse::<i64>().ok()?
    };
    Some(if neg { v.wrapping_neg() } else { v })
}

impl P<'_> {
    fn ws(&mut self) {
        while self.c.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }

    /// Consome o operador `op` se for o próximo (sem confundir `&` com `&&`, `<` com `<<`...).
    fn eat(&mut self, op: &str) -> bool {
        self.ws();
        let o: Vec<char> = op.chars().collect();
        if self.c.get(self.i..self.i + o.len()) != Some(&o[..]) {
            return false;
        }
        let next = self.c.get(self.i + o.len()).copied();
        let clash = match op {
            "&" => next == Some('&'),
            "|" => next == Some('|'),
            "<" => matches!(next, Some('<' | '=')),
            ">" => matches!(next, Some('>' | '=')),
            "!" => next == Some('='),
            _ => false,
        };
        if clash {
            return false;
        }
        self.i += o.len();
        true
    }

    fn or(&mut self) -> Result<i64, String> {
        let mut l = self.and()?;
        while self.eat("||") {
            let r = self.and()?;
            l = i64::from(l != 0 || r != 0);
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<i64, String> {
        let mut l = self.bor()?;
        while self.eat("&&") {
            let r = self.bor()?;
            l = i64::from(l != 0 && r != 0);
        }
        Ok(l)
    }
    fn bor(&mut self) -> Result<i64, String> {
        let mut l = self.bxor()?;
        while self.eat("|") {
            l |= self.bxor()?;
        }
        Ok(l)
    }
    fn bxor(&mut self) -> Result<i64, String> {
        let mut l = self.band()?;
        while self.eat("^") {
            l ^= self.band()?;
        }
        Ok(l)
    }
    fn band(&mut self) -> Result<i64, String> {
        let mut l = self.eq()?;
        while self.eat("&") {
            l &= self.eq()?;
        }
        Ok(l)
    }
    fn eq(&mut self) -> Result<i64, String> {
        let mut l = self.rel()?;
        loop {
            if self.eat("==") {
                l = i64::from(l == self.rel()?);
            } else if self.eat("!=") {
                l = i64::from(l != self.rel()?);
            } else {
                return Ok(l);
            }
        }
    }
    fn rel(&mut self) -> Result<i64, String> {
        let mut l = self.shift()?;
        loop {
            if self.eat("<=") {
                l = i64::from(l <= self.shift()?);
            } else if self.eat(">=") {
                l = i64::from(l >= self.shift()?);
            } else if self.eat("<") {
                l = i64::from(l < self.shift()?);
            } else if self.eat(">") {
                l = i64::from(l > self.shift()?);
            } else {
                return Ok(l);
            }
        }
    }
    fn shift(&mut self) -> Result<i64, String> {
        let mut l = self.add()?;
        loop {
            if self.eat("<<") {
                let r = self.add()?;
                l = l.wrapping_shl(r.clamp(0, 63) as u32);
            } else if self.eat(">>") {
                let r = self.add()?;
                l = l.wrapping_shr(r.clamp(0, 63) as u32);
            } else {
                return Ok(l);
            }
        }
    }
    fn add(&mut self) -> Result<i64, String> {
        let mut l = self.mul()?;
        loop {
            if self.eat("+") {
                l = l.wrapping_add(self.mul()?);
            } else if self.eat("-") {
                l = l.wrapping_sub(self.mul()?);
            } else {
                return Ok(l);
            }
        }
    }
    fn mul(&mut self) -> Result<i64, String> {
        let mut l = self.unary()?;
        loop {
            if self.eat("*") {
                l = l.wrapping_mul(self.unary()?);
            } else if self.eat("/") {
                let r = self.unary()?;
                if r == 0 {
                    return Err("divisão por zero".into());
                }
                l = l.wrapping_div(r);
            } else if self.eat("%") {
                let r = self.unary()?;
                if r == 0 {
                    return Err("divisão por zero".into());
                }
                l = l.wrapping_rem(r);
            } else {
                return Ok(l);
            }
        }
    }
    fn unary(&mut self) -> Result<i64, String> {
        if self.eat("-") {
            return Ok(self.unary()?.wrapping_neg());
        }
        if self.eat("+") {
            return self.unary();
        }
        if self.eat("!") {
            return Ok(i64::from(self.unary()? == 0));
        }
        if self.eat("~") {
            return Ok(!self.unary()?);
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<i64, String> {
        self.ws();
        let Some(&ch) = self.c.get(self.i) else { return Err("expressão incompleta".into()) };
        if ch == '(' {
            self.i += 1;
            let v = self.or()?;
            if !self.eat(")") {
                return Err("falta ')'".into());
            }
            return Ok(v);
        }
        if ch.is_ascii_digit() {
            let s = self.i;
            while self.c.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric()) {
                self.i += 1;
            }
            let t: String = self.c[s..self.i].iter().collect();
            return parse_int(&t).ok_or_else(|| format!("número inválido: {t}"));
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let s = self.i;
            while self.c.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
                self.i += 1;
            }
            let name: String = self.c[s..self.i].iter().collect();
            return Ok((self.var)(&name).map_or(0, |v| number_of(&v)));
        }
        Err(format!("símbolo inesperado '{ch}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> Result<i64, String> {
        eval(s, &mut |n| match n {
            "x" => Some("7".into()),
            "h" => Some("0x10".into()),
            "t" => Some("texto".into()),
            _ => None,
        })
    }

    #[test]
    fn contas() {
        assert_eq!(ev("1+1"), Ok(2));
        assert_eq!(ev(" 2 + 3 * 4 "), Ok(14));
        assert_eq!(ev("(2+3)*4"), Ok(20));
        assert_eq!(ev("-7 / 2"), Ok(-3));
        assert_eq!(ev("-7 % 3"), Ok(-1));
        assert_eq!(ev("x*x-1"), Ok(48));
        assert_eq!(ev("h + 1"), Ok(17));
        assert_eq!(ev("t + nada + 1"), Ok(1));
        assert_eq!(ev("0x1f + 010"), Ok(39));
        assert_eq!(ev("1 << 4 | 3"), Ok(19));
        assert_eq!(ev("6 & 3 ^ 1"), Ok(3));
        assert_eq!(ev("~0"), Ok(-1));
        assert_eq!(ev(""), Ok(0));
    }

    #[test]
    fn logica_e_comparacao() {
        assert_eq!(ev("3 < 5 && 5 <= 5"), Ok(1));
        assert_eq!(ev("3 > 5 || 2 == 3"), Ok(0));
        assert_eq!(ev("!0 + !5"), Ok(1));
        assert_eq!(ev("4 != 4"), Ok(0));
        assert_eq!(ev("8 >> 1 >= 4"), Ok(1));
    }

    #[test]
    fn erros() {
        assert!(ev("1/0").unwrap_err().contains("divisão por zero"));
        assert!(ev("1%0").is_err());
        assert!(ev("(1+2").is_err());
        assert!(ev("1 +").is_err());
        assert!(ev("1 2").is_err());
        assert!(ev("08").is_err());
        assert_eq!(ev("9223372036854775807 + 1"), Ok(i64::MIN));
    }
}
