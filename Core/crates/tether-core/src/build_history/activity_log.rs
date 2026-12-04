//! What the build history needs from one `.xcactivitylog`: whether the build had to create its
//! build folder, how many compile tasks ran, and the configuration and platform it built for.
//!
//! An activity log is a gzip file in Xcode's SLF serialisation: `SLF0`, then a stream of
//! tokens, each a decimal (or, for doubles, hexadecimal) prefix and a one-character type:
//!
//! | token          | meaning                                   |
//! |----------------|-------------------------------------------|
//! | `12#`          | integer                                   |
//! | `<hex>^`       | double                                    |
//! | `-`            | null                                      |
//! | `5"hello`      | string of 5 bytes                         |
//! | `3*{...}`      | JSON attachment of 3 bytes                |
//! | `4(`           | array of 4 items                          |
//! | `9%ClassName`  | a class name, defined once                |
//! | `2@`           | an instance of the second class defined   |
//!
//! The object layout (which field is the title, which the signature) changes between Xcode
//! versions, so this reader does not rebuild objects. It looks at strings only: every task
//! appears as a section whose title and signature are strings, and the facts below can be
//! told from those strings alone.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

/// How much of a log is decompressed and scanned. The whole stream is held in memory while it is
/// scanned, so a very large log is read only this far: the tasks that create the build folders
/// run before any compiling, so the kind is still found, but the compile count stops short.
pub const MAX_LOG_BYTES: u64 = 256 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityFacts {
    /// The build created its intermediates folder (`$(OBJROOT)`) or the products folder for its
    /// configuration and platform (`$(TARGET_BUILD_DIR)…`). Xcode only runs those tasks when the
    /// folder is missing: in a new DerivedData folder, after a clean, or the first time a
    /// configuration or platform is built. Nothing earlier could be reused, so it was a clean
    /// build.
    pub created_build_folder: bool,
    /// Distinct compile tasks that ran (one Swift file or batch per architecture, one C,
    /// Objective-C or C++ file per architecture).
    pub compile_tasks: u32,
    /// From the products folder the build wrote to, e.g. `Debug` from `Debug-iphonesimulator`.
    pub configuration: Option<String>,
    /// e.g. "iOS Simulator", from the same folder.
    pub platform: Option<String>,
}

/// Reads and scans the log at `path`. `None` when it cannot be read or is not an activity log.
pub fn read(path: &Path) -> Option<ActivityFacts> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut data = Vec::new();
    let mut head = [0u8; 2];
    file.read_exact(&mut head).ok()?;
    let rest = std::io::Read::chain(&head[..], file);
    if head == [0x1f, 0x8b] {
        flate2::read::GzDecoder::new(rest)
            .take(MAX_LOG_BYTES)
            .read_to_end(&mut data)
            .ok()?;
    } else {
        rest.take(MAX_LOG_BYTES).read_to_end(&mut data).ok()?;
    }
    scan(&data)
}

/// Scans decompressed SLF data. `None` when it is not SLF. A stream that is cut short or has
/// a token this reader does not know yields what was read up to there.
pub fn scan(data: &[u8]) -> Option<ActivityFacts> {
    let mut tokens = Tokens::new(data)?;
    let mut facts = ActivityFacts::default();
    let mut compiles: HashSet<&[u8]> = HashSet::new();
    let mut products: HashMap<&str, usize> = HashMap::new();
    for string in &mut tokens {
        look_at(string, &mut facts, &mut compiles, &mut products);
    }
    facts.compile_tasks = u32::try_from(compiles.len()).unwrap_or(u32::MAX);
    // The folder most tasks wrote to is the one the build was for; packages and tools built
    // for the Mac on the side show up less often.
    if let Some((folder, _)) = products
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
    {
        let (configuration, platform) = split_products_folder(folder);
        facts.configuration = Some(configuration.to_owned());
        facts.platform = Some(platform.to_owned());
    }
    Some(facts)
}

const CREATE_OBJROOT: &[u8] = b"Create build directory $(OBJROOT)";
const CREATE_TARGET_BUILD_DIR: &[u8] = b"Create build directory $(TARGET_BUILD_DIR)";
const PRODUCTS: &str = "/Build/Products/";

