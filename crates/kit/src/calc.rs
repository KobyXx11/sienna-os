//! A small calculator: + - * / ^ %, brackets and common functions.

pub fn eval(s: &str) -> Option<f64> {
    let s: String = s.replace('×', "*").replace('÷', "/").replace('−', "-").replace(',', "").replace('π', "pi").replace('√', "sqrt");
    let b: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Parser { b, i: 0 };
    let v = p.sum()?;
    (p.i == p.b.len() && v.is_finite()).then_some(v)
}

struct Parser {
    b: Vec<char>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.b.get(self.i).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        let y = self.peek() == Some(c);
        self.i += y as usize;
        y
    }
    fn sum(&mut self) -> Option<f64> {
        let mut v = self.product()?;
        loop {
            if self.eat('+') {
                v += self.product()?;
            } else if self.eat('-') {
                v -= self.product()?;
            } else {
                return Some(v);
            }
        }
    }
    fn product(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat('*') {
                v *= self.unary()?;
            } else if self.eat('/') {
                v /= self.unary()?;
            } else if matches!(self.peek(), Some('(') | Some('a'..='z')) {
                v *= self.unary()?; // 2(3+4), 2pi
            } else {
                return Some(v);
            }
        }
    }
    fn unary(&mut self) -> Option<f64> {
        if self.eat('-') {
            return Some(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        let base = self.postfix()?;
        if self.eat('^') {
            return Some(base.powf(self.unary()?));
        }
        Some(base)
    }
    fn postfix(&mut self) -> Option<f64> {
        let mut v = self.atom()?;
        loop {
            if self.peek() == Some('%') && !matches!(self.b.get(self.i + 1), Some(c) if c.is_ascii_digit() || *c == '(') {
                self.i += 1;
                v /= 100.0;
            } else if self.eat('%') {
                v %= self.atom()?;
            } else if self.eat('!') {
                if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
                    return None;
                }
                v = (1..=v as u32).map(|n| n as f64).product();
            } else {
                return Some(v);
            }
        }
    }
    fn atom(&mut self) -> Option<f64> {
        if self.eat('(') {
            let v = self.sum()?;
            self.eat(')');
            return Some(v);
        }
        if self.peek()?.is_ascii_alphabetic() {
            let s = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                self.i += 1;
            }
            let name: String = self.b[s..self.i].iter().collect::<String>().to_lowercase();
            return Some(match name.as_str() {
                "pi" => std::f64::consts::PI,
                "e" => std::f64::consts::E,
                f => {
                    let x = self.atom()?;
                    match f {
                        "sqrt" => x.sqrt(),
                        "sin" => x.sin(),
                        "cos" => x.cos(),
                        "tan" => x.tan(),
                        "ln" => x.ln(),
                        "log" => x.log10(),
                        "abs" => x.abs(),
                        "exp" => x.exp(),
                        "round" => x.round(),
                        _ => return None,
                    }
                }
            });
        }
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        if self.i > s && self.peek() == Some('e') && matches!(self.b.get(self.i + 1), Some(c) if c.is_ascii_digit() || *c == '-' || *c == '+') {
            self.i += 2;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
        }
        self.b[s..self.i].iter().collect::<String>().parse().ok()
    }
}

/// Up to 12 significant digits, with commas between thousands.
pub fn format(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-9..1e15).contains(&a) {
        let s = format!("{v:.8e}");
        let (m, e) = s.split_once('e').unwrap();
        return format!("{}e{e}", m.trim_end_matches('0').trim_end_matches('.'));
    }
    let digits = (11 - a.log10().floor() as i32).clamp(0, 12) as usize;
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    let (neg, s) = s.strip_prefix('-').map_or(("", s.as_str()), |r| ("-", r));
    let (int, frac) = s.split_once('.').map_or((s, None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    match frac {
        Some(f) => format!("{neg}{out}.{f}"),
        None => format!("{neg}{out}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sums() {
        for (s, v) in [
            ("1+2*3", 7.0),
            ("(1+2)*3", 9.0),
            ("2^3^2", 512.0),
            ("-2^2", -4.0),
            ("10/4", 2.5),
            ("50%", 0.5),
            ("10%3", 1.0),
            ("2(3+4)", 14.0),
            ("5!", 120.0),
            ("sqrt(16)", 4.0),
            ("1e3+1", 1001.0),
            ("200*15%", 30.0),
        ] {
            assert!((eval(s).unwrap() - v).abs() < 1e-9, "{s} gave {:?}", eval(s));
        }
        for s in ["", "1+", "abc", "1/0", "2**3", ")"] {
            assert_eq!(eval(s), None, "{s}");
        }
    }
    #[test]
    fn numbers() {
        for (v, s) in [(0.1 + 0.2, "0.3"), (1234567.5, "1,234,567.5"), (-1000.0, "-1,000"), (1.0 / 3.0, "0.333333333333"), (1e20, "1e20"), (100.0, "100")] {
            assert_eq!(format(v), s);
        }
    }
}
