//! Sends files.

use crate::archive::{self, Progress};
use crate::http::{Chunked, Head};
use crate::message::{self, Ask, Empty, FileInfo};
use crate::invalid;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;

const LARGEST_REPLY: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    Declined,
}

/// Asks a device for its name. `None` means it doesn't want to be found.
pub fn discover<S: Read + Write>(stream: S) -> io::Result<Option<String>> {
    let mut stream = BufReader::new(stream);
    let (status, body) = post(&mut stream, "/Discover", &message::encode(&Empty {})?)?;
    if status != 200 {
        return Ok(None);
    }
    Ok(message::decode::<message::Receiver>(&body)?.receiver_computer_name)
}

/// Asks the other person, then sends. Blocks until they answer.
pub fn send<S: Read + Write>(
    stream: S,
    own_name: &str,
    paths: &[PathBuf],
    progress: Progress,
) -> io::Result<Outcome> {
    let mut stream = BufReader::new(stream);
    let ask = Ask {
        sender_computer_name: own_name.into(),
        sender_model_name: message::MODEL.into(),
        sender_id: uuid::Uuid::new_v4().simple().to_string()[..12].into(),
        bundle_id: "com.apple.finder".into(),
        convert_media_formats: false,
        files: paths.iter().map(|path| FileInfo::describe(path)).collect(),
    };
    match post(&mut stream, "/Ask", &message::encode(&ask)?)?.0 {
        200 => {}
        401 | 403 | 406 => return Ok(Outcome::Declined),
        status => return Err(io::Error::other(format!("the device answered {status}"))),
    }

    let out = stream.get_mut();
    out.write_all(
        b"POST /Upload HTTP/1.1\r\nHost: airdrop\r\nContent-Type: application/x-cpio\r\n\
          Transfer-Encoding: chunked\r\n\r\n",
    )?;
    let mut body = BufWriter::with_capacity(64 * 1024, Chunked(out));
    archive::pack(paths, &mut body, progress)?;
    body.into_inner().map_err(io::IntoInnerError::into_error)?.finish()?;
    match read_reply(&mut stream)?.0 {
        200 => Ok(Outcome::Sent),
        status => Err(io::Error::other(format!("the device could not save the files ({status})"))),
    }
}

fn post<S: Read + Write>(stream: &mut BufReader<S>, path: &str, body: &[u8]) -> io::Result<(u16, Vec<u8>)> {
    let out = stream.get_mut();
    write!(
        out,
        "POST {path} HTTP/1.1\r\nHost: airdrop\r\nContent-Type: application/octet-stream\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    )?;
    out.write_all(body)?;
    out.flush()?;
    read_reply(stream)
}

fn read_reply<S: Read>(stream: &mut BufReader<S>) -> io::Result<(u16, Vec<u8>)> {
    loop {
        let head = Head::read(stream)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        let status = head.status().ok_or_else(|| invalid("not HTTP"))?;
        let body = head.body(stream)?.read_all(LARGEST_REPLY)?;
        if status >= 200 {
            return Ok((status, body));
        }
    }
}
