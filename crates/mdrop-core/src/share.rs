//! Selections handed over by Explorer, and the summaries shown in the app.

use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShareItem {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    /// Total bytes, including everything inside a folder. `None` until a folder
    /// has been measured.
    pub size: Option<u64>,
    pub missing: bool,
}

/// Stores a selection in a new file in `dir`. A file is used because a command
/// line can't hold hundreds of paths.
pub fn write_list(dir: &Path, items: &[PathBuf]) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let file = dir.join(format!("{}.json", uuid::Uuid::new_v4()));
    fs::write(&file, serde_json::to_vec(items)?)?;
    Ok(file)
}

/// Reads and deletes a list. Files outside `dir` are refused, because the path
/// comes from a command line and the file is deleted.
pub fn take_list(dir: &Path, file: &Path) -> io::Result<Vec<PathBuf>> {
    let file = file.canonicalize()?;
    if file.parent() != Some(dir.canonicalize()?.as_path()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a share list"));
    }
    let bytes = fs::read(&file)?;
    fs::remove_file(&file)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Describes each item and measures folders, which can take a while.
pub fn summarize(paths: &[PathBuf]) -> Vec<ShareItem> {
    let mut items = outline(paths);
    for item in items.iter_mut().filter(|item| item.size.is_none()) {
        item.size = Some(folder_size(&item.path));
    }
    items
}

/// Like `summarize`, but quick: folder sizes are left out.
pub fn outline(paths: &[PathBuf]) -> Vec<ShareItem> {
    paths.iter().map(|path| outline_one(path)).collect()
}

fn outline_one(path: &Path) -> ShareItem {
    let metadata = fs::metadata(path).ok();
    let is_dir = metadata.as_ref().is_some_and(|m| m.is_dir());
    ShareItem {
        name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
        is_dir,
        size: (!is_dir).then(|| metadata.as_ref().map_or(0, |m| m.len())),
        missing: metadata.is_none(),
        path: path.to_owned(),
    }
}

/// Links and junctions are skipped: they can loop or lead out of the folder.
fn folder_size(root: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(metadata) = entry.metadata() else { continue };
            if metadata.is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::ErrorKind;
    use std::path::PathBuf;

    #[test]
    fn keeps_500_paths_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let items: Vec<PathBuf> = (0..500).map(|i| format!(r"C:\a\{i}.txt").into()).collect();
        let list = write_list(dir.path(), &items).unwrap();
        assert_eq!(take_list(dir.path(), &list).unwrap(), items);
    }

    #[test]
    fn keeps_unicode() {
        let dir = tempfile::tempdir().unwrap();
        let items: Vec<PathBuf> =
            vec![r"C:\a\ඡායාරූප 📷.jpg".into(), r"C:\my files\a b.txt".into()];
        let list = write_list(dir.path(), &items).unwrap();
        assert_eq!(take_list(dir.path(), &list).unwrap(), items);
    }

    #[test]
    fn take_deletes_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let list = write_list(dir.path(), &[r"C:\a".into()]).unwrap();
        take_list(dir.path(), &list).unwrap();
        assert!(!list.exists());
    }

    #[test]
    fn refuses_files_outside_dir() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("share");
        fs::create_dir(&dir).unwrap();
        let other = root.path().join("other.json");
        fs::write(&other, r#"["C:\\a"]"#).unwrap();
        for path in [other.clone(), dir.join("..").join("other.json")] {
            assert_eq!(take_list(&dir, &path).unwrap_err().kind(), ErrorKind::InvalidInput);
        }
        assert!(other.exists());
    }

    #[test]
    fn summarizes_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Photos");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a"), "123").unwrap();
        fs::write(dir.join("sub").join("b"), "12345").unwrap();
        let got = summarize(std::slice::from_ref(&dir));
        let expected =
            ShareItem { path: dir, name: "Photos".into(), is_dir: true, size: Some(8), missing: false };
        assert_eq!(got, vec![expected]);
    }

    #[test]
    fn marks_missing() {
        let root = tempfile::tempdir().unwrap();
        let got = summarize(&[root.path().join("gone.txt")]);
        assert!(got[0].missing);
        assert_eq!((got[0].name.as_str(), got[0].size), ("gone.txt", Some(0)));
    }

    #[test]
    fn does_not_follow_links() {
        let root = tempfile::tempdir().unwrap();
        let (shared, outside) = (root.path().join("shared"), root.path().join("outside"));
        fs::create_dir(&shared).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(shared.join("a"), "123").unwrap();
        fs::write(outside.join("secret"), "1234567").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(shared.join("link"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success());
        assert_eq!(summarize(&[shared])[0].size, Some(3));
    }

    #[test]
    fn outline_does_not_measure_folders() {
        let root = tempfile::tempdir().unwrap();
        let (folder, file) = (root.path().join("Photos"), root.path().join("a"));
        fs::create_dir(&folder).unwrap();
        fs::write(&file, "123").unwrap();
        let got = outline(&[folder, file]);
        assert!(got[0].is_dir);
        assert_eq!((got[0].size, got[1].size), (None, Some(3)));
    }
}
