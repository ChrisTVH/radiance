use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Archive,
    Document,
    Music,
    Program,
    Video,
    Other,
}

impl Category {
    pub const ALL: [Self; 6] = [
        Self::Archive,
        Self::Document,
        Self::Music,
        Self::Program,
        Self::Video,
        Self::Other,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::Archive => 0,
            Self::Document => 1,
            Self::Music => 2,
            Self::Program => 3,
            Self::Video => 4,
            Self::Other => 5,
        }
    }
}

const ARCHIVE: &[&str] = &[
    "7z", "ace", "ar", "arj", "br", "bz", "bz2", "cab", "cb7", "cbr", "cbz", "cpio", "gz", "gzip",
    "lha", "lz", "lz4", "lzh", "lzma", "lzo", "r0*", "r1*", "rar", "sea", "sit", "sitx", "tar",
    "tbz", "tbz2", "tgz", "tlz", "txz", "tzst", "xz", "z", "zip", "zst", "zstd",
];
const DOCUMENT: &[&str] = &[
    "abw", "accdb", "accde", "accdt", "csv", "dif", "doc", "docm", "docx", "dot", "dotm", "dotx",
    "epub", "fodg", "fodp", "fods", "fodt", "key", "md", "mdb", "mobi", "mpp", "mpt", "numbers",
    "odb", "odf", "odg", "odi", "odm", "odp", "ods", "odt", "one", "onepkg", "otc", "otg", "oth",
    "oti", "otp", "ots", "ott", "oxps", "pages", "pdf", "plj", "pot", "potm", "potx", "ppa",
    "ppam", "pps", "ppsm", "ppsx", "ppt", "pptm", "pptx", "ps", "pub", "rtf", "sldm", "sldx",
    "sxc", "sxd", "sxi", "sxw", "tsv", "txt", "vsd", "vsdm", "vsdx", "vss", "vssm", "vssx", "vst",
    "vstm", "vstx", "wpd", "xla", "xlam", "xls", "xlsb", "xlsm", "xlsx", "xlt", "xltm", "xltx",
    "xps",
];
const MUSIC: &[&str] = &[
    "aac", "aif", "aifc", "aiff", "alac", "ape", "au", "flac", "m4a", "m4b", "mid", "midi", "mp2",
    "mp3", "mpa", "oga", "ogg", "opus", "ra", "wav", "wma", "wv",
];
const PROGRAM: &[&str] = &[
    "apk",
    "apkm",
    "appimage",
    "deb",
    "exe",
    "flatpak",
    "flatpakref",
    "jar",
    "msi",
    "msix",
    "msu",
    "pkg.tar",
    "pkg.tar.gz",
    "pkg.tar.xz",
    "pkg.tar.zst",
    "rpm",
    "run",
    "sh",
    "snap",
    "xapk",
];
const VIDEO: &[&str] = &[
    "3g2", "3gp", "asf", "avi", "f4v", "flv", "m2ts", "m4v", "mkv", "mov", "mp4", "mpe", "mpeg",
    "mpg", "mts", "ogv", "qt", "rm", "rmvb", "vob", "webm", "wmv",
];
const OTHER: &[&str] = &[
    "avif", "bin", "bmp", "dmg", "gif", "heic", "heif", "ico", "img", "iso", "jpeg", "jpg", "png",
    "qcow2", "svg", "tif", "tiff", "vdi", "vhd", "vhdx", "vmdk", "webp", "xcf",
];

// The settings catalog and classifier share exactly these extensions.
pub fn built_in_extensions(category: Category) -> &'static [&'static str] {
    match category {
        Category::Archive => ARCHIVE,
        Category::Document => DOCUMENT,
        Category::Music => MUSIC,
        Category::Program => PROGRAM,
        Category::Video => VIDEO,
        Category::Other => OTHER,
    }
}

pub fn category(path: &Path) -> Category {
    known_category(path).unwrap_or(Category::Other)
}

pub(crate) fn known_category(path: &Path) -> Option<Category> {
    let name = path.file_name()?.as_encoded_bytes();
    // Arch packages take precedence over the final compression extension.
    if PROGRAM
        .iter()
        .filter(|item| item.contains('.'))
        .any(|item| {
            name.len().checked_sub(item.len() + 1).is_some_and(|start| {
                name[start] == b'.' && name[start + 1..].eq_ignore_ascii_case(item.as_bytes())
            })
        })
    {
        return Some(Category::Program);
    }
    let extension = path.extension()?.to_str()?;
    let exact = Category::ALL.into_iter().find(|category| {
        built_in_extensions(*category)
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(extension))
    });
    exact.or_else(|| {
        let candidate = extension.as_bytes();
        ARCHIVE
            .iter()
            .filter_map(|item| item.strip_suffix('*'))
            .any(|prefix| {
                candidate
                    .get(..prefix.len())
                    .is_some_and(|initial| initial.eq_ignore_ascii_case(prefix.as_bytes()))
            })
            .then_some(Category::Archive)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_extension_matches_its_builtin_category() {
        for group in Category::ALL {
            let formats = built_in_extensions(group);
            assert!(!formats.is_empty());
            assert!(formats.windows(2).all(|pair| pair[0] < pair[1]));
            for extension in formats {
                let extension = extension.replace('*', "0");
                assert_eq!(
                    known_category(Path::new(&format!("sample.{extension}"))),
                    Some(group)
                );
            }
        }
    }

    #[test]
    fn recognizes_every_reference_extension_case_insensitively() {
        let formats = concat!(
            "3GP 7Z AAC ACE AIF APK ARJ ASF AVI BIN BZ2 EXE GZ GZIP IMG ISO LZH ",
            "M4A M4V MKV MOV MP3 MP4 MPA MPE MPEG MPG MSI MSU OGG OGV PDF PLJ PPS PPT QT ",
            "R00 R19 RA RAR RM RMVB SEA SIT SITX TAR TIF TIFF WAV WMA WMV Z ZIP JAR",
        );
        for extension in formats.split_whitespace() {
            assert!(
                known_category(Path::new(&format!("sample.{extension}"))).is_some(),
                "Unrecognized extension: {extension}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn recognizes_ascii_extensions_on_non_utf8_names() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let name = OsStr::from_bytes(b"sample\xff.PDF");
        assert_eq!(category(Path::new(name)), Category::Document);
    }

    #[test]
    fn classifies_office_open_document_and_linux_package_formats() {
        for name in [
            "sample.DocM",
            "sample.xlsb",
            "sample.ppsx",
            "sample.odt",
            "sample.ods",
            "sample.odp",
            "sample.fodt",
            "sample.ott",
        ] {
            assert_eq!(category(Path::new(name)), Category::Document);
        }
        for name in [
            "sample.tar.ZST",
            "sample.tbz2",
            "sample.txz",
            "sample.cpio",
            "sample.lz4",
        ] {
            assert_eq!(category(Path::new(name)), Category::Archive);
        }
        for name in [
            "sample.pkg.tar.ZST",
            "sample.deb",
            "sample.appimage",
            "sample.flatpak",
            "sample.snap",
        ] {
            assert_eq!(category(Path::new(name)), Category::Program);
        }
        assert_eq!(category(Path::new("README")), Category::Other);
        assert_eq!(category(Path::new("sample.pdf.backup")), Category::Other);
    }
}
