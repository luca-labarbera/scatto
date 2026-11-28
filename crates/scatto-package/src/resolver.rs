use std::collections::BTreeMap;

use crate::dependency::DependencySpec;
use crate::error::PackageError;
use crate::id::PackageId;
use crate::lock::{LockedPackage, Lockfile};
use crate::registry::{Registry, RegistryPackage, ResolverEnvironment};

#[derive(Debug, Clone, Copy)]
pub struct ResolveLimits {
    pub max_packages: usize,
    pub max_edges: usize,
    pub max_candidates: usize,
}

impl Default for ResolveLimits {
    fn default() -> Self {
        Self {
            max_packages: 128,
            max_edges: 1024,
            max_candidates: 100_000,
        }
    }
}

#[derive(Default, Clone)]
struct State {
    selected: BTreeMap<PackageId, RegistryPackage>,
    aliases: BTreeMap<String, PackageId>,
}

pub fn resolve(
    dependencies: &[DependencySpec],
    registry: &Registry,
    environment: &ResolverEnvironment,
) -> Result<Lockfile, PackageError> {
    resolve_with_limits(
        dependencies,
        registry,
        environment,
        ResolveLimits::default(),
    )
}

pub fn resolve_with_limits(
    dependencies: &[DependencySpec],
    registry: &Registry,
    environment: &ResolverEnvironment,
    limits: ResolveLimits,
) -> Result<Lockfile, PackageError> {
    let mut resolver = Resolver {
        registry,
        environment,
        limits,
        edges: 0,
        candidates: 0,
    };
    let state = resolver.search_many(dependencies, State::default())?;
    let mut packages = Vec::with_capacity(state.selected.len());
    for candidate in state.selected.values() {
        let mut package_dependencies = candidate
            .dependencies()
            .iter()
            .map(|dependency| dependency.package().clone())
            .collect::<Vec<_>>();
        package_dependencies.sort();
        package_dependencies.dedup();
        packages.push(LockedPackage::new(
            candidate.package().clone(),
            candidate.version().clone(),
            candidate.package().default_alias(),
            "local",
            candidate.sha256(),
            package_dependencies,
            candidate.std_constraint().map(ToString::to_string),
            candidate.compiler_constraint().map(ToString::to_string),
        )?);
    }
    Lockfile::new(packages)
}

struct Resolver<'a> {
    registry: &'a Registry,
    environment: &'a ResolverEnvironment,
    limits: ResolveLimits,
    edges: usize,
    candidates: usize,
}

impl Resolver<'_> {
    fn search_many(
        &mut self,
        dependencies: &[DependencySpec],
        mut state: State,
    ) -> Result<State, PackageError> {
        for dependency in dependencies {
            state = self.search_one(dependency, state)?;
        }
        Ok(state)
    }

    fn search_one(
        &mut self,
        dependency: &DependencySpec,
        state: State,
    ) -> Result<State, PackageError> {
        self.edges += 1;
        if self.edges > self.limits.max_edges {
            return Err(PackageError::ResolutionLimit("dependency edge"));
        }
        if let Some(existing) = state.aliases.get(dependency.alias())
            && existing != dependency.package()
        {
            return Err(PackageError::DependencyConflict(format!(
                "alias `{}` is requested by both `{existing}` and `{}`",
                dependency.alias(),
                dependency.package()
            )));
        }
        if let Some(selected) = state.selected.get(dependency.package()) {
            if !dependency.requirement().matches(selected.version()) {
                return Err(PackageError::DependencyConflict(format!(
                    "`{}` is selected at `{}` but also requires `{}`",
                    dependency.package(),
                    selected.version(),
                    dependency.requirement()
                )));
            }
            if dependency.alias() != selected.package().default_alias() {
                return Err(PackageError::DependencyConflict(format!(
                    "`{}` cannot be renamed to alias `{}`",
                    dependency.package(),
                    dependency.alias()
                )));
            }
            return Ok(state);
        }

        let candidates = self
            .registry
            .candidates(
                dependency.package(),
                dependency.requirement(),
                self.environment,
            )
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Err(PackageError::DependencyNotFound {
                package: dependency.package().to_string(),
                requirement: dependency.requirement().to_string(),
            });
        }

        let mut last_error = None;
        for candidate in candidates {
            self.candidates += 1;
            if self.candidates > self.limits.max_candidates {
                return Err(PackageError::ResolutionLimit("candidate"));
            }
            if state.selected.len() >= self.limits.max_packages {
                return Err(PackageError::ResolutionLimit("package"));
            }
            let mut next = state.clone();
            next.selected
                .insert(candidate.package().clone(), candidate.clone());
            next.aliases.insert(
                candidate.package().default_alias(),
                candidate.package().clone(),
            );
            match self.search_many(candidate.dependencies(), next) {
                Ok(resolved) => return Ok(resolved),
                Err(error) if is_backtrackable(&error) => last_error = Some(error),
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            PackageError::DependencyConflict(format!(
                "no compatible version of `{}` satisfies the complete graph",
                dependency.package()
            ))
        }))
    }
}

