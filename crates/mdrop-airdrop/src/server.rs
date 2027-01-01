//! Receives files.

use crate::http::{respond, Head};
use crate::message::{self, Ask};
use crate::{archive, invalid};
use std::io::{self, BufReader, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

/// An `/Ask` can include a preview picture.
const LARGEST_MESSAGE: u64 = 16 * 1024 * 1024;
/// Never fill the drive completely.
const KEEP_FREE: u64 = 200 * 1024 * 1024;

/// What the app decides and wants to know.
pub trait Receiver {
    fn name(&self) -> String;
    /// Blocks until the user answers. No answer must count as no.
    fn ask(&self, ask: &Ask) -> bool;
    fn save_dir(&self) -> PathBuf;
    /// File bytes received so far. Returning false cancels.
    fn progress(&self, bytes: u64) -> bool;
    fn finished(&self, result: &io::Result<Vec<PathBuf>>);
}

/// Answers one connection until the other side closes it.
pub fn serve<S: Read + Write>(stream: S, receiver: &dyn Receiver) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let result = answer_all(&mut stream, receiver);
    if result.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::InvalidData) {
        let _ = respond(stream.get_mut(), "400 Bad Request", b"");
    }
    result
}

fn answer_all<S: Read + Write>(stream: &mut BufReader<S>, receiver: &dyn Receiver) -> io::Result<()> {
    // Files are welcome once per yes, and only on the connection that asked.
    let mut accepted = false;
    while let Some(head) = Head::read(stream)? {
        let mut words = head.first.split(' ');
        let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        if method != "POST" {
            return Err(invalid("only POST is used"));
        }
        let allowed = path != "/Upload" || std::mem::take(&mut accepted);
        if !allowed {
            respond(stream.get_mut(), "403 Forbidden", b"")?;
            return Ok(());
        }
        if head.header("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
            stream.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            stream.get_mut().flush()?;
        }
        let who = message::Receiver {
            receiver_computer_name: Some(receiver.name()),
            receiver_model_name: Some(message::MODEL.into()),
        };
        match path {
            "/Discover" => {
                head.body(stream)?.read_all(LARGEST_MESSAGE)?;
                respond(stream.get_mut(), "200 OK", &message::encode(&who)?)?;
            }
            "/Ask" => {
                let ask: Ask = message::decode(&head.body(stream)?.read_all(LARGEST_MESSAGE)?)?;
                accepted = receiver.ask(&ask);
                if accepted {
                    respond(stream.get_mut(), "200 OK", &message::encode(&who)?)?;
                } else {
                    respond(stream.get_mut(), "401 Unauthorized", b"")?;
                }
            }
            "/Upload" => {
                let result = save(&mut head.body(stream)?, receiver);
                receiver.finished(&result);
                let status = if result.is_ok() { "200 OK" } else { "500 Internal Server Error" };
                respond(stream.get_mut(), status, b"")?;
                result?;
            }
            _ => {
                respond(stream.get_mut(), "404 Not Found", b"")?;
                return Ok(());
            }
        }
    }
    Ok(())
}

fn save(body: &mut impl Read, receiver: &dyn Receiver) -> io::Result<Vec<PathBuf>> {
    let dir = receiver.save_dir();
    std::fs::create_dir_all(&dir)?;
    let limit = free_space(&dir)?.saturating_sub(KEEP_FREE);
    let saved = archive::unpack(&mut *body, &dir, limit, &mut |bytes| receiver.progress(bytes))?;
    // The next request on this connection starts after the last byte.
    io::copy(body, &mut io::sink())?;
    Ok(saved)
}

fn free_space(dir: &Path) -> io::Result<u64> {
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: `wide` ends with a zero and `free` outlives the call.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None)? };
    Ok(free)
}
