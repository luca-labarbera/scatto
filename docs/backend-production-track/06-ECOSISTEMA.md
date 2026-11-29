# Pacchetti applicativi e verticali complete

Ogni pacchetto segue docs/10-ecosystem.md: API tipizzata, lock, effects/ownership, prebuilt native adapters con target/ABI e notices, test positivi/negativi, no dipendenze obbligatorie per il compiler, no package vuoti. I nomi scatto-labs sono namespace concettuali finché registry/owner lo consentono. Il ruolo del crate Rust è adapter trusted; non rendere Cargo requisito dei consumatori.

## BE-14 — Jobs ed eventi affidabili

Ampliare M6.4 jobs e M7 queue come una feature applicativa reale sopra BE-11 e P runtime verificato.
- JobSpec con idempotency key, payload tipizzato/versionato, scheduled monotonic/wall time espliciti, max attempts, backoff policy, timeout. Persisted state Pending/Running/Completed/Failed/Cancelled con lease expiration e identificatore tentativo. No task detached.
- Worker service con bounded concurrency, leases, shutdown drain/release; retry solo per policy esplicita, non ripetere side effects non idempotenti in automatico.
- Outbox transazionale nello stesso DB della business mutation; dispatcher transactional claiming e acknowledgement, gestione duplicate consumer con key persistente, dead-letter e recovery esplicita. Semantica at-least-once con dedup, non exactly-once universale.
- Pub/sub locale e notification events tipizzati; event version e schema compatibility. NATS/AMQP/MQTT adapters sono feature autonome future, no catalogo vuoto o "supporto" inventato.
- Comandi/list/inspect/retry/cancel con operator authorization e audit; nessuna retry massiva automatica.

Gate: due worker con database locale reale, crash/restart, lease expiry, duplicate idempotency key, simulated failure dopo commit prima ack, retry exhausted, cancellation/cleanup, ordering dove dichiarato, shutdown senza perdita di job, consumer schema mismatch. Benchmark queue saturation e CPU idle.

## BE-21 — Decimal e soldi

Libreria pure Scatto se possibile; native adapter audited se necessario. Decimal nominale con significand signed i128 interno, valore assoluto <= 10^38-1, scale esplicita 0..18, checked conversion e overflow; backing non pubblico. Add/subtract, multiply/divide con scale risultato esplicita e rounding, compare, abs, parse/format. Eseguire gli intermedi con aritmetica checked sufficientemente larga da non causare overflow spurio per un risultato rappresentabile. Currency come tipo ISO code con regole esplicite; Money coppia currency+amount, operazioni tra valute differenti rifiutate. Rounding mode dichiarato: half-even, down/toward-zero; niente Float. String parsing/formatting deterministic, JSON wire decimal string, conversioni SQL Decimal validate e schema supportato. Nessun cambio implicit FX.

Gate: rounding tie positivo/negativo, max/min overflow, unit/scale mismatch, zero, negative zero canonical, property test exact arithmetic e round-trip DB/JSON. Ratificare backing type e cap dell'ADR prima del codice; implementare integralmente il contratto.

## BE-22 — Cache applicativa

scatto-labs/cache: memory cache bounded con TTL monotonic, LRU deterministico o policy esplicita, max bytes, stats; adapter Redis (BE-11) con API comune via BE-07. Cache typed key/value, codec versionato, get miss vs error distinti, set/delete/invalidate, single-flight bounded per key se concorrenza supportata. Per BE-22 implementare in-memory e Redis completi, no fake store Redis.
Gate: eviction, expiration con test clock esplicito, wrong schema/version miss o error documentato, deterministic key, concurrency stampede, backend unavailable, limits, cancellation e metriche.

## BE-23 — Email

scatto-labs/mail: composizione Message tipizzata (from/to/subject/text/html/attachment bounded) e adapter SMTP su TLS autenticata, esplicito config/secret handling. Header/mail address validazione, no arbitrary control characters, typed DeliveryError e retry policy idempotency-documentata (SMTP non prova exactly-once). Template HTML escaped da BE-24 opzionale via explicit input. Non inviare a destinatari reali in test: server SMTP locale cattura messaggio, verifica MIME/Unicode, timeout e attachment cap. Test fixture locale reale, no setup provider nascosto.

## BE-24 — Server-side rendering

scatto-labs/templating: HTML template compilato/validato contro record DTO, escaping per testo e attributi; inclusioni locali bounded, layout e loop, errori su missing field/type. Nessun eval, raw HTML di default vietato, se serve trusted_html deve essere tipo e API esplicita approvata. Rendering response body via stream BE-13 oppure string bounded. Static asset serving con content type e directory esplicitamente autorizzata, immutable cache/version hash. Non un framework JS o browser engine.
Gate: output golden HTML e unicode, escaping contestuale e negative fixtures, missing fields, include cycle/depth limit, public/private distinction, render page reale servita da BE-10 e form handling auth/CSRF.

## BE-25 — RPC classico tra servizi

scatto-labs/rpc sopra ServiceContract/BE-09 e HTTP, typed client/server generated, request ID, error mapping, cancellation, deadlines, retry solo per operation idempotente, protocol version. Transport HTTP JSON esplicito, nessun custom binary protocol. Protobuf/gRPC è feature distinta future, non mascherarlo con HTTP JSON. Schema diff e compatibility support.
Gate: due binari Scatto reali locali e un client generated TS, typed response/error, cancellation, timeout, mismatch version, no hidden network, bounded requests, restart, no retry implicito.

## Ecosistema già pianificato da integrare

M6.1 config/cli/testkit: typed config layers defaults/file/env/CLI in ordine documentato, secret redaction, bounded parsing e test clock/random espliciti. M6.2 net/html/sqlite; M6.3 web/postgres/redis; M6.4 ai/mcp/jobs/crawl: riutilizzare e non aprire implementazioni duplicate. Questo track non altera scope autorizzato degli adapter o strumenti MCP.

## Progetto di riferimento BE-20

Workspace Team API:
- Users/teams/projects/tasks con membership typed, permessi e transazioni SQL.
- REST CRUD con error variants, pagination cursor, OpenAPI derivata dal codice; client Expo/React generato da contract.
- Login OIDC locale per test, sessione, authorization.
- Upload/download file di progetto, checksum.
- SSE/WebSocket aggiornamento task, job persistito per elaborazione attachment, outbox e retry.
- Cache opzionale Redis, metriche e health, lifecycle e deploy senza Cargo.
- Mail di notifica e rendering pagina HTML (BE-23/24); decimal/budget esempio di dominio (BE-21).
- Test non finti: actual service, client e database locali; UI client può essere minimale ma funzionante.

Organizzare l'esempio come un'app reale mantenuta con la stessa compatibilità toolchain; nessun secret committato. Consegna user-facing README, contratto, fixture, release locale riproducibile, benchmark equivalente Rust/Go.
