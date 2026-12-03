# Baseline e integrazione con roadmap originale

## Stato osservato al commit e558d04

| Area | Stato effettivamente dichiarato dal ledger | Conseguenza per il track BE |
|---|---|---|
| M0–M3.6 | Core compiler, ABI, types, GC, Array/Map, effetti, fs/path/env/time/random/JSON subset e package locale verificati | Riutilizzare e completare ergonomia/codec senza riscrivere |
| M4.1, M4.2 | Verificati sequenziale e N=1; ADR 0060 join2/try_join2/timeout; ABI 0.20.0 | Non aggiungere altro scheduler. Arbitrary scopes, composite cleanup, reactor I/O e N>1 sono gate separati |
| M4.3–4.4 | Pianificati (net/http/crypto, web iniziale) | Gate per vera applicazione web |
| M4.5 | Packaging host interno verificato Linux x86_64/macOS arm64, sidecar in bin/ | Aggiungere deploy e cross target solo su contratti separati; distinguere artifact interno da release pubblica |
| M5.1 | Distinct/refinement pianificati | Precondizione per DTO e tipi applicativi raffinati |
| M5.2 | Hole ID, diagnostics v2, semantic queries, sei tool MCP read-only reali | Riutilizzare snapshot, discovery e MCP; completare impatto di schema e test, senza un secondo indice |
| M5.3–M7 | Pianificati | Non marcare completati da questo piano |
| P1–P8 | P1 in corso, P2+ condizionati dai gate; lavoro su root esterne | Il principale mantiene priorità P1/P2/P3 e contratti multicore |
| X3.1–X3.5 | Native bridge, SQL binding SQLite, Go process bridge, PostgreSQL/Redis previsti | Estendere le feature senza implementazioni parallele concorrenti |
| X4 | Capability/sandbox in corso o pianificato | Effetti e policy runtime non equivalgono a isolamento OS |
| X5 | SBOM, advisories, comparative benchmark previsti | Integrare benchmark backend e release gate |
| D096 | MIT OR Apache-2.0 approvata per originale | Conservare notice di dipendenze e non pubblicare automaticamente |

Il ledger è autorevole per lo stato dichiarato, non prova che i test siano stati rieseguiti da noi. In caso di nuovi commit rileggere STATUS.md, docs/implementation/multicore/STATUS.md e ADR approvati; aggiornare la mappa del ticket.

## Baseline da preservare

D002/D003: Rust come host; Cranelift AOT come backend standard. D004–D009: tipi espliciti alle frontiere, ADT, immutabilità, generici bounded, DAG moduli, niente macro o solver ricorsivo. D010/D013: GC preciso, roadmap P1–P8 per shared heap/scheduler; non creare runtime alternativo. D011/D012: risorse affini ed effetti finiti. D014: unico semantic engine. D016/D025: pacchetti separati, native adapter con safe interface; niente raw ABI Rust/Go o installazione Cargo per utenti finali. D026: deny-by-default e puro in assenza di effetti. D028: documentazione canonica inglese. D030: typed holes bloccano build, run e pubblicazione. D032: supporto target reale e provato.

## Delta rispetto al progetto esistente

| Feature | Già prevista | Delta da realizzare |
|---|---|---|
| Funzioni e closure | docs/01, P5, 37 | Anticipare function values normali verso framework web; catture safe; non duplicare parallel closures |
| Iterazione | Staged | Contratto public Array/Map e for-in, ordinato e verificato, collezioni ergonomiche |
| Builder | Value semantics, COW ammesso se equivalente | Builder localmente affine e bounded, costruzione efficiente; eliminare copie misurate |
| Interfacce | Nessun general trait solver | Conformità esplicita a interfaccia statica, no blanket o ricorsione |
| JSON | Opaque Value, codec typed planned | Codec verificati per nominali, enum, option; schema canonico, prerequisito API/DB |
| Web | M4.3, M4.4, M6.3 | Route/DTO/errori/contratti completi, real-time, lifecycle, auth |
| SQL | M5.5, X3.2, X3.5 | Snapshot schema e query binding, migrazione controllata, client reali e transazioni |
| Contratti API e SDK | OpenAPI/proto optional research | Feature indipendente portabile, diff contrattuale, generazione type-safe TS/Swift/Kotlin/Python |
| Runtime | P1–P8, ext 35–39 | Integrazione di I/O e richieste reali; non rinumerare, non saltare gate |
| Deploy | M4.5, M7.1 | Direct binary policy, health/shutdown, release riproducibile, Linux arm64 e cross kit |
| Agent | M5.2, X2 | Schema/API/SQL impact + affected tests, semantic checks prima dei refactor |
| Package | M3.6 locale, M6 official | Registry autenticato e consumi verificabili quando owner autorizza |

## Riferimenti di autorità

- Root AGENTS.md, docs/extensions/AGENTS-ADDENDUM.md, docs/implementation/multicore/AGENTS.md.
- docs/00-decisions.md, 01-language.md, 02-types-and-checks.md, 05-effects-concurrency.md, 06-toolchain-packages.md, 07-agent-engine.md, 09-stdlib.md, 10-ecosystem.md, 11-testing-benchmarks.md, 12-roadmap.md, 13-security-release.md, 16-grammar.md, 17-library-api.md, 19-implementation-plan.md.
- docs/extensions/19–25 e 27–39, soprattutto 30/31/33/35/36/37/38/39.
- ADR 0019/0028/0030/0031/0042/0046/0054/0057/0058/0059/0060/0061/0062/0063/0064.
- Source crate inventory e `STATUS.md`, `docs/implementation/multicore/STATUS.md`; commit citato nel README.

Non copiare i vecchi documenti dentro il repository: le decisioni approvate si integrano con patch minimali e riferimenti incrociati.
