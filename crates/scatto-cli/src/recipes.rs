use std::io::{self, Write};

use serde_json::{Value, json};

use crate::{COMPILER_VERSION, EDITION, EXIT_INTERNAL, EXIT_USAGE, TARGET, discovery, semantic};

const VERIFIED_TARGETS: &[&str] = &["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"];
const LOCAL_FIXTURE: &str =
    "crates/scatto-cli/tests/cli.rs#bundled_recipe_programs_compile_and_run_offline";
const MAX_ID_BYTES: usize = 128;

pub(crate) struct Recipe {
    pub(crate) id: &'static str,
    pub(crate) title: &'static str,
    italian_alias: &'static str,
    pub(crate) summary: &'static str,
    keywords: &'static str,
    pub(crate) effects: &'static [&'static str],
    pub(crate) source_ref: &'static str,
    source: &'static str,
    manifest: &'static str,
    expected_stdout: &'static str,
    invocation: Invocation,
}

struct Invocation {
    dependencies: &'static [&'static str],
    arguments: &'static [&'static str],
    fixture: &'static str,
}

const LOCAL_RUN: Invocation = Invocation {
    dependencies: &[],
    arguments: &["run"],
    fixture: LOCAL_FIXTURE,
};

const SQLITE_RUN: Invocation = Invocation {
    dependencies: &["scatto-sqlite-adapter"],
    arguments: &[
        "run",
        "--allow",
        "filesystem_read",
        "--allow",
        "filesystem_write",
    ],
    ..LOCAL_RUN
};

impl Recipe {
    pub(crate) fn verification_fixture(&self) -> &'static str {
        self.invocation.fixture
    }
}

macro_rules! example {
    ($id:literal, $dir:literal, $title:literal, $alias:literal, $summary:literal, $keywords:literal, $effects:expr, $stdout:literal) => {
        example!(
            $id, $dir, $title, $alias, $summary, $keywords, $effects, $stdout, LOCAL_RUN
        )
    };
    ($id:literal, $dir:literal, $title:literal, $alias:literal, $summary:literal, $keywords:literal, $effects:expr, $stdout:literal, $invocation:expr) => {
        Recipe {
            id: $id,
            title: $title,
            italian_alias: $alias,
            summary: $summary,
            keywords: $keywords,
            effects: $effects,
            source_ref: concat!("examples/extensions/", $dir, "/src/main.sctt"),
            source: include_str!(concat!(
                "../../../examples/extensions/",
                $dir,
                "/src/main.sctt"
            )),
            manifest: include_str!(concat!(
                "../../../examples/extensions/",
                $dir,
                "/scatto.toml"
            )),
            expected_stdout: $stdout,
            invocation: $invocation,
        }
    };
}

