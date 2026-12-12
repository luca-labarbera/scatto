use std::collections::BTreeSet;
use std::io::{self, Write};

use clap::{ArgAction, Command};
use serde_json::{Value, json};

use crate::{EXIT_INTERNAL, EXIT_USAGE, VersionInfo, command as cli_command};

const SCHEMA_VERSION: u32 = 1;
const MAX_QUERY_BYTES: usize = 4_096;
pub(crate) const MAX_LIMIT: u8 = 50;

#[derive(Debug)]
struct CatalogEntry {
    path: &'static [&'static str],
    keywords: &'static [&'static str],
    aliases: &'static [&'static str],
    side_effects: &'static [&'static str],
}

const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        path: &[],
        keywords: &[
            "version",
            "identity",
            "compiler",
            "abi",
            "std",
            "edition",
            "target",
            "versione",
            "identita",
            "bersaglio",
        ],
        aliases: &[
            "show compiler version",
            "show version information",
            "mostra la versione",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["check"],
        keywords: &[
            "check",
            "typecheck",
            "verify",
            "validate",
            "diagnostics",
            "errors",
            "source",
            "project",
            "controlla",
            "verifica",
            "diagnostica",
            "errori",
            "progetto",
            "validare",
        ],
        aliases: &[
            "check the current project",
            "type check source",
            "report diagnostics",
            "controlla il progetto",
            "verifica il codice",
            "mostra gli errori",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["inspect-hole"],
        keywords: &[
            "inspect",
            "hole",
            "typed hole",
            "semantic",
            "bindings",
            "candidates",
            "revision",
            "paginate",
            "buco",
            "ispeziona",
            "contesto",
            "candidati",
        ],
        aliases: &[
            "inspect a typed hole",
            "show hole bindings and candidates",
            "continue hole candidate pagination",
            "ispeziona un buco tipizzato",
            "mostra binding e candidati",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["context"],
        keywords: &[
            "context",
            "semantic",
            "modules",
            "signatures",
            "effects",
            "dependencies",
            "revision",
            "contesto",
            "moduli",
            "firme",
            "dipendenze",
        ],
        aliases: &[
            "inspect project semantic context",
            "list checked modules and signatures",
            "show dependency context",
            "mostra il contesto semantico",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["contract", "validate"],
        keywords: &["service", "schema", "interface", "contratto", "validare"],
        aliases: &[
            "check schema-compliant service interface",
            "inspect a portable service schema",
            "controlla lo schema del servizio",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["adapter", "validate"],
        keywords: &[
            "native adapter",
            "manifest",
            "artifact",
            "sha256",
            "target",
            "symbol",
            "architecture",
            "format",
            "bridge abi",
            "probe report",
            "offline",
            "integrity",
        ],
        aliases: &[
            "validate a native adapter manifest and artifact",
            "check adapter target bridge abi and hash",
            "verifica manifest e hash di un adapter nativo",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["bind", "inspect"],
        keywords: &[
            "C header",
            "native binding",
            "function prototype",
            "fixed-width scalar",
            "declaration",
        ],
        aliases: &[
            "inspect C declarations for supported bindings",
            "inventaria le dichiarazioni di un header C",
        ],
        side_effects: &["read_only", "executes"],
    },
    CatalogEntry {
        path: &["bind", "plan"],
        keywords: &[
            "C header",
            "native binding",
            "draft adapter manifest",
            "bridge policy",
            "function prototype",
        ],
        aliases: &[
            "draft adapter metadata from explicitly selected C functions",
            "prepara un piano per dichiarazioni C selezionate",
        ],
        side_effects: &["read_only", "executes"],
    },
    CatalogEntry {
        path: &["bind", "generate"],
        keywords: &[
            "native binding",
            "C facade",
            "scalar wrapper",
            "saved plan",
            "adapter draft",
        ],
        aliases: &[
            "generate a C facade from a binding plan",
            "genera una facciata C dal piano dei binding",
        ],
        side_effects: &["writes_artifacts", "executes"],
    },
    CatalogEntry {
        path: &["bind", "verify"],
        keywords: &[
            "native binding",
            "generated C facade",
            "saved plan",
            "freshness",
            "file hash",
            "ABI probe",
            "native layout",
        ],
        aliases: &[
            "compare generated C binding files with their plan",
            "verifica i file generati dal piano dei binding",
            "run an explicitly approved native ABI probe",
        ],
        side_effects: &["executes"],
    },
    CatalogEntry {
        path: &["bind", "bridge", "plan"],
        keywords: &["bridge", "IDL", "process", "worker interface"],
        aliases: &[
            "validate the local worker IDL",
            "verifica interfaccia del worker",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["bind", "bridge", "generate"],
        keywords: &["bridge", "IDL", "Go worker", "Scatto client"],
        aliases: &[
            "generate typed process bindings",
            "genera client e worker tipizzati",
        ],
        side_effects: &["writes_artifacts"],
    },
    CatalogEntry {
        path: &["bind", "bridge", "check"],
        keywords: &["bridge", "IDL", "drift", "generated code"],
        aliases: &[
            "check generated process bindings",
            "controlla binding del worker",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["bind", "doctor"],
        keywords: &[
            "native binding",
            "pinned adapter",
            "missing library",
            "cache",
            "target",
            "bridge abi",
            "sha256",
        ],
        aliases: &[
            "diagnose native adapters in the project lock",
            "check pinned native libraries and ABI reports",
            "diagnostica adapter nativi e dipendenze in cache",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["adapter", "pin"],
        keywords: &[
            "native adapter",
            "pin",
            "lock",
            "manifest",
            "artifact",
            "target",
            "bridge abi",
            "sha256",
            "package",
        ],
        aliases: &[
            "pin a reviewed native adapter to a direct package",
            "record a native adapter manifest and target in the lock",
            "blocca un adapter nativo per il package",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["adapter", "unpin"],
        keywords: &["native adapter", "unpin", "remove", "lock", "package"],
        aliases: &[
            "remove a native adapter pin while keeping the package",
            "unpin a native adapter from the project lock",
            "rimuovi il pin di un adapter nativo",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["adapter", "export-registry"],
        keywords: &[
            "native adapter",
            "export",
            "offline",
            "registry",
            "lock",
            "package",
        ],
        aliases: &[
            "export verified locked packages for offline fetch",
            "esporta la cache portabile degli adapter e delle loro dipendenze",
        ],
        side_effects: &["writes_artifacts"],
    },
    CatalogEntry {
        path: &["contract", "hash"],
        keywords: &[
            "sha256",
            "canonical",
            "identity",
            "fingerprint",
            "contratto",
            "impronta",
        ],
        aliases: &[
            "calculate a canonical service fingerprint",
            "identify an interface by sha256",
            "calcola impronta canonica",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["contract", "diff"],
        keywords: &[
            "wire",
            "compatibility",
            "breaking",
            "schema",
            "compatibilita",
            "modifiche",
        ],
        aliases: &[
            "compare old and new wire profiles",
            "detect breaking interface changes",
            "confronta profili wire",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["contract", "openapi"],
        keywords: &[
            "contract",
            "openapi",
            "swagger",
            "generate",
            "publish",
            "contratto",
            "genera",
        ],
        aliases: &[
            "generate OpenAPI from a service contract",
            "publish a guarded OpenAPI artifact",
            "genera OpenAPI dal contratto",
        ],
        side_effects: &["writes_artifacts"],
    },
    CatalogEntry {
        path: &["contract", "sdk"],
        keywords: &[
            "contract",
            "typescript",
            "sdk",
            "client",
            "generate",
            "api",
            "libreria client",
        ],
        aliases: &[
            "generate a TypeScript client from a contract",
            "publish a guarded API SDK",
            "genera SDK TypeScript",
        ],
        side_effects: &["writes_artifacts"],
    },
    CatalogEntry {
        path: &["contract", "check-sdk"],
        keywords: &[
            "contract",
            "sdk",
            "check",
            "freshness",
            "stale",
            "typescript",
            "verifica",
            "obsoleto",
        ],
        aliases: &[
            "check whether the generated SDK is stale",
            "inspect TypeScript client freshness",
            "verifica se SDK e aggiornato",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["inspect"],
        keywords: &[
            "inspect",
            "symbol",
            "semantic",
            "signature",
            "docs",
            "fields",
            "variants",
            "simbolo",
            "ispeziona",
            "firma",
        ],
        aliases: &[
            "inspect a source symbol",
            "show symbol signature and docs",
            "ispeziona un simbolo",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["references"],
        keywords: &[
            "references",
            "usages",
            "calls",
            "symbol",
            "semantic",
            "riferimenti",
            "usi",
            "chiamate",
            "simbolo",
        ],
        aliases: &[
            "find symbol references",
            "show checked usages",
            "find usages of a public symbol",
            "trova i riferimenti",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["impact"],
        keywords: &[
            "impact",
            "dependents",
            "transitive",
            "symbol",
            "semantic",
            "impatto",
            "dipendenze",
            "dipendenti",
        ],
        aliases: &[
            "find symbol impact",
            "show transitive dependents",
            "mostra l'impatto di un simbolo",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["mcp"],
        keywords: &[
            "mcp",
            "model context protocol",
            "stdio",
            "agent",
            "semantic",
            "tools",
            "read-only",
            "agente",
            "strumenti",
        ],
        aliases: &[
            "serve semantic tools over MCP",
            "start the MCP stdio server",
            "avvia il server MCP",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["fix"],
        keywords: &[
            "fix",
            "repair",
            "safe",
            "dry-run",
            "diagnostic",
            "edit",
            "correzione",
            "ripara",
        ],
        aliases: &[
            "propose safe diagnostic fixes",
            "preview compiler fixes",
            "proponi correzioni sicure",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["test-plan"],
        keywords: &[
            "test",
            "affected",
            "changed",
            "plan",
            "select",
            "tests",
            "pianifica",
            "test interessati",
        ],
        aliases: &[
            "plan affected tests",
            "select tests for changed paths",
            "seleziona i test interessati",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["build"],
        keywords: &[
            "build",
            "compile",
            "compiler",
            "binary",
            "native",
            "release",
            "optimized",
            "dist",
            "artifacts",
            "compila",
            "costruisci",
            "binario",
            "nativo",
            "rilascio",
            "artefatti",
        ],
        aliases: &[
            "build the project",
            "compile a native binary",
            "create release binary",
            "compila il progetto",
            "crea un eseguibile",
        ],
        side_effects: &["writes_artifacts"],
    },
    CatalogEntry {
        path: &["rewrite", "plan"],
        keywords: &[
            "rewrite",
            "migration",
            "plan",
            "dependencies",
            "blocked",
            "migrazione",
            "piano",
            "dipendenze",
            "bloccati",
        ],
        aliases: &[
            "show a verified Go migration plan",
            "order packages for conversion",
            "inspect blocked migration packages",
            "mostra il piano di migrazione Go",
            "ordina i pacchetti da convertire",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["rewrite", "report"],
        keywords: &[
            "rewrite",
            "report",
            "migration",
            "symbols",
            "candidates",
            "stato",
            "migrazione",
        ],
        aliases: &[
            "report migration readiness by package and symbol",
            "inspect migration candidates and blockers",
            "report sullo stato della migrazione",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["rewrite", "convert"],
        keywords: &[
            "rewrite",
            "convert",
            "migration",
            "deterministic",
            "stage",
            "riscrivi",
            "converti",
            "migrazione",
            "deterministico",
        ],
        aliases: &[
            "convert checked Go candidates into a new Scatto project",
            "stage deterministic rewrite candidates",
            "convert a verified subset without changing the source",
            "converti le anteprime Go in un nuovo progetto Scatto",
        ],
        side_effects: &["writes_artifacts", "executes_importer"],
    },
    CatalogEntry {
        path: &["rewrite", "verify"],
        keywords: &[
            "rewrite",
            "verify",
            "migration",
            "fixtures",
            "go",
            "verifica",
            "migrazione",
        ],
        aliases: &[
            "compare Go and Scatto migration candidates on fixtures",
            "verify converted Go functions",
            "verifica la conversione Go con casi di prova",
        ],
        side_effects: &["writes_artifacts", "executes"],
    },
    CatalogEntry {
        path: &["rewrite", "scan"],
        keywords: &[
            "rewrite",
            "migration",
            "go",
            "inventory",
            "importer",
            "syntax",
            "scan source",
            "migrazione",
            "inventario",
            "scansiona sorgenti",
        ],
        aliases: &[
            "scan a Go source tree for migration",
            "create a Go syntax inventory",
            "scan source without executing it",
            "crea un inventario Go senza eseguire il codice",
        ],
        side_effects: &["writes_artifacts", "executes_importer"],
    },
    CatalogEntry {
        path: &["run"],
        keywords: &[
            "run",
            "execute",
            "launch",
            "program",
            "args",
            "arguments",
            "permissions",
            "capabilities",
            "restricted",
            "allow",
            "filesystem",
            "network",
            "env",
            "process",
            "esegui",
            "avvia",
            "programma",
            "argomenti",
            "permessi",
            "capacita",
            "limitato",
            "consenti",
        ],
        aliases: &[
            "run the program",
            "execute with permissions",
            "grant filesystem access",
            "grant network access",
            "pass arguments to program",
            "esegui il programma",
            "avvia con permessi",
            "concedi accesso ai file",
        ],
        side_effects: &["writes_artifacts", "executes"],
    },
    CatalogEntry {
        path: &["fmt"],
        keywords: &[
            "format",
            "formatter",
            "style",
            "whitespace",
            "source",
            "formatta",
            "formattazione",
            "stile",
            "codice",
        ],
        aliases: &[
            "format source files",
            "check formatting",
            "format the code",
            "formatta il codice",
            "controlla la formattazione",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["test"],
        keywords: &[
            "test",
            "tests",
            "unit",
            "integration",
            "verify behavior",
            "affected tests",
            "test suite",
            "verifica comportamento",
        ],
        aliases: &[
            "run only affected tests",
            "run tests",
            "execute test suite",
            "esegui i test",
            "lancia i test",
        ],
        side_effects: &["writes_artifacts", "executes"],
    },
    CatalogEntry {
        path: &["doctor"],
        keywords: &[
            "doctor",
            "diagnose",
            "diagnostics",
            "health",
            "toolchain",
            "runtime",
            "linker",
            "sdk",
            "cache",
            "manifest",
            "environment",
            "checkup",
            "diagnostica",
            "salute",
            "strumenti",
            "collegatore",
            "manifest",
        ],
        aliases: &[
            "inspect local toolchain health",
            "diagnose linker and cache",
            "check compiler setup",
            "diagnostica la toolchain",
            "controlla linker e cache",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["audit"],
        keywords: &[
            "audit",
            "security",
            "integrity",
            "lock",
            "hash",
            "sha256",
            "cache",
            "permissions",
            "offline",
            "coverage",
            "verifica",
            "sicurezza",
            "integrita",
            "impronta",
            "permessi",
            "controllo",
        ],
        aliases: &[
            "audit package locks and hashes",
            "check local package integrity",
            "review permission roots offline",
            "controlla lock e hash",
            "verifica i permessi offline",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["doc"],
        keywords: &[
            "doc",
            "docs",
            "documentation",
            "api",
            "public",
            "reference",
            "markdown",
            "html",
            "json",
            "search index",
            "check",
            "missing docs",
            "coverage",
            "documentazione",
            "riferimento",
            "indice",
        ],
        aliases: &[
            "generate public api documentation",
            "build the api reference",
            "write markdown docs",
            "check missing documentation",
            "genera la documentazione api",
            "crea il riferimento api",
            "controlla la documentazione mancante",
        ],
        side_effects: &["writes_artifacts"],
    },
    CatalogEntry {
        path: &["lsp"],
        keywords: &[
            "lsp",
            "language server",
            "editor",
            "stdio",
            "completion",
            "diagnostics",
            "hover",
            "server linguaggio",
            "editore",
            "completamento",
        ],
        aliases: &[
            "start the language server",
            "integrate with an editor",
            "avvia il language server",
            "integra l'editor",
        ],
        side_effects: &["long_running"],
    },
    CatalogEntry {
        path: &["new"],
        keywords: &[
            "new",
            "create",
            "init",
            "initialize",
            "project",
            "scaffold",
            "template",
            "nuovo",
            "crea",
            "inizializza",
            "progetto",
            "modello",
        ],
        aliases: &[
            "create a new project",
            "initialize a project",
            "nuovo progetto",
            "crea un progetto",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["cli", "search"],
        keywords: &[
            "search",
            "find",
            "discover",
            "commands",
            "flags",
            "options",
            "help",
            "capabilities",
            "cerca",
            "trova",
            "scopri",
            "comandi",
            "opzioni",
            "aiuto",
        ],
        aliases: &[
            "search cli commands",
            "find a command",
            "discover command flags",
            "cerca comandi",
            "trova un comando",
            "scopri le opzioni",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["explain"],
        keywords: &[
            "explain",
            "diagnostic",
            "error",
            "code",
            "repair",
            "meaning",
            "message",
            "spiega",
            "diagnostica",
            "errore",
            "codice",
            "riparazione",
        ],
        aliases: &[
            "explain a diagnostic code",
            "show an error meaning and repair",
            "spiega un codice diagnostico",
            "mostra significato e riparazione di un errore",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["search"],
        keywords: &[
            "search",
            "find",
            "commands",
            "public api",
            "symbols",
            "documentation",
            "cerca",
            "comandi",
            "api pubbliche",
            "simboli",
            "documentazione",
        ],
        aliases: &[
            "search commands and public APIs",
            "find a public symbol",
            "search local API documentation",
            "cerca comandi e API pubbliche",
            "trova un simbolo pubblico",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["recipes", "search"],
        keywords: &[
            "recipes",
            "examples",
            "verified",
            "ricette",
            "esempi",
            "verificati",
        ],
        aliases: &["find a verified recipe", "cerca una ricetta verificata"],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["recipes", "show"],
        keywords: &["recipe", "source", "manifest", "ricetta", "sorgente"],
        aliases: &[
            "show a verified recipe",
            "mostra il sorgente di una ricetta",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["ask"],
        keywords: &[
            "ask",
            "answer",
            "question",
            "how",
            "retrieval",
            "evidence",
            "commands",
            "public api",
            "diagnostics",
            "chiedi",
            "risposta",
            "domanda",
            "come",
            "evidenza",
        ],
        aliases: &[
            "answer from local search evidence",
            "ask how to use scatto",
            "find a verified local answer",
            "rispondi usando le evidenze locali",
            "chiedi come usare scatto",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["schema"],
        keywords: &[
            "schema",
            "arguments",
            "flags",
            "options",
            "usage",
            "side effects",
            "json",
            "command",
            "comando",
            "argomenti",
            "opzioni",
            "effetti",
        ],
        aliases: &[
            "show a command schema",
            "inspect command arguments and flags",
            "show command side effects",
            "mostra lo schema di un comando",
            "ispeziona argomenti e opzioni",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["skills", "show"],
        keywords: &[
            "skills", "guide", "agent", "workflow", "commands", "llms", "guida", "agente",
            "flusso", "comandi",
        ],
        aliases: &[
            "show the agent workflow guide",
            "print agent instructions",
            "mostra la guida per agenti",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["skills", "export"],
        keywords: &[
            "skills", "guide", "export", "markdown", "agent", "workflow", "file", "esporta",
            "guida", "agente", "flusso",
        ],
        aliases: &[
            "export the agent workflow guide",
            "write the agent guide as markdown",
            "esporta la guida per agenti",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["add"],
        keywords: &[
            "add",
            "dependency",
            "package",
            "install",
            "lock",
            "version",
            "aggiungi",
            "dipendenza",
            "pacchetto",
            "installa",
        ],
        aliases: &[
            "add a package dependency",
            "install a dependency",
            "aggiungi una dipendenza",
            "installa un pacchetto",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["remove"],
        keywords: &[
            "remove",
            "dependency",
            "package",
            "uninstall",
            "lock",
            "rimuovi",
            "dipendenza",
            "pacchetto",
            "disinstalla",
        ],
        aliases: &[
            "remove a package dependency",
            "uninstall a dependency",
            "rimuovi una dipendenza",
            "disinstalla un pacchetto",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["update"],
        keywords: &[
            "update",
            "resolve",
            "dependencies",
            "packages",
            "lock",
            "registry",
            "aggiorna",
            "risolvi",
            "dipendenze",
            "pacchetti",
            "registro",
        ],
        aliases: &[
            "update the dependency lock",
            "resolve package versions",
            "aggiorna il lock delle dipendenze",
            "risolvi le versioni dei pacchetti",
        ],
        side_effects: &["writes_project"],
    },
    CatalogEntry {
        path: &["fetch"],
        keywords: &[
            "fetch",
            "download",
            "verify",
            "install",
            "packages",
            "dependencies",
            "cache",
            "registry",
            "scarica",
            "verifica",
            "installa",
            "pacchetti",
            "dipendenze",
            "cache",
            "registro",
        ],
        aliases: &[
            "fetch locked packages",
            "verify and install dependencies",
            "scarica i pacchetti bloccati",
            "verifica e installa le dipendenze",
        ],
        side_effects: &["writes_cache"],
    },
    CatalogEntry {
        path: &["cache", "stats"],
        keywords: &[
            "cache",
            "stats",
            "size",
            "limit",
            "usage",
            "disk",
            "artifacts",
            "cache",
            "statistiche",
            "dimensione",
            "limite",
            "spazio",
        ],
        aliases: &[
            "show cache usage",
            "inspect cache size and limit",
            "mostra l'uso della cache",
            "controlla dimensione e limite della cache",
        ],
        side_effects: &["read_only"],
    },
    CatalogEntry {
        path: &["cache", "limit"],
        keywords: &[
            "cache",
            "limit",
            "soft limit",
            "size",
            "bytes",
            "eviction",
            "cache",
            "limite",
            "dimensione",
            "byte",
            "espulsione",
        ],
        aliases: &[
            "set cache soft limit",
            "bound rebuildable artifacts",
            "imposta il limite della cache",
            "limita gli artefatti ricostruibili",
        ],
        side_effects: &["writes_cache"],
    },
    CatalogEntry {
        path: &["cache", "prune"],
        keywords: &[
            "cache",
            "prune",
            "clean",
            "evict",
            "lru",
            "size",
            "cache",
            "pulisci",
            "rimuovi",
            "spazio",
            "dimensione",
        ],
        aliases: &[
            "prune cache entries",
            "reclaim cache space",
            "pulisci la cache",
            "recupera spazio dalla cache",
        ],
        side_effects: &["writes_cache"],
    },
];

#[derive(Debug)]
struct ArgumentInfo {
    kind: &'static str,
    name: String,
    long: Option<String>,
    short: Option<String>,
    value_name: Option<String>,
    required: bool,
    multiple: bool,
    min_values: usize,
    max_values: Option<usize>,
    allow_hyphen_values: bool,
    help: String,
}

#[derive(Debug)]
struct CommandInfo {
    id: String,
    command: String,
    summary: String,
    usage: String,
    arguments: Vec<ArgumentInfo>,
    side_effects: &'static [&'static str],
    availability: &'static str,
}

#[derive(Debug)]
struct SearchEntry {
    info: CommandInfo,
    keywords: &'static [&'static str],
    aliases: &'static [&'static str],
}

#[derive(Debug)]
struct SearchHit {
    entry_index: usize,
    score: u32,
}

#[derive(Debug)]
struct SearchReport {
    query: String,
    results: Vec<(usize, u32)>,
    truncated: bool,
}

pub(crate) struct UnifiedCommandHit {
    pub id: String,
    pub command: String,
    pub summary: String,
    pub usage: String,
    pub side_effects: Vec<String>,
    pub availability: String,
    pub score: u32,
}

impl SearchReport {
    fn to_json(&self, entries: &[SearchEntry]) -> Value {
        let status = if self.results.is_empty() {
            "no_match"
        } else {
            "ok"
        };
        let results = self
            .results
            .iter()
            .map(|(entry_index, score)| {
                let entry = &entries[*entry_index];
                let info = &entry.info;
                json!({
                    "id": info.id,
                    "command": info.command,
                    "summary": info.summary,
                    "usage": info.usage,
                    "arguments": info.arguments.iter().map(argument_json).collect::<Vec<_>>(),
                    "side_effects": info.side_effects,
                    "availability": info.availability,
                    "score": score,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "schema_version": SCHEMA_VERSION,
            "scope": "cli",
            "compiler": VersionInfo::current().compiler,
            "source": "running_executable",
            "query": self.query,
            "status": status,
            "results": results,
            "truncated": self.truncated,
            "warnings": [],
        })
    }

    fn write_human(&self, entries: &[SearchEntry], output: &mut impl Write) -> io::Result<()> {
        writeln!(
            output,
            "cli search: {} result(s){}",
            self.results.len(),
            if self.truncated { " (truncated)" } else { "" }
        )?;
        for (entry_index, _) in &self.results {
            let info = &entries[*entry_index].info;
            writeln!(output, "{}", info.command)?;
            writeln!(output, "  {}", info.summary)?;
            writeln!(output, "  usage: {}", info.usage)?;
            writeln!(output, "  side effects: {}", info.side_effects.join(", "))?;
        }
        Ok(())
    }
}

fn argument_json(argument: &ArgumentInfo) -> Value {
    json!({
        "kind": argument.kind,
        "name": argument.name,
        "long": argument.long,
        "short": argument.short,
        "value_name": argument.value_name,
        "required": argument.required,
        "multiple": argument.multiple,
        "min_values": argument.min_values,
        "max_values": argument.max_values,
        "allow_hyphen_values": argument.allow_hyphen_values,
        "help": argument.help,
    })
}

pub(crate) fn parse_query(value: &str) -> Result<String, String> {
    if value.len() > MAX_QUERY_BYTES {
        return Err(format!(
            "query is {} bytes; the maximum is {MAX_QUERY_BYTES}",
            value.len()
        ));
    }
    Ok(value.to_owned())
}

pub(crate) fn parse_limit(value: &str) -> Result<u8, String> {
    let limit = value
        .parse::<u8>()
        .map_err(|_| "limit must be an integer".to_owned())?;
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(format!("limit must be between 1 and {MAX_LIMIT}"));
    }
    Ok(limit)
}

pub(crate) fn run(
    query: Option<&str>,
    json_output: bool,
    limit: u8,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let Some(query) = query else {
        writeln!(stderr, "scatto: command search requires a query")?;
        return Ok(EXIT_USAGE);
    };
    let entries = match build_entries() {
        Ok(entries) => entries,
        Err(error) => {
            writeln!(stderr, "scatto: command registry error: {error}")?;
            return Ok(EXIT_INTERNAL);
        }
    };
    let report = search(&entries, query, usize::from(limit));
    if json_output {
        writeln!(stdout, "{}", report.to_json(&entries))?;
    } else {
        report.write_human(&entries, stdout)?;
    }
    Ok(0)
}

pub(crate) fn unified_command_hits(query: &str) -> Result<Vec<UnifiedCommandHit>, String> {
    let entries = build_entries()?;
    let report = search(&entries, query, entries.len());
    Ok(report
        .results
        .into_iter()
        .map(|(entry_index, score)| {
            let info = &entries[entry_index].info;
            UnifiedCommandHit {
                id: info.id.clone(),
                command: info.command.clone(),
                summary: info.summary.clone(),
                usage: info.usage.clone(),
                side_effects: info
                    .side_effects
                    .iter()
                    .map(|effect| (*effect).to_owned())
                    .collect(),
                availability: info.availability.to_owned(),
                score,
            }
        })
        .collect())
}

pub(crate) fn schema(
    path: &[String],
    json_output: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let report = match schema_report(path) {
        Ok(report) => report,
        Err(SchemaError::Registry(error)) => {
            writeln!(stderr, "scatto: command registry error: {error}")?;
            return Ok(EXIT_INTERNAL);
        }
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(EXIT_USAGE);
        }
    };
    if json_output {
        let value = report.to_json();
        writeln!(stdout, "{value}")?;
    } else {
        report.write_human(stdout)?;
    }
    Ok(0)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SchemaError {
    Empty,
    Unknown(String),
    Registry(String),
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("command schema requires a command path"),
            Self::Unknown(wanted) => write!(formatter, "unknown command schema `{wanted}`"),
            Self::Registry(error) => write!(formatter, "command registry error: {error}"),
        }
    }
}

pub(crate) struct SchemaReport {
    info: CommandInfo,
}

impl SchemaReport {
    pub(crate) fn to_json(&self) -> Value {
        let info = &self.info;
        json!({
            "schema_version": SCHEMA_VERSION,
            "scope": "cli",
            "source": "running_executable",
            "compiler": VersionInfo::current().compiler,
            "command": info.command,
            "summary": info.summary,
            "usage": info.usage,
            "arguments": info.arguments.iter().map(argument_json).collect::<Vec<_>>(),
            "side_effects": info.side_effects,
            "availability": info.availability,
        })
    }

    fn write_human(&self, stdout: &mut impl Write) -> io::Result<()> {
        let info = &self.info;
        writeln!(stdout, "{}", info.command)?;
        writeln!(stdout, "  {}", info.summary)?;
        writeln!(stdout, "  usage: {}", info.usage)?;
        writeln!(stdout, "  availability: {}", info.availability)?;
        writeln!(stdout, "  side effects: {}", info.side_effects.join(", "))?;
        for argument in &info.arguments {
            let name = argument
                .long
                .as_deref()
                .or(argument.short.as_deref())
                .unwrap_or(&argument.name);
            writeln!(stdout, "  {} ({})", name, argument.kind)?;
            if !argument.help.is_empty() {
                writeln!(stdout, "    {}", argument.help)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn schema_json(path: &[String]) -> Result<Value, SchemaError> {
    Ok(schema_report(path)?.to_json())
}

fn schema_report(path: &[String]) -> Result<SchemaReport, SchemaError> {
    if path.is_empty() {
        return Err(SchemaError::Empty);
    }
    let mut wanted = path.join(" ");
    if wanted != "scatto" && !wanted.starts_with("scatto ") {
        wanted = format!("scatto {wanted}");
    }
    let entries = build_entries().map_err(SchemaError::Registry)?;
    let entry = entries
        .into_iter()
        .find(|entry| entry.info.command == wanted)
        .ok_or(SchemaError::Unknown(wanted))?;
    Ok(SchemaReport { info: entry.info })
}

fn build_entries() -> Result<Vec<SearchEntry>, String> {
    let mut root = cli_command();
    root.build();
    CATALOG
        .iter()
        .map(|metadata| {
            let command = find_command(&root, metadata.path).ok_or_else(|| {
                format!("catalog path `{}` is missing", path_label(metadata.path))
            })?;
            let summary = command
                .get_about()
                .map(ToString::to_string)
                .filter(|summary| !summary.is_empty())
                .ok_or_else(|| format!("`{}` has no summary", path_label(metadata.path)))?;
            let invocation = invocation_path(metadata.path);
            Ok(SearchEntry {
                info: CommandInfo {
                    id: if metadata.path.is_empty() {
                        "cli.root".to_owned()
                    } else {
                        format!("cli.{}", metadata.path.join("."))
                    },
                    command: invocation.clone(),
                    summary,
                    usage: usage_for(command, metadata.path),
                    arguments: arguments_for(command),
                    side_effects: metadata.side_effects,
                    availability: "available",
                },
                keywords: metadata.keywords,
                aliases: metadata.aliases,
            })
        })
        .collect()
}

fn find_command<'a>(root: &'a Command, path: &[&str]) -> Option<&'a Command> {
    let mut command = root;
    for segment in path {
        command = command
            .get_subcommands()
            .find(|subcommand| subcommand.get_name() == *segment)?;
    }
    Some(command)
}

fn arguments_for(command: &Command) -> Vec<ArgumentInfo> {
    command
        .get_arguments()
        .filter(|argument| !argument.is_hide_set())
        .map(|argument| {
            let positional = argument.is_positional();
            let takes_values = argument.get_action().takes_values();
            let range = argument.get_num_args();
            let min_values = if takes_values {
                range.map_or(1, |range| range.min_values())
            } else {
                0
            };
            let max_values = if takes_values {
                range
                    .map(|range| range.max_values())
                    .filter(|maximum| *maximum < usize::MAX)
            } else {
                Some(0)
            };
            let multiple = matches!(argument.get_action(), ArgAction::Append)
                || (takes_values && max_values.is_none());
            ArgumentInfo {
                kind: if positional { "positional" } else { "flag" },
                name: argument.get_id().as_str().to_owned(),
                long: argument.get_long().map(|name| format!("--{name}")),
                short: argument.get_short().map(|short| format!("-{short}")),
                value_name: argument
                    .get_value_names()
                    .and_then(|names| names.first())
                    .map(ToString::to_string)
                    .or_else(|| positional.then(|| argument.get_id().as_str().to_owned())),
                required: argument.is_required_set(),
                multiple,
                min_values,
                max_values,
                allow_hyphen_values: argument.is_allow_hyphen_values_set(),
                help: argument
                    .get_help()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            }
        })
        .collect()
}

fn usage_for(command: &Command, path: &[&str]) -> String {
    let mut command = command.clone();
    let rendered = command.render_usage().to_string();
    let usage = rendered
        .strip_prefix("Usage: ")
        .unwrap_or(rendered.as_str())
        .trim();
    let invocation = invocation_path(path);
    if usage.starts_with("scatto") {
        usage.to_owned()
    } else if let Some(rest) = usage.strip_prefix(command.get_name()) {
        format!("{invocation}{rest}")
    } else {
        format!("{invocation} {usage}")
    }
}

fn invocation_path(path: &[&str]) -> String {
    if path.is_empty() {
        "scatto".to_owned()
    } else {
        format!("scatto {}", path.join(" "))
    }
}

fn path_label(path: &[&str]) -> String {
    if path.is_empty() {
        "scatto".to_owned()
    } else {
        path.join(" ")
    }
}

fn search(entries: &[SearchEntry], query: &str, limit: usize) -> SearchReport {
    let normalized = normalize(query);
    let terms = terms(&normalized);
    let mut hits = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let score = score(entry, &normalized, &terms);
            (score > 0).then_some(SearchHit {
                entry_index: index,
                score,
            })
        })
        .collect::<Vec<_>>();
    hits.sort_by(|left, right| {
        right.score.cmp(&left.score).then_with(|| {
            entries[left.entry_index]
                .info
                .id
                .cmp(&entries[right.entry_index].info.id)
        })
    });
    let truncated = hits.len() > limit;
    hits.truncate(limit);
    SearchReport {
        query: query.to_owned(),
        results: hits
            .into_iter()
            .map(|hit| (hit.entry_index, hit.score))
            .collect(),
        truncated,
    }
}

fn score(entry: &SearchEntry, query: &str, terms: &BTreeSet<String>) -> u32 {
    let info = &entry.info;
    let argument_details = info
        .arguments
        .iter()
        .flat_map(|argument| {
            [
                argument.name.as_str(),
                argument.long.as_deref().unwrap_or_default(),
                argument.value_name.as_deref().unwrap_or_default(),
                argument.help.as_str(),
            ]
        })
        .collect::<Vec<_>>();
    score_fields(
        query,
        &info.command,
        entry.aliases,
        entry.keywords,
        &info.summary,
        &argument_details,
        terms,
    )
}

pub(crate) fn score_unified_fields(
    query: &str,
    title: &str,
    summary: &str,
    keywords: &[&str],
    details: &[&str],
) -> u32 {
    let normalized = normalize(query);
    let query_terms = terms(&normalized);
    score_fields(
        &normalized,
        title,
        &[],
        keywords,
        summary,
        details,
        &query_terms,
    )
}

fn score_fields(
    query: &str,
    title: &str,
    aliases: &[&str],
    keywords: &[&str],
    summary: &str,
    details: &[&str],
    terms: &BTreeSet<String>,
) -> u32 {
    if query.is_empty() {
        return 0;
    }
    let normalized_title = normalize(title);
    let title_terms = terms_for(&normalized_title);
    let mut score = 0_u32;
    if query == normalized_title {
        score += 160;
    } else if query
        == normalized_title
            .split_whitespace()
            .last()
            .unwrap_or_default()
    {
        score += 70;
    }
    for alias in aliases {
        score = score.saturating_add(phrase_score(query, alias));
    }
    let alias_terms = aliases
        .iter()
        .flat_map(|alias| terms_for(alias))
        .collect::<BTreeSet<_>>();
    let keyword_terms = keywords
        .iter()
        .flat_map(|keyword| terms_for(keyword))
        .collect::<BTreeSet<_>>();
    let summary_terms = terms_for(summary);
    let detail_terms = details
        .iter()
        .flat_map(|detail| terms_for(detail))
        .collect::<BTreeSet<_>>();
    for term in terms {
        if title_terms.contains(term) {
            score = score.saturating_add(14);
        }
        if alias_terms.contains(term) {
            score = score.saturating_add(8);
        }
        if keyword_terms.contains(term) {
            score = score.saturating_add(6);
        }
        if summary_terms.contains(term) {
            score = score.saturating_add(3);
        }
        if detail_terms.contains(term) {
            score = score.saturating_add(2);
        }
    }
    score
}

fn phrase_score(query: &str, phrase: &str) -> u32 {
    let phrase = normalize(phrase);
    if phrase.is_empty() {
        return 0;
    }
    if query == phrase {
        110
    } else if query.len() >= 3 && phrase.contains(query) {
        35
    } else if phrase.split_whitespace().count() >= 2 && query.contains(&phrase) {
        55
    } else {
        0
    }
}

fn normalize(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut separator = false;
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() || character == '_' || character == '-' {
            if separator && !normalized.is_empty() {
                normalized.push(' ');
            }
            normalized.push(character);
            separator = false;
        } else {
            separator = true;
        }
    }
    normalized
}

fn terms(value: &str) -> BTreeSet<String> {
    terms_for(&normalize(value))
}

fn terms_for(normalized: &str) -> BTreeSet<String> {
    normalized
        .split_whitespace()
        .filter(|term| !term.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn catalog_covers_every_visible_leaf_command() {
        let mut root = cli_command();
        root.build();
        let mut actual = BTreeSet::new();
        collect_leaf_paths(&root, &mut Vec::new(), &mut actual);
        let catalog = CATALOG
            .iter()
            .filter(|entry| !entry.path.is_empty())
            .map(|entry| entry.path.join(" "))
            .collect::<BTreeSet<_>>();
        assert_eq!(catalog, actual);
    }

    fn collect_leaf_paths(
        command: &Command,
        path: &mut Vec<String>,
        output: &mut BTreeSet<String>,
    ) {
        for subcommand in command.get_subcommands() {
            if subcommand.get_name() == "help" {
                continue;
            }
            path.push(subcommand.get_name().to_owned());
            if subcommand.has_subcommands() {
                collect_leaf_paths(subcommand, path, output);
            } else {
                output.insert(path.join(" "));
            }
            path.pop();
        }
    }

    #[test]
    fn query_limits_are_strict() {
        assert!(parse_limit("1").is_ok());
        assert!(parse_limit("50").is_ok());
        assert!(parse_limit("0").is_err());
        assert!(parse_limit("51").is_err());
        assert!(parse_limit("not-a-number").is_err());
        assert!(parse_query(&"x".repeat(MAX_QUERY_BYTES)).is_ok());
        assert!(parse_query(&"x".repeat(MAX_QUERY_BYTES + 1)).is_err());
    }

    #[test]
    fn registry_exposes_actual_nested_flags() {
        let entries = build_entries().unwrap();
        let run = entries
            .iter()
            .find(|entry| entry.info.id == "cli.run")
            .unwrap();
        let allow = run
            .info
            .arguments
            .iter()
            .find(|argument| argument.long.as_deref() == Some("--allow"))
            .unwrap();
        assert_eq!(allow.value_name.as_deref(), Some("CAPABILITY"));
        assert!(allow.multiple);
        assert!(!allow.required);
        assert!(
            run.info
                .arguments
                .iter()
                .any(|argument| argument.long.as_deref() == Some("--restricted"))
        );
    }
}
