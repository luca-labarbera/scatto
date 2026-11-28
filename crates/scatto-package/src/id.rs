use std::fmt;
use std::str::FromStr;

use crate::error::PackageError;

const MAX_COMPONENT_BYTES: usize = 64;
const MAX_PACKAGE_ID_BYTES: usize = 129;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageId(String);

impl PackageId {
    pub fn parse(value: impl Into<String>) -> Result<Self, PackageError> {
        let value = value.into();
        if value.len() > MAX_PACKAGE_ID_BYTES {
            return Err(PackageError::InvalidPackageId(value));
        }
        let mut parts = value.split('/');
        let Some(scope) = parts.next() else {
            return Err(PackageError::InvalidPackageId(value));
        };
        let Some(name) = parts.next() else {
            return Err(PackageError::InvalidPackageId(value));
        };
        if parts.next().is_some()
            || !valid_component(scope)
            || !valid_component(name)
            || value.contains('@')
        {
            return Err(PackageError::InvalidPackageId(value));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn scope(&self) -> &str {
        self.0.split_once('/').map_or("", |(scope, _)| scope)
    }

    pub fn name(&self) -> &str {
        self.0.split_once('/').map_or("", |(_, name)| name)
    }

    pub fn default_alias(&self) -> String {
        self.name().replace('-', "_")
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FromStr for PackageId {
    type Err = PackageError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

pub fn validate_alias(alias: &str) -> Result<(), PackageError> {
    let mut bytes = alias.bytes();
    let valid = alias != "std"
        && alias.len() <= MAX_COMPONENT_BYTES
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if valid {
        Ok(())
    } else {
        Err(PackageError::InvalidAlias(alias.to_owned()))
    }
}

fn valid_component(component: &str) -> bool {
    let mut bytes = component.bytes();
    component.len() <= MAX_COMPONENT_BYTES
        && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_identities_and_aliases_are_bounded() {
        let id = PackageId::parse("scatto-labs/web-tools").unwrap();
        assert_eq!(id.scope(), "scatto-labs");
        assert_eq!(id.name(), "web-tools");
        assert_eq!(id.default_alias(), "web_tools");
        validate_alias("web_tools").unwrap();

        for value in ["web", "Scope/name", "scope", "scope/name/more", "scope/@"] {
            assert!(PackageId::parse(value).is_err(), "accepted {value}");
        }
        assert!(validate_alias("Web").is_err());
        assert!(validate_alias("std").is_err());
    }
}
