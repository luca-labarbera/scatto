# Contratti API e SDK — prima feature indipendente

## BE-01 — ServiceContract v1, OpenAPI e client TypeScript

**Iniziare qui.** Deliverable autonomo: un contratto esplicito può descrivere anche un servizio esistente non scritto in Scatto e produrre un SDK verificato. Non dipende da P2/P3, native HTTP o generazione da HIR. Non è un mock del compilatore. La successiva estrazione da codice Scatto è BE-09, distinta e completa.

### Entrata e uscita

Comandi proposti (integrare con dispatch Clap, command metadata e convenzioni CLI attuali):
- scatto contract validate <file> [--json]
- scatto contract openapi <file> --out <file>
- scatto contract generate <file> --language typescript --out <directory>

File locale UTF-8, parser JSON con rifiuto duplicate keys prima della deserializzazione, schema in contracts/contract-v1.schema.json. SemVer verificato dal parser SemVer, il regex è solo controllo grammaticale. Error envelope versione 1 (schema_version, success, diagnostics con code, message, pointer), pointer RFC 6901, diagnosi ordinate, exit 0/1/2/70 secondo docs/06; JSON stdout, umani stderr. Nessun network o accesso fuori input/output esplicitamente richiesti. Output atomico, non sovrascrivere file non generati; manifest generato con hash per ogni file, check stale; niente timestamp/percorsi assoluti nei contenuti. Generazione deterministica, stable sorting e identità canonica. SHA-256 del modello canonico, non del whitespace JSON originale: UTF-8 JSON compatto, chiavi oggetti ordinate lessicograficamente, types/operations ordinati per name/id, fields/variants per name/tag, parameters per location/name, responses per status; non cambiare ordine di array quando semantico. Schema emit senza orari/generator environment.

API libreria candidata scatto-contracts: parse_and_validate, canonical_json, contract_hash, emit_openapi, emit_typescript. Tutte pure (lettura/scrittura appartengono al CLI). Schema v1 parte del prodotto, non forme non definite. Pin dipendenze dopo review e lock.

### Modello v1

Il JSON Schema allegato definisce la forma grammaticale. La validazione semantica completa aggiunge:
- Service id, version SemVer, operations con ID unico e stabile, HTTP methods GET/POST/PUT/PATCH/DELETE, path assoluto template, parametri path/query tipizzati, body JSON opzionale, risposte status -> tipo o assenza body. Status distinti, almeno un 2xx; 204 e 304 senza body; status 200–599. Ogni errore atteso dichiarato esplicitamente. Non inventare codici.
- Segmento path statico oppure parametro intero tra graffe. No wildcard o pattern arbitrario. Segmenti letterali solo unreserved ASCII; parametro occupa segmento intero. / è ammesso, altrimenti segmenti non vuoti, nessuno . o .., niente slash finale. Per stesso method, route sovrapposte ammesse solo se una ha numero di segmenti letterali strettamente maggiore (priorità statica); parità con intersezione = collisione. Equivalenti sempre rifiutati. Ogni path parameter dichiarato, unico e required; query parameter unico. Parametri scalari string/bool/i32/i64 o riferimento ad alias scalare ammesso. GET non ha body.
- Tipi bool/string/i32/i64/f64/bytes, array, map a chiave String, option (null rappresenta None), reference a tipo nominato, record, tagged enum, scalar nominale. Nessun Task, resource, funzione o Any. Nomi wire e code identifiers mapping univoco/escaping; collisioni dopo conversione target = errore.
- Record: tutti i campi presenti, anche option=null. Enum tag stable string, payload presente solo con value. Rifiutare unknown enum tag. Grafo tipi aciclico in v1. Option<Option<T>> vietato perché il profilo null collasserebbe valori distinti; annidamenti in container ammessi. Nessun default implicito.
- Alias scalar: base string/i32/i64, constraints min_int/max_int (stringhe canoniche signed 64 bit, range del tipo base) oppure min_utf8_bytes/max_utf8_bytes per string; no combinazione tra domini, min <= max, constraint assente significa range base. Nominal scalar conserva identità (tipo branded TS e checked constructor); il decoder verifica anche refinement. I nomi wire sono identificatori ASCII come nello schema, collisioni con nomi riservati target gestite tramite mapping deterministico o errore. Campi/operazioni/reference univoci; risolvere refs e rifiutare cicli, depth oltre limite. Un solo modello per service. No source text/secret/env; metadata descrittivi non diventano codice.
- Limiti: documento 1 MiB, max 256 tipi, 256 operations, 128 fields/variants, profondità 32, 16 parametri/op, 32 responses/op. Payload client predefinito max 4 MiB e profondità 32; range documentato e bounded. Cap proposti, non attuali parametri runtime.

### Wire semantics cross-language

- i32 JSON number intero, range esatto; i64/Int JSON **stringa decimale canonica** (zero, segno meno solo se nonzero, no leading zero, range signed 64 bit). TypeScript pubblico bigint, encode/decode verificati. Swift Int64, Kotlin Long, Python int nei rispettivi ticket; mai conversion through double.
- f64 finite number; NaN/Infinity -> errore. Bool/string senza coercizione. Bytes Base64 standard con padding verificato.
- Array/Map limitati da byte/nodes; map chiavi stringa, encoding deterministico, duplicate JSON keys rifiutate. Request strict exact fields salvo option/null; response decoder ignora solo campi nuovi sconosciuti, ma valida tutti i campi noti/required. Enum sconosciuto -> errore tipizzato.
- Path/query percent encoding via libreria standard. Parametro query opzionale assente si omette.