const CATALOG: &[Recipe] = &[
    example!(
        "cli/arguments",
        "cli-arguments",
        "Read command line arguments with a default",
        "leggi gli argomenti da riga di comando",
        "Read the first argument after -- and print world when it is absent. An explicit empty argument stays empty.",
        "argument args argv env parse program first missing fallback default make cli leggi leggo leggere argomenti argomento riga comando comandi primo predefinito parametri",
        &["Console", "Env"],
        "héllo\n",
        Invocation {
            arguments: &["run", "--allow", "env", "--", "héllo"],
            ..LOCAL_RUN
        }
    ),
    example!(
        "compress/gzip-round-trip",
        "gzip-round-trip",
        "Compress and decompress gzip data with an output limit",
        "comprimi e decomprimi gzip con limite",
        "Round-trip UTF-8 bytes with gzip, then handle the typed error for an output limit that is too small.",
        "gzip compression decompression g zip bytes utf8 byte testo dati compressione decompressione limite output bounded encode decode restore",
        &["Console"],
        "Rapporto: città\ngzip-limit\n",
        Invocation {
            dependencies: &["scatto-compress-adapter"],
            ..LOCAL_RUN
        }
    ),
    example!(
        "config/toml-defaults",
        "toml-defaults",
        "Validate TOML and apply defaults",
        "valida toml e applica valori predefiniti",
        "Validate settings against a strict scalar schema, preserve explicit values, and fill missing settings.",
        "parse read schema configuration settings validate apply default defaults missing config strict reject unknown toml configurazione schema valida validare imposta applica valori predefiniti mancanti",
        &["Console"],
        "normalized:\nfalse\n250\nsource:\nfalse\ntimeout absent\n"
    ),
    example!(
        "files/atomic-write",
        "atomic-file",
        "Write and read a file with atomic replacement",
        "scrivi e rileggi un file in modo atomico",
        "Create the data directory first. Replace data/status.txt atomically and read it back with a byte limit.",
        "filesystem file files write replace rename atomic read directory path utf8 bounds cap permessi filesystem_write filesystem_read lettura scrittura sostituisci sostituzione atomica leggi scrivi testo",
        &["Console", "FileRead", "FileWrite"],
        "status=ready\n",
        Invocation {
            arguments: &[
                "run",
                "--allow",
                "filesystem_read",
                "--allow",
                "filesystem_write"
            ],
            ..LOCAL_RUN
        }
    ),
    example!(
        "html/css-select",
        "html-css-select",
        "Extract links from HTML with CSS selectors",
        "estrai link da html con selettori css",
        "Parse an embedded page, extract link text and URLs in document order, and report the offset of an unsupported selector.",
        "html css select selector selectors parse markup dom links link extract scrape text href urls titles headlines estrarre analizza pagina titoli seleziona selettore",
        &["Console"],
        "Roma & Milano\n/roma\nTorino\n/torino\n1\n"
    ),
    example!(
        "http/get-timeout",
        "http-get-timeout",
        "Make an HTTPS GET request with a timeout",
        "invia una richiesta https con timeout",
        "Bound the request to one second and the body to 8192 bytes. Handle HttpError.Timeout separately from HTTP 200 and other failures.",
        "http https get fetch request requests timeout timeouts deadline handle bounded body tls network reply response richiesta richieste rete scarica gestione gestire",
        &["Console", "Env", "Network", "Task"],
        "http-ok\n",
        Invocation {
            dependencies: &["scatto-net-adapter"],
            arguments: &[
                "run",
                "--allow",
                "network",
                "--allow",
                "env",
                "--",
                "https://example.com/"
            ],
            fixture: "crates/scatto-conformance/tests/native_http.rs#bundled_http_recipe_handles_success_and_timeout",
        }
    ),
    example!(
        "http/post-json",
        "http-post-json",
        "Send JSON with an HTTPS POST and decode the reply",
        "invia una richiesta json con post https",
        "Encode a typed request, send it with Content-Type application/json, and decode the bounded reply. Supply your HTTPS endpoint and declare its origin in the manifest.",
        "http https post json request requests content reply serialize encode decode api typed body bounded richiesta richieste inviare invio tipizzata tipizzato serializza rispondi risposta corpo",
        &["Console", "Env", "Network", "Task"],
        "caffè \"speciale\"\n\n3\n",
        Invocation {
            dependencies: &["scatto-net-adapter"],
            arguments: &[
                "run",
                "--allow",
                "network",
                "--allow",
                "env",
                "--",
                "https://example.invalid/json/round-trip"
            ],
            fixture: "crates/scatto-conformance/tests/native_http.rs#native_typed_json_post_round_trips_under_gc_stress",
        }
    ),
    example!(
        "json/typed-round-trip",
        "typed-json",
        "Decode and encode typed JSON records",
        "decodifica e codifica json tipizzato",
        "Decode a JSON object into a record, round-trip it, and check the field path on an invalid value.",
        "json typed type record records encode encoding decode decoding parse schema round trip roundtrip serialize deserialize field validate decode error tipizzato tipizzata codifica decodifica converti record",
        &["Console"],
        "typed-json-ok\n"
    ),
    example!(
        "map/insertion-order",
        "map-insertion-order",
        "Iterate a map in insertion order",
        "itera una mappa in ordine di inserimento",
        "Iterate key/value pairs in insertion order. Replacing a key preserves its position, and rebinding the map keeps the current loop on its original snapshot.",
        "map maps dictionary hashmap insertion order iterate iteration loop key keys value values pairs replacement snapshot mappa dizionario chiave chiavi valori iterare scorrere ordinare aggiornare sostituire",
        &["Console"],
        "Roma\n9\nMilano\n2\nTorino\n3\nkeys after removal\nRoma\nMilano\n"
    ),
    example!(
        "sqlite/parameterized-query",
        "sqlite-parameterized",
        "Write and query SQLite with bound parameters",
        "scrivi e interroga sqlite con parametri",
        "Create the data directory first. Insert a score with bound SQL parameters, read it back as an Int, and close the connection with using.",
        "sqlite sql database local create table insert read write parameter parameters parameterized bind bound query queries select prepared locale dati tabella inserisci leggi scrivi parametri interroga",
        &["Console", "Database", "FileRead", "FileWrite"],
        "42\n",
        SQLITE_RUN
    ),
    example!(
        "sqlite/prepared-statements",
        "sqlite-prepared",
        "Reuse SQLite prepared statements",
        "riusa statement preparati in sqlite",
        "Create the data directory first. Prepare the write and read once, bind new values on each call, and reuse the write after a parameter-count error.",
        "sqlite sql database prepared statement statements prepare prepared-statement reuse reused rebind bind bound parameter parameters query write read insert upsert execute statement_execute statement_query_int2 parametri bindati riutilizza riutilizzare query preparate preparato preparata riuso",
        &["Console", "Database", "FileRead", "FileWrite"],
        "wrong parameter count\n41\n42\n",
        SQLITE_RUN
    ),
    example!(
        "sqlite/transactions",
        "sqlite-transaction",
        "Commit and roll back a SQLite transaction",
        "gestisci commit e rollback delle transazioni sqlite",
        "Create the data directory first. Commit one insert, roll back another on scope exit, and reopen the database to confirm what persisted.",
        "sqlite database sql transaction transactions commit committed rollback back begin scope persistence atomic transazione transazioni conferma annulla annullamento persistente",
        &["Console", "Database", "FileRead", "FileWrite"],
        "committed\n1\nrolled back\n0\n",
        SQLITE_RUN
    ),
    example!(
        "task/configured-delay",
        "configured-delay",
        "Wait with a configured delay",
        "attesa con ritardo configurato",
        "Read TOML settings and await a monotonic timer with typed error handling.",
        "sleep wait delay timer monotonic async task await timeout toml configured aspetta attendi attesa asincrona configurata ritardo orologio",
        &["Clock", "Console", "Task"],
        "configured-delay-ok\n"
    ),
    example!(
        "task/deadline",
        "task-deadline",
        "Set a deadline and handle a task timeout",
        "imposta una scadenza per un task",
        "Await a result with a deadline, handle timeout for a sleeping child, and check that an invalid deadline leaves its child unstarted.",
        "task timeout deadline deadlines async await sleep timer clock cancel cancelled cancellation invalid limite scadenze attesa asincrono asincrona annulla annullare cancellazione gestisci",
        &["Clock", "Console", "Task"],
        "started\nready\ndeadline reached\ninvalid deadline\n"
    ),
    example!(
        "task/try-join",
        "task-try-join",
        "Combine two fallible tasks with try_join2",
        "unisci due task con errore",
        "Collect two successful values and handle an application error separately from TaskError. A failed child cancels the unfinished sibling.",
        "task async await join try join2 try_join2 combine fallible tasks children sibling cancel cancellation error result valori risultati combinare combina asincroni asincrone unire unisci annullamento",
        &["Clock", "Console", "Task"],
        "42\nlookup missing\n"
    ),
    example!(
        "text/cleanup",
        "text-cleanup",
        "Clean up a log line and extract a request ID",
        "ripulisci una riga di log ed estrai un identificativo",
        "Collapse spaces, find the first request ID with regex, and handle an invalid pattern.",
        "normalize collapse spacing whitespace clean cleanup log line regex extract request identifier id invalid pattern text ripulisci pulisci estrai estrarre spazi riga richiesta identificativo testo",
        &["Console"],
        "INFO REQ-42 GET /users 200\nREQ-42\ninvalid pattern\ntext-cleanup-ok\n"
    ),
];

