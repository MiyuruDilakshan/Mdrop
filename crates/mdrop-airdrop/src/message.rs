//! The property lists inside `/Discover` and `/Ask`.

use crate::invalid;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Cursor};
use std::path::Path;

pub const MODEL: &str = "Windows";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Empty {}

/// The answer to `/Discover` and `/Ask`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Receiver {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_computer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_model_name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Ask {
    pub sender_computer_name: String,
    pub sender_model_name: String,
    #[serde(rename = "SenderID")]
    pub sender_id: String,
    #[serde(rename = "BundleID")]
    pub bundle_id: String,
    pub convert_media_formats: bool,
    pub files: Vec<FileInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FileInfo {
    pub file_name: String,
    /// An Apple type name such as `public.jpeg`.
    pub file_type: String,
    pub file_bom_path: String,
    pub file_is_directory: bool,
}

impl FileInfo {
    pub fn describe(path: &Path) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let is_directory = path.is_dir();
        let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let file_type = match extension.as_str() {
            _ if is_directory => "public.folder",
            "jpg" | "jpeg" => "public.jpeg",
            "png" => "public.png",
            "heic" => "public.heic",
            "gif" => "com.compuserve.gif",
            "mp4" | "m4v" => "public.mpeg-4",
            "mov" => "com.apple.quicktime-movie",
            "mp3" => "public.mp3",
            "m4a" => "public.mpeg-4-audio",
            "pdf" => "com.adobe.pdf",
            "txt" => "public.plain-text",
            "zip" => "public.zip-archive",
            _ => "public.data",
        };
        Self {
            file_bom_path: format!("./{name}"),
            file_name: name,
            file_type: file_type.into(),
            file_is_directory: is_directory,
        }
    }
}

pub(crate) fn encode(message: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    plist::to_writer_binary(&mut bytes, message).map_err(io::Error::other)?;
    Ok(bytes)
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
    plist::from_reader(Cursor::new(bytes)).map_err(|_| invalid("unexpected message"))
}
