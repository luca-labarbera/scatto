# Web, database e runtime — feature di produzione

Principio: nessun adapter finto, no networking concorrente simulato sopra timer. Ogni funzione esposta usa un adapter reale, con errori, limiti, cancellazione e cleanup verificati. I prerequisiti M/P restano responsabilità primaria del principale; l'agente backend realizza integrazione e package solo quando quei gate risultano chiusi.

## BE-10 — HTTP service framework

Prerequisiti M4.3, M4.4, M6.3, BE-06 e BE-08; gate native adapters X3.1 per wrapper prebuilt. Estensione completa di scatto-labs/web sulla base di std.http, non nuovo HTTP core. Perimetro: REST JSON HTTP/1.1 e HTTP/2 soltanto per protocolli realmente conformi già ratificati; al termine HTTP/1.1 obbligatorio, HTTP/2 è feature separata nel catalogo futuro se non già supportato dalla base.

### Contratto pubblico (da ratificare in ADR)

- ServerConfig: bind address/port, max connections, max in-flight, header/body caps, idle e request deadline, graceful shutdown deadline. Default loopback in sviluppo; bind pubblico esplicito. Listener affine e lifecycle controlled. start/run/stop/await_shutdown, errori Listen/Denied/Limit/Timeout/Cancelled/Protocol/IO.
- Stato applicativo ordinario immutabile/passato esplicitamente; servizi/pool solo attraverso opaque lease e ownership verificata. Handler async con typed request/context e response ADT; middleware ordine dichiarato, no dynamic reflection, dispatch preciso e closed effect set.
- Route GET/POST/PUT/PATCH/DELETE e path-scoped typed parameters, query, JSON body e headers; validazione con limite errore path; routing conflict reject prima di ascoltare. 404, 405 con Allow, 400 malformed, 413 size, 415 media, 422 type validation, stato errore applicativo dichiarato. No concatenazioni URL non validate.
- Registrazione route dichiarativa con op ID stabile e metadata type-checked; nel profilo exportable la route table è statica, ma handler può invocare logica applicativa normale. BE-09 estrae esattamente tale tabella nel semantic engine.
- Error response centralizzata, safe public message, correlation ID; stack/internal details solo log redatto. Nessun secret nel body/log.
- Middleware auth, tracing, CORS allowlist configurata, rate limiting e access logs. Auth obbligatoria dove esplicitamente dichiarata; autenticazione non definita automaticamente da effetti. Sessione, cookie e OIDC da BE-12.
- TLS verificata per client e supporto deployment dietro reverse proxy TLS esplicito; trusted proxy policy con forwarded headers solo da proxy configurati. No TLS custom e nessuna impostazione unsafe pubblica. HTTP server TLS diretto solo se base M4.3 lo ratifica come feature.

### Reactor e sicurezza operativa

Non duplicare P scheduler. Native reactor e adapter usando completions ID/generation e copied buffers, mai puntatori GC su thread nativi. Bounded pool/thread/queue; wake/cancel non perduti, backpressure senza spin, memoria e admission separati. Scope cleanup prima della risposta/cancel e shutdown. Scatto-labs/web deve supportare traffico concorrente in modalità N=1 se M4.3 lo prova; N>1 solo quando P3/P4/P7 completati. Niente thread per richiesta, task detached, risposte perse o silent fallback.

Gate: HTTP loopback via native Scatto binary; N concurrent clients entro cap, overload con typed error/503, malformed requests normative, handler error, middleware ordering, route conflict, percent encoding, auth hook, connection close, cancellation/disconnect, timeout, shutdown draining, resource cleanup, stable route metadata. Native TLS locale con CA di fixture verificata quando supportata, no Internet. Benchmarks W5 estesi con p99, RSS, latency distribution e no leaked in-flight. Autorità per M4.3: docs/09/17, ext/31, ext/38.

## BE-11 — Database, SQL binding, transazioni e migrazioni

Integra M5.5, M6.2, M6.3, X3.2, X3.5. Feature completa per SQLite e PostgreSQL driver; Redis client typed per cache/queue nel perimetro ufficiale. Non creare un secondo std.sql.

### Schema e query a tempo di compilazione

- Snapshot schema esplicito, versionato e hashato, con engine/dialect/version, table/columns, type/nullability, keys, relations e constraints rilevanti. Command esplicito di introspection su DB autorizzato; check/build offline consumano soltanto snapshot locale firmato/hashato e lock verificati. Nessun secret, DSN, query data nei file schema.
- Query come file .sql o string literal costante, identificata stabilmente. SQL driver-specific, prepared parameters obbligatori per dati runtime, no interpolazione SQL arbitraria. Definire il subset statico preciso: SELECT projection/where/join, INSERT/UPDATE/DELETE parametrizzati, RETURNING dove dialect lo supporta. Syntax, column names, arity, param/types e output record derivati e verificati. Nullability conservativa: outer join/expression nullable se non provata, mai assumere NotNull da metadata privo di prova.
- Snapshot analyzer con parser audited, dialect-specific type checking; fixture validation mediante database engine reale. SQL dinamico rimane API esplicita con row runtime validation, non viene trattato come staticamente provato. Non accettare static query non supportata come successo.
- Bind file/schema/hash -> generated typed query declaration, enforce type/nominal e Option mapping; decoder bounded, cardinality one/optional/many con errori NotFound/Multiple/Decode. Invalidate cache e API impact quando schema/query cambia; local deterministic extraction no network.

