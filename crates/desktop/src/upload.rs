//! Explicit local file selection shared with the browser bridge.
/// User-confirmed local files. Empty means cancellation.
#[derive(Clone, Default)]
#[cfg_attr(
    all(feature = "browser", target_os = "linux"),
    derive(serde::Serialize, serde::Deserialize)
)]
pub struct UploadFiles(pub Vec<String>);

impl std::fmt::Debug for UploadFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UploadFiles([redacted])")
    }
}
impl UploadFiles {
    pub const MAX_FILES: usize = 128;
    pub fn valid(&self, multiple: bool) -> bool {
        self.0.len() <= if multiple { Self::MAX_FILES } else { 1 }
            && self.0.iter().all(|path| {
                path.len() <= 4096
                    && !path.chars().any(char::is_control)
                    && std::path::Path::new(path).is_absolute()
            })
    }
}
