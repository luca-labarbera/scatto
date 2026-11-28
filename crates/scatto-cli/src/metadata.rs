use serde_json::{Map, Value};

pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const ABI_VERSION: &str = scatto_abi::ABI_VERSION;
pub const STD_VERSION: &str = "0.1.0";
pub const SCHEMA_VERSION: u32 = scatto_diagnostics::SCHEMA_VERSION;
pub const EDITION: &str = "2026";
pub const TARGET: &str = env!("SCATTO_BUILD_TARGET");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionInfo {
    pub compiler: &'static str,
    pub abi: &'static str,
    pub std: &'static str,
    pub schema: u32,
    pub edition: &'static str,
    pub target: &'static str,
}

impl VersionInfo {
    pub const fn current() -> Self {
        Self {
            compiler: COMPILER_VERSION,
            abi: ABI_VERSION,
            std: STD_VERSION,
            schema: SCHEMA_VERSION,
            edition: EDITION,
            target: TARGET,
        }
    }

    pub fn plain(self) -> String {
        format!("scatto {}", self.compiler)
    }

    pub fn json(self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&Value::Object(self.object()))
    }

    pub fn object(self) -> Map<String, Value> {
        Map::from_iter([
            ("abi".to_owned(), Value::from(self.abi)),
            ("compiler".to_owned(), Value::from(self.compiler)),
            ("edition".to_owned(), Value::from(self.edition)),
            ("schema".to_owned(), Value::from(self.schema)),
            ("std".to_owned(), Value::from(self.std)),
            ("target".to_owned(), Value::from(self.target)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_metadata_matches_bootstrap_contract() {
        let info = VersionInfo::current();

        assert_eq!(info.compiler, "0.1.0");
        assert_eq!(info.abi, "0.17.0");
        assert_eq!(info.std, "0.1.0");
        assert_eq!(info.schema, 1);
        assert_eq!(info.edition, "2026");
        assert!(!info.target.is_empty());
    }

    #[test]
    fn plain_version_has_stable_shape() {
        assert_eq!(VersionInfo::current().plain(), "scatto 0.1.0");
    }
}
