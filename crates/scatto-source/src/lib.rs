use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub const DEFAULT_MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(u32);

impl FileId {
    pub const fn from_raw(value: u32) -> Self {
        Self(value)
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

impl fmt::Display for FileId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceHash([u8; 32]);

impl SourceHash {
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(self) -> String {
        blake3::Hash::from(self.0).to_hex().to_string()
    }
}

impl fmt::Display for SourceHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRange {
    start: usize,
    end: usize,
}

impl TextRange {
    pub fn new(start: usize, end: usize) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    pub const fn start(self) -> usize {
        self.start
    }

    pub const fn end(self) -> usize {
        self.end
    }

    pub const fn len(self) -> usize {
        self.end - self.start
    }

    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineColumn {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLimits {
    pub max_file_bytes: usize,
}

impl Default for SourceLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

#[derive(Debug)]
pub enum SourceError {
    RootNotFound(PathBuf),
    RootNotDirectory(PathBuf),
    PathNotUtf8,
    InvalidPath(String),
    PathOutsideRoot(PathBuf),
    SymlinkNotAllowed(PathBuf),
    LimitExceeded {
        limit: usize,
    },
    InvalidUtf8 {
        offset: usize,
    },
    BomNotAllowed,
    InvalidRange {
        start: usize,
        end: usize,
        text_len: usize,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    FileIdOverflow,
}

impl fmt::Display for SourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RootNotFound(path) => {
                write!(formatter, "source root does not exist: {}", path.display())
            }
            Self::RootNotDirectory(path) => {
                write!(
                    formatter,
                    "source root is not a directory: {}",
                    path.display()
                )
            }
            Self::PathNotUtf8 => formatter.write_str("source path is not valid UTF-8"),
            Self::InvalidPath(path) => write!(
                formatter,
                "source path must be relative, normalized and use forward slashes: {path}"
            ),
            Self::PathOutsideRoot(path) => write!(
                formatter,
                "source path resolves outside the configured root: {}",
                path.display()
            ),
            Self::SymlinkNotAllowed(path) => {
                write!(
                    formatter,
                    "symlink source path is not allowed: {}",
                    path.display()
                )
            }
            Self::LimitExceeded { limit } => {
                write!(formatter, "source file exceeds the {limit}-byte limit")
            }
            Self::InvalidUtf8 { offset } => {
                write!(
                    formatter,
                    "source is not valid UTF-8 at byte offset {offset}"
                )
            }
            Self::BomNotAllowed => formatter.write_str("UTF-8 BOM is not allowed"),
            Self::InvalidRange {
                start,
                end,
                text_len,
            } => write!(
                formatter,
                "invalid source range {start}..{end} for {text_len}-byte text"
            ),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "cannot {operation} {}: {source}", path.display()),
            Self::FileIdOverflow => formatter.write_str("too many source files in VFS"),
        }
    }
}

impl Error for SourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct SourceFile {
    id: FileId,
    path: String,
    original: Arc<str>,
    normalized: Arc<str>,
    collapsed_crlf_offsets: Vec<usize>,
    line_starts: Vec<usize>,
    hash: SourceHash,
}

impl SourceFile {
    fn from_bytes(
        id: FileId,
        path: String,
        bytes: &[u8],
        limits: SourceLimits,
    ) -> Result<Self, SourceError> {
        if bytes.len() > limits.max_file_bytes {
            return Err(SourceError::LimitExceeded {
                limit: limits.max_file_bytes,
            });
        }
        if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            return Err(SourceError::BomNotAllowed);
        }
        let original = std::str::from_utf8(bytes).map_err(|error| SourceError::InvalidUtf8 {
            offset: error.valid_up_to(),
        })?;
        let (normalized, collapsed_crlf_offsets) = normalize_crlf(original);
        let original: Arc<str> = Arc::from(original);
        let normalized: Arc<str> = if collapsed_crlf_offsets.is_empty() {
            Arc::clone(&original)
        } else {
            Arc::from(normalized)
        };
        let line_starts = compute_line_starts(&normalized);

        Ok(Self {
            id,
            path,
            hash: SourceHash::of(bytes),
            original,
            normalized,
            collapsed_crlf_offsets,
            line_starts,
        })
    }

