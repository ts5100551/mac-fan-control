//! Line-delimited JSON between the daemon and its clients.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config::Mode;

pub const SOCKET: &str = "/var/run/mac-fan-control.sock";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_MESSAGE: u64 = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Also serves as the heartbeat of the controlling connection.
    Status,
    /// Take control with a mode, or give it up with `None`.
    Control { mode: Option<Mode> },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    /// The daemon is currently overriding the system's fan control.
    pub engaged: bool,
    pub overheated: bool,
    pub message: Option<String>,
}

pub type Reply = Result<Status, String>;

/// Read one message. `None` means the peer closed the connection.
pub fn receive<T: DeserializeOwned>(reader: &mut impl BufRead) -> Result<Option<T>, String> {
    let mut line = Vec::new();
    let size = reader
        .take(MAX_MESSAGE)
        .read_until(b'\n', &mut line)
        .map_err(|e| e.to_string())?;
    if size == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err("訊息過長或不完整".into());
    }
    serde_json::from_slice(&line)
        .map(Some)
        .map_err(|e| format!("訊息格式錯誤：{e}"))
}

pub fn send(stream: &mut impl Write, message: &impl Serialize) -> Result<(), String> {
    let mut line = serde_json::to_vec(message).map_err(|e| e.to_string())?;
    line.push(b'\n');
    stream.write_all(&line).map_err(|e| e.to_string())
}

pub struct Client(BufReader<UnixStream>);

impl Client {
    pub fn connect() -> Result<Self, String> {
        let stream = UnixStream::connect(SOCKET)
            .map_err(|e| format!("無法連線到背景服務（{e}），可能尚未安裝"))?;
        let timeout = Some(Duration::from_secs(2));
        stream
            .set_read_timeout(timeout)
            .and_then(|()| stream.set_write_timeout(timeout))
            .map_err(|e| e.to_string())?;
        Ok(Self(BufReader::new(stream)))
    }

    /// The outer error means the connection is unusable; the inner one is a refusal.
    pub fn request(&mut self, request: &Request) -> Result<Reply, String> {
        send(self.0.get_mut(), request)?;
        receive(&mut self.0)?.ok_or_else(|| "背景服務已中斷連線".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing() {
        let mut wire = Vec::new();
        let mode = Some(Mode::Fixed { percent: 40 });
        send(&mut wire, &Request::Control { mode }).unwrap();
        let mut reader = wire.as_slice();
        let request: Option<Request> = receive(&mut reader).unwrap();
        assert!(matches!(
            request,
            Some(Request::Control {
                mode: Some(Mode::Fixed { percent: 40 })
            })
        ));
        assert!(receive::<Request>(&mut reader).unwrap().is_none());
    }

    #[test]
    fn rejects_truncated_and_oversized_messages() {
        assert!(receive::<Request>(&mut b"\"status\"".as_slice()).is_err());
        let huge = vec![b' '; MAX_MESSAGE as usize + 10];
        assert!(receive::<Request>(&mut huge.as_slice()).is_err());
    }
}
