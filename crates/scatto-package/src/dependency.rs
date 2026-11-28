use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::error::PackageError;
use crate::id::{PackageId, validate_alias};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum VersionRequirement {
    Exact(Version),
    Caret(Version),
}

impl VersionRequirement {
    pub fn parse(text: &str) -> Result<Self, PackageError> {
        let trimmed = text.trim();
        if let Some(version) = trimmed.strip_prefix('^') {
            let version = Version::parse(version)
                .map_err(|_| PackageError::InvalidVersionRequirement(text.to_owned()))?;
            return Ok(Self::Caret(version));
        }
        let version = Version::parse(trimmed)
            .map_err(|_| PackageError::InvalidVersionRequirement(text.to_owned()))?;
        Ok(Self::Exact(version))
    }

    pub fn matches(&self, version: &Version) -> bool {
        match self {
            Self::Exact(exact) => exact == version,
            Self::Caret(minimum) => VersionReq::parse(&format!("^{minimum}"))
                .is_ok_and(|requirement| requirement.matches(version)),
        }
    }

    pub fn canonical(&self) -> String {
        match self {
            Self::Exact(version) => version.to_string(),
            Self::Caret(version) => format!("^{version}"),
        }
    }
}

impl fmt::Display for VersionRequirement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.canonical())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DependencySpec {
    package: PackageId,
    requirement: VersionRequirement,
    alias: String,
}

impl DependencySpec {
    pub fn new(
        package: PackageId,
        requirement: VersionRequirement,
        alias: Option<&str>,
    ) -> Result<Self, PackageError> {
        let default_alias = package.default_alias();
        let alias = alias.unwrap_or(&default_alias).to_owned();
        validate_alias(&alias)?;
        if alias != default_alias {
            return Err(PackageError::InvalidAlias(format!(
                "{alias}; M3.6 requires the default alias `{default_alias}`"
            )));
        }
        Ok(Self {
            package,
            requirement,
            alias,
        })
    }

    pub fn package(&self) -> &PackageId {
        &self.package
    }

    pub fn requirement(&self) -> &VersionRequirement {
        &self.requirement
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn from_input(name: &str, input: DependencyInput) -> Result<Self, PackageError> {
        let package = PackageId::parse(name)?;
        match input {
            DependencyInput::Version(version) => {
                Self::new(package, VersionRequirement::parse(&version)?, None)
            }
            DependencyInput::Table(table) => Self::new(
                package,
                VersionRequirement::parse(&table.version)?,
                table.alias.as_deref(),
            ),
        }
    }
}

pub fn parse_dependencies(
    values: BTreeMap<String, DependencyInput>,
) -> Result<Vec<DependencySpec>, PackageError> {
    if values.len() > 128 {
        return Err(PackageError::DependencyConflict(
            "a manifest may declare at most 128 dependencies".to_owned(),
        ));
    }
    let mut dependencies = values
        .into_iter()
        .map(|(name, input)| DependencySpec::from_input(&name, input))
        .collect::<Result<Vec<_>, _>>()?;
    dependencies.sort();
    let mut aliases = BTreeSet::new();
    for dependency in &dependencies {
        if !aliases.insert(dependency.alias.as_str()) {
            return Err(PackageError::DependencyConflict(format!(
                "duplicate dependency alias `{}`",
                dependency.alias
            )));
        }
    }
    Ok(dependencies)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum DependencyInput {
    Version(String),
    Table(DependencyTable),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyTable {
    pub version: String,
    #[serde(default)]
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestDependency {
    pub version: String,
    pub alias: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dependency(name: &str, version: &str) -> DependencySpec {
        DependencySpec::new(
            PackageId::parse(name).unwrap(),
            VersionRequirement::parse(version).unwrap(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn exact_and_caret_requirements_are_strict() {
        let exact = VersionRequirement::parse("0.1.2").unwrap();
        assert!(exact.matches(&Version::parse("0.1.2").unwrap()));
        assert!(!exact.matches(&Version::parse("0.1.3").unwrap()));

        let caret = VersionRequirement::parse("^0.1.2").unwrap();
        assert!(caret.matches(&Version::parse("0.1.9").unwrap()));
        assert!(!caret.matches(&Version::parse("0.2.0").unwrap()));
        for invalid in ["~1.0.0", ">=1.0.0", "^1", "1.2"] {
            assert!(
                VersionRequirement::parse(invalid).is_err(),
                "accepted {invalid}"
            );
        }
    }

    #[test]
    fn dependencies_are_sorted_and_aliases_are_unique() {
        let dependencies = parse_dependencies(BTreeMap::from([
            (
                "scope/zeta".to_owned(),
                DependencyInput::Version("^1.0.0".to_owned()),
            ),
            (
                "scope/alpha".to_owned(),
                DependencyInput::Table(DependencyTable {
                    version: "2.0.0".to_owned(),
                    alias: None,
                }),
            ),
        ]))
        .unwrap();
        assert_eq!(dependencies[0].package().as_str(), "scope/alpha");
        assert_eq!(dependencies[0].canonical(), "2.0.0");
        assert_eq!(dependencies[1].alias(), "zeta");

        let first = dependency("one/shared", "^1.0.0");
        let second = dependency("two/shared", "^1.0.0");
        let mut conflicting = [first, second];
        conflicting.sort();
        assert_eq!(conflicting[0].alias(), "shared");
        assert_eq!(conflicting[1].alias(), "shared");
    }

    impl DependencySpec {
        fn canonical(&self) -> String {
            self.requirement.canonical()
        }
    }
}
