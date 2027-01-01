//! Turns names chosen by another device into names that are safe on Windows.

use crate::invalid;
use std::io;
use std::path::{Path, PathBuf};

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
/// Leaves room for the folder, and for " (2)" at the end.
const LONGEST: usize = 180;

/// A path that can only point inside the folder it is joined to. `None` means
/// the folder itself.
pub fn safe_relative(name: &str) -> io::Result<Option<PathBuf>> {
    let mut path = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(invalid("a file name points outside the folder")),
            _ => path.push(safe_name(part)),
        }
    }
    Ok((!path.as_os_str().is_empty()).then_some(path))
}

fn safe_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    if safe.chars().count() > LONGEST {
        let extension = Path::new(&safe)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .filter(|e| e.chars().count() <= 20)
            .unwrap_or_default();
        let keep = LONGEST - extension.chars().count();
        safe = safe.chars().take(keep).collect::<String>() + &extension;
    }
    safe.truncate(safe.trim_end_matches(['.', ' ']).len());
    if safe.is_empty() {
        return "_".into();
    }
    let stem = safe.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.chars().count() == 4;
    if RESERVED.contains(&stem.as_str()) || numbered {
        safe.insert(0, '_');
    }
    safe
}

/// Moves `from` into `dir` without replacing anything: `a.jpg`, `a (2).jpg`, ...
pub fn move_into(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = Path::new(from.file_name().unwrap_or_default());
    let is_dir = from.is_dir();
    let (stem, extension) = match name.extension() {
        Some(extension) if !is_dir => {
            (name.file_stem().unwrap_or_default().to_string_lossy(), format!(".{}", extension.to_string_lossy()))
        }
        _ => (name.to_string_lossy(), String::new()),
    };
    for number in 1..10_000 {
        let to = match number {
            1 => dir.join(name),
            _ => dir.join(format!("{stem} ({number}){extension}")),
        };
        // Claiming the name first means another program can't take it meanwhile.
        let claimed = if is_dir {
            std::fs::create_dir(&to)
        } else {
            std::fs::File::create_new(&to).map(drop)
        };
        match claimed {
            Ok(()) if is_dir => {
                std::fs::remove_dir(&to)?;
                std::fs::rename(from, &to)?;
                return Ok(to);
            }
            Ok(()) => {
                std::fs::rename(from, &to)?;
                return Ok(to);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "too many files with the same name"))
}
