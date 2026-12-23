//! Order of names in lists.

use std::cmp::Ordering;

/// Compares ignoring case and numbers by value: `file9` before `file10`.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let (Some(&p), Some(&q)) = (x.peek(), y.peek()) else {
            return x.peek().is_some().cmp(&y.peek().is_some()).then_with(|| a.cmp(b));
        };
        let order = if p.is_ascii_digit() && q.is_ascii_digit() {
            let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                let mut digits = String::new();
                while let Some(d) = it.next_if(char::is_ascii_digit) {
                    digits.push(d);
                }
                let digits = digits.trim_start_matches('0').to_string();
                (digits.len(), digits)
            };
            number(&mut x).cmp(&number(&mut y))
        } else {
            x.next();
            y.next();
            p.to_lowercase().cmp(q.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = ["b", "file10", "File9", "a", "file09", "file"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["a", "b", "file", "File9", "file09", "file10"]);
    }
}