### Runtime contract

Connessione SQLite affine e single owner, bounded native queue. PostgreSQL pool opaque, lease esclusiva, prepared statements, TLS verificata, deadlines, cancellation e rollback su errore/cancel. Pub API Session/Transaction acquisizione e consuming commit/rollback; using rollback automatico secondo contratto resource-safe. Se non validato across await, non esporre sessione attraverso await. Assicurare runtime resource policies P7 compiute per handle sospesi. Connection pooling bounded; explicit max connections/waiters, no pool exhaustion deadlock.

Redis: typed get/set/delete con TTL e bounds, compare/version update atomico tramite funzionalità standard verificata, no concatenazione comandi non tipizzati; outcome timeout/denied/disconnected/invalid value. Redis non garantisce delivery exactly-once.

### Migrazioni

scatto db (comando proposto) schema/check/plan/apply con output deterministico; plan read-only, apply solo autorizzato esplicitamente contro DB selezionato. File numerati immutabili, SHA-256 ledger, lock/mutual exclusion, transazione ove supportata, rollback in caso di failure, esito preciso per DDL non transazionale. Non applicare automaticamente migrazioni durante app start; cambi distruttivi evidenziati e confermati dall'operatore. Fixture locale e backup/restore verificabile per test.

Gate: native integration su SQLite file temporaneo e PostgreSQL reale locale (no Docker obbligatorio); Redis reale locale. Migration from empty e version upgrade, failed transaction rollback, statement binding, stale snapshot, wrong type/NULL/unknown field, joins nullable, constraint error, pool saturation, cancellation, shutdown, safe error messages; old/new query hash; benchmark W5 e pool/throughput. SQL statici non pubblicabili senza schema lock verificato.

## BE-12 — Authentication & authorization

Pacchetto scatto-labs/auth sopra web, database, crittografia e config. Implementare intero perimetro session auth e OIDC authorization code con PKCE per browser/app, via librerie mature e protocolli standard; nessun algoritmo crittografico inventato. Pin e test provider indipendenti.

- Principal nominale, claims tipizzati, Roles/Permissions, policy esplicita per operation, server-side authority (mai affidarsi a client claim non verificati), typed Unauthorized vs Forbidden.
- Session server-side con secure random ID, storage e TTL, rotazione al login, invalidazione logout; cookie HttpOnly/Secure/SameSite con policy configurabile e CSRF protection per mutazioni cookie-auth. OIDC issuer/client/audience espliciti, state/nonce/PKCE, discovery/JWK validation e key rotation tramite provider affidabile, error handling; test fixture IdP locale con validazione reale.
- Access-token bearer verificato secondo policy issuer/audience/expiry/signature, token non esposto in telemetry; modal app Expo usa browser/OIDC flow standard, generated client riceve token esplicito. Non conservare secret nel repository, non loggare credential.
- Password auth fuori dal perimetro OIDC/sessione iniziale; è una nuova feature completa nel catalogo futuro, non endpoint password mock.

Gate: login callback completo con IdP locale, token valid/expired/wrong audience, redaction, protected route 401/403/success, logout/revocation session, role changes, cookie & CSRF tests e cancellation/cleanup; nessuna sessione admin di default. Test normale di autenticazione e autorizzazione, revisione security prima di release pubblica.

## BE-13 — Realtime e trasferimento dati

Feature completa WebSocket, SSE con Event ID e bounded replay, upload/download streaming multipart e byte streaming. Estendere pacchetti ws/storage già previsti. Client e server reali.

- Risorse connection/stream affini; close reason e heartbeat, handshake validato, message byte/time limits, backpressure, max in-flight, explicit close/cancel; stream Reader/Writer typed via interfaccia BE-07, chunk size bounded, no obbligo di copiare tutto il body in heap.
- SSE: event id monotonic per topic, reconnect esplicito e finestra replay limitata; gap dichiarato, non promettere storico illimitato. Auth policy anche su stream.
- Upload: metadata, max request/file/chunk, upload a destinazione autorizzata mediante storage, cleanup incompleto su errore/cancel, nome logico safe; niente esecuzione o path derivato da input senza policy.
- Storage adapter usa filesystem o object storage ufficiale verificato, limit/checksum/permissions. Download range solo se supportato col contratto appropriato; MIME e status espliciti.

Gate: local client/server Scatto reali, slow consumer, disconnessione, reconnect, replay gap, over-limit, checksum mismatch, resource leak e cancellation, file parziale rimosso, upload round-trip. Memoria bounded su file grande; throughput e p95/p99 misurati. Documentare differenza tra WebSocket e SSE e supporto reale degli SDK (SDK BE-01 è HTTP JSON, realtime è una API/feature separata, niente claims impliciti).