pub(crate) enum Request<'a> {
    Search { query: &'a str, limit: u8 },
    Show { id: &'a str },
}

#[derive(Debug)]
pub(crate) enum RecipeError {
    Usage(String),
    OutputLimit,
}

impl std::fmt::Display for RecipeError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(message) => out.write_str(message),
            Self::OutputLimit => out.write_str("recipe report exceeds the response limit"),
        }
    }
}

pub(crate) fn report(request: Request<'_>) -> Result<Value, RecipeError> {
    let (recipes, truncated) = match request {
        Request::Search { query, limit } => {
            let query = discovery::parse_query(query).map_err(RecipeError::Usage)?;
            if !(1..=discovery::MAX_LIMIT).contains(&limit) {
                return Err(RecipeError::Usage(format!(
                    "limit must be between 1 and {}",
                    discovery::MAX_LIMIT
                )));
            }
            let matches = ranked_matches(&query);
            let truncated = matches.len() > usize::from(limit);
            let results = matches
                .into_iter()
                .take(usize::from(limit))
                .map(|(recipe, _)| recipe.value(false))
                .collect::<Vec<_>>();
            (results, truncated)
        }
        Request::Show { id } => {
            if id.is_empty() || id.len() > MAX_ID_BYTES {
                return Err(RecipeError::Usage(format!(
                    "recipe ID must be between 1 and {MAX_ID_BYTES} bytes"
                )));
            }
            let results = CATALOG
                .iter()
                .find(|recipe| recipe.id == id)
                .map(|recipe| vec![recipe.value(true)])
                .unwrap_or_default();
            (results, false)
        }
    };
    let value = json!({
        "schema_version": 1,
        "compiler_version": COMPILER_VERSION,
        "edition": EDITION,
        "target": TARGET,
        "status": if recipes.is_empty() { "no_match" } else { "ok" },
        "recipes": recipes,
        "truncated": truncated,
    });
    let encoded = serde_json::to_vec(&value).map_err(|_| RecipeError::OutputLimit)?;
    if encoded.len() > semantic::MAX_SEMANTIC_BYTES {
        return Err(RecipeError::OutputLimit);
    }
    Ok(value)
}

