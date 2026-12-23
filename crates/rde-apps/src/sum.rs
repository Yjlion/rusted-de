//! Arithmetic for the calculator.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wrong {
    /// Not a complete calculation yet.
    Unfinished,
    /// Something that is no calculation.
    Syntax,
    /// Division by zero, or the root of a negative number.
    Undefined,
}

type Result<T> = std::result::Result<T, Wrong>;

struct Parser<'a> {
    rest: &'a str,
    depth: u32,
}

/// `a + b * c`, with `%`, `^`, `√`, `π` and brackets. Both `.` and `,` are decimal points.
pub fn evaluate(text: &str) -> Result<f64> {
    let mut parser = Parser { rest: text, depth: 0 };
    let value = parser.sum()?;
    match parser.peek() {
        None if value.is_finite() => Ok(value),
        None => Err(Wrong::Undefined),
        Some(_) => Err(Wrong::Syntax),
    }
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start();
        self.rest.chars().next()
    }

    fn skip(&mut self) {
        let mut chars = self.rest.chars();
        chars.next();
        self.rest = chars.as_str();
    }

    fn sum(&mut self) -> Result<f64> {
        let mut value = self.product()?.0;
        while let Some(sign) = self.peek().filter(|c| "+-−".contains(*c)) {
            self.skip();
            let (mut next, percent) = self.product()?;
            if percent {
                // 80 + 25% is 100, as on every pocket calculator.
                next *= value;
            }
            value = if sign == '+' { value + next } else { value - next };
        }
        Ok(value)
    }

    /// Also tells whether it was only a percentage.
    fn product(&mut self) -> Result<(f64, bool)> {
        let (mut value, mut percent) = self.signed()?;
        loop {
            match self.peek() {
                Some('*' | '×' | '·') => {
                    self.skip();
                    value *= self.signed()?.0;
                }
                Some('/' | '÷' | ':') => {
                    self.skip();
                    let divisor = self.signed()?.0;
                    if divisor == 0.0 {
                        return Err(Wrong::Undefined);
                    }
                    value /= divisor;
                }
                // 2(3+4) and 2π
                Some('(' | 'π' | '√') => value *= self.power()?.0,
                _ => return Ok((value, percent)),
            }
            percent = false;
        }
    }

    fn signed(&mut self) -> Result<(f64, bool)> {
        match self.peek() {
            Some('-' | '−') => {
                self.deeper(|parser| parser.signed()).map(|(value, percent)| (-value, percent))
            }
            Some('+') => self.deeper(|parser| parser.signed()),
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Result<(f64, bool)> {
        let base = self.atom()?;
        let (value, percent) = self.percent(base);
        if self.peek() == Some('^') {
            // From the right: 2^3^2 is 2^9.
            let exponent = self.deeper(|parser| parser.signed())?.0;
            let value = value.powf(exponent);
            return if value.is_nan() { Err(Wrong::Undefined) } else { Ok((value, false)) };
        }
        Ok((value, percent))
    }

    fn percent(&mut self, mut value: f64) -> (f64, bool) {
        let mut percent = false;
        while self.peek() == Some('%') {
            self.skip();
            value /= 100.0;
            percent = true;
        }
        (value, percent)
    }

    fn atom(&mut self) -> Result<f64> {
        match self.peek().ok_or(Wrong::Unfinished)? {
            '(' => self.deeper(|parser| {
                let value = parser.sum()?;
                match parser.peek() {
                    Some(')') => parser.skip(),
                    // Brackets at the end may be left open.
                    None => {}
                    Some(_) => return Err(Wrong::Syntax),
                }
                Ok(value)
            }),
            'π' => {
                self.skip();
                Ok(PI)
            }
            '√' => {
                let value = self.deeper(|parser| parser.atom())?;
                if value < 0.0 { Err(Wrong::Undefined) } else { Ok(value.sqrt()) }
            }
            c if c.is_ascii_digit() || c == '.' || c == ',' => self.number(),
            _ => Err(Wrong::Syntax),
        }
    }

    /// Skips one character and goes on inside, but not without end.
    fn deeper<T>(&mut self, inside: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.skip();
        self.depth += 1;
        if self.depth > 100 {
            return Err(Wrong::Syntax);
        }
        let result = inside(self);
        self.depth -= 1;
        result
    }

    fn number(&mut self) -> Result<f64> {
        let bytes = self.rest.as_bytes();
        let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
        let mut end = digits(0);
        if matches!(bytes.get(end), Some(b'.' | b',')) {
            end += 1 + digits(end + 1);
        }
        // Results such as 1.5e20 can be used again.
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            let count = digits((end + 1 + sign).min(bytes.len()));
            if count > 0 {
                end += 1 + sign + count;
            }
        }
        let text = self.rest[..end].replace(',', ".");
        self.rest = &self.rest[end..];
        text.parse().map_err(|_| Wrong::Unfinished)
    }
}

/// Twelve digits: enough for money, and short enough to hide that computers count in
/// twos (0.1 + 0.2).
pub fn format(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let exponent = value.abs().log10().floor() as i32;
    if !(-7..15).contains(&exponent) {
        let text = format!("{value:.11e}");
        let (digits, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        return format!("{}e{exponent}", trim(digits));
    }
    let text = format!("{value:.*}", (11 - exponent).max(0) as usize);
    let text = if text.contains('.') { trim(&text) } else { &text };
    if text == "-0" { "0".into() } else { text.into() }
}

fn trim(digits: &str) -> &str {
    digits.trim_end_matches('0').trim_end_matches('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> String {
        evaluate(text).map_or_else(|wrong| format!("{wrong:?}"), format)
    }

    #[test]
    fn calculations() {
        for (text, result) in [
            ("1+2*3", "7"),
            ("(1+2)×3", "9"),
            ("0.1+0.2", "0.3"),
            ("1,5 + 1.5", "3"),
            ("-2^2", "-4"),
            ("2^-1", "0.5"),
            ("2^3^2", "512"),
            ("10÷4", "2.5"),
            ("√16+√(9)", "7"),
            ("2(3+4)", "14"),
            ("2π", "6.28318530718"),
            ("80+25%", "100"),
            ("80−25%", "60"),
            ("50%", "0.5"),
            ("200×10%", "20"),
            ("(1+2", "3"),
            ("--5", "5"),
            ("1/3", "0.333333333333"),
            ("1/3*3", "1"),
            ("5-5", "0"),
            ("123456789×1000", "123456789000"),
            ("1.5e3+1", "1501"),
            ("10^20", "1e20"),
            ("1/10^9", "1e-9"),
        ] {
            assert_eq!(shown(text), result, "{text}");
        }
    }

    #[test]
    fn mistakes() {
        for text in ["", "1+", "(", "√", "2^"] {
            assert_eq!(evaluate(text), Err(Wrong::Unfinished), "{text}");
        }
        for text in ["1/0", "√-1", "√(-1)", "10^999", "0/0"] {
            assert!(evaluate(text).is_err(), "{text}");
        }
        for text in ["a", "1 2", "1)", "2**3", "1..2", "()"] {
            assert!(evaluate(text).is_err(), "{text}");
        }
        assert_eq!(evaluate("1/0"), Err(Wrong::Undefined));
        assert_eq!(evaluate(&"(".repeat(100_000)), Err(Wrong::Syntax));
        assert_eq!(evaluate(&"-".repeat(100_000)), Err(Wrong::Syntax));
    }
}
