# Toolchain, distribuzione e qualità

## BE-15 — Runtime operations e deploy

Integrare ext/31/38, P7, X4 e M4.5. Niente secondo sistema di stats o nuova gestione permessi. Direct native binary deve essere operabile senza compiler/Rust installato, con policy esplicita e fail-closed. Effetti verificati staticamente non equivalgono a sandbox OS: usare X4.2/X4.3 solo sui target provati.

- Health endpoint /health/live e /health/ready nella app di esempio; readiness non dichiara sano un DB irraggiungibile. Lifecycle STARTING/READY/DRAINING/STOPPED, disattivare readiness su shutdown prima di terminare in-flight.
- Process signal/release: shutdown cooperativo con deadline monotonic, drain e cleanup pool/socket/task/transaction; chiusura forzata di processo è un esito distinto. Bounded admission per server ed adapter, log overload e reject typed.
- Config runtime documentata per numero worker effettivo, heap, native buffers, tasks, queue, connection e I/O cap; operator override non può aumentare sandbox/permission grant; workers fixed per process. N=1 modo reale; N>1 solo dopo P gates, nessuna silent fallback.
- Structured log/correlation ID, metrics e tracing via scatto-labs/observe; OTLP exporter opzionale explicit Network effect, bounded queue e redaction. Counter/histogram legati a task/I/O/gc/admission e HTTP, snapshot JSON versioned; no segreti/body log, no std stdout pollution. Usare ext/38 e existing runtime-stats.
- Manifest dist con version, target, ABI, required system libs, schema/contract hash e cap richiesti. Policy di deploy selezionata dall'operatore; direct binary con policy mancante non concede I/O. Doc systemd Linux con non-root user, environment secrets esterni, restart e stop timeout, reverse proxy TLS standard; nessun container obbligatorio né install script implicito.
- Release private packaging già presente: estendere smoke per server e package runtime assets. Verificare extracted host senza Cargo o toolchain, ma con esplicite dipendenze sistema.

Gate: signal shutdown native su Linux/macOS supportati, in-flight request e DB rollback, cap saturation, health transition, failure sink telemetry non blocca applicazione, redaction, policy denied, runtime stats schema e overhead. P7 test e X4 evidence separati; no claim N>1/sandbox senza gate. Developer deployment installabile con manuale, service file e smoke automatizzato.

## BE-17 — Toolchain developer-first

Aggiungere al dispatch esistente, non nuovo CLI. Feature complete:
- scatto dev: file watch bounded, debounce e cancellazione build obsolete, check/build/run con exact revision; stop del processo precedente e avvio del nuovo solo dopo build riuscita; eventuale vecchio server chiaramente indicato, mai stale binary lanciato come nuova versione. No arbitrary command execution; avvio del proprio project è azione esplicita. stdout/stderr distinti. Stato e diagnostics JSON; hot reload browser non promesso, process reload reale.
- scatto new --template api: progetto effettivamente compilabile per feature disponibili, manifest/lock riproducibile, route, codec, config, test locali, contract export dopo BE-09. Nessuna template che usa sintassi non supportata.
- scatto test --coverage: source-level instrumentation dove verifier e mapping la supportano; branch/line count, JSON e formato interoperabile (LCOV), mapping CRLF/UTF-8, union report tra test, niente percentuali inventate. Isolated test runner esistente; preserve cleanup/effects; include/exclude espliciti.
- scatto profile: estensione di runtime-stats e bench; CPU sample o tracciamento verificato, alloc/GC stats, mapping sorgente con debug info, export versioned, support report per target e overhead. Non produrre tracce fittizie se profiler non supportato: target specifico non è annunciato.
- LSP: integrare M2.4/X2 con completion, references, rename preview, code actions verified, formatter e semantic tokens secondo contratti del semantic DB. Non duplicare parser. Doctest sul subset disponibile.
- Incremental: misurare invalidazione package-wide attuale e introdurre memo a livello modulo/funzione solo quando equivalenza warm vs clean (types/effects/ABI/dependencies) è dimostrata. Budget del documento 11 sono obiettivi, non prestazioni già raggiunte.
- Debugger: emit debug symbols e source mapping, documentare uso LLDB/GDB sui target effettivamente provati; breakpoint/stack/local variables con constraint sui frame async. Nessuna interfaccia DAP fittizia.

Gate: dev test edit valido/errore/rapido/stale, subprocess cleanup; template compile/run/test; coverage golden contro known control flow, source maps; profiler support e misurazioni, no secrets; rename stale edit rifiutata; LSP parity vs CLI; cold/warm replay; full test suite e packaging del CLI.

