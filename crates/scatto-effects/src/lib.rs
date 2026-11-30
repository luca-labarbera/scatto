//! Closed effect and capability vocabulary shared by the compiler stages.

/// Effect named by a function's `effects [...]` contract.
///
/// The declaration order is also the canonical order used by checked output,
/// interfaces and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effect {
    Console,
    Network,
    FileRead,
    FileWrite,
    Database,
    Process,
    Clock,
    Random,
    Env,
    Trap,
    Native,
    Task,
}

impl Effect {
    /// Complete M3 finite effect set in canonical order.
    pub const ALL: [Self; 12] = [
        Self::Console,
        Self::Network,
        Self::FileRead,
        Self::FileWrite,
        Self::Database,
        Self::Process,
        Self::Clock,
        Self::Random,
        Self::Env,
        Self::Trap,
        Self::Native,
        Self::Task,
    ];

    /// Canonical source and interface spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Console => "Console",
            Self::Network => "Network",
            Self::FileRead => "FileRead",
            Self::FileWrite => "FileWrite",
            Self::Database => "Database",
            Self::Process => "Process",
            Self::Clock => "Clock",
            Self::Random => "Random",
            Self::Env => "Env",
            Self::Trap => "Trap",
            Self::Native => "Native",
            Self::Task => "Task",
        }
    }

    /// Resolve an exact, case-sensitive effect name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Console" => Some(Self::Console),
            "Network" => Some(Self::Network),
            "FileRead" => Some(Self::FileRead),
            "FileWrite" => Some(Self::FileWrite),
            "Database" => Some(Self::Database),
            "Process" => Some(Self::Process),
            "Clock" => Some(Self::Clock),
            "Random" => Some(Self::Random),
            "Env" => Some(Self::Env),
            "Trap" => Some(Self::Trap),
            "Native" => Some(Self::Native),
            "Task" => Some(Self::Task),
            _ => None,
        }
    }

    /// Coarse manifest capability covering this effect, when one is specified.
    ///
    /// `Database` and `Native` deliberately have no generic mapping: adapters
    /// must declare their concrete underlying capabilities before restricted
    /// execution is approved for them.
    pub const fn capability(self) -> Option<Capability> {
        match self {
            Self::Network => Some(Capability::Network),
            Self::FileRead => Some(Capability::FileRead),
            Self::FileWrite => Some(Capability::FileWrite),
            Self::Env => Some(Capability::Env),
            Self::Process => Some(Capability::Process),
            Self::Console
            | Self::Database
            | Self::Clock
            | Self::Random
            | Self::Trap
            | Self::Native
            | Self::Task => None,
        }
    }
}

/// Host capability named by the documented `[permissions]` manifest table and
/// the matching `scatto run --allow` token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    Network,
    NetworkListen,
    FileRead,
    FileWrite,
    Env,
    Process,
}

impl Capability {
    /// All capability keys currently defined by the toolchain contract.
    pub const ALL: [Self; 6] = [
        Self::Network,
        Self::NetworkListen,
        Self::FileRead,
        Self::FileWrite,
        Self::Env,
        Self::Process,
    ];

    /// Stable manifest key and CLI token.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::NetworkListen => "network_listen",
            Self::FileRead => "filesystem_read",
            Self::FileWrite => "filesystem_write",
            Self::Env => "env",
            Self::Process => "process",
        }
    }

    /// Resolve the exact lowercase manifest/CLI spelling.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "network" => Some(Self::Network),
            "network_listen" => Some(Self::NetworkListen),
            "filesystem_read" => Some(Self::FileRead),
            "filesystem_write" => Some(Self::FileWrite),
            "env" => Some(Self::Env),
            "process" => Some(Self::Process),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_has_one_canonical_name() {
        for effect in Effect::ALL {
            assert_eq!(Effect::from_name(effect.name()), Some(effect));
        }
    }

    #[test]
    fn effect_names_are_case_sensitive() {
        assert_eq!(Effect::from_name("console"), None);
        assert_eq!(Effect::from_name("Network"), Some(Effect::Network));
    }

    #[test]
    fn every_capability_has_one_manifest_name() {
        for capability in Capability::ALL {
            assert_eq!(Capability::from_name(capability.name()), Some(capability));
        }
    }

    #[test]
    fn documented_effects_map_to_the_documented_capabilities() {
        assert_eq!(Effect::Network.capability(), Some(Capability::Network));
        assert_eq!(Effect::Task.capability(), None);
        assert_eq!(Effect::FileRead.capability(), Some(Capability::FileRead));
        assert_eq!(Effect::FileWrite.capability(), Some(Capability::FileWrite));
        assert_eq!(Effect::Env.capability(), Some(Capability::Env));
        assert_eq!(Effect::Process.capability(), Some(Capability::Process));
        assert_eq!(Effect::Console.capability(), None);
        assert_eq!(Effect::Native.capability(), None);
    }
}
