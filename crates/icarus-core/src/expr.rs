//! The conversion between a raw number in the ECU's memory and the value a person reads ("0.375*X+12.0" turns a stored 0..255
//! into degrees of crank angle). Definition files write it as a formula in X; Icarus evaluates it to show a value and inverts
//! it to store one.
//!
//! The grammar: numbers (`12`, `0.375`, `1e-3`, `0x1F`), the variable `X`, `+ - * /`, `^` (power), unary minus and parentheses.
//! A formula may also name other variables (TunerPro's "Y" that stands for another element's value) when they are declared
//! (`parse_with`); they are bound to numbers (`bind`) before the formula is worked out or inverted.

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(f64),
    X,
    /// Another declared variable, by the name the formula uses (works out as NaN until bound).
    Var(String),
    Neg(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExprError(pub String);

impl fmt::Display for ExprError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ExprError {}

impl Expr {
    /// The identity, X: a value stored as it is read.
    pub fn identity() -> Expr {
        Expr::X
    }

    pub fn parse(text: &str) -> Result<Expr, ExprError> {
        Expr::parse_with(text, &[])
    }

    /// Parses a formula in X and the variables in `vars` (any case, as for X).
    pub fn parse_with(text: &str, vars: &[&str]) -> Result<Expr, ExprError> {
        let mut p = Parser {
            s: text.as_bytes(),
            i: 0,
            vars,
        };
        let e = p.expr()?;
        p.ws();
        if p.i != p.s.len() {
            return Err(ExprError(format!(
                "unexpected '{}' at {} in \"{text}\"",
                p.s[p.i] as char, p.i
            )));
        }
        Ok(e)
    }

    pub fn eval(&self, x: f64) -> f64 {
        match self {
            Expr::Num(n) => *n,
            Expr::X => x,
            Expr::Var(_) => f64::NAN,
            Expr::Neg(a) => -a.eval(x),
            Expr::Bin(op, a, b) => {
                let (a, b) = (a.eval(x), b.eval(x));
                match op {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div => a / b,
                    Op::Pow => a.powf(b),
                }
            }
        }
    }

    /// The other variables the formula names.
    pub fn vars(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.collect_vars(&mut out);
        out
    }

    fn collect_vars(&self, out: &mut Vec<String>) {
        match self {
            Expr::Var(v) if !out.contains(v) => out.push(v.clone()),
            Expr::Neg(a) => a.collect_vars(out),
            Expr::Bin(_, a, b) => {
                a.collect_vars(out);
                b.collect_vars(out);
            }
            _ => {}
        }
    }

    /// The formula with each named variable replaced by its value; a variable not in `values` stays (and works out as NaN).
    pub fn bind(&self, values: &[(String, f64)]) -> Expr {
        match self {
            Expr::Var(v) => match values.iter().find(|(n, _)| n == v) {
                Some((_, n)) => Expr::Num(*n),
                None => self.clone(),
            },
            Expr::Neg(a) => Expr::Neg(Box::new(a.bind(values))),
            Expr::Bin(op, a, b) => {
                Expr::Bin(*op, Box::new(a.bind(values)), Box::new(b.bind(values)))
            }
            _ => self.clone(),
        }
    }

    /// Whether the stored number changes the result at all (not for "0*X", or "X*Y" with Y bound to 0): a formula that
    /// does not cannot be turned around to store a value.
    fn depends_on_x(&self, lo: f64, hi: f64) -> bool {
        let first = self.eval(lo);
        [hi, (lo + hi) / 2.0, lo + 1.0, hi - 1.0]
            .iter()
            .any(|x| self.eval(*x) != first)
    }

    /// (a, b) when the formula is a*X + b (almost all of them are), checked at several points.
    pub fn affine(&self) -> Option<(f64, f64)> {
        let b = self.eval(0.0);
        let a = self.eval(1.0) - b;
        if !a.is_finite() || !b.is_finite() || a == 0.0 {
            return None;
        }
        for x in [-1000.0, -3.0, 2.0, 7.5, 255.0, 65535.0, 1.0e6] {
            let want = a * x + b;
            let got = self.eval(x);
            if !got.is_finite() || (got - want).abs() > 1e-9 * want.abs().max(1.0) {
                return None;
            }
        }
        Some((a, b))
    }

    /// The raw value in `lo..=hi` whose converted value is closest to `value`: exact for a*X+b, otherwise a search (every raw
    /// value for ranges up to 2^20, else bisection, which assumes the formula keeps rising or falling).
    pub fn invert_int(&self, value: f64, lo: i64, hi: i64) -> Result<i64, ExprError> {
        if !value.is_finite() {
            return Err(ExprError("not a number".into()));
        }
        if let Some((a, b)) = self.affine() {
            let raw = ((value - b) / a).round();
            return Ok(raw.clamp(lo as f64, hi as f64) as i64);
        }
        if !self.depends_on_x(lo as f64, hi as f64) {
            return Err(ExprError(
                "the formula gives the same value whatever is stored, so no stored number can be worked out".into(),
            ));
        }
        let dist = |r: i64| (self.eval(r as f64) - value).abs();
        if hi - lo <= 1 << 20 {
            let mut best = (lo, f64::INFINITY);
            for r in lo..=hi {
                let d = dist(r);
                if d < best.1 {
                    best = (r, d);
                }
            }
            if best.1.is_finite() {
                return Ok(best.0);
            }
            return Err(ExprError(
                "the formula gives no number in the stored range".into(),
            ));
        }
        let rising = self.eval(hi as f64) >= self.eval(lo as f64);
        let (mut a, mut b) = (lo, hi);
        while b - a > 1 {
            let m = a + (b - a) / 2;
            if (self.eval(m as f64) < value) == rising {
                a = m;
            } else {
                b = m;
            }
        }
        Ok(if dist(a) <= dist(b) { a } else { b })
    }

    /// The formula as text in the grammar `parse_with` reads, with as few parentheses as keep its meaning: parsing the
    /// text gives back the same formula, except that a negative number reads back as a minus before the number, and
    /// `a + (-n)` as `a - n` (each the same value). A number that is not finite has no text, so it is an error.
    pub fn to_text(&self) -> Result<String, ExprError> {
        let mut out = String::new();
        self.write(&mut out)?;
        Ok(out)
    }

    /// How tightly a formula binds: a sum 1, a product 2, a minus before a value 3, a power 4, a number or variable 5.
    fn binding(&self) -> u8 {
        match self {
            Expr::Num(n) if n.is_sign_negative() => 3,
            Expr::Num(_) | Expr::X | Expr::Var(_) => 5,
            Expr::Neg(_) => 3,
            Expr::Bin(Op::Add | Op::Sub, ..) => 1,
            Expr::Bin(Op::Mul | Op::Div, ..) => 2,
            Expr::Bin(Op::Pow, ..) => 4,
        }
    }

    fn write(&self, out: &mut String) -> Result<(), ExprError> {
        // `wrap`: in parentheses. A minus before a value is wrapped wherever it is a side of an operation ("X*(-3)"), so
        // no two signs ever stand together
        let side = |e: &Expr, wrap: bool, out: &mut String| -> Result<(), ExprError> {
            if wrap || e.binding() == 3 {
                out.push('(');
                e.write(out)?;
                out.push(')');
                Ok(())
            } else {
                e.write(out)
            }
        };
        match self {
            Expr::Num(n) if !n.is_finite() => {
                return Err(ExprError(format!("{n} cannot be written in a formula")))
            }
            Expr::Num(n) if n.is_sign_negative() => {
                out.push('-');
                out.push_str(&(-n).to_string());
            }
            Expr::Num(n) => out.push_str(&n.to_string()),
            Expr::X => out.push('X'),
            Expr::Var(v) => out.push_str(v),
            Expr::Neg(a) => {
                out.push('-');
                // the operand of a minus is read as a power or tighter
                side(a, a.binding() < 4, out)?;
            }
            Expr::Bin(op, a, b) => {
                let p = self.binding();
                let sign = match op {
                    Op::Add => '+',
                    Op::Sub => '-',
                    Op::Mul => '*',
                    Op::Div => '/',
                    Op::Pow => '^',
                };
                if let (Op::Add | Op::Sub, Expr::Num(n)) = (op, &**b) {
                    // a + (-10) is written a - 10 (and a - (-10) as a + 10): the same value, a - b being a + (-b)
                    if n.is_finite() && n.is_sign_negative() {
                        side(a, false, out)?;
                        out.push(if *op == Op::Add { '-' } else { '+' });
                        out.push_str(&(-n).to_string());
                        return Ok(());
                    }
                }
                if *op == Op::Pow {
                    // the base is a number, a variable or a formula in parentheses; the power, read as a minus or
                    // tighter, needs them only for a sum or a product
                    side(a, a.binding() <= p, out)?;
                    out.push(sign);
                    side(b, b.binding() < 3, out)?;
                } else {
                    // left to right: the right side of a - b or a / b needs parentheses at the same binding
                    side(a, a.binding() < p, out)?;
                    out.push(sign);
                    side(b, b.binding() <= p, out)?;
                }
            }
        }
        Ok(())
    }

    /// The raw value of a floating-point cell for `value` (a*X+b only).
    pub fn invert_float(&self, value: f64) -> Result<f64, ExprError> {
        match self.affine() {
            Some((a, b)) => Ok((value - b) / a),
            None => Err(ExprError(
                "only a*X+b formulas can be inverted for floating-point data".into(),
            )),
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    vars: &'a [&'a str],
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }

    fn expr(&mut self) -> Result<Expr, ExprError> {
        let mut e = self.term()?;
        while let Some(c @ (b'+' | b'-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            e = Expr::Bin(
                if c == b'+' { Op::Add } else { Op::Sub },
                Box::new(e),
                Box::new(r),
            );
        }
        Ok(e)
    }

    fn term(&mut self) -> Result<Expr, ExprError> {
        let mut e = self.unary()?;
        while let Some(c @ (b'*' | b'/')) = self.peek() {
            self.i += 1;
            let r = self.unary()?;
            e = Expr::Bin(
                if c == b'*' { Op::Mul } else { Op::Div },
                Box::new(e),
                Box::new(r),
            );
        }
        Ok(e)
    }

    fn unary(&mut self) -> Result<Expr, ExprError> {
        match self.peek() {
            Some(b'-') => {
                self.i += 1;
                Ok(Expr::Neg(Box::new(self.unary()?)))
            }
            Some(b'+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Result<Expr, ExprError> {
        let base = self.primary()?;
        if self.peek() == Some(b'^') {
            self.i += 1;
            let exp = self.unary()?; // right-associative: 2^3^2 = 2^9
            return Ok(Expr::Bin(Op::Pow, Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<Expr, ExprError> {
        match self.peek() {
            Some(b'(') => {
                self.i += 1;
                let e = self.expr()?;
                if self.peek() != Some(b')') {
                    return Err(ExprError("missing ')'".into()));
                }
                self.i += 1;
                Ok(e)
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let start = self.i;
                while self
                    .s
                    .get(self.i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    self.i += 1;
                }
                let word = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                if word.eq_ignore_ascii_case("X") {
                    return Ok(Expr::X);
                }
                if let Some(v) = self.vars.iter().find(|v| v.eq_ignore_ascii_case(word)) {
                    return Ok(Expr::Var(v.to_string()));
                }
                Err(ExprError(if self.vars.is_empty() {
                    format!("\"{word}\": only the variable X is supported (no functions or other variables)")
                } else {
                    format!(
                        "\"{word}\" is not one of the formula's variables (X, {})",
                        self.vars.join(", ")
                    )
                }))
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => self.number(),
            Some(c) => Err(ExprError(format!("unexpected '{}'", c as char))),
            None => Err(ExprError("the formula ends too early".into())),
        }
    }

    fn number(&mut self) -> Result<Expr, ExprError> {
        let start = self.i;
        if self.s[self.i..].starts_with(b"0x") || self.s[self.i..].starts_with(b"0X") {
            self.i += 2;
            let h = self.i;
            while self.i < self.s.len() && self.s[self.i].is_ascii_hexdigit() {
                self.i += 1;
            }
            let t = std::str::from_utf8(&self.s[h..self.i]).unwrap();
            return u64::from_str_radix(t, 16)
                .map(|n| Expr::Num(n as f64))
                .map_err(|_| ExprError("bad hex number".into()));
        }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
            self.i += 1;
        }
        if self.i < self.s.len() && (self.s[self.i] == b'e' || self.s[self.i] == b'E') {
            let save = self.i;
            self.i += 1;
            if self.i < self.s.len() && (self.s[self.i] == b'+' || self.s[self.i] == b'-') {
                self.i += 1;
            }
            if self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    self.i += 1;
                }
            } else {
                self.i = save;
            }
        }
        let t = std::str::from_utf8(&self.s[start..self.i]).unwrap();
        t.parse::<f64>()
            .map(Expr::Num)
            .map_err(|_| ExprError(format!("bad number \"{t}\"")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str, x: f64) -> f64 {
        Expr::parse(s).unwrap().eval(x)
    }

    #[test]
    fn formulas_from_definition_files() {
        assert_eq!(ev("X", 7.0), 7.0);
        assert_eq!(ev("0.375*X+12.0", 8.0), 15.0);
        assert_eq!(ev("0.75*X-48.0", 64.0), 0.0);
        assert_eq!(ev("(X*100)/255", 255.0), 100.0);
        assert_eq!(ev("X/2-40", 100.0), 10.0);
        assert_eq!(ev("-X", 3.0), -3.0);
        assert_eq!(ev("2^3^2", 0.0), 512.0);
        assert_eq!(ev("1e-3*X", 1000.0), 1.0);
        assert_eq!(ev("0x10*X", 2.0), 32.0);
        assert_eq!(ev(" 1.0 * x ", 4.0), 4.0);
    }

    #[test]
    fn bad_formulas_are_errors_not_guesses() {
        for bad in ["", "X+", "(X", "Y*2", "X2", "sin(X)", "X $ 2", "1..2"] {
            assert!(Expr::parse(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn declared_variables_are_bound_before_use() {
        let e = Expr::parse_with("X*y/100 + Z", &["Y", "Z"]).unwrap();
        assert_eq!(e.vars(), vec!["Y".to_string(), "Z".to_string()]);
        assert!(e.eval(50.0).is_nan(), "unbound variables give no number");
        let b = e.bind(&[("Y".into(), 20.0), ("Z".into(), 1.0)]);
        assert!(b.vars().is_empty());
        assert_eq!(b.eval(50.0), 11.0);
        assert_eq!(b.invert_int(11.0, 0, 255).unwrap(), 50);
        assert!(Expr::parse_with("X*W", &["Y"])
            .unwrap_err()
            .0
            .contains("not one of"));
        assert!(Expr::parse("X*Y").is_err(), "undeclared, as before");
        // Y bound to 0: every stored number gives 0, so none can be worked out for a value
        let zero = Expr::parse_with("X*X*Y", &["Y"])
            .unwrap()
            .bind(&[("Y".into(), 0.0)]);
        assert!(zero
            .invert_int(5.0, 0, 255)
            .unwrap_err()
            .0
            .contains("same value"));
    }

    /// ICA-148: a formula written as text reads back as the same formula, with no parentheses it does not need.
    #[test]
    fn a_formula_written_as_text_reads_back_the_same() {
        for (text, written) in [
            ("X", "X"),
            ("0.375*X+12", "0.375*X+12"),
            ("(X-400)/10", "(X-400)/10"),
            ("X-(1-X)", "X-(1-X)"),
            ("X/(2*X)", "X/(2*X)"),
            ("(X+1)*(X-1)", "(X+1)*(X-1)"),
            ("2^3^2", "2^3^2"),
            ("(2^3)^2", "(2^3)^2"),
            ("2^(X+1)", "2^(X+1)"),
            ("-X^2", "-X^2"),
            ("(-X)^2", "(-X)^2"),
            ("X*-3", "X*(-3)"),
            ("--X", "-(-X)"),
            ("X*Y/Scale", "X*Y/Scale"),
            ("1e-3*X", "0.001*X"),
        ] {
            let e = Expr::parse_with(text, &["Y", "Scale"]).unwrap();
            let t = e.to_text().unwrap();
            assert_eq!(t, written, "{text}");
            assert_eq!(Expr::parse_with(&t, &["Y", "Scale"]).unwrap(), e, "{text}");
        }
        // built in code (an A2L's conversion): a negative number reads back as the same value
        let made = Expr::Bin(
            Op::Add,
            Box::new(Expr::Bin(
                Op::Mul,
                Box::new(Expr::Num(0.5)),
                Box::new(Expr::X),
            )),
            Box::new(Expr::Num(-10.0)),
        );
        assert_eq!(made.to_text().unwrap(), "0.5*X-10");
        assert_eq!(Expr::Num(-2.5).to_text().unwrap(), "-2.5");
        let back = Expr::parse(&made.to_text().unwrap()).unwrap();
        for x in [0.0, 1.0, 7.0, 255.0, 65535.0] {
            assert_eq!(back.eval(x), made.eval(x));
        }
        assert!(Expr::Num(f64::INFINITY).to_text().is_err());
        assert!(
            Expr::Bin(Op::Mul, Box::new(Expr::X), Box::new(Expr::Num(f64::NAN)))
                .to_text()
                .is_err()
        );
    }

    #[test]
    fn inverting_finds_the_stored_value() {
        let e = Expr::parse("0.375*X+12.0").unwrap();
        assert_eq!(e.affine(), Some((0.375, 12.0)));
        assert_eq!(e.invert_int(15.0, 0, 255).unwrap(), 8);
        assert_eq!(
            e.invert_int(15.1, 0, 255).unwrap(),
            8,
            "the nearest stored value"
        );
        assert_eq!(
            e.invert_int(1000.0, 0, 255).unwrap(),
            255,
            "kept inside the cell"
        );
        let sq = Expr::parse("X*X/100").unwrap();
        assert_eq!(sq.affine(), None);
        assert_eq!(sq.invert_int(25.0, 0, 255).unwrap(), 50);
        assert_eq!(
            Expr::parse("0.5*X").unwrap().invert_float(3.0).unwrap(),
            6.0
        );
        assert!(sq.invert_float(1.0).is_err());
        assert!(e.invert_int(f64::NAN, 0, 255).is_err());
    }
}