pub(crate) fn verified_matches(query: &str) -> Vec<(&'static Recipe, u32)> {
    if !VERIFIED_TARGETS.contains(&TARGET) || query.trim().is_empty() {
        return Vec::new();
    }
    ranked_matches(query)
}

fn ranked_matches(query: &str) -> Vec<(&'static Recipe, u32)> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        let mut recipes = CATALOG.iter().collect::<Vec<_>>();
        recipes.sort_unstable_by_key(|recipe| recipe.id);
        return recipes.into_iter().map(|recipe| (recipe, 0)).collect();
    }
    if let Some(exact) = CATALOG.iter().find(|recipe| recipe.id == query) {
        return vec![(exact, 160)];
    }
    let terms = words(&query)
        .filter(|term| {
            !matches!(
                *term,
                "a" | "an"
                    | "and"
                    | "can"
                    | "con"
                    | "come"
                    | "da"
                    | "del"
                    | "di"
                    | "do"
                    | "e"
                    | "ed"
                    | "for"
                    | "from"
                    | "gli"
                    | "how"
                    | "i"
                    | "il"
                    | "in"
                    | "la"
                    | "le"
                    | "of"
                    | "per"
                    | "the"
                    | "to"
                    | "un"
                    | "una"
                    | "with"
            )
        })
        .collect::<std::collections::BTreeSet<_>>();
    if terms.is_empty() {
        return Vec::new();
    }

    let mut ranked = CATALOG
        .iter()
        .filter_map(|recipe| {
            let title = recipe.title.to_ascii_lowercase();
            let words_in_title = words(&title)
                .chain(words(recipe.italian_alias))
                .collect::<std::collections::BTreeSet<_>>();
            let keywords = words(recipe.keywords).collect::<std::collections::BTreeSet<_>>();
            let ids = words(recipe.id).collect::<std::collections::BTreeSet<_>>();
            let mut score = 0;
            for term in &terms {
                score += if words_in_title.contains(term) || ids.contains(term) {
                    14
                } else if keywords.contains(term) {
                    7
                } else {
                    return None;
                };
            }
            Some((recipe, score))
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable_by(|(left, left_score), (right, right_score)| {
        right_score
            .cmp(left_score)
            .then_with(|| left.id.cmp(right.id))
    });
    ranked
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

impl Recipe {
    fn value(&self, show: bool) -> Value {
        let mut value = json!({
            "id": self.id,
            "title": self.title,
            "summary": self.summary,
            "source_ref": self.source_ref,
            "effects": self.effects,
            "dependencies": self.invocation.dependencies,
            "verification": {
                "fixture": self.verification_fixture(),
                "targets": VERIFIED_TARGETS,
                "current_target_verified": VERIFIED_TARGETS.contains(&TARGET),
            },
        });
        if show {
            value["project"] = json!({
                "manifest": self.manifest,
                "source": self.source,
                "expected_stdout": self.expected_stdout,
                "run_arguments": self.invocation.arguments,
            });
        }
        value
    }
}

pub(crate) fn run(
    request: Request<'_>,
    json_output: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<u8> {
    let value = match report(request) {
        Ok(value) => value,
        Err(error) => {
            writeln!(stderr, "scatto: {error}")?;
            return Ok(match error {
                RecipeError::Usage(_) => EXIT_USAGE,
                RecipeError::OutputLimit => EXIT_INTERNAL,
            });
        }
    };
    if json_output {
        writeln!(stdout, "{value}")?;
        return Ok(0);
    }
    if value["status"] == "no_match" {
        writeln!(stdout, "No bundled verified recipe matched.")?;
        return Ok(0);
    }
    for recipe in value["recipes"].as_array().into_iter().flatten() {
        let field = |key| recipe[key].as_str().unwrap_or_default();
        writeln!(stdout, "{}  {}", field("id"), field("title"))?;
        writeln!(stdout, "  {}", field("summary"))?;
        writeln!(stdout, "  Source: {}", field("source_ref"))?;
        if recipe["verification"]["current_target_verified"] == false {
            writeln!(
                stdout,
                "  Target {TARGET} is not in the verification record."
            )?;
        }
        if let Some(project) = recipe.get("project") {
            if let Some(dependencies) = recipe["dependencies"].as_array()
                && !dependencies.is_empty()
            {
                let dependencies = dependencies
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>();
                writeln!(stdout, "  Requires: {}", dependencies.join(", "))?;
            }
            if let Some(arguments) = project["run_arguments"].as_array() {
                let arguments = arguments
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>();
                writeln!(stdout, "  Run: scatto {}", arguments.join(" "))?;
            }
            for (label, key) in [
                ("scatto.toml", "manifest"),
                ("src/main.sctt", "source"),
                ("Expected scatto run stdout", "expected_stdout"),
            ] {
                writeln!(stdout, "\n{label}")?;
                write!(stdout, "{}", project[key].as_str().unwrap_or_default())?;
            }
        }
    }
    if value["truncated"] == true {
        writeln!(stdout, "Additional matches omitted.")?;
    }
    Ok(0)
}
