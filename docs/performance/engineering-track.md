# SCATTO — Performance Engineering Track

**Revisione:** 1.0 — 29 novembre 2026  
**Repository:** [luca-labarbera/scatto](https://github.com/luca-labarbera/scatto)  
**Baseline:** `main`, commit `607209ca7c21b542adff2b8a63cc458eafdd33fa` — M5.2 safe fix proposals e affected test plans.  
**Destinatario:** agente ottimizzatore, già impegnato nell'eliminazione delle copie ripetute di Array e Map.

## 1. Mandato e obiettivo

Rendere Scatto competitivo con Go e Rust nei workload backend, elaborazione dati, servizi concorrenti e compilazione nativa. **Massimizzare il lavoro utile per secondo e minimizzare latenza, memoria e allocazioni, senza cambiare la semantica del linguaggio per vincere i benchmark.**

Conservare Cranelift AOT come backend predefinito. Sfruttare Rust per la maggioranza delle ottimizzazioni. Se una libreria C/C++ specializzata dimostra un vantaggio end-to-end e supera i gate ABI, adottarla. Utilizzare Assembly solo per kernel selezionati dopo il confronto con Rust e intrinsics.

Questo documento è un piano di implementazione additivo. Non sostituisce M/P/X/B né l'addendum multicore. Le decisioni LOCKED, gli ADR approvati e AGENTS.md hanno priorità. I ticket OPT sono identificatori nuovi, non milestone già implementate. Il piano non autorizza cambi di semantica/ABI o pubblicazione senza il normale processo di review.

### Non negoziabile

- Nessuno stub, fake fast path, mock nel runtime distribuito, TODO che nasconde funzionalità promesse o claim di supporto non provato.
- Una feature è completa solo se il suo perimetro è interamente implementato, misurato, testato e integrato. Se il prerequisito manca, scegliere un altro ticket pronto; non fornire un'implementazione fittizia.
- I candidati di libreria sono **alternative da valutare**, non una lista di dipendenze da installare tutte. La selezione provata di una soluzione è parte del ticket.
- Un'ottimizzazione che non migliora il risultato rispetto al riferimento non viene fusa come miglioramento: consegnare evidenza negativa e adottare la soluzione migliore disponibile. Non registrare un candidato scartato come implementazione.
- Nessun indebolimento di GC, verifica MIR, bounds/overflow, ownership, effects, policy, limiti o validazione di input per ottenere numeri più alti.
- Include test positivi/negativi e, per modifica a memoria/concorrenza, reviewer dedicato ai contratti di sicurezza e test native reali.

## 2. Baseline verificata e lavoro già esistente

La review ha letto codice, documenti e report del commit indicato. Non sono stati eseguiti nuovi benchmark o test per redigere questo piano; i numeri riportati sono evidenza storica della repository, non previsioni.

### Problemi osservati in main

| Percorso | Evidenza nel codice | Implicazione |
|---|---|---|
| Array push/set | `crates/scatto-runtime/src/lib.rs`: scatto_rt_array_push, allocate_array, copy_array_data, scatto_rt_array_set | Alloca un nuovo oggetto e copia gli elementi esistenti. Append in sequenza O(n²) in byte copiati a stride fisso. |
| Map insert | Stesso file: scatto_rt_map_insert, map_rebuild_table | Cerca linearmente la chiave, alloca/copia le entry e ricostruisce la tabella. |
| Heap allocation | HeapState, HEAP, with_heap, alloc_raw | Mutex globale, HashMap degli oggetti, allocazione nativa per oggetto e accounting sotto lock. |
| GC | collect_locked | Azzera mark bit degli oggetti, enumera worker/task roots, visita worklist, sweep e deallocazione; reference STW nonmoving. |
| String/Bytes | validate_text_object, alloc_text, scatto_rt_string_len, scatto_rt_text_char_count, scatto_rt_text_from_utf8 | String viene validata anche su accesso; alcuni percorsi rivalidano UTF-8, copiano buffer o scandiscono ripetutamente. |
| Map hash | hash_bytes, hash_key, random_map_seed | Hash byte-per-byte, più eventuali validazioni text; conservare integrità ed equivalenza delle chiavi e protezione su input non fidato. |
| JSON | `crates/scatto-runtime/src/json.rs`: Parser, ParsedValue, parse_object, parse_number, build_document, DocumentBuilder | Parser a scansione byte, String/Vec/BTreeSet intermedi e clone chiavi; al termine misura/conta, materializza buffer temporanei e copia in documento flat GC. Potenziale risparmio algoritmico indipendente dalla libreria utilizzata. |
| Compilatore | scatto-mir lower/verify, scatto-cranelift backend, Salsa DB, scatto-cache | Misurare separatamente costi di check, codegen, linker, startup, cache hit; l'host language Rust non è un limite intrinseco all'esecuzione. |

Il fatto che questi percorsi siano ancora visibili in main **non implica** che l'agente ottimizzatore non li abbia già cambiati nel suo branch. Prima di intervenire, rileggere il suo diff e gli ADR in corso. OPT-01 continua il lavoro esistente, non lo ricrea.

### Stato roadmap rilevante

- M3.1/M3.2/M3.5: managed heap nonmoving, collezioni immutabili, JSON bounded, text e path baseline verificati.
- M4.2: verificato solo per lo structured surface N=1 (join2, try_join2, timeout); ABI runtime 0.20.0 nella milestone.
- M4.3: reactor I/O e network adapter pubblici non ancora dichiarati implementati.
- M4.5: packaging host interno macOS arm64 e Linux x86_64 verificato. Nessun nuovo target assunto.
- M5.2: ledger VERIFIED, otto strumenti MCP read-only. Semantic engine unico da preservare.
- P1 in corso; P2–P8 dipendono dal completamento dei gate multicore. MC04 impone cache locale worker in P6 salvo eccezione approvata; MC06 SIMD readiness; MC07 collector/store inventory. Non anticipare allocazione condivisa non sicura a P2.
- M7.2: optimizer e backend opzionali soggetti a beneficio misurato. LLVM non è requisito del core.

Documenti di riferimento: docs/02-types-and-checks.md, 03-compiler.md, 04-runtime-abi.md, 09-stdlib.md, 11-testing-benchmarks.md, 12-roadmap.md, 22-native-adapter-inventory.md; ADR 0016/0017/0028/0046/0053/0060; docs/extensions/24, 29, 32, 35–39. Il documento 39 governa precedenza dei gate multicore.

### Evidenze storiche utilizzabili come confronto, non come baseline fresca

| Workload | Mediana | Commit/condizione |
|---|---:|---|
| W0 Scatto cold build | 56,231 ms | e399b55, M4 Pro, full, 20 campioni |
| W0 Scatto warm build | 15,266 ms | stesso report |
| Rust compile comparabile W0 | 75,253 ms | 10 campioni |
| Go compile comparabile W0 | 97,706 ms | 10 campioni, p95 molto disperso |
| W4 data run | 28,972 ms | e399b55, 20 campioni; build esclusa |
| W4 GC-stress run | 455,307 ms | condizione di correttezza, non throughput normale |
| Allocazione managed String 5 byte | 28,825 ns | d005158, p1-runtime-fastpath, raccolta esclusa |
| Accesso String len 5 byte | 32,440 ns | stesso microbench, include lock e validazione |

Fonti locali: benches/raw/m3.5-full-baseline.{json,md}, m3.5-w4-baseline-full.{json,md}, p1-runtime-fastpath-microbench.md. Non estendere questi dati a tutte le applicazioni o ad altri target. Per ogni ticket misurare di nuovo il **commit precedente al cambiamento**, con sistemi e condizioni equivalenti.

## 3. Roadmap tecnica ordinata

| ID | Feature | Priorità | Dipendenza/ownership |
|---|---|---|---|
| OPT-00 | Baseline, profiling e benchmark di regressione | MASSIMA | Subito; harness esistente |
| OPT-01 | Array/Map, algoritmo e layout persistente | MASSIMA | Già in corso; stesso agente e coordinamento BE-03/04 |
| OPT-08 | JSON flat builder e confronto simdjson/sonic-rs | MASSIMA | Subito dopo baseline e lease sul runtime JSON |
| OPT-09 | UTF-8, String/Bytes, memchr e instrinsics | MASSIMA | Subito; lease sui text intrinsics |
| OPT-06 | Profilazione GC e fast path reference STW | MASSIMA | OPT-00, compatibile con P1/P2; approvazione runtime |
| OPT-03 | Lock contention e managed access | MASSIMA | P2/P3 root/epoch contracts, lease multicore |
| OPT-02 | Allocator worker-local e confronto mimalloc/jemalloc | MASSIMA | P2/P3/P4 e P5, implementazione P6 secondo MC04 |
| OPT-07 | Layout managed object, cache locality, metadata | MASSIMA | OPT-01/06, P2 invariant review |
| OPT-04 | Escape analysis e stack promotion | MASSIMA | MIR verifier, GC root/store inventory, lease compiler |
| OPT-05 | Buffer e temporary allocation elimination | MASSIMA | OPT-01/04/08/09 secondo operazione |
| OPT-10 | Hashing, key caching, table strategy | ALTA | OPT-01/09, map owner |
| OPT-11 | SIMD kernel per byte/array/numeric | ALTA | OPT-09; P5/P6 SIMD readiness, scalar reference |
| OPT-12 | Optimizer MIR, bounds, cost-aware inline | ALTA | OPT-04; compiler lease |
| OPT-13 | Tempo di compilazione e linking incrementale | ALTA | M2.3/M2.4/cache; no secondo semantic engine |
| OPT-14 | Compressione, checksum, archive throughput | ALTA | M3.6/M4.5; package/release owner |
| OPT-15 | Backend LLVM opzionale | ALTA | M7.2, OPT-12, ABI e equivalence tests |
| OPT-16 | Assembly kernel mirati | ALTA, condizionata a beneficio | OPT-11, confronto con intrinsics |
| OPT-17 | PGO per build ottimizzate | ALTA | OPT-15 o supporto provato backend effettivo |
| OPT-18 | Gate competitivo reale | MASSIMA, integrazione finale | Tutti ticket adottati e P/X/BE gate applicabili |

**Corsia di lavoro immediata:** OPT-00 + completamento OPT-01, poi OPT-08 e OPT-09; attività indipendenti su JSON/text/harness anche prima di N>1. Non aspettare il completamento multicore per ottimizzare puro lavoro CPU verificabile. Non toccare root protocol/scheduler in parallelo al principale.

## 4. OPT-00 — Profilazione e misurazioni

### 4.1 Harness

Riutilizzare benches/scatto-bench e formati benchmark esistenti; non creare una seconda pipeline di comparazione incompatibile. Estendere schema e fixture con versione quando necessario. Nuovi case ID con prefisso opt- e integrazione consensuale nel registry dei case.

Prima del cambio:

- Registrare commit/dirty state, ABI, toolchain, target, CPU feature, numero worker **effettivo**, RAM, OS, build flags, allocator, parser, cache state, dataset hash e benchmark command.
- Build release di compiler/runtime/harness con stesso lock; sidecar runtime corrispondente al compiler.
- Isolare workspace/build cache di baseline e candidate; evitare confronto tra hot cache di uno e cold dell'altro.
- Prima checksum/output e test di correttezza, poi tempo. No data generati durante sezione misurata salvo sia parte del workload.
- Warmup espliciti; almeno 20 sample per microbench e 10 processi/run per macrobench, aumentare quando variance elevata. Alternare baseline/candidate in blocchi sulla stessa macchina. p99 solo con sufficienti osservazioni: percentile di migliaia di request/task distinto dal p95 tra pochi run.
- Su Mac M4 Pro annotare AC, temperatura/stabilità e attività concorrenti; su Linux x86_64 hardware dedicato. Misurare N=1 ora; N>1 esclusivamente dopo gate P3 con configurazione non simulata.

Comandi già coerenti con il toolchain osservato (verificare path target e disponibilità toolchain sul worktree):

```sh
./scripts/cargo build --release --locked -p scatto-cli -p scatto-runtime -p scatto-bench
./target/release/scatto-bench list
./target/release/scatto-bench run --profile full \
  --scatto ./target/release/scatto \
  --case w0-build-cold --case w0-build-warm \
  --case w4-data-run --case w4-gc-stress-run \
  --output /absolute/evidence/baseline.json
./target/release/scatto-bench compare \
  --baseline /absolute/evidence/baseline.json \
  --candidate /absolute/evidence/candidate.json
```

Usare percorsi assoluti esistenti e distinti; l'esempio non crea la directory evidence. Ripetere il full harness e i case specifici dopo ogni cluster. Riutilizzare microbench P1 già presenti, inclusi runtime fastpath, worker budget, queue e deadline; mantenere flags e misurazioni identiche. Per collection/JSON/text nuovi microbench aggiunti al runtime, separare allocazione, accesso, GC e work completo.

### 4.2 Matrix da implementare integralmente

| Case | Workload | Misure |
|---|---|---|
| opt-array-growth | 10, 100, 1k, 10k, 100k append, versioni retained e discard | ns/op, total bytes copied, allocation count, p95, RSS |
| opt-array-random | get/set, range, small vs large, record/String managed | throughput, allocations, locality |
| opt-map-growth | insert unique/replace mixed, int/string/bytes keys, short/long keys | ns/op, lookup probe, rebuild, bytes copied |
| opt-gc | short-lived/long-lived graphs, nested value, varying live sets | pause p50/p95/p99, root scan, sweep, live/committed/native bytes |
| opt-alloc | object sizes 16 B–64 KiB, reuse, mixed sizes e idle workers | ns/op, cache hit/refill, central lock wait, fragmentation |
| opt-json | 128 B, 1 KiB, 16 KiB, 256 KiB, 1/10/64 MiB ove validi; nested/escaped | parse+managed materialization, stringify, field lookup, MB/s, allocation/RSS |
| opt-text | ASCII, italiano/multilingue, emoji, invalid bytes, short-to-large | validation/count/search/equality latency+GB/s |
| opt-numeric | checked integer, floats, reductions, bytes copy, scalar/SIMD | ns/element, hardware path, exact outcome |
| opt-compile | W0-W3, warm leaf/interface change, high generic count | phases, p50/p95, RSS, binary/cache bytes |
| opt-mixed | real app BE-20 o equivalente, a gate raggiunto | req/s, p95/p99, response checksum, RSS/CPU, GC/pool waits |

Per ogni dimensione oltre limiti ABI misurare rifiuto corretto, non forzare input fuori contratto nel percorso throughput. JSON near-limit separare input massimo da documento flat massimo.

### 4.3 Regola di adozione proposta

Soglie di review, non promesse di prestazione:

- Per sostituzione di libreria/parser/allocator: beneficio riproducibile sul workload completo (indicativamente ≥15% di tempo o memoria nel caso rappresentativo), regressioni small input/startup/footprint dichiarate e motivate; non scegliere sulla velocità del solo parsing isolato.
- Per intervento algoritmico: dimostrare la crescita sub-quadratica del lavoro effettivo (bytes copied/alloc/probe), oltre alla mediana. Non basta un benchmark su 100 elementi.
- Per kernel SIMD/Assembly: guadagno rispetto a scalare e Rust già ottimizzato su almeno un target, nessuna regressione significativa sugli input piccoli (obiettivo indicativo ≤5%, altrimenti soglia di dispatch). Assembly deve superare anche gli intrinsics.
- Per LLVM: beneficio su workload computazionale reale e costi di compile time, download/disk/RSS misurati; non adottare solo per ridurre un microbenchmark.
- Safety e correttezza non sono tradeoff. Il reviewer può accettare un miglioramento minore o una regressione limitata per motivi documentati, mai una violazione semantica.

Amdahl: se una parte occupa il 20% del tempo, velocizzarla 4× dà circa 1,18× complessivo. Usare profili reali per scegliere la prossima ottimizzazione, non sommare i possibili speed-up dei kernel.

## 5. OPT-01 — Completare Array e Map senza duplicare il lavoro

**Priorità massima · già in corso.** Prima del nuovo intervento, acquisire l'ultimo commit dell'agente su OPT-01 e documentare rappresentazione, costi e invarianti. Non imporre una seconda rappresentazione se il lavoro attuale è valido.

### Array

- Conservare firme scatto_rt_array_empty/len/get/push/set e value semantics. Obiettivo: crescita incrementale senza copia dell'intero prefisso; struttura persistente segmentata o trie vettoriale, con path copy e blocchi condivisi, oppure backing con capacità e aggiornamento unico provato.
- Rappresentazione flat per small array se conveniente; transizione deterministica a blocchi. Nessuna penalità generalizzata sui piccoli array.
- Target algoritmico: append/update persistenti sublineari rispetto alla dimensione completa (es. O(log n) path copy; O(1) ammortizzato nel builder a crescita geometrica); accesso indicizzato bounded.
- COW solo quando unicità o assenza di alias osservabili è dimostrata dal compilatore/runtime. Non contare le sole root dirette per dichiarare unicità: alias possono essere in record, map, frame sospesi. GC nonmoving non è automaticamente reference counter.
- Versioni precedenti leggibili anche se un'altra versione viene aggiornata e pubblicata ad altri task/worker.

### Map

- Primo miglioramento locale: usare l'indice/hash lookup esistente invece della scansione lineare quando la posizione è determinabile con lo stesso confronto. Misurare lookup, copy e rebuild separatamente.
- Obiettivo finale: evitare rebuild totale per ogni insert/replace. Rappresentazione persistente (trie hash con nodi condivisi e struttura ordinata indipendente) oppure COW con mutazione dimostrata unica. Conservare insertion order, key types, update della chiave senza spostarne la posizione, collision correctness.
- Misurare resize/rebuild, load factor, metadata, stringhe lunghe, piccoli map e versioni conservate. Migliorare hashing dopo il costo quadratico.
- Allocation/publication: root/descriptor precisi, riferimenti inizializzati prima della visibilità alla GC o worker. Cap e checked arithmetic; non aggirare limiti di allocazione tramite grafo illimitato senza accounting.

### Interoperabilità con Backend Track

BE-03 (iterazione) consuma rappresentazione logica; BE-04 (builder affine) riutilizza le stesse primitive interne e ownership protocol. Nessun builder alternativo. Se il backend agent implementa superficie pubblica builder, l'ottimizzatore fornisce backing interno; principale ratifica tipi/signatures/ABI una sola volta.

### Gate OPT-01

- Test alias: conserva A, deriva B, aggiorna B, verifica A/B; nested aggregate/managed elements, versioni in frame, forced GC a ogni allocazione rilevante.
- Property test deterministic seed contro modello immutabile Rust per append/get/set e insert/get/replace. Cardinalità, order, bounds error invariati.
- Descriptor/scan/root flat e condiviso; nessun riferimento a storage liberato; accounting delle versioni e limiti, OOM.
- Native conformance macOS arm64 e Linux x86_64. Se layout attraversa ABI, bump, inventory, linker e cache invalidation; nessuna compatibilità accidentale.
- Bench growth/lookup con retained versions; tempi e bytes copiati vs N; W4 e GC. Chiudere solo con beneficio e semantica dimostrati.

## 6. OPT-08 — JSON ad alte prestazioni

**Priorità massima: prima integrazione di librerie native da valutare.** Il costo attuale contiene parsing in ParsedValue, String/Vec e BTreeSet per oggetto, conteggio/misurazione, costruzione flat node/data/refs, copia nel managed document.

### 6.1 Contratto Scatto per tutti i candidati

ADR 0028 e implementazione esistente sono riferimento; nessun cambio implicito per adottare una libreria.

- Cinque funzioni pubbliche pure parse, stringify, field, as_string, as_int; Value opaco come documento immutabile condiviso + node index. Nessun oggetto C++ esposto alla lingua.
- Esattamente un JSON completo con whitespace; rifiuto malformed/trailing content, UTF-8 invalido al confine appropriato, escapes e surrogate pair invalidi.
- Chiavi duplicate rifiutate dopo decodifica escape, con path RFC 6901 e stessa precedenza tra errori documentata o verificata dalle fixture esistenti.
- Preserve lexical number token, grandi interi, esponenti, -0; non passare attraverso f64/i64 generici. as_int solo token intero base 10 nel range signed 64 bit.
- Stringify compatto, insertion order, stessi number lexemes. field conserva document sharing, path e discriminanti.
- Limiti attuali: 64 MiB input e managed document separati; 128 nested containers; 1.000.000 nodes; error path bounded a 1 MiB secondo implementazione. Niente capacità maggiore nascosta tramite native scratch.
- Esiti Syntax/MissingField/WrongType/Range/Limit/DuplicateKey, tag/layout ABI, path esatto. Una libreria non equivalente non è sostituto integrale senza adapter/reference path corretto.

### 6.2 Candidati, in ordine di prova

| Candidato | Lingua | Impiego | Condizione |
|---|---|---|---|
| Parser Scatto attuale | Rust | Reference correctness | Congelare fixture |
| Parser Rust flat diretto + memchr | Rust | Ridurre intermedi e scan delimitatori | Favorito per semplicità e semantica |
| [sonic-rs](https://github.com/cloudwego/sonic-rs) | Rust | Parser SIMD, RawNumber/LazyValue | Preferito per integrazione; validare completo documento |
| [simdjson](https://github.com/simdjson/simdjson) | C++ | Structural indexing/On-Demand o DOM adattato | Massima priorità alla prova; C++ solo se vantaggio netto |
| [simd-json](https://github.com/simd-lite/simd-json) | Rust | Parser SIMD alternativo | Verificare input mutabile e costo copia |
| serde_json con raw token APIs | Rust | Baseline esterna | Non usare DOM che converta numeri o elimini duplicati |

sonic-rs documenta [RawNumber](https://docs.rs/sonic-rs/latest/sonic_rs/struct.RawNumber.html) e [LazyValue](https://docs.rs/sonic-rs/latest/sonic_rs/struct.LazyValue.html); sono candidati per preservare token, non prova di equivalenza di parse lazy. simdjson documenta [On-Demand e raw_json_token](https://simdjson.github.io/simdjson/md_doc_2basics.html). Non usare accessor lazy su pochi campi come sostituzione di parse: visitare/validare l'intero documento dentro limiti e conservare errori. Valutare costi di padded input, durata parser e view native rispetto al documento GC definitivo.

### 6.3 Implementazione raccomandata

1. Isolare reference behavior nelle fixture. Aggiungere counters opzionali e test end-to-end parse+materialize e stringify, non mutare API.
2. Costruire builder flat da token/eventi, node index/offset verificati, refs aggregate e storage UTF-8, evitando albero temporaneo String/Vec per ogni nodo. Scratch locale bounded e checked offsets, una sola materializzazione managed document. Riutilizzare le regole DocumentBuilder/JsonDocument.
3. Ottimizzare scan di stringhe e whitespace con primitive ottimizzate; escaped/Unicode/control validation ancora completo. Per object keys struttura keyed bounded, ridurre clone quando ownership corretta. Per field ripetuti misurare indice opzionale; small objects linear se conveniente.
4. Scambiare tokenizer/parser tramite interfaccia interna privata compatibile con stesso builder. A/B identico output e validation cost, incluse copy/padding, decoded key, lexical numbers, scratch cap e oggetto definitivo.
5. Se simdjson vince: C ABI wrapper piccolo, fixed-width types, buffer ownership; nessuna C++ exception oltre ABI o STL object attraverso confine. Input copiato in native-owned bounded buffer quando richiesto da native transition; view non sopravvive al parser; nessun puntatore GC durante native quiescence. Returned data materializzato nel runtime managed, cleanup successo/errore. Review P7, architetture/linker/notices, prebuilt artifacts senza compiler C++ per utente.
6. Se Rust flat + sonic-rs (o parser migliorato) risulta migliore tenendo conto di size e portability, scegliere Rust. Non integrare due parser di produzione solo per nominarli. Reference per differential; eventuale fallback scalare/di contratto deve essere reale, deterministico e misurato, non bypass validazione.

### 6.4 Gate

- Golden fixture identiche parse/stringify/error path/tag, numeri enormi/esponenti, duplicate escaped key, nested, root scalar, malformed UTF-8/escape e limiti esatti. Differential bounded deterministic seed, malformed test e fuzz smoke, GC-stress.
- Bench piccoli API (128 B–16 KiB), grandi, escaped, non-ASCII, deep, near-limit; throughput/p50/p95/CPU/alloc/peak scratch/managed/native/RSS/size/compile.
- Field/as_int/as_string separati e parse+stringify completo da Scatto nativo. Non confrontare DOM lazy parziale con documento materializzato e pienamente validato.
- ADR del vincitore con versioni pinned, licenze e costi. Candidati perdenti evidenza di selezione, non implementazioni incomplete.

## 7. OPT-09 — String, Bytes, UTF-8

**Priorità massima.** validate_text_object legge metadata e rivalida String; alcuni intrinsics ripetono il check. alloc_text valida input String e copia. Eliminare passaggi ridondanti soltanto quando dimostrato corretto.

### Contratto

- String UTF-8 valido, immutable, size in byte; char_count scalari Unicode, non grafemi. Bytes arbitrario. Slice checked su byte boundaries; errors invariati.
- Creazione da input esterno/native boundary sempre validata. Path da String pubblicato usa invariant UTF-8 già stabilita solo dopo prova che ogni allocation/publication/ABI path lo conserva. Check di extent/kind/root lifetime resta. Assert/reference revalidation stress/debug; non bypassare validazione di input non fidato.
- Unificare metadata lookup e ridurre lock ripetuti; heap/worker protocol. Temporanei a payload non sopravvivono a GC/native transition non autorizzata.
- Cache byte length esistente: length non deve scandire tutta stringa se invariant e metadata provati. ASCII fast path e cached char_count soltanto se costo memoria/initialization giustificato.
- Non condividere buffer String/Bytes tramite puntatori esterni senza managed backing/GC tracking. Condivisione immutable slice/conversione solo con lifetime/accounting provati.

### Candidati primari

- [memchr](https://github.com/BurntSushi/memchr): ricerca byte/string, substring, JSON delimiter; confronto con Rust std e compiler-generated routines.
- [simdutf8](https://github.com/rusticstuff/simdutf8): basic quando basta valid/invalid, compat quando servono dettagli equivalenti alla std. [API ufficiale](https://docs.rs/simdutf8/latest/simdutf8/basic/index.html).
- [simdutf](https://github.com/simdutf/simdutf): C++ per validazione, conteggio/transcoding e Base64 quando una feature lo richiede. Confronto overhead FFI, non link automatico.
- libc/memcpy/memcmp e Rust intrinsics: baseline copy/equality potrebbe essere già ottimizzata dal compiler/libc.

Gate: UTF-8 valido/invalido, 1–4 byte, emoji/combining marks, slice boundary, empty/long ASCII/multilingual, invalid replacement vietata, alignment, GC stress, cross-target. Bench size sweep con soglia dispatch misurata e scalar equivalence. Input piccoli backend (headers, route, key) inclusi.

## 8. OPT-06 — GC reference più veloce e misurabile

**Priorità massima.** Preservare P2 reference STW e roots. Nessun collector moving/concurrent che invalidi invarianti P1–P6.

1. Instrument root enumeration (worker/task/native), mark worklist, traversal, reset/trace/sweep, reclaim, pause, objects visited, live/allocated/committed bytes, descriptor checks. Counters locali e histogram bounded; disabled overhead misurato, no app payload log.
2. Misurare clear mark, scansioni ripetute, hashing metadata worklist, descriptor walks e root snapshot allocation.
3. Candidati: worklist riutilizzabile bounded; metadata prevalidato/cache per descriptor immutabili; ridurre reset tramite epoch marking solo con wraparound/root protocol provati; locality inventory; precomputed reference offsets verificati per forme statiche. Conservare reference per confronto.
4. Collector/store boundary ext 36: managed-reference stores classificati, initialization/publication distinti; value semantics non significa assenza store interni.
5. GC termina e resta corretta sotto pressure; non aumentare heap threshold per vincere in throughput senza riportare RSS, pause e policy.

Gate: reachability uguale reference su grafi casuali/cicli supportati, live nested, frames sospesi, roots esterni/nativi, malformed descriptor fixtures, stress collection, epoch wrap test se adottato; A-01/A-05 e T-P applicabili. Pause e throughput low allocation e high live set. Nessuna raccolta con lock che impedisce rendezvous.

## 9. OPT-03 — Contesa globale senza rompere il modello GC

**Priorità massima · subordinata P2/P3.** Mutex globale è reference di sicurezza. N=1 misura costo uncontended; N>1 reale misura contesa/scaling. Non rimuovere mutex per un microbench.

- Profilare acquisition/wait/hold e hot ops; distinguere claim thread, roots, metadata, allocations, collector. Count locks per array.get, text length/hash, map lookup, JSON parse.
- Ridurre lookup/lock multipli con validazione combinata e metadata immutable; check object live/extent/descriptor. Fast path di lettura solo con publication/lifetime/rendezvous provati.
- P2 authoritative inventory/root registry; P3 rendezvous/worker protocol per ogni path. No random concurrent map/RwLock senza prova benefit/lifetimes/lock ordering. Un puntatore non rimane valido solo perché trovato una volta.
- Lock order esplicito, no native callback con heap/scheduler lock held, no collection mentre lock necessari a rendezvous sono trattenuti. Terminal wake/cleanup non impediti dalla capacità di nuovi task.

Gate: reference vs optimized, T-P04–06/13 e applicabili, forced GC su root transfer/shutdown, park/unpark, worker exit, deadlock tests, native entry/reentry fail-closed; contention N=1/2/4/8 solo supportati. Nessuna emulazione N>1.

## 10. OPT-02 — Allocazione scalabile e confronto con librerie native

**Priorità massima · MC04 / P6.** Distinguere tre costi: allocazione di memoria nativa via allocator OS/Rust; managed-object layout e accounting Scatto; sincronizzazione GC. Cambiare global allocator Rust da solo non risolve il mutex del managed heap.

### 10.1 Implementazione managed allocator

Seguire esattamente docs/extensions/36. Il principale è owner del reference allocator P2; l'ottimizzatore realizza i percorsi misurati di cache P6 dopo che worker registration/rendezvous e lifecycle P3/P4 sono verificati.

- Separare allocation reserve, initialization e publication; size/alignment checked, descriptor/lifetime verificati. Central heap authority conserva inventario, bytes committed, reserved, allocated/live, free-cached.
- Cache locale per worker registrato (non per task migrabile) con size class bounded, batch refill e return da central spans. Classi candidate fino a 2 KiB, da calibrare dopo histogram reale; esempio 32/64/128/256/512/1024/2048 B con cap separato per worker e globale. Large objects dal percorso centrale. Le dimensioni/cap definitive richiedono ADR e misure, non promesse ABI.
- Slot state free/reserved/initialized-live; niente store di managed ref non classificato. Budget contabilizzato prima allocazione, nessun double-count tra cache e central. Non chiamare GC con mutex indispensabili a rendezvous trattenuti.
- Su GC rendezvous freeze/flush cache alla reference collector per primo design. Solo collector libera oggetti managed irraggiungibili, indipendentemente dal worker di origine; un worker che esce restituisce cache/credits ma **non** libera oggetti vivi.
- Trimming in idle/pressure/shutdown, supporto a cache off/reference mode e stress. Nessun custom lock-free allocator nuovo prima di provare benefici.

### 10.2 Librerie da confrontare

| Libreria | Priorità | Utilizzo |
|---|---|---|
| System allocator/Rust alloc | Reference | Misurazione reale con release link |
| [mimalloc](https://github.com/microsoft/mimalloc) | MASSIMA | Backend native per spans/scratch/heap alloc, confronto small objects e multithread |
| [jemalloc](https://github.com/jemalloc/jemalloc) | MASSIMA | Alternativa native allocator, latency/fragmentation/RSS |
| [rpmalloc](https://github.com/mjansson/rpmalloc) | ALTA | Candidato secondario se prime alternative non convincono |

Per ogni candidato: verifica target macOS arm64/Linux x86_64, alloc/free allineati, thread lifetime e dealloc altrui, configurazione e memoria, OOM, artifact/link size, build requirements, license/notices e supply-chain. Scelta global allocator o allocatore privato per spans deve essere esplicita: un Rust staticlib in un eseguibile nativo non è sufficiente a garantire che l'override sia effettivamente usato da ogni componente. Verificare simboli, chiamate allocate/free in coppia, e test del binario estratto. Nessun override process-wide implicito che rompa allocator di terzi.

Bench A/B sullo stesso layout/GC e worker mode. Un candidato native può essere adottato anche in N=1 per beneficio provato, senza dichiarare cache P6 completata. Worker-local path è feature distinta MC04 e non può essere sostituita da un cambio global allocator.

### Gate

A-01–A-05 e MC04: forced allocation/GC refill, remote readers, cache trim/shutdown, memory pressure, alignment/overflow, budget exhaustion, no free list duplication, no leaks, charge/release exactly once. N=1/2/4/8 effettivi, high/low alloc, idle worker, mixed sizes, retained sets. Cache hit, refill/return, central lock count/wait, wasted/committed bytes, pause, peak RSS, throughput. Niente claim P6 prima dei gate 39.

## 11. OPT-07 — Layout, accessi e località della memoria

**Priorità massima.** Ridurre costi di memoria senza alterare layout pubblico casualmente.

- Profilare ObjectHeader, descriptor walks, map inventory, Array/Map node allocation, task/frame descriptors; misurare percentuale metadata vs payload, cache misses se contatori disponibili, stride/alignment e cache locality.
- Candidate: compact internal headers solo con ABI/invariant review, metadata per size class, descriptor validation memoized per immutable descriptor identity, contiguous primitive data e layout a blocchi per aggregates, small object fast path, compressed offsets solo entro dimostrabile range.
- Non comprimere o cancellare marker/descriptor/root metadata necessari alla verifica. Separare ordinary unmanaged bytes da managed reference fields. Non introdurre tag sugli indirizzi o interior pointers senza contratto formalmente verificato.
- Respective reference stores e descriptor scan devono corrispondere al layout emesso da MIR/codegen. Se layout compiler-visible cambia, bump runtime ABI, hash di artifact/cache, update inventory e linker, negative test mismatch ABI; supporto vecchio dichiarato solo se realmente implementato.

Gate: tutti shape nominali/tuple/enum/Option/Result, alignment, padding, zero-sized elements, nested managed references, cycles, root stress, field offset differential tra backend e verifier, native conformance. Bench memoria per object e per workload, allocation/lookup/pause e p99, non solo size header.

## 12. OPT-04 — Escape analysis e allocazioni sullo stack

**Priorità massima nel compiler, lease dedicata.** Portare la GC meno spesso sul critical path riducendo il numero di oggetti creati, anziché spostare semplicemente costo di allocazione.

### Fase implementativa

1. Inventario MIR di tutte le allocation sites, call targets, roots, field/reference stores, address-taken, task frames, native boundary e publication. Raccogliere il numero/byte di allocazioni reali per funzione.
2. Analysis conservativa con classificazione per allocation/value: local-nonescaping, escapes-via-return/store/capture/call/async/publication, unknown. Propagare attraverso CFG, phi/join o local assignment, loop e call summary; unknown/ricorsione non provata è escape. Summary interprocedurale solamente dove bounded e verificabile.
3. Primo percorso da implementare: scalar replacement di aggregate ordinari e temporanei nonescaping, eliminazione di intermediate allocation/copy quando basta mantenere campi in registri/local slot. Conservare evaluation order, effetti, checked arithmetic e trap observable.
4. Stack promotion solo per classi di oggetto il cui address/lifetime e precise roots sono dimostrabili dall'ABI/verifier. Un indirizzo stack non è un managed heap pointer: non spacciarlo al runtime come normale managed object. Se l'oggetto contiene references, ogni root necessario resta enumerabile; root stack/slot esplicito e layout approvato. Mai escape in heap, return, closure environment, frame sospeso, native call con lifetime non provato, task/channel/worker publication.
5. Re-run verifier dopo ogni trasformazione; compiler-generated root metadata rigenerato o verificato dopo liveness. Difetto di proof -> percorso reference heap, non unchecked optimization. Nessun pubblico stack/borrow syntax.

Gate: positive escape-free e negative escape/transitive/alias/return/native/capture/await/async loop; CFG join e early error, GC-stress a ogni pertinente allocation, compare output/trap/effects con optimization disabled. Benchmark count/byte alloc eliminate, pause, runtime e compiler overhead; cache/interface hash include optimization contract. Ottimizzazione sempre deterministica e bounded.

## 13. OPT-05 — Buffer reuse, zero-copy dove dimostrato

**Priorità massima.** Eliminare allocazioni/copie inutili sulle pipeline BE data/JSON/text prima di accelerare le copie con Assembly.

- Identificare lifecycle di scratch Vec/String, builder append buffers, temporary encode/decode, JSON intermediate, map rebuilding; introdurre reusable bounded scratch per operazione/worker (non per task che può migrare senza contratto).
- Geometric growth checked; reserve esplicita e limit max; riutilizzo solo dopo ultimo use e cleanup, no contenuto di richieste precedenti esposto. Trimming in idle e cap globali.
- Borrowed views interne limitate al lifetime del buffer; nessuna slice/view che sopravvive a GC/native transition o mutazione. Managed immutable backing condiviso solo con nuovo descriptor/owner accounting provati. API pubblica mantiene valore immutabile e semantica error.
- Con BE-04 usare un unico builder; evitare copia di ponte tra std.json e typed codec BE-08: un solo wire/flat document contratto per profilo, niente merge di semantiche JSON differenti.

Gate: differential, invalid/bounds, cancellation/cleanup, memory pressure, repeated requests/empty, no retained giant scratch per worker, native vs managed budget, W4/large stream e small payload. Misurare bytes copied, allocations, RSS e tail.

## 14. OPT-10 — Hashing e lookup

**Priorità alta; dopo o insieme a OPT-01, non al posto di OPT-01.**

Priorità per valutazione:
- [hashbrown](https://github.com/rust-lang/hashbrown) per metadata/native table e ricerca, dove layout e ownership consentono; confrontare con std HashMap già ottimizzato.
- [aHash](https://github.com/tkaitchuck/aHash) e std RandomState/hasher: candidati per keyed lookup non crittografico con threat-model review; nessuna assunzione di equivalenza per protezione su dati non fidati.
- [xxHash](https://github.com/Cyan4973/xxHash) / xxhash-rust / xxh3: per hashing non crittografico di dati trusted o checksum non security; non sostituire SHA-256/BLAKE3 di artifact, signature policy o hash-flooding resistance con xxHash non keyed.
- BLAKE3 già workspace: conservare per content identity dove contrattualmente richiesto, misurare costi di hashing cache, non inventare nuove fingerprint incompatibili.

Rimuovere lookup e hash duplicati; cached hash su immutable string/key se seed/policy e layout lo rendono corretto, non usare hash come equality (sempre confronto chiave su collisione). Se random seed per map diverso, non cache di valore seed-specific erroneo. Conservare insertion order, deterministic semantics ed effetti. Security claim richiede review separata; non diminuire hard bounds o randomized policy.

Gate: collision correctness, seed-independent logical order, key equivalence per ogni tipo, bounded pathological inputs, large/small keys e long-lived map, property tests con reference, native runtime GC. Misurare hash cost, probe length e throughput map reale, non solo GB/s di hash isolato.

## 15. OPT-11 — SIMD (ARM64 NEON e x86-64)

**Priorità alta.** P5/P6 richiede design readiness, implementazione kernel quando il beneficio è provato. Data-level parallelism non è worker-level parallelism.

- Baseline scalar reference invariata; Rust auto-vectorization/standard library prima, poi intrinsics arch-specific. Mac M4 Pro testa ARM64; Linux x86_64 prova baseline SSE2 e AVX2 dove rilevato. AVX-512 solo su hardware e OS enablement validati, non obbligatoria. Non compilare toolchain universale con target-cpu=native.
- Runtime CPU feature detection una volta (o policy equivalente provata), dispatch per arch e soglia input-size misurata. Forzare percorso scalare e optimized nei test interni; pubblico support report reale. Nessuna esecuzione di istruzioni non supportate.
- Prima implementare kernel già necessari: Bytes equality/search/copy, UTF-8/ASCII classification, byte scan JSON. Dopo numeric operations su arrays/loop, checked integer arithmetic e overflow handling.
- Per reduction preservare ordine e IEEE: no reassociation float, fast-math o overflow wrap implicito. Vectorization su potenziali trap deve mantenere stesso primo errore e side-effect ordering. Se proof non disponibile usare scalare.
- Tail processing bounded, no over-read/write, alignment e endian policy esplicite, length 0 e small sizes. Managed references non trattati come routine raw copy su fasce non inizializzate.
- MIR/vector op interno o tabella intrinsics secondo ext 37; non esporre vector public API senza feature separata. Verificare supporto Cranelift pinned per opcode target-specific.

Gate V-01–V-05: random scalar differential, lengths 0/1/lane-1/lane/lane+1 e misalignment, overflow/NaN/Inf/signed zero, forced feature paths, lower-feature host/emulator validato, generated disassembly, guard strongly-bounded tail tests e sanitizers su native adapter dove disponibili. Misura scalar vs SIMD stesso core, N>1 separato dopo gate P3.

## 16. OPT-12 — Optimizer MIR e lowering

**Priorità alta.** Migliorare codice generato una volta che il reference MIR e correctness test sono solidi. Non creare un secondo type checker.

Sequenza di pass indipendenti e verificati:
1. Constant folding e propagation su operazioni typed; rispettare checked arithmetic, division, casts e trap rules. Non valutare effetti o unbranch reachable failure come comportamento sempre eseguito.
2. Dead code/block elimination e branch simplification soltanto se non elimina effects, cleanup, root operations, traps o observable ordering. Preserve CFG/liveness/MIR invariants.
3. Copy propagation e scalar replacement integrati con OPT-04; dead-store elimination su slot locali provati e non volatile/aliased.
4. Bounds check elimination tramite range/liveness proof, loop induction analysis, redundant check hoisting dove stesso errore observable. Hoist di check non deve anticipare effetti/trap.
5. Inlining cost-aware: functions small/pure e hot callsites, explicit code-size budget e recursion budget, precise debug/source spans, generics monomorph budget. No unbounded specialization.
6. Loop optimizations: invariant hoisting, strength reduction, fuse, unroll bounded dopo prova di alias/effects e order. Vectorization OPT-11.
7. Devirtualization di named function values/interfacce quando target risolto e effect signature preservata (integra BE-06/07).
8. Ottimizzare native ABI calls/aggregate copy e passaggio di descriptor, non rimuovere GC-safe-point necessari. Codegen Cranelift optimization settings misurate.

Ogni pass ha pre/post verify, differential optimized/reference MIR e native code output, test positive/negative su overflow, loops, alias, returns, resources e async cancellation. Compiler metadata/roots e interface/cache identity aggiornati. Budget deterministico di pass/inlining/compile memory, tempo W0-W3 e code size riportati. Modalità di riferimento selezionabile nei test; no impossibility-driven silent success.

## 17. OPT-13 — Compilation throughput e startup

**Priorità alta.** Uno dei differenziatori reali per AI coding. M2.3/M2.4 hanno interface/cache già esistenti; HIR/type checking ancora whole-package nella baseline documentata.

- Instrument fase VFS, parse, HIR, type/effect/ownership, verification/MIR, Cranelift codegen/object, link, startup e cache access. Distinguere latency di native link da compiler CPU e child RSS.
- Riusare Salsa parse snapshot e dependences; ridurre invalidazione a modulo/funzione dove hash di interface/private/generic body e effects dimostrano correttezza; clean vs incremental equivalence per edit locali e API.
- Separate compilation/cache artifact: analizzare object granularity, linker work, dedup descriptors, cache hit/miss, toolchain/link flags/ABI in fingerprint. No cache reuse se versioni o policy diverse.
- Incremental codegen e parallel compilation di unità indipendenti bounded dal resource budget, quando disponibile deterministic output; evitare oversubscription con runtime.
- Profilare parser/lexer Rust e hot allocation senza riscrivere; intern, scratch/arena locale bounded, data structures e memchr solo se benchmark indica. Evitare nuove dipendenze runtime per migliorare compiler.
- Evaluare thin LTO/linker optimized solo su target supportato, come build-tool optimization distinta da LLVM backend per codice generato; preservare system SDK baseline, extracted package e compiler availability.

Gate: W0/W1/W2/W3 cold/warm, leaf/interface/generic edits, cache corruption/tampering negative test, CLI/LSP parity, codegen reproducibility, output/hash deterministic, linker/sidecar smoke. Non sacrificare latenza dev per guadagno production. Nel caso W2 distinguere cache hit da vera invalidazione parziale.

## 18. OPT-14 — Compressione, pacchetti e checksum

**Priorità alta per package/release e payload data, condizionata a misura.** Non inserire compressione nuova nel core runtime se non utilizzata.

- Confrontare flate2 attuale e [libdeflate](https://github.com/ebiggers/libdeflate) per gzip/deflate in-memory compatibile con il formato archive esistente; verificare API, stream/whole-buffer memory cap, deterministic artifact e hash pinning.
- [zstd](https://github.com/facebook/zstd) per feature compressione/streaming esplicita, storage/network e formato package solo con ADR versionato. Non cambiare tar.gz manifest, checksum, signature o archive acceptance per velocità.
- [lz4](https://github.com/lz4/lz4) come candidato per scratch/cache block o feature data dove latency prioritaria e formato distinto. Scelta basata sul rapporto compression ratio/throughput/RSS, non benchmark generico.
- Link archivi per oggetto/feature quando possibile: una CLI che non usa JSON/compression/BLAS non deve pagare tutto il peso delle librerie.

Gate: dati compressi/decompressi identici, invalid/limit, archive integrity, zero-length/multi-chunk, deterministic manifest e extracted release smoke, nessun cambio default non versionato. Misurare time, RSS, archive size, consumed binary size e toolchain size. Se non è workload significativo, conservare feature specifica in catalogo e procedere al prossimo intervento reale.

## 19. OPT-15 — LLVM come backend opzionale

**Priorità alta, ma dopo optimizer/reference e vantaggio misurato.** D003 resta Rust/Cranelift native AOT; M7.2 ammette backend opzionale. Non imporre LLVM per check, build dev o consumo di programmi Scatto.

Contratto proposto:
- Cranelift default per dev e production normale, preservato e completo. Profilo ottimizzato opzionale con LLVM disponibile solo quando target kit validato.
- Uno HIR/checker/effects, un verified MIR, un runtime ABI. Separare backend interface per object emission, symbol resolution, relocation, layouts e target features; nessuna duplicazione di semantica nel LLVM lowering.
- Proposta CLI da ratificare: scatto build --release --backend llvm (cranelift resta default). Se kit LLVM assente o target non supportato, errore actionable; nessun silent fallback su Cranelift. Candidati Rust bindings LLVM da scegliere dopo compatibilità/version/license audit.
- Lowering completo delle feature supportate dal profilo dichiarato: checked numeric/traps, calls, aggregate layouts, text/array/map/JSON/runtime calls, precise roots, async frames/checkpoints/cancellation, resource cleanup, effects. Nessun backend che compila solo hello e si dichiara production-ready.
- Applicare LLVM optimizer e target CPU flags senza fast-math o behavior difference. Preserve safepoints, root publication, stackmap/descriptor contracts e debug/source spans. Verificare ABI e linker su entrambi target correnti. LLVM toolchain separatamente installabile/pinned, non aumentare dipendenza ordinaria dei consumatori.

Gate: full conformance reference Cranelift vs LLVM, fixture complete e differential generated corpus, forced GC, errors/trap/exit/stdout equivalence, cache backend identity, target feature tests, extracted binaries e toolchain artifact. Bench CPU-intensive, data pipeline/backend reale, build cold/warm, compiler/linker time, size/RSS. Adottare solo se beneficio supera costo di manutenzione e distribuzione; altrimenti nessuna flag/options annunciata.

## 20. OPT-16 — Assembly selettivo

**Priorità alta solo per kernel con beneficio già individuato.** Nessun assembly sparso nel runtime o frontend.

- Prendere hotspot di OPT-11 (byte scan, UTF-8, copy/equality, numeric reduction, hash) con risultato provato di libreria o intrinsics. Ispezionare il codice già generato per ARM64 e x86_64.
- Confrontare sequenza scalare, standard library/Rust intrinsics, native library, Assembly. Assembly adottato esclusivamente se più veloce con dataset rappresentativo e invarianti identiche.
- Confine funzione minimale, calling convention, clobber, register preservation, alignment, memory effects, CPU capabilities, tail e unwind/ABI policy documentati. Rust wrapper safe o audited unsafe con SAFETY rationale. Niente istruzioni non supportate o accesso ai payload managed non rooted.
- Specificare per arch: NEON ARM64, baseline SSE2/AVX2 x86_64, AVX-512 solo target rilevato e testato; scalar fallback portabile sempre disponibile. Nessuna promessa ARM64/x86 parity senza evidence.
- Evitare duplicare memcpy/memcmp già ottimizzate da libc, non riscrivere criptografia o GC lock primitive in Assembly per principio.

Gate: V-01–05, native differential, disassembly/ABI check su target, sanitizers dove applicabili, small/large latency, CPU support reports, link footprint. Rust/intrinsics vince -> non integrare ASM, documentare risultato.

## 21. OPT-17 — Profile guided optimization (PGO)

**Priorità alta · dopo disponibilità backend con supporto verificato.** Non pubblicare PGO fittizio.

- Distinguere PGO del compiler/toolchain Rust (velocità di check/build) da PGO dei programmi Scatto (runtime e code layout).
- Profili versionati, associati a source hash, backend, target, flags e ABI; raccolta esplicita da fixture affidabili, niente upload o dati utente. Build instrumented e optimized distinte; profile mismatch/stale -> errore, mai usare profilo sbagliato in silenzio.
- Usare meccanismo PGO realmente supportato e verificato dal backend scelto; per LLVM, validare instrument/profile merge/use nel kit specifico. Cranelift non viene dichiarato PGO-capable senza reale prova.
- Dataset training e evaluation distinti; test di generalizzazione e regressioni su carichi non visti, file profile bounded e cache identity distinta.

Gate: profili riproducibili, no data/input leakage, clean/invalid/stale profile tests, conformance, generated binary same semantics, performance e build overhead su workload held-out, dimensioni e deployment artefatti.

## 22. Catalogo delle librerie ad alta priorità

La priorità indica **ordine di valutazione e integrazione se idonea**, non obbligo di tutte le dipendenze.

| Libreria | Priorità | Ticket | Destinazione |
|---|---|---|---|
| simdjson | MASSIMA | OPT-08 | JSON; C++ candidate |
| sonic-rs | MASSIMA | OPT-08 | JSON; Rust candidate |
| memchr | MASSIMA | OPT-08/09 | Byte scan/search, UTF-8/JSON paths |
| simdutf8 | MASSIMA | OPT-09 | UTF-8 validation Rust |
| simdutf | MASSIMA | OPT-09 | Unicode C++ candidate |
| mimalloc | MASSIMA | OPT-02 | Allocator native candidate |
| jemalloc | MASSIMA | OPT-02 | Allocator native candidate |
| simd-json | ALTA | OPT-08 | JSON Rust alternativa |
| hashbrown / aHash | ALTA | OPT-10 | Native tables/lookup, compatibilità e keyed review |
| xxHash / xxhash-rust | ALTA | OPT-10 | Nonsecurity hashing benchmark |
| [Highway](https://github.com/google/highway) | ALTA | OPT-11/16 | C++ portable SIMD, solo se più vantaggioso di Rust intrinsics |
| libdeflate | ALTA | OPT-14 | Compatibile gzip/deflate workload |
| zstd | ALTA | OPT-14 | Compression/streaming feature con formato esplicito |
| rpmalloc | ALTA | OPT-02 | Native allocator alternativa |
| [itoa](https://github.com/dtolnay/itoa) / [ryu](https://github.com/dtolnay/ryu) | ALTA | OPT-08/09 | Integer/float formatting in typed codecs dove contratto lo consente; non alterare lexical number token |
| [base64](https://github.com/marshallpierce/rust-base64) / simdutf | ALTA | OPT-09 | BE-08/SDK bytes wire codec; benchmark quando API esiste |
| libc/Rust core intrinsics | MASSIMA come reference | OPT-09/11/16 | Optimized memory ops già disponibili |

Nota: nessuna nuova versione fissata senza verifica effettiva dell'ultima versione compatibile col toolchain di Scatto, revisione di API/feature flags, licenze/transitive deps e benchmark sul commit pin. Il documento dà la scelta tecnica, non inventa versioni.

### Gate obbligatori per ogni nuova dipendenza

1. Project upstream, release/commit pin, checksum/provenance, license/SPDX e notices, transitive dependency tree, known advisory review.
2. Rust edition/toolchain o C/C++ toolchain realmente disponibile; build offline da artifact locked/prebuilt; niente download durante normale check/build.
3. Piattaforme macOS arm64 e Linux x86_64, feature detection, fallback deterministico; dichiarare altri target solo su prove e ADR.
4. FFI C ABI e safety inventory; immutable/copied buffers, no ownership leak, no raw pointer esposti al linguaggio. No unwind across FFI, error mapping esplicito, memory limits.
5. Performance completa vs reference, size/disk e link time. Compiler/runtime core non dipende da librerie non necessarie ai consumatori.
6. Full native conformance, forced GC, differential tests e review. Preferire alternativa Rust a parità di beneficio e semplicità; C/C++ deve giustificare costo di packaging.

## 23. OPT-18 — Gate di prestazioni competitive

Misurazione finale quando backend e multicore hanno le feature reali. Non usare HTTP simulato per dichiarare throughput server. P0–P8, MC01–11, X5.2 e BE-20 forniscono i prerequisiti per i claim; questo ticket integra, non duplica.

- Runtime/algorithm workloads: W4, opt-array/map/text/json/gc/alloc/numeric; comportamento equivalente Rust e Go, stessa precisione, input, validation ed error handling.
- Backend: service BE-20 (REST, DB, auth/test local, streaming, jobs) con gli stessi workload e cap; request rate, p50/p95/p99, max latency, CPU/RSS, memory under pressure, cancellation/shutdown, error rate.
- Multicore: N=1,2,4,8 realmente supportati sul target, scalar/SIMD per core e parallel indipendenti, effective CPU count, scheduler fairness, GC rendezvous e pause.
- Compiler DX: W0–W3, startup, build/link/RSS/artifact size, small and large edits, warm vs cold, default Cranelift e LLVM opzionale se adottato.
- Stress/negative test prima di ogni performance commit; report raw JSON e summary Markdown con commit, hardware/flags, sample, uncertainty e scelte rifiutate.
- No overall speedup claim senza comparabilità; nessun risultato da microbenchmark arbitrario presentato come applicazione in produzione.

## 24. Feature autonome future (non componenti mancanti dei ticket)

Queste feature si implementano integralmente quando assegnate e con ADR indipendente. Nessun placeholder anticipato nel core.

- Generational GC o concurrent mark/sweep: barrier/remembered-set inventory, termination/root proof, reference differential, pause/memory gate. Non richiesto dalla release P6.
- Parallel STW marking: prova root reachability e safe collector work coordination, speedup/pause misurati.
- Moving GC: root rewrite, interior pointer/native handle policy, precise descriptors, incompatible ABI se applicabile; separate owner decision.
- Public SIMD/vector API: typed lanes, scalar equivalence, checked semantics, baseline/dispatch, effect contract e complete conformance.
- Numerica avanzata: [OpenBLAS](https://github.com/OpenMathLib/OpenBLAS), Apple Accelerate (target-specific), altre implementazioni solo per future librerie matriciali; confrontare stessi risultati/precisione, thread budget e licenze. Non caricare BLAS nel backend web generico.
- Linux ARM64 quando BE-19 è verificato: ripetere library/allocator/ISA gates e native conformance su hardware target. No claim cross-target automatico.

## 25. Ownership e integrazione con gli altri agenti

| Area | Owner primario | Compito ottimizzatore |
|---|---|---|
| OPT-01 Array/Map | Ottimizzatore già attivo | Continuare branch esistente, inviare contract a BE-03/04 e principale |
| Runtime JSON/text/hash | Ottimizzatore con lease | Ottimizzazioni indipendenti e test; evitare concurrent edit a runtime lib.rs |
| Scheduler/GC root/rendezvous P1–P4, ABI | Principale multicore/core | Profiling e design review; modifica solo a lease singola, OPT-02/03/06 a gate raggiunti |
| Builder pubblico, codec e web | Backend agent | Riutilizzare backing/layout/flat JSON e ABI condivisi, fornire benchmark e adapter contract |
| MIR/Cranelift/LLVM | Principale oppure ottimizzatore con lease | Un solo owner per pass e ABI/lowering; separare review e merge |
| Cargo.toml/Cargo.lock/CI/STATUS/ADR index | Integratore concordato | Commit di integrazione separati, versioni/ADR ID assegnati |
| Benchmark/performance ledger | Ottimizzatore | Nuovi case, raw evidence e PERFORMANCE-STATUS.md |

Usare il worktree/branch dell'ottimizzatore già esistente se dedicato; verificare status prima di cambiare branch. Non perdere modifiche in corso. Nuovo worktree solo se necessario, mai checkout del principale. Prima di ogni ticket concordare file ownership e baseline, salvare commit piccoli. Se un'altra modifica riguarda lo stesso runtime, scegliere ticket veramente indipendente (benchmark, JSON proof isolato, compiler analysis autorizzata), non fondere regioni incompatibili. Nessun push/merge/release automatico senza owner.

Formato PERFORMANCE-STATUS.md:
- ticket, base commit e candidate commit, gate esterno, status proposed/active/verified/blocked/rejected-candidate;
- selected approach e alternatives, raw evidence path, target, benchmark flags/hardware/cpu/workers, metrics prima/dopo e regression;
- actual tests/commands e risultati, known limits; ADR, ABI/cache impact e reviewer;
- integration owner/commit. Mai usare "VERIFIED" per un caso misurato ma non integrato o con test di sicurezza falliti.

## 26. Definition of done per ogni ticket

Comandi canonici della repo (verificare toolchain locale e aggiungere i case specifici):

```sh
./scripts/cargo fmt --all -- --check
./scripts/cargo clippy --workspace --all-targets --locked -- -D warnings
./scripts/cargo test -p scatto-runtime --lib --locked -- --test-threads=1 --nocapture
./scripts/cargo test --workspace --all-targets --locked
./scripts/cargo test -p scatto-conformance --locked
```

- Feature interamente funzionante nel perimetro definito, verifier e runtime reference preservati, negativo e regressione.
- Test stress GC, ownership/resource/cancellation/multicore se applicabili; ABI audit, safety rationale per unsafe/FFI, compiler-generated roots.
- Gate benchmark prima/dopo sullo stesso host; nessun falso speedup, regression e footprint documentati.
- Nuovi candidate dependencies selezionati con version/license/target review. Release smoke del sidecar/runtime e toolchain se link cambia.
- Spec, ADR, inventory, cache keys, feature availability, docs e discovery aggiornati dal solo integratore. Evidenze nel ledger; no claim unsupported.
- Il ticket è chiuso quando tutti i gate pertinenti passano. Blocco = feature ancora non implementata; cambiare ticket pronto. Un candidato scartato è risultato di una decisione tecnica, non codice morto da tenere.



Riferimenti upstream consultati per la selezione iniziale: documentazione ufficiale sonic-rs (RawNumber/LazyValue), simdjson basics, simdutf README, simdutf8 API, memchr API e mimalloc repository. I benchmark dei progetti upstream non sono sostituti delle misure Scatto. La review del repository è statica e fotografa il commit in apertura; non è stata modificata la repository.
