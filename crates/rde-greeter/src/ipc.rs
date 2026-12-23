//! greetd's protocol: JSON with its length in front, one answer per request.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request<'a> {
    CreateSession { username: &'a str },
    PostAuthMessageResponse { response: Option<&'a str> },
    StartSession { cmd: &'a [String], env: &'a [String] },
    CancelSession,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error { error_type: ErrorType, description: String },
    AuthMessage { auth_message_type: MessageType, auth_message: String },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    AuthError,
    Error,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MessageType {
    Visible,
    Secret,
    Info,
    Error,
}

pub struct Greetd<S = UnixStream>(S);

impl Greetd {
    pub fn connect() -> io::Result<Self> {
        let path = std::env::var_os("GREETD_SOCK").ok_or_else(|| {
            io::Error::other("GREETD_SOCK is not set; greetd starts this program")
        })?;
        Ok(Self(UnixStream::connect(path)?))
    }
}

impl<S: Read + Write> Greetd<S> {
    pub fn ask(&mut self, request: &Request) -> io::Result<Response> {
        let body = serde_json::to_vec(request)?;
        let mut message = (body.len() as u32).to_ne_bytes().to_vec();
        message.extend(body);
        self.0.write_all(&message)?;
        // It may have held a password.
        message.fill(0);
        std::hint::black_box(&message);

        let mut length = [0; 4];
        self.0.read_exact(&mut length)?;
        let length = u32::from_ne_bytes(length);
        if length > 1 << 20 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; length as usize];
        self.0.read_exact(&mut body)?;
        Ok(serde_json::from_slice(&body)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers from a prepared buffer and keeps what was sent.
    struct Fake {
        answers: io::Cursor<Vec<u8>>,
        sent: Vec<u8>,
    }
    impl Read for Fake {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.answers.read(buffer)
        }
    }
    impl Write for Fake {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.sent.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn messages() {
        let mut answers = Vec::new();
        for text in [
            r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#,
            r#"{"type":"error","error_type":"auth_error","description":"no"}"#,
        ] {
            answers.extend((text.len() as u32).to_ne_bytes());
            answers.extend(text.as_bytes());
        }
        let mut greetd = Greetd(Fake { answers: io::Cursor::new(answers), sent: Vec::new() });
        assert_eq!(
            greetd.ask(&Request::CreateSession { username: "a" }).unwrap(),
            Response::AuthMessage {
                auth_message_type: MessageType::Secret,
                auth_message: "Password: ".into()
            }
        );
        assert!(matches!(
            greetd.ask(&Request::PostAuthMessageResponse { response: Some("x") }).unwrap(),
            Response::Error { error_type: ErrorType::AuthError, .. }
        ));
        assert!(greetd.ask(&Request::CancelSession).is_err());
        let sent = String::from_utf8_lossy(&greetd.0.sent).into_owned();
        assert!(sent.contains(r#"{"type":"create_session","username":"a"}"#));
        assert!(sent.contains(r#"{"type":"post_auth_message_response","response":"x"}"#));
    }
}