fn look_at<'a>(
    string: &'a [u8],
    facts: &mut ActivityFacts,
    compiles: &mut HashSet<&'a [u8]>,
    products: &mut HashMap<&'a str, usize>,
) {
    if string == CREATE_OBJROOT || string.starts_with(CREATE_TARGET_BUILD_DIR) {
        facts.created_build_folder = true;
    }
    // A task's signature and its command line both start with the same first line; counting
    // distinct first lines counts each task once.
    let first_line = string
        .split(|b| *b == b'\r' || *b == b'\n')
        .next()
        .unwrap_or(string);
    let is_compile = (first_line.starts_with(b"SwiftCompile ")
        && contains(first_line, b" Compiling\\ "))
        || first_line.starts_with(b"CompileC ")
        || first_line.starts_with(b"CompileSwift ");
    if is_compile {
        compiles.insert(first_line);
    }
    if products.len() < 64
        && let Ok(text) = std::str::from_utf8(string)
        && let Some(start) = text.find(PRODUCTS)
    {
        let rest = &text[start + PRODUCTS.len()..];
        let end = rest
            .find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(rest.len());
        let folder = &rest[..end];
        if !folder.is_empty() && !folder.contains('$') {
            *products.entry(folder).or_default() += 1;
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// `Debug-iphonesimulator` → ("Debug", "iOS Simulator"); `Release` → ("Release", "macOS").
pub fn split_products_folder(folder: &str) -> (&str, &'static str) {
    if let Some((configuration, sdk)) = folder.rsplit_once('-')
        && let Some(platform) = platform_name(sdk)
    {
        return (configuration, platform);
    }
    (folder, "macOS")
}

fn platform_name(sdk: &str) -> Option<&'static str> {
    Some(match sdk {
        "iphonesimulator" => "iOS Simulator",
        "iphoneos" => "iOS",
        "maccatalyst" => "Mac Catalyst",
        "appletvsimulator" => "tvOS Simulator",
        "appletvos" => "tvOS",
        "watchsimulator" => "watchOS Simulator",
        "watchos" => "watchOS",
        "xrsimulator" => "visionOS Simulator",
        "xros" => "visionOS",
        "driverkit" => "DriverKit",
        _ => return None,
    })
}

/// The strings of an SLF stream, in order. Stops at the first malformed token.
struct Tokens<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Tokens<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        data.starts_with(b"SLF0").then_some(Self { data, at: 4 })
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            let start = self.at;
            let mut end = start;
            while end < self.data.len() && matches!(self.data[end], b'0'..=b'9' | b'a'..=b'f') {
                end += 1;
            }
            let kind = *self.data.get(end)?;
            let prefix = &self.data[start..end];
            self.at = end + 1;
            match kind {
                b'#' | b'^' | b'(' | b'@' | b'-' => {}
                b'"' | b'%' | b'*' => {
                    let length: usize = std::str::from_utf8(prefix).ok()?.parse().ok()?;
                    let body_end = self.at.checked_add(length)?;
                    let body = self.data.get(self.at..body_end)?;
                    self.at = body_end;
                    if kind == b'"' {
                        return Some(body);
                    }
                }
                _ => {
                    // Not a token: stop rather than guess.
                    self.at = self.data.len();
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An SLF stream holding `strings`, with the header and the kinds of tokens real logs
    /// put between them.
    pub(crate) fn slf(strings: &[&str]) -> Vec<u8> {
        let mut out = b"SLF013#22%IDECommandLineBuildLog1@0#".to_vec();
        for (index, string) in strings.iter().enumerate() {
            out.extend(format!("{}\"{string}", string.len()).as_bytes());
            out.extend(b"caa8b001eb60c841^-2(");
            if index % 3 == 0 {
                let json = r#"{"wcDuration":26465}"#;
                out.extend(format!("{}*{json}", json.len()).as_bytes());
            }
        }
        out
    }

    #[test]
    fn a_build_that_created_its_folders_is_seen() {
        let data = slf(&[
            "Build Preparation",
            "Create build directory $(DERIVED_DATA_DIR)/ModuleCache.noindex",
            "Create build directory $(OBJROOT)",
            "Create build directory $(TARGET_BUILD_DIR)/Debug-iphonesimulator",
            "SwiftCompile normal arm64 Compiling\\ App.swift /work/Notes/App.swift",
            "SwiftCompile normal arm64 Compiling\\ App.swift /work/Notes/App.swift\r    cd /work/Notes",
            "SwiftCompile normal arm64 /work/Notes/App.swift (in target 'Notes' from project 'Notes')",
            "SwiftCompile normal x86_64 Compiling\\ App.swift /work/Notes/App.swift",
            "CompileC /dd/Build/Intermediates.noindex/Notes.build/Debug-iphonesimulator/Notes.build/Objects-normal/arm64/Bridge.o /work/Notes/Bridge.m normal arm64 objective-c com.apple.compilers.llvm.clang.1_0.compiler",
            "Ld /dd/Build/Products/Debug-iphonesimulator/Notes.app/Notes normal",
            "CodeSign /dd/Build/Products/Debug-iphonesimulator/Notes.app",
            "ProcessInfoPlistFile /dd/Build/Products/Release/Helper.app/Contents/Info.plist",
        ]);
        let facts = scan(&data).unwrap();
        assert!(facts.created_build_folder);
        assert_eq!(facts.compile_tasks, 3);
        assert_eq!(facts.configuration.as_deref(), Some("Debug"));
        assert_eq!(facts.platform.as_deref(), Some("iOS Simulator"));
    }

    #[test]
    fn shared_cache_folders_do_not_make_a_build_clean() {
        let data = slf(&[
            "Create build directory $(DERIVED_DATA_DIR)/ModuleCache.noindex",
            "Create build directory $(OBJROOT)/EagerLinkingTBDs/Debug-iphoneos",
            "SwiftCompile normal arm64 Compiling\\ Model.swift /work/Notes/Model.swift",
        ]);
        let facts = scan(&data).unwrap();
        assert!(!facts.created_build_folder);
        assert_eq!(facts.compile_tasks, 1);
        assert_eq!(facts.platform, None);
    }

    #[test]
    fn products_folders_name_the_configuration_and_platform() {
        assert_eq!(split_products_folder("Debug-iphoneos"), ("Debug", "iOS"));
        assert_eq!(
            split_products_folder("Beta-Debug-xrsimulator"),
            ("Beta-Debug", "visionOS Simulator")
        );
        assert_eq!(split_products_folder("Release"), ("Release", "macOS"));
        assert_eq!(split_products_folder("App-Store"), ("App-Store", "macOS"));
    }

    #[test]
    fn data_that_is_not_slf_is_refused_and_a_cut_stream_keeps_what_it_read() {
        assert_eq!(scan(b"PK\x03\x04"), None);
        let mut data = slf(&["Create build directory $(OBJROOT)"]);
        data.extend(b"500\"cut short");
        assert!(scan(&data).unwrap().created_build_folder);
        let mut odd = slf(&["SwiftCompile normal arm64 Compiling\\ A.swift /a/A.swift"]);
        odd.extend(b"12?garbage");
        assert_eq!(scan(&odd).unwrap().compile_tasks, 1);
    }

    #[test]
    fn gzip_and_plain_files_are_both_read() {
        use std::io::Write;
        let folder =
            std::env::temp_dir().join(format!("tether-activity-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder).unwrap();
        let data = slf(&["Create build directory $(OBJROOT)"]);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&data).unwrap();
        std::fs::write(folder.join("a.xcactivitylog"), encoder.finish().unwrap()).unwrap();
        std::fs::write(folder.join("b.xcactivitylog"), &data).unwrap();
        assert!(
            read(&folder.join("a.xcactivitylog"))
                .unwrap()
                .created_build_folder
        );
        assert!(
            read(&folder.join("b.xcactivitylog"))
                .unwrap()
                .created_build_folder
        );
        assert_eq!(read(&folder.join("missing.xcactivitylog")), None);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