    pub const fn id(&self) -> FileId {
        self.id
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn original_text(&self) -> &str {
        &self.original
    }

    pub fn text(&self) -> &str {
        &self.normalized
    }

    pub const fn hash(&self) -> SourceHash {
        self.hash
    }

    pub fn range(&self, start: usize, end: usize) -> Result<TextRange, SourceError> {
        if start > end
            || end > self.normalized.len()
            || !self.normalized.is_char_boundary(start)
            || !self.normalized.is_char_boundary(end)
        {
            return Err(SourceError::InvalidRange {
                start,
                end,
                text_len: self.normalized.len(),
            });
        }
        TextRange::new(start, end).ok_or(SourceError::InvalidRange {
            start,
            end,
            text_len: self.normalized.len(),
        })
    }

    pub fn original_range(&self, range: TextRange) -> Result<TextRange, SourceError> {
        let start = self.normalized_to_original(range.start());
        let end = self.normalized_to_original(range.end());
        TextRange::new(start, end).ok_or(SourceError::InvalidRange {
            start,
            end,
            text_len: self.normalized.len(),
        })
    }

    pub fn normalized_to_original(&self, normalized_offset: usize) -> usize {
        let collapsed_before = self
            .collapsed_crlf_offsets
            .partition_point(|offset| *offset < normalized_offset);
        normalized_offset + collapsed_before
    }

    pub fn line_column(&self, offset: usize) -> Result<LineColumn, SourceError> {
        if offset > self.normalized.len() || !self.normalized.is_char_boundary(offset) {
            return Err(SourceError::InvalidRange {
                start: offset,
                end: offset,
                text_len: self.normalized.len(),
            });
        }

        let line_index = self
            .line_starts
            .partition_point(|line_start| *line_start <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line_index];
        let column = self.normalized[line_start..offset].chars().count() + 1;

        Ok(LineColumn {
            line: line_index + 1,
            column,
        })
    }

    pub fn line_starts(&self) -> &[usize] {
        &self.line_starts
    }
}

pub struct Vfs {
    root: PathBuf,
    limits: SourceLimits,
    paths: BTreeMap<String, FileId>,
    files: Vec<Arc<SourceFile>>,
}

impl Vfs {
    pub fn new(root: impl AsRef<Path>, limits: SourceLimits) -> Result<Self, SourceError> {
        let requested = root.as_ref().to_path_buf();
        let canonical = fs::canonicalize(&requested).map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                SourceError::RootNotFound(requested.clone())
            } else {
                SourceError::Io {
                    operation: "resolve source root",
                    path: requested.clone(),
                    source,
                }
            }
        })?;
        if !canonical.is_dir() {
            return Err(SourceError::RootNotDirectory(canonical));
        }

        Ok(Self {
            root: canonical,
            limits,
            paths: BTreeMap::new(),
            files: Vec::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub const fn limits(&self) -> SourceLimits {
        self.limits
    }

    pub fn load(
        &mut self,
        relative_path: impl AsRef<Path>,
    ) -> Result<Arc<SourceFile>, SourceError> {
        let normalized_path = normalize_relative_path(relative_path.as_ref())?;
        if let Some(id) = self.paths.get(&normalized_path) {
            return Ok(Arc::clone(&self.files[id.as_u32() as usize]));
        }

        self.reject_symlink_components(&normalized_path)?;
        let disk_path = self.root.join(&normalized_path);
        let canonical = fs::canonicalize(&disk_path).map_err(|source| SourceError::Io {
            operation: "resolve source file",
            path: disk_path.clone(),
            source,
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(SourceError::PathOutsideRoot(canonical));
        }

        let file = File::open(&canonical).map_err(|source| SourceError::Io {
            operation: "open source file",
            path: canonical.clone(),
            source,
        })?;
        let metadata = file.metadata().map_err(|source| SourceError::Io {
            operation: "read source metadata",
            path: canonical.clone(),
            source,
        })?;
        if metadata.len() > self.limits.max_file_bytes as u64 {
            return Err(SourceError::LimitExceeded {
                limit: self.limits.max_file_bytes,
            });
        }

        let take_limit = u64::try_from(self.limits.max_file_bytes)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let mut bytes = Vec::with_capacity(
            usize::try_from(metadata.len())
                .unwrap_or(self.limits.max_file_bytes)
                .min(self.limits.max_file_bytes),
        );
        file.take(take_limit)
            .read_to_end(&mut bytes)
            .map_err(|source| SourceError::Io {
                operation: "read source file",
                path: canonical,
                source,
            })?;
        if bytes.len() > self.limits.max_file_bytes {
            return Err(SourceError::LimitExceeded {
                limit: self.limits.max_file_bytes,
            });
        }

        let raw_id = u32::try_from(self.files.len()).map_err(|_| SourceError::FileIdOverflow)?;
        let id = FileId::from_raw(raw_id);
        let source = Arc::new(SourceFile::from_bytes(
            id,
            normalized_path.clone(),
            &bytes,
            self.limits,
        )?);
        self.paths.insert(normalized_path, id);
        self.files.push(Arc::clone(&source));
        Ok(source)
    }

    pub fn source(&self, id: FileId) -> Option<Arc<SourceFile>> {
        self.files.get(id.as_u32() as usize).cloned()
    }

    pub fn files(&self) -> impl Iterator<Item = &SourceFile> {
        self.paths
            .values()
            .map(|id| self.files[id.as_u32() as usize].as_ref())
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn source_revision(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        for file in self.files() {
            hasher.update(file.path().as_bytes());
            hasher.update(&[0]);
            hasher.update(file.hash().as_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }

    fn reject_symlink_components(&self, normalized_path: &str) -> Result<(), SourceError> {
        let mut current = self.root.clone();
        for component in normalized_path.split('/') {
            current.push(component);
            let metadata = match fs::symlink_metadata(&current) {
                Ok(metadata) => metadata,
                Err(source) if source.kind() == io::ErrorKind::NotFound => break,
                Err(source) => {
                    return Err(SourceError::Io {
                        operation: "inspect source path",
                        path: current,
                        source,
                    });
                }
            };
            if metadata.file_type().is_symlink() {
                return Err(SourceError::SymlinkNotAllowed(current));
            }
        }
        Ok(())
    }
}

fn normalize_relative_path(path: &Path) -> Result<String, SourceError> {
    let path_text = path.to_str().ok_or(SourceError::PathNotUtf8)?;
    if path_text.ends_with('/') || path_text.contains("//") {
        return Err(SourceError::InvalidPath(path_text.to_owned()));
    }
    let mut normalized = String::new();

    for component in Path::new(path_text).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(segment) => {
                let segment = segment.to_str().ok_or(SourceError::PathNotUtf8)?;
                if segment.is_empty() || segment.contains('\\') {
                    return Err(SourceError::InvalidPath(path_text.to_owned()));
                }
                if !normalized.is_empty() {
                    normalized.push('/');
                }
                normalized.push_str(segment);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SourceError::InvalidPath(path_text.to_owned()));
            }
        }
    }

    if normalized.is_empty() {
        Err(SourceError::InvalidPath(path_text.to_owned()))
    } else {
        Ok(normalized)
    }
}

fn normalize_crlf(original: &str) -> (String, Vec<usize>) {
    if !original
        .as_bytes()
        .windows(2)
        .any(|window| window == b"\r\n")
    {
        return (original.to_owned(), Vec::new());
    }

    let bytes = original.as_bytes();
    let mut normalized = Vec::with_capacity(bytes.len());
    let mut collapsed_crlf_offsets = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            collapsed_crlf_offsets.push(normalized.len());
            normalized.push(b'\n');
            index += 2;
        } else {
            normalized.push(bytes[index]);
            index += 1;
        }
    }

    (
        String::from_utf8(normalized).expect("CRLF removal preserves UTF-8"),
        collapsed_crlf_offsets,
    )
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::with_capacity(text.bytes().filter(|byte| *byte == b'\n').count() + 1);
    starts.push(0);
    for (offset, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(offset + 1);
        }
    }
    starts
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("source-{name}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn crlf_is_normalized_and_maps_back_to_original_ranges() {
        let directory = test_dir("crlf");
        fs::write(directory.join("main.scatto"), "a\r\nb\r\n").unwrap();
        let mut vfs = Vfs::new(&directory, SourceLimits::default()).unwrap();
        let source = vfs.load("main.scatto").unwrap();

        assert_eq!(source.original_text(), "a\r\nb\r\n");
        assert_eq!(source.text(), "a\nb\n");
        assert_eq!(source.normalized_to_original(2), 3);
        assert_eq!(source.normalized_to_original(3), 4);

        let normalized_range = source.range(1, 3).unwrap();
        let original_range = source.original_range(normalized_range).unwrap();
        assert_eq!(original_range.start(), 1);
        assert_eq!(original_range.end(), 4);
        assert_eq!(
            &source.original_text()[original_range.start()..original_range.end()],
            "\r\nb"
        );

        let full_range = source.range(0, source.text().len()).unwrap();
        let full_original = source.original_range(full_range).unwrap();
        assert_eq!(
            &source.original_text()[full_original.start()..full_original.end()],
            source.original_text()
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unicode_columns_count_scalars_and_hashes_are_stable() {
        let directory = test_dir("unicode");
        fs::write(directory.join("main.scatto"), "ok\nciao \u{1f600}\n").unwrap();
        let mut vfs = Vfs::new(&directory, SourceLimits::default()).unwrap();
        let source = vfs.load("./main.scatto").unwrap();
        let offset = source.text().find('\u{1f600}').unwrap() + '\u{1f600}'.len_utf8();

        assert_eq!(
            source.line_column(offset).unwrap(),
            LineColumn { line: 2, column: 7 }
        );
        assert_eq!(source.hash().to_hex().len(), 64);
        assert_eq!(
            source.hash(),
            SourceHash::of("ok\nciao \u{1f600}\n".as_bytes())
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn invalid_utf8_bom_and_limits_are_rejected() {
        let invalid = SourceFile::from_bytes(
            FileId::from_raw(0),
            "bad.scatto".to_owned(),
            &[b'a', 0xFF],
            SourceLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(invalid, SourceError::InvalidUtf8 { offset: 1 }));

        let bom = SourceFile::from_bytes(
            FileId::from_raw(0),
            "bom.scatto".to_owned(),
            b"\xEF\xBB\xBFfn",
            SourceLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(bom, SourceError::BomNotAllowed));

        let limit = SourceFile::from_bytes(
            FileId::from_raw(0),
            "large.scatto".to_owned(),
            b"12345",
            SourceLimits { max_file_bytes: 4 },
        )
        .unwrap_err();
        assert!(matches!(limit, SourceError::LimitExceeded { limit: 4 }));
    }

    #[test]
    fn traversal_absolute_and_symlink_paths_are_rejected() {
        let directory = test_dir("paths");
        let outside = test_dir("outside");
        fs::write(directory.join("main.scatto"), "ok").unwrap();
        fs::write(outside.join("secret.scatto"), "secret").unwrap();

        let mut vfs = Vfs::new(&directory, SourceLimits::default()).unwrap();
        for path in ["../secret.scatto", "/etc/passwd", "src\\main.scatto", ""] {
            assert!(matches!(vfs.load(path), Err(SourceError::InvalidPath(_))));
        }

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                outside.join("secret.scatto"),
                directory.join("linked.scatto"),
            )
            .unwrap();
            assert!(matches!(
                vfs.load("linked.scatto"),
                Err(SourceError::SymlinkNotAllowed(_))
            ));
        }

        fs::remove_dir_all(directory).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn snapshot_is_cached_sorted_and_has_a_deterministic_revision() {
        let directory = test_dir("revision");
        fs::write(directory.join("b.scatto"), "b").unwrap();
        fs::write(directory.join("a.scatto"), "a").unwrap();
        let mut vfs = Vfs::new(&directory, SourceLimits::default()).unwrap();
        let b = vfs.load("b.scatto").unwrap();
        let a = vfs.load("a.scatto").unwrap();
        let revision = vfs.source_revision();

        assert_eq!(b.id(), FileId::from_raw(0));
        assert_eq!(a.id(), FileId::from_raw(1));
        assert_eq!(
            vfs.files().map(SourceFile::path).collect::<Vec<_>>(),
            ["a.scatto", "b.scatto"]
        );

        fs::write(directory.join("a.scatto"), "changed").unwrap();
        let cached = vfs.load("a.scatto").unwrap();
        assert_eq!(cached.text(), "a");
        assert_eq!(vfs.source_revision(), revision);

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn known_blake3_empty_hash_is_used() {
        assert_eq!(
            SourceHash::of(b"").to_hex(),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }
}