L'applicazione Scatto usa `json.encode_service<T>`,
`json.decode_service_request<T>` e `json.decode_service_response<T>` sui propri
DTO pubblici. I tipi devono corrispondere al contratto dell'operazione.
Il test usa l'SDK generato con il trasporto Fetch iniettato e un binario Scatto
nativo. [ADR 0173](../../adr/0173-service-contract-json-codecs.md)

### OpenAPI e SDK TypeScript

Output OpenAPI 3.1.0, schemas component canoniche con range numerico documentato (i64 string con pattern + range checked nel decoder), JSON media type, status/body, operationId e optional auth scheme metadata. Nessuna endpoint inventata.

SDK TypeScript con trasporto esplicito (Fetch compatibile e iniettabile), base URL fornita dall'utente, request options con AbortSignal; nessun lookup automatico di credenziali. Tipi, union discriminata, client method per operation, serializer e validator runtime. Result discriminato per ogni HTTP status dichiarato; errori Transport/Cancelled/Timeout/Decode/UnexpectedStatus/Limit distinti; non lanciare per 4xx/5xx normali. Non-JSON body, limite dimensione, malformed JSON, tipo inatteso -> errore esplicito. Timeout default 30 s configurabile 1–300000 ms, payload cap default 4 MiB configurabile 1–64 MiB, check Content-Length quando presente e cap durante lettura; AbortSignal combinato con timeout, causa di cancel distinta. No retry implicito su mutazione. security public/bearer: Bearer solo parametro esplicito, errore se mancante per operation protetta, mai loggato; 401/403 dichiarati se previsti dal servizio. I generatori non fanno login o refresh implicito.

Gate BE-01:
1. Schema validato, positive e negative (duplicate refs, path collision, ID collision, undefined ref, cycle, enum payload, non-finite, oversized schema).
2. Due generazioni identiche byte per byte, validazione OpenAPI e path collision detection.
3. TypeScript strict typecheck, runtime test su fixture HTTP locale 200/201/204, 400/404/422/500, unknown status, abort, timeout, invalid payload, Int64 estremi. Fixture server reale loopback; no token reali.
4. Test CLI stdout/exit, output atomic/no unintended overwrite, local root scope, reproducible compiler build. Generated code indica origine contract-file esplicita.
5. Documentation e discovery reali, licenze/lock, full workspace tests. Solo allora BE-01 completo.

## BE-02 — Compatibilità dei contratti

Feature autonoma dopo BE-01. scatto contract diff <old> <new> --json produce changes[] con schema_version, old/new semantic hash, operation ID, pointer, categoria backward_compatible/breaking/review_required e motivazione. Convenzione: vecchio client contro nuovo server; no promessa di compatibilità di business.

Regole:
- Rimozione operation, modifica route/method, required input aggiunto, input ristretto, status rimosso, response required field rimosso, nuova variante enum output non gestita, cambio wire encoding -> breaking.
- Endpoint nuovo, query input opzionale nuovo, output field nuovo compatibile col decoder tollerante -> additive.
- Forma non provabile, semantica auth non comparabile -> review_required. Nessuna auto-approvazione.
- Opzione --strict: exit 1 su breaking o review_required; default report-only exit 0 su input valido.

Invarianza a ordine JSON, golden diff, test SDK vecchio contro fixture server nuovo additive/breaking, schema completo, CLI. Diff non legge rete/DB né modifica file.

## BE-09 — Contratto derivato da codice Scatto

Prerequisiti BE-01/02/08/10, snapshot M5.2. scatto contract export --from-project --json e scatto contract check <expected>. Semantic engine esistente sole source of truth: route registration declarativa verificata (BE-10), firma handler, DTO, status/error ADT, effects/permission facts diventano modello portabile. Nessuna esecuzione, reflection, regex scan o schema duplicato. Rifiutare route dinamica non derivabile nel profilo contract-bound. Contratto stale o type/schema mismatch = diagnostic esatta. Check blocca artifact API quando incompatibile, non modifica file.

Aggiungere a impact/test planning grafo DTO -> endpoint -> schema -> SDK (e SQL in BE-11); query revision-bound, visibility e output bounded; CLI/MCP read-only parità per tool approvati. Safe fixes solo proposte verificabili, niente apply automatico.

Gate: app Scatto realmente compilata, OpenAPI uguale a route handler, round-trip e client generato contro server Scatto, drift dopo cambio DTO, ref revision mismatch, collisione schema, no hidden route. Generazione nel release pipeline.

## BE-16 — SDK Swift, Kotlin e Python

Tre generatori target, ognuno completo sul modello BE-01. API pubblica: request/response, tutti status, enum/tag/Option/Bytes/Int64, parsing bounded e typed error, trasporto/cancel/timeout espliciti, file manifest e golden. Reuse normalized IR, non tre parser.

- Swift: compilazione/test con toolchain target dichiarata, URLSession o protocol iniettato, async/await, Int64 verificato.
- Kotlin: sealed result, Long verificato, HTTP transport scelto e pinned, coroutine cancellation verificata.
- Python: dataclass/typing discriminata, int vincolato al range, client e validator runtime, ambiente test locked.
- Stessa fixture cross-language, API additive/breaking diff, Expo resta sul TS. Nessuna dipendenza da questi toolchain per consumer che non genera quel target. Supporto target solo quando compilazione e runtime test cliente provati.
