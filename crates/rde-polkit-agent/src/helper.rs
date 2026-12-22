//! Talks to polkit's setuid `polkit-agent-helper-1`, which checks the password
//! through PAM and reports the result to polkitd itself. We only pass text on.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};

const HELPER: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Prompt { text: String, visible: bool },
    Info(String),
    Success,
    Failure,
}

/// Undoes GLib's `g_strescape`.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        match bytes[i] {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'0'..=b'7' => {
                let digits = bytes[i..].iter().take(3).take_while(|b| (b'0'..=b'7').contains(b));
                let digits: Vec<u32> = digits.map(|b| u32::from(b - b'0')).collect();
                out.push(digits.iter().fold(0, |n, d| n * 8 + d) as u8);
                i += digits.len() - 1;
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse(line: &str) -> Option<Line> {
    let line = unescape(line.trim_end_matches('\n'));
    let (kind, text) = line.split_once(' ').unwrap_or((&line, ""));
    let text = text.trim_end().to_string();
    Some(match kind {
        "PAM_PROMPT_ECHO_OFF" => Line::Prompt { text, visible: false },
        "PAM_PROMPT_ECHO_ON" => Line::Prompt { text, visible: true },
        "PAM_ERROR_MSG" | "PAM_TEXT_INFO" => Line::Info(text),
        "SUCCESS" => Line::Success,
        "FAILURE" => Line::Failure,
        _ => return None,
    })
}

pub struct Helper(Child);

impl Helper {
    pub fn start(user: &str, cookie: &str) -> std::io::Result<Self> {
        let mut child = Command::new(HELPER)
            .arg(user)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.as_mut().expect("stdin is piped");
        writeln!(stdin, "{cookie}")?;
        Ok(Self(child))
    }

    /// Calls `on_line` for everything the helper says; it returns the answer to a prompt.
    pub fn converse(mut self, mut on_line: impl FnMut(&Line) -> Option<String>) -> bool {
        let (Some(mut stdin), Some(stdout)) = (self.0.stdin.take(), self.0.stdout.take()) else {
            return false;
        };
        let mut success = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Some(line) = parse(&line) else { continue };
            success |= line == Line::Success;
            let answer = on_line(&line);
            if let Line::Prompt { .. } = line {
                // A newline inside an answer would be read as a second one.
                let answer = answer.filter(|a| !a.contains('\n'));
                let Some(answer) = answer else { break };
                if writeln!(stdin, "{answer}").is_err() {
                    break;
                }
            }
        }
        drop(stdin);
        self.0.wait().is_ok_and(|status| status.success()) && success
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_lines() {
        assert_eq!(
            parse("PAM_PROMPT_ECHO_OFF Password: \n"),
            Some(Line::Prompt { text: "Password:".into(), visible: false })
        );
        assert_eq!(parse(r"PAM_TEXT_INFO f\303\274r\nSie"), Some(Line::Info("für\nSie".into())));
        assert_eq!(parse("SUCCESS"), Some(Line::Success));
        assert_eq!(parse("noise"), None);
        assert_eq!(unescape(r"tail\"), r"tail\");
    }
}