## BE-18 — Pacchetti, registry autenticato e release pubblica

Riutilizzare M3.6 e M7.1/X5.1: manifest lock resolver e artifact identity già implementati localmente.
- Registry remoto autenticato via signed index, immutable content-addressed archives, checksums, trust keys e revocation, offline cache, exact semver constraints. No package scripts o native loading non autorizzato. Token espliciti, redatti.
- Publish: validate archive, dependency lock e source API, check build/test, typed holes bloccano, license/SBOM/notices, ABI/target manifest, version non riutilizzabile; dry-run senza upload; publish effettiva solo autorizzata dall'owner.
- Package compatibility delta (schema/API diff), advisories/downgrade handling, yank distinta da cancellazione. Client offline verifica cache e firma.
- Registry server: design con owner-approved operator, namespace, storage e trust policy. End-to-end su registry locale con autenticazione; non registrare domini o avviare servizio pubblico automaticamente.
- Release: firmare artifact con identità/trust policy approvata, checksums e source commit, SBOM, completa bundle notices, reproducibility manifest, macOS/Linux smoke. Distinguere candidate interna e release pubblica.

Gate: publish/fetch da test registry, reject duplicate version, tampered package, untrusted signature, revoked key, missing network in offline, corrupted cache, dependency incompatibility, cross-target metadata, audit schema. D023 registry/trademark/publication è decisione owner indipendente da D096. Nessuna release dichiarata senza firma e approvazione.

## BE-19 — Platform support e cross compilation

Conservare target host esistenti. Aggiungere Linux aarch64-unknown-linux-gnu completo, con CI su ARM64 reale: native conformance, toolchain release, smoke e benchmark. Poi feature cross compile nei due sensi tra Linux x86_64 e Linux arm64, generazione object/link su target kit e sysroot/toolchain espliciti. scatto build --target <triple> rifiuta kit mancante/version mismatch/target non supportato; artifact manifest con CPU features baseline, SDK/linker identity e runtime. Niente redistribuzione SDK proprietari o automatiche installazioni. macOS universal/cross Linux da macOS sono nuove feature autonome, non promesse nel target base.

Gate: due architetture eseguono realmente binary e conformance; compile/link target con kit pin, verifica ABI e native archives; execution su hardware target reale, no false fallback, output riproducibili con identico toolchain. Confronto cold/warm, size e startup.

## BE-20 — Reference app e gate competitivo

Concludere con la Workspace Team API descritta in 06. Scatto, Go e Rust implementano la stessa semantica, dataset, serialization, auth mode e limiti comparabili. Nessun benchmark "hello world" usato per affermare superiorità generale.

| Workload | Misure |
|---|---|
| W0/W1/W2/W3/W4 esistenti | Startup, size, cold/warm compile, rebuild, GC/alloc, RSS, correctness |
| W5a JSON REST | req/s e p50/p95/p99, CPU/RSS, fixed payload e concurrency |
| W5b DB CRUD/transactions | query/s, p95/p99, pool wait, cancellation, consistency |
| W5c streaming/realtime | throughput bytes, peak RSS indipendente dalla dimensione, slow consumer/backpressure |
| W5d mixed I/O + CPU | N=1 e N=2/4/8 solo sui worker provati, fairness, throughput, tail latency, GC pause |
| W5e jobs/outbox | sustained jobs/s, duplicate/recovery, memory e shutdown |
| W7 application edits | agent aggiunge route, modifica DTO/schema, corregge errore, genera SDK; tempo, token, test, regression rate |

Harden protocol: preregister scenario, versions/toolchains, target hardware/OS, flags, exact inputs, checks enabled, cache state, repetitions/warmup, load pattern, concurrency e dataset. Report raw samples/median/p95/p99, CPU/RSS/size e error rate. Fixed correctness/compliance test prima della misura; same machine e disabled/enabled profiler separati. Non togliere validation/permissions per migliorare i numeri; no benchmark comparativo se semantiche non equivalenti.

Obiettivo qualitativo: performance backend entro fascia competitiva con Go/Rust, stabilità sotto overload, toolchain e DX migliori. Fissare budget numerici solo dopo baseline reale e owner review; target non è risultato misurato. P0–P8 e X5 restano gate per claim multicore/public release.

### Gate di prima release backend

App build/run/check reali; test DB/API/SDK/auth/realtime/jobs, no endpoint mock; service concorrente N>1 provato su target di release; direct native deploy senza compiler; package install offline e signed artifact; docs/tutorial, semver/API compatibility, SBOM/notices e policy operatore; performance evidence; owner approval. Release candidate interna è distinta da distribuzione pubblica.
