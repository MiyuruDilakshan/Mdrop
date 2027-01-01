//! The small part of HTTP/1.1 that AirDrop uses.

use crate::invalid;
use std::io::{self, BufRead, BufReader, Read, Write};

const LONGEST_HEAD: u64 = 16 * 1024;

pub struct Head {
    /// The request or status line.
    pub first: String,
    headers: Vec<(String, String)>,
}

impl Head {
    /// Returns `None` when the other side has closed the connection.
    pub fn read<S: Read>(input: &mut BufReader<S>) -> io::Result<Option<Self>> {
        let mut input = input.take(LONGEST_HEAD);
        let mut lines = Vec::new();
        loop {
            let mut line = Vec::new();
            if input.read_until(b'\n', &mut line)? == 0 && lines.is_empty() {
                return Ok(None);
            }
            if line.pop() != Some(b'\n') {
                return Err(invalid("the request is too long or was cut off"));
            }
            let line = String::from_utf8(line).map_err(|_| invalid("not HTTP"))?;
            let line = line.trim_end_matches('\r').to_owned();
            if line.is_empty() {
                break;
            }
            lines.push(line);
        }
        let mut lines = lines.into_iter();
        let first = lines.next().ok_or_else(|| invalid("not HTTP"))?;
        let headers = lines
            .map(|line| {
                let (name, value) = line.split_once(':').ok_or_else(|| invalid("not HTTP"))?;
                Ok((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            })
            .collect::<io::Result<_>>()?;
        Ok(Some(Self { first, headers }))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    pub fn status(&self) -> Option<u16> {
        self.first.strip_prefix("HTTP/1.")?.get(2..5)?.parse().ok()
    }

    pub fn body<'a, S: Read>(&self, input: &'a mut BufReader<S>) -> io::Result<Body<'a, S>> {
        let chunked =
            self.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let left = match self.header("content-length") {
            _ if chunked => 0,
            Some(length) => length.parse().map_err(|_| invalid("bad length"))?,
            None => 0,
        };
        Ok(Body { input, left, chunked, started: false })
    }
}

pub struct Body<'a, S> {
    input: &'a mut BufReader<S>,
    left: u64,
    chunked: bool,
    started: bool,
}

impl<S: Read> Body<'_, S> {
    pub fn read_all(mut self, limit: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.by_ref().take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(invalid("the request is too big"));
        }
        Ok(bytes)
    }

    fn line(&mut self) -> io::Result<String> {
        let mut line = String::new();
        self.input.by_ref().take(1024).read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(line.trim_end().to_owned())
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        if self.started && !self.line()?.is_empty() {
            return Err(invalid("bad chunk"));
        }
        self.started = true;
        let line = self.line()?;
        let size = line.split(';').next().unwrap_or_default().trim();
        self.left = u64::from_str_radix(size, 16).map_err(|_| invalid("bad chunk"))?;
        if self.left == 0 {
            while !self.line()?.is_empty() {}
            self.chunked = false;
        }
        Ok(())
    }
}

impl<S: Read> Read for Body<'_, S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && self.chunked {
            self.next_chunk()?;
        }
        if self.left == 0 || buffer.is_empty() {
            return Ok(0);
        }
        let want = buffer.len().min(self.left.try_into().unwrap_or(usize::MAX));
        let got = self.input.read(&mut buffer[..want])?;
        if got == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= got as u64;
        Ok(got)
    }
}

/// Writes a body whose size isn't known in advance.
pub struct Chunked<W: Write>(pub W);

impl<W: Write> Chunked<W> {
    pub fn finish(mut self) -> io::Result<()> {
        self.0.write_all(b"0\r\n\r\n")?;
        self.0.flush()
    }
}

impl<W: Write> Write for Chunked<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !bytes.is_empty() {
            write!(self.0, "{:x}\r\n", bytes.len())?;
            self.0.write_all(bytes)?;
            self.0.write_all(b"\r\n")?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub fn respond(out: &mut impl Write, status: &str, body: &[u8]) -> io::Result<()> {
    write!(out, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len())?;
    if !body.is_empty() {
        out.write_all(b"Content-Type: application/octet-stream\r\n")?;
    }
    out.write_all(b"\r\n")?;
    out.write_all(body)?;
    out.flush()
}
