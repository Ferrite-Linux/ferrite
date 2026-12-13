//! greetd's IPC: native-endian u32 length + JSON, over $GREETD_SOCK.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use serde::{Deserialize, Serialize};

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error {
        error_type: String,
        description: String,
    },
    AuthMessage {
        auth_message_type: String,
        #[allow(dead_code)] // the prompt text; we always show our own
        auth_message: String,
    },
}

pub struct Greetd(UnixStream);

impl Greetd {
    pub fn connect() -> Result<Self, String> {
        let path = std::env::var("GREETD_SOCK").map_err(|_| "GREETD_SOCK is not set")?;
        UnixStream::connect(&path)
            .map(Greetd)
            .map_err(|e| format!("connect {path}: {e}"))
    }

    pub fn send(&mut self, req: &Request) -> Result<Response, String> {
        let body = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        let io = |e: std::io::Error| format!("greetd: {e}");
        self.0
            .write_all(&(body.len() as u32).to_ne_bytes())
            .map_err(io)?;
        self.0.write_all(&body).map_err(io)?;
        let mut len = [0u8; 4];
        self.0.read_exact(&mut len).map_err(io)?;
        let mut buf = vec![0u8; u32::from_ne_bytes(len) as usize];
        self.0.read_exact(&mut buf).map_err(io)?;
        serde_json::from_slice(&buf).map_err(|e| format!("greetd reply: {e}"))
    }
}

/// Authenticate `user` with `password` and ask greetd to start `cmd` once
/// the greeter exits. Err is a message for the user.
pub fn login(user: &str, password: &str, cmd: Vec<String>, env: Vec<String>) -> Result<(), String> {
    let mut g = Greetd::connect()?;
    let mut resp = g.send(&Request::CreateSession {
        username: user.to_string(),
    })?;
    loop {
        match resp {
            Response::AuthMessage {
                auth_message_type, ..
            } => {
                let response = match auth_message_type.as_str() {
                    "secret" | "visible" => Some(password.to_string()),
                    _ => None,
                };
                resp = g.send(&Request::PostAuthMessageResponse { response })?;
            }
            Response::Success => break,
            Response::Error {
                error_type,
                description,
            } => {
                let _ = g.send(&Request::CancelSession);
                return Err(if error_type == "auth_error" {
                    "That password isn't right. Try again.".into()
                } else {
                    description
                });
            }
        }
    }
    match g.send(&Request::StartSession { cmd, env })? {
        Response::Success => Ok(()),
        Response::Error { description, .. } => {
            let _ = g.send(&Request::CancelSession);
            Err(description)
        }
        other => Err(format!("unexpected reply from greetd: {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        let j = serde_json::to_string(&Request::PostAuthMessageResponse {
            response: Some("x".into()),
        })
        .unwrap();
        assert_eq!(j, r#"{"type":"post_auth_message_response","response":"x"}"#);
        let r: Response = serde_json::from_str(
            r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#,
        )
        .unwrap();
        assert!(matches!(r, Response::AuthMessage { .. }));
    }
}
