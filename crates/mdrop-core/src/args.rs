//! Command-line arguments passed by Explorer and by Windows at sign-in.

use std::path::PathBuf;

pub const SHARE_LIST: &str = "--share-list";
pub const HIDDEN: &str = "--hidden";

pub fn parse_share_arg(args: &[String]) -> Option<PathBuf> {
    let position = args.iter().position(|arg| arg == SHARE_LIST)?;
    args.get(position + 1).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_share_list_argument() {
        let got = parse_share_arg(&args(&["mdrop.exe", "--share-list", r"C:\a b\x.json"]));
        assert_eq!(got, Some(PathBuf::from(r"C:\a b\x.json")));
    }

    #[test]
    fn ignores_other_arguments() {
        assert_eq!(parse_share_arg(&args(&["mdrop.exe", "--hidden"])), None);
        assert_eq!(parse_share_arg(&args(&["mdrop.exe", "--share-list"])), None);
    }
}
