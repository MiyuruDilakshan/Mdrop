use mdrop_airdrop::archive::{pack, unpack};
use std::fs;
use std::io::Write;
use std::path::Path;

fn odc(name: &str, mode: u32, data: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "070707{:06o}{:06o}{mode:06o}{:06o}{:06o}{:06o}{:06o}{:011o}{:06o}{:011o}{name}\0",
        0, 0, 0, 0, 1, 0, 0, name.len() + 1, data.len()
    )
    .into_bytes();
    out.extend(data);
    out
}

fn gz(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    for part in parts {
        out.write_all(part).unwrap();
    }
    out.write_all(&odc("TRAILER!!!", 0, b"")).unwrap();
    out.finish().unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<_> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    all.sort();
    all
}

#[test]
fn files_and_folders_come_back_the_same() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let folder = from.path().join("ඡායාරූප 📷");
    fs::create_dir_all(folder.join("inner/empty")).unwrap();
    fs::write(folder.join("inner/a.bin"), vec![7; 300_000]).unwrap();
    let file = from.path().join("note one.txt");
    fs::write(&file, "hello").unwrap();

    let mut packed = Vec::new();
    pack(&[folder, file], &mut packed, &mut |_| true).unwrap();
    let saved = unpack(&packed[..], to.path(), u64::MAX, &mut |_| true).unwrap();

    assert_eq!(saved.len(), 2);
    assert_eq!(names(to.path()), ["note one.txt", "ඡායාරූප 📷"]);
    assert_eq!(fs::read(to.path().join("ඡායාරූප 📷/inner/a.bin")).unwrap(), vec![7; 300_000]);
    assert!(to.path().join("ඡායාරූප 📷/inner/empty").is_dir());
}

#[test]
fn existing_files_are_kept() {
    let to = tempfile::tempdir().unwrap();
    fs::write(to.path().join("a.jpg"), "old").unwrap();
    let packed = gz(&[odc("./a.jpg", 0o100644, b"new")]);
    unpack(&packed[..], to.path(), u64::MAX, &mut |_| true).unwrap();
    assert_eq!(fs::read(to.path().join("a.jpg")).unwrap(), b"old");
    assert_eq!(fs::read(to.path().join("a (2).jpg")).unwrap(), b"new");
}

#[test]
fn hostile_names_stay_inside_the_folder() {
    for name in ["../evil", "a/../../evil", "..\\evil", "/../evil", "C:\\evil", "C:evil", "\\\\pc\\x"] {
        let outer = tempfile::tempdir().unwrap();
        let to = outer.path().join("save");
        fs::create_dir(&to).unwrap();
        let _ = unpack(&gz(&[odc(name, 0o100644, b"x")])[..], &to, u64::MAX, &mut |_| true);
        assert_eq!(names(outer.path()), ["save"], "{name}");
        assert!(names(&to).iter().all(|n| !n.starts_with(".mdrop")), "{name}");
    }
}

#[test]
fn names_windows_refuses_are_changed() {
    let to = tempfile::tempdir().unwrap();
    let packed = gz(&[
        odc("./CON.txt", 0o100644, b"1"),
        odc("./what?.txt:hidden", 0o100644, b"2"),
        odc("./dot. ", 0o100644, b"3"),
        odc("./link", 0o120777, b"C:/Windows"),
    ]);
    unpack(&packed[..], to.path(), u64::MAX, &mut |_| true).unwrap();
    assert_eq!(names(to.path()), ["_CON.txt", "dot", "what_.txt_hidden"]);
}

#[test]
fn failures_leave_nothing_behind() {
    let whole = gz(&[odc("./a", 0o100644, &[1; 5000]), odc("./b", 0o100644, &[2; 5000])]);
    let to = tempfile::tempdir().unwrap();
    assert!(unpack(&whole[..whole.len() / 2], to.path(), u64::MAX, &mut |_| true).is_err());
    assert!(unpack(&whole[..], to.path(), 6000, &mut |_| true).is_err(), "over the limit");
    assert!(unpack(&whole[..], to.path(), u64::MAX, &mut |_| false).is_err(), "cancelled");
    assert!(names(to.path()).is_empty());
}

#[test]
fn reads_the_newer_cpio_format() {
    let mut entry = b"070701".to_vec();
    for value in [0, 0o100644, 0, 0, 1, 0, 3, 0, 0, 0, 0, 4, 0] {
        entry.extend(format!("{value:08x}").bytes());
    }
    entry.extend(b"abc\0\0\0xyz\0");
    let to = tempfile::tempdir().unwrap();
    unpack(&gz(&[entry])[..], to.path(), u64::MAX, &mut |_| true).unwrap();
    assert_eq!(fs::read(to.path().join("abc")).unwrap(), b"xyz");
}
