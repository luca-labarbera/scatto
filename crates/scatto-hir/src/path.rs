use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModulePath(Vec<String>);

impl ModulePath {
    pub fn from_source_path(path: &str) -> Result<Self, ModulePathError> {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains('\\')
            || path
                .split('/')
                .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(ModulePathError::InvalidSourcePath(path.to_owned()));
        }
        let (relative, test_module) = if let Some(relative) = path.strip_prefix("src/") {
            (relative, false)
        } else if let Some(relative) = path.strip_prefix("tests/") {
            (relative, true)
        } else {
            return Err(ModulePathError::InvalidSourcePath(path.to_owned()));
        };
        let Some(stem) = relative.strip_suffix(".sctt") else {
            return Err(ModulePathError::InvalidSourcePath(path.to_owned()));
        };
        if stem.is_empty() {
            return Err(ModulePathError::InvalidSourcePath(path.to_owned()));
        }
        let path = Self::from_segments(
            test_module
                .then_some("tests".to_owned())
                .into_iter()
                .chain(stem.split('/').map(str::to_owned)),
        )?;
        if !test_module
            && path
                .segments()
                .first()
                .is_some_and(|segment| segment == "tests")
        {
            return Err(ModulePathError::ReservedTestNamespace(path.to_string()));
        }
        if path
            .segments()
            .first()
            .is_some_and(|segment| segment == "std")
        {
            return Err(ModulePathError::ReservedStandardLibrary(path.to_string()));
        }
        Ok(path)
    }

    pub fn from_segments(
        segments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Self, ModulePathError> {
        let segments: Vec<String> = segments.into_iter().map(Into::into).collect();
        if segments.is_empty() {
            return Err(ModulePathError::Empty);
        }
        for segment in &segments {
            if !is_identifier(segment) {
                return Err(ModulePathError::InvalidSegment(segment.clone()));
            }
        }
        Ok(Self(segments))
    }

    pub fn segments(&self) -> &[String] {
        &self.0
    }

    pub fn last_segment(&self) -> &str {
        self.0.last().map_or("", String::as_str)
    }
}

impl fmt::Display for ModulePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.join("."))
    }
}

fn is_identifier(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModulePathError {
    Empty,
    InvalidSegment(String),
    InvalidSourcePath(String),
    ReservedStandardLibrary(String),
    ReservedTestNamespace(String),
}

impl fmt::Display for ModulePathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("module path cannot be empty"),
            Self::InvalidSegment(segment) => {
                write!(formatter, "invalid module path segment: {segment}")
            }
            Self::InvalidSourcePath(path) => {
                write!(formatter, "invalid Scatto source path: {path}")
            }
            Self::ReservedStandardLibrary(path) => {
                write!(
                    formatter,
                    "source module cannot use reserved std path: {path}"
                )
            }
            Self::ReservedTestNamespace(path) => write!(
                formatter,
                "source module cannot use the reserved test namespace: {path}"
            ),
        }
    }
}

impl Error for ModulePathError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_paths_map_to_canonical_module_paths() {
        assert_eq!(
            ModulePath::from_source_path("src/main.sctt")
                .unwrap()
                .to_string(),
            "main"
        );
        assert_eq!(
            ModulePath::from_source_path("src/foo/bar.sctt")
                .unwrap()
                .to_string(),
            "foo.bar"
        );
        assert_eq!(
            ModulePath::from_source_path("tests/foo/bar.sctt")
                .unwrap()
                .to_string(),
            "tests.foo.bar"
        );
    }

    #[test]
    fn invalid_and_standard_library_source_paths_are_rejected() {
        for path in [
            "main.sctt",
            "main.scatto",
            "src//main.sctt",
            "src/../main.sctt",
            "src/foo/main",
            "src/main.scatto",
            "/src/main.sctt",
            "src/std/io.sctt",
            "src/tests/smoke.sctt",
            "tests/main.scatto",
            "tests/",
            "tests//main.sctt",
            "tests/../main.sctt",
        ] {
            assert!(
                ModulePath::from_source_path(path).is_err(),
                "accepted {path}"
            );
        }
    }
}
