# Piano di esecuzione: 25 ticket BE

## Ordine di lavoro

Le dipendenze M/P/X sono predicati di gate esistente, non numeri da saltare. Quando il BE estende direttamente una milestone (per esempio codec di M5.5 o web di M6.3), base significa il prerequisito contrattuale/implementativo specifico; non aspettare la chiusura dell'intera milestone se BE è precisamente il lavoro che la completa. Assegnare con il principale un'unica implementazione, non due feature concorrenti. Verificare l'owner della base: il principale sta lavorando su milestone originali. Gli ID BE sono proposte additive e restano distinti dal ledger ufficiale. Tutti i ticket BE indicati nel grafo sono da implementare integralmente, compatibilmente con ADR e lease.

| ID | Titolo | Prerequisiti BE | Area principale | Output verificabile |
|---|---|---|---|---|
| BE-01 | ServiceContract + OpenAPI + SDK TS | nessuno | nuova libreria, CLI con lease | contract file -> client TS realmente testato |
| BE-02 | API diff semantico | 01 | libreria contratti | compat checker old-client/new-server |
| BE-03 | Iterazione e collezioni | nessuno | core con lease | native for-in e collection API |
| BE-04 | Builder affini | 03 | core/runtime con lease | native bounded builders con cleanup |
| BE-06 | First-class functions e closure | nessuno | core/runtime con lease | sync/async closures reali |
| BE-07 | Interfacce statiche | 06 | core con lease | nominal conformity + static dispatch |
| BE-05 | Ergonomia/error context | 03,06,07 | core con lease | destructuring, update, format, G026 |
| BE-08 | Codec tipizzati | 01 | core/runtime con lease | Profilo ServiceContract v1 e round-trip con SDK TypeScript generato ([D209](../../adr/0173-service-contract-json-codecs.md)) |
| BE-10 | Framework HTTP | 01,06,07,08 | pacchetto web + ABI lease | service REST compilato realmente |
| BE-09 | Export API dal compilatore | 01,02,08,10 | semantic/CLI lease | codice Scatto -> contratto -> SDK |
| BE-11 | Typed SQL, DB e migrazioni | 07,08 | pacchetto/semantic lease | SQLite, PostgreSQL e Redis reali |
| BE-12 | Auth & authorization | 10,11 | pacchetto auth | OIDC e session app funzionante |
| BE-13 | Streaming, upload, realtime | 07,10,12 | pacchetti ws/storage | native SSE/WS/upload/download |
| BE-14 | Jobs/outbox | 08,11 | pacchetto jobs | persist/recovery e worker bounded |
| BE-15 | Runtime ops e deployment | 10,11,13,14 | pacchetti, runtime/CI lease | lifecycle, stats, deploy |
| BE-16 | SDK Swift/Kotlin/Python | 01,02 | libreria contratti | client compilati e testati |
| BE-17 | Dev, coverage, profiler, LSP | 09,15 | tooling con lease | CLI e debug/source tools reali |
| BE-18 | Registry e public release | 15,17 | package/CI, owner | authenticated registry e signed artifact |
| BE-19 | Linux ARM64/cross target | nessuno | linker/release/CI con lease | conformance sulle due architetture |
| BE-21 | Decimal/money | 08,11 | pacchetto pure/native | decimal checked e DB codec |
| BE-22 | Cache | 07,11 | pacchetto | bounded memory/Redis cache |
| BE-23 | Mail | 10,08 | pacchetto | SMTP reale con test loopback |
| BE-24 | Server-side templating | 07,10,12,13 | pacchetto | template validated e HTML server |
| BE-25 | RPC typed HTTP | 09,10 | pacchetto | due servizi nativi interoperabili |
| BE-20 | Reference app e benchmark | 01–19,21–25 | fixtures/benches/CI lease | gate di produzione end-to-end |

## Primo sprint del nuovo agente

1. Inspect HEAD, stato e ownership. Proporre ADR per BE-01 usando contratti allegati come bozza esatta; assicurarsi che namespace CLI non collida con X2.2.
2. Implementare libreria contratti completa nel branch nuovo; schema, parser bounded, canonical model, semantic validation, OpenAPI e codegen TS, real local fixture. Non aggiungere una route Scatto fittizia. Test unitari e generator golden.
3. Integrare CLI e command registry con patch piccola e lease concordata; full tests e test TypeScript. Solo dopo merge/review/owner approval si può riportare BE-01 verificato.
4. BE-02 e BE-16 sono lavoro separabile, sfruttano il modello portabile. Possono essere assegnati al secondo agente anche mentre principale lavora su runtime/GC/compiler.
5. Quando lease linguistica disponibile, richiedere implementazione BE-03/06/07 (ordine coordinato), poi BE-04/05/08. Non dare priorità a tutta l'ergonomia se impedisce M4.3: i ticket core sono assegnati in porzioni indivisibili, mai due agenti editano interfacce overlapping.
6. Dopo M4.3/4.4, M5.1/5.5, M6.1/2/3 e X3.1/2/5 verificati, integrare BE-10/11. BE-09 esporta contract dai handler reali; BE-12–15 e pacchetti completano app.
7. BE-19 può procedere indipendentemente se principale concede lease linker/release/CI.
8. Mai aprire un ticket più grande del contratto definito senza owner ADR. Se un ticket è in coda per dipendenza non soddisfatta, scegliere altro ready; niente implementazioni parziali.

## Ownership e dipendenze machine-readable

tickets.json contiene tutti 25 ticket, i BE prerequisites, gate esterni e ownership. Le colonne external_gates sono baseline minima; verificare gli ADR effettivi per exact stage. Un "gate verificato" significa prove/test, non che il nome compare in README.

## Checkpoint di integrazione

- C1 portable contracts: BE-01/02 (SDK TS, diff), toolchain senza runtime changes.
- C2 usable language: BE-03–08 reviewata, stable subset, niente regressioni.
- C3 backend application: BE-10/09/11, contratti da codice, DB, service nativo.
- C4 production services: BE-12–15, P2–P8, pacchetti BE-21–25, app funzionante.
- C5 ecosystem: BE-16/17/18/19, install/distribution/dev.
- C6 competitive evidence: BE-20, tutte acceptance, report di misure; owner decide release.

Non usare version number di Scatto finché principale non aggiorna M/feature gate e integra il track. Nessun commit automatico su main.