fn is_backtrackable(error: &PackageError) -> bool {
    matches!(
        error,
        PackageError::DependencyNotFound { .. } | PackageError::DependencyConflict(_)
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use semver::Version;

    use super::*;
    use crate::dependency::VersionRequirement;
    use crate::registry::REGISTRY_INDEX_FILE;

    fn registry(label: &str, index: &str) -> (std::path::PathBuf, Registry) {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "scatto-resolver-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(REGISTRY_INDEX_FILE), index).unwrap();
        let registry = Registry::open(&root).unwrap();
        (root, registry)
    }

    fn dependency(name: &str, requirement: &str) -> DependencySpec {
        DependencySpec::new(
            PackageId::parse(name).unwrap(),
            VersionRequirement::parse(requirement).unwrap(),
            None,
        )
        .unwrap()
    }

    fn environment() -> ResolverEnvironment {
        ResolverEnvironment {
            compiler: Version::parse("0.1.0").unwrap(),
            std: Version::parse("0.1.0").unwrap(),
        }
    }

    #[test]
    fn highest_caret_match_is_selected() {
        let (root, registry) = registry(
            "highest",
            "schema = 1\n[[package]]\nname = \"scope/lib\"\nversion = \"0.1.2\"\narchive = \"a.tar.gz\"\nsha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n[[package]]\nname = \"scope/lib\"\nversion = \"0.1.9\"\narchive = \"b.tar.gz\"\nsha256 = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n[[package]]\nname = \"scope/lib\"\nversion = \"0.2.0\"\narchive = \"c.tar.gz\"\nsha256 = \"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\"\n",
        );
        let lock = resolve(
            &[dependency("scope/lib", "^0.1.0")],
            &registry,
            &environment(),
        )
        .unwrap();
        assert_eq!(lock.packages()[0].version().to_string(), "0.1.9");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolver_backtracks_to_a_compatible_older_candidate() {
        let (root, registry) = registry(
            "backtrack",
            "schema = 1\n[[package]]\nname = \"scope/app\"\nversion = \"1.0.0\"\narchive = \"a1.tar.gz\"\nsha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\ndependencies = [{ name = \"scope/core\", version = \"^0.2.0\" }]\n[[package]]\nname = \"scope/app\"\nversion = \"0.9.0\"\narchive = \"a9.tar.gz\"\nsha256 = \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\ndependencies = [{ name = \"scope/core\", version = \"^0.1.0\" }]\n[[package]]\nname = \"scope/consumer\"\nversion = \"1.0.0\"\narchive = \"c.tar.gz\"\nsha256 = \"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\"\ndependencies = [{ name = \"scope/core\", version = \"^0.1.0\" }]\n[[package]]\nname = \"scope/core\"\nversion = \"0.1.9\"\narchive = \"core1.tar.gz\"\nsha256 = \"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\"\n[[package]]\nname = \"scope/core\"\nversion = \"0.2.0\"\narchive = \"core2.tar.gz\"\nsha256 = \"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\"\n",
        );
        let lock = resolve(
            &[
                dependency("scope/app", "^0.9.0"),
                dependency("scope/consumer", "1.0.0"),
            ],
            &registry,
            &environment(),
        )
        .unwrap();
        let app = lock
            .package(&PackageId::parse("scope/app").unwrap())
            .unwrap();
        assert_eq!(app.version().to_string(), "0.9.0");
        let core = lock
            .package(&PackageId::parse("scope/core").unwrap())
            .unwrap();
        assert_eq!(core.version().to_string(), "0.1.9");
        fs::remove_dir_all(root).unwrap();
    }
}
