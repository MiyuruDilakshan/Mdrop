//! AirDrop sends everything as one gzip-compressed cpio archive.

use crate::{invalid, names};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Gets the file bytes handled so far. Returning false cancels the transfer.
pub type Progress<'a> = &'a mut dyn FnMut(u64) -> bool;

const TRAILER: &str = "TRAILER!!!";
const TYPE_MASK: u64 = 0o170000;
const FOLDER: u64 = 0o040000;
const FILE: u64 = 0o100000;
/// The size field has 11 octal digits.
const LARGEST_FILE: u64 = 0o77777777777;
const MOST_ENTRIES: usize = 1_000_000;
const CHUNK: usize = 256 * 1024;

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

/// Writes files and folders, with their contents, as one archive.
pub fn pack(paths: &[PathBuf], out: impl Write, progress: Progress) -> io::Result<()> {
    // Photos and videos don't compress; spend as little time as possible.
    let mut packer = Packer { out: GzEncoder::new(out, Compression::fast()), done: 0, inode: 0, progress };
    for path in paths {
        let name = path.file_name().ok_or_else(|| invalid("a drive can't be sent"))?;
        packer.add(path, &format!("./{}", name.to_string_lossy()))?;
    }
    packer.header(TRAILER, 0, 0)?;
    packer.out.finish()?.flush()
}

struct Packer<'a, W: Write> {
    out: GzEncoder<W>,
    done: u64,
    inode: u64,
    progress: Progress<'a>,
}

impl<W: Write> Packer<'_, W> {
    fn add(&mut self, path: &Path, name: &str) -> io::Result<()> {
        if path.is_dir() {
            self.header(name, FOLDER | 0o755, 0)?;
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                // A link could lead back to its own folder and never end.
                if !entry.file_type()?.is_symlink() {
                    self.add(&entry.path(), &format!("{name}/{}", entry.file_name().to_string_lossy()))?;
                }
            }
            return Ok(());
        }
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        if size > LARGEST_FILE {
            return Err(invalid("files over 8 GB can't be sent yet"));
        }
        self.header(name, FILE | 0o644, size)?;
        let (out, done, progress) = (&mut self.out, &mut self.done, &mut *self.progress);
        copy_exact(&mut file, out, size, &mut |n| {
            *done += n;
            progress(*done)
        })
    }

    fn header(&mut self, name: &str, mode: u64, size: u64) -> io::Result<()> {
        self.inode = (self.inode + 1) % 0o777777;
        write!(
            self.out,
            "070707{:06o}{:06o}{mode:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{size:011o}{name}\0",
            0, self.inode, 0, 0, 1, 0, 0, name.len() + 1
        )
    }
}

/// Extracts into `dir` and returns what was added to it. Nothing appears there
/// unless the whole archive is good. `limit` is the most file data to accept.
pub fn unpack(input: impl Read, dir: &Path, limit: u64, progress: Progress) -> io::Result<Vec<PathBuf>> {
    let temporary = dir.join(format!(".mdrop-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&temporary)?;
    let result = extract(input, &temporary, limit, progress).and_then(|()| {
        let mut items: Vec<_> =
            fs::read_dir(&temporary)?.map(|entry| Ok(entry?.path())).collect::<io::Result<_>>()?;
        items.sort();
        items.iter().map(|item| names::move_into(item, dir)).collect()
    });
    let _ = fs::remove_dir_all(&temporary);
    result
}

fn extract(input: impl Read, dir: &Path, limit: u64, progress: Progress) -> io::Result<()> {
    let mut input = GzDecoder::new(input);
    let mut done = 0;
    for _ in 0..MOST_ENTRIES {
        let entry = Entry::read(&mut input)?;
        if entry.name == TRAILER {
            // Reads the checksum too, so a damaged archive is noticed.
            io::copy(&mut input.by_ref().take(CHUNK as u64), &mut io::sink())?;
            return Ok(());
        }
        if entry.size > limit - done {
            return Err(io::Error::new(io::ErrorKind::StorageFull, "not enough space for these files"));
        }
        let path = names::safe_relative(&entry.name)?.map(|name| dir.join(name));
        let mut count = |n| {
            done += n;
            progress(done)
        };
        match (path, entry.mode & TYPE_MASK) {
            (Some(path), FOLDER) => {
                fs::create_dir_all(path)?;
                copy_exact(&mut input, &mut io::sink(), entry.size, &mut count)?;
            }
            (Some(path), FILE) => {
                fs::create_dir_all(path.parent().unwrap_or(dir))?;
                let mut file = create_unique(&path)?;
                copy_exact(&mut input, &mut file, entry.size, &mut count)?;
            }
            // Links and devices have no use here and could be a trick.
            _ => copy_exact(&mut input, &mut io::sink(), entry.size, &mut count)?,
        }
        io::copy(&mut input.by_ref().take(entry.padding), &mut io::sink())?;
    }
    Err(invalid("too many files"))
}

/// Names that differ on the sender can be equal here, such as `A` and `a`.
fn create_unique(path: &Path) -> io::Result<File> {
    let mut number = 1;
    let mut candidate = path.to_path_buf();
    loop {
        match File::create_new(&candidate) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < 1000 => {
                number += 1;
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                let end = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                candidate = path.with_file_name(format!("{stem} ({number}){end}"));
            }
            result => return result,
        }
    }
}

struct Entry {
    name: String,
    mode: u64,
    size: u64,
    padding: u64,
}

impl Entry {
    fn read(input: &mut impl Read) -> io::Result<Self> {
        match &read_array::<6>(input)? {
            // Old format: octal numbers, no padding.
            b"070707" => {
                let h: [u8; 70] = read_array(input)?;
                let name = read_name(input, number(&h[53..59], 8)?)?;
                Ok(Self { name, mode: number(&h[12..18], 8)?, size: number(&h[59..70], 8)?, padding: 0 })
            }
            // Newer format: hexadecimal numbers, padded to four bytes.
            b"070701" | b"070702" => {
                let h: [u8; 104] = read_array(input)?;
                let field = |i: usize| number(&h[i * 8..i * 8 + 8], 16);
                let (mode, size, name_size) = (field(1)?, field(6)?, field(11)?);
                let name = read_name(input, name_size)?;
                let after_name = (110 + name_size).next_multiple_of(4) - (110 + name_size);
                io::copy(&mut input.take(after_name), &mut io::sink())?;
                Ok(Self { name, mode, size, padding: size.next_multiple_of(4) - size })
            }
            _ => Err(invalid("the files arrived in an unknown format")),
        }
    }
}

fn read_array<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn number(digits: &[u8], radix: u32) -> io::Result<u64> {
    let text = std::str::from_utf8(digits).map_err(|_| invalid("damaged archive"))?;
    u64::from_str_radix(text, radix).map_err(|_| invalid("damaged archive"))
}

fn read_name(input: &mut impl Read, size: u64) -> io::Result<String> {
    if !(1..=4096).contains(&size) {
        return Err(invalid("damaged archive"));
    }
    let mut bytes = vec![0; size as usize];
    input.read_exact(&mut bytes)?;
    bytes.pop();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn copy_exact(
    from: &mut impl Read,
    to: &mut impl Write,
    mut left: u64,
    count: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    let mut buffer = vec![0; CHUNK.min(left as usize)];
    while left > 0 {
        let want = buffer.len().min(left as usize);
        let got = from.read(&mut buffer[..want])?;
        if got == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        to.write_all(&buffer[..got])?;
        left -= got as u64;
        if !count(got as u64) {
            return Err(cancelled());
        }
    }
    Ok(())
}
