//! Minimal msgpack-RPC peer over stdio, as spoken by Neovim's `jobstart({rpc = true})`.

use std::io::{Cursor, ErrorKind};

use anyhow::{Context, Result, bail};
use rmpv::Value;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

/// Largest message accepted from Neovim (a big paste fits comfortably).
const MAX_MESSAGE: usize = 32 << 20;
const DISPATCH: &str = "require('droidview.daemon').on_event(...)";

#[derive(Debug)]
pub struct Call {
    /// Present for requests, which must be answered; absent for notifications.
    pub id: Option<u64>,
    pub method: String,
    pub arg: Value,
}

impl Call {
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T> {
        rmpv::ext::from_value(self.arg.clone())
            .with_context(|| format!("invalid arguments for `{}`", self.method))
    }
}

#[derive(Clone)]
pub struct Peer(mpsc::UnboundedSender<Vec<u8>>);

impl Peer {
    pub fn event(&self, name: &str, data: Value) {
        let args = Value::Array(vec![name.into(), data]);
        self.send(vec![2.into(), "nvim_exec_lua".into(), Value::Array(vec![DISPATCH.into(), args])]);
    }

    /// Have Neovim's UI write `data` to the terminal, in order with its own output.
    pub fn ui_send(&self, data: String) {
        self.send(vec![2.into(), "nvim_ui_send".into(), Value::Array(vec![data.into()])]);
    }

    pub fn reply(&self, id: Option<u64>, result: Result<Value>) {
        match (id, result) {
            (Some(id), Ok(v)) => self.send(vec![1.into(), id.into(), Value::Nil, v]),
            (Some(id), Err(e)) => {
                self.send(vec![1.into(), id.into(), format!("{e:#}").into(), Value::Nil])
            }
            (None, Ok(_)) => {}
            (None, Err(e)) => self.event("error", map([("message", format!("{e:#}").into())])),
        }
    }

    fn send(&self, message: Vec<Value>) {
        let mut buf = Vec::new();
        if rmpv::encode::write_value(&mut buf, &Value::Array(message)).is_ok() {
            // Fails only when Neovim is gone, which the reader reports.
            let _ = self.0.send(buf);
        }
    }

    /// A peer with no Neovim attached; messages go to the returned receiver.
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<Vec<u8>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self(tx), rx)
    }
}

pub fn map<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

/// Start the stdio tasks. The call channel closes when Neovim goes away.
pub fn serve() -> (Peer, mpsc::Receiver<Call>) {
    let (peer, mut out) = Peer::channel();
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(buf) = out.recv().await {
            if stdout.write_all(&buf).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });

    let (tx, rx) = mpsc::channel(256);
    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buf = Vec::new();
        loop {
            match stdin.read_buf(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let mut used = 0;
            loop {
                match decode(&buf[used..]) {
                    Ok(Some((call, n))) => {
                        used += n;
                        if let Some(call) = call
                            && tx.send(call).await.is_err()
                        {
                            return;
                        }
                    }
                    Ok(None) if buf.len() - used < MAX_MESSAGE => break,
                    Ok(None) | Err(_) => return,
                }
            }
            buf.drain(..used);
        }
    });
    (peer, rx)
}

/// Decode one message: `None` means more bytes are needed. Responses decode to
/// `(None, n)`, since this side never sends requests.
fn decode(buf: &[u8]) -> Result<Option<(Option<Call>, usize)>> {
    let mut cursor = Cursor::new(buf);
    let value = match rmpv::decode::read_value(&mut cursor) {
        Ok(v) => v,
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let used = cursor.position() as usize;
    let Value::Array(items) = value else { bail!("message is not an array") };
    let mut items = items.into_iter();
    let id = match items.next().and_then(|v| v.as_u64()) {
        Some(0) => Some(items.next().and_then(|v| v.as_u64()).context("request without id")?),
        Some(2) => None,
        _ => return Ok(Some((None, used))),
    };
    let method = items.next().and_then(|v| v.as_str().map(String::from)).context("no method")?;
    let arg = match items.next() {
        Some(Value::Array(args)) => args.into_iter().next(),
        _ => None,
    };
    // An empty Lua table arrives as an array; treat it and nil as "no fields".
    let arg = match arg {
        None | Some(Value::Nil) => Value::Map(vec![]),
        Some(Value::Array(a)) if a.is_empty() => Value::Map(vec![]),
        Some(v) => v,
    };
    Ok(Some((Some(Call { id, method, arg }), used)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(v: Value) -> Vec<u8> {
        let mut buf = Vec::new();
        rmpv::encode::write_value(&mut buf, &v).unwrap();
        buf
    }

    #[test]
    fn decodes_split_and_joined_messages() {
        let note = encode(Value::Array(vec![
            2.into(),
            "resize".into(),
            Value::Array(vec![map([("cols", 80.into())])]),
        ]));
        for cut in 0..note.len() {
            assert!(decode(&note[..cut]).unwrap().is_none(), "cut {cut}");
        }
        let joined = [note.clone(), note.clone()].concat();
        let (call, n) = decode(&joined).unwrap().unwrap();
        assert_eq!(n, note.len());
        let call = call.unwrap();
        assert_eq!((call.id, call.method.as_str()), (None, "resize"));

        #[derive(serde::Deserialize)]
        struct R {
            cols: u32,
            rows: Option<u32>,
        }
        let r: R = call.parse().unwrap();
        assert_eq!((r.cols, r.rows), (80, None));
    }

    #[test]
    fn requests_carry_ids_and_responses_are_skipped() {
        let req = encode(Value::Array(vec![0.into(), 7.into(), "list".into(), Value::Array(vec![])]));
        assert_eq!(decode(&req).unwrap().unwrap().0.unwrap().id, Some(7));
        let resp = encode(Value::Array(vec![1.into(), 7.into(), Value::Nil, Value::Nil]));
        assert!(decode(&resp).unwrap().unwrap().0.is_none());
        assert!(decode(&encode(5.into())).is_err());
    }
}
