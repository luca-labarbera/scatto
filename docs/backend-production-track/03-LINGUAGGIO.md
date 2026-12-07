# Linguaggio e libreria fondamentale

Tutte le sintassi qui sono proposte da ratificare in ADR, non codice già disponibile. Il secondo agente non modifica frontend/checker/MIR/ABI finché il principale non gli assegna la lease. Per ogni modifica: EBNF, parser, HIR, types, effects, ownership, MIR, verifier, codegen, formatter, semantic DB, interface hash e fixture pertinenti.

## BE-03 — Iterazione e collezioni

Perimetro completo: for name in expression { statements } su Array<T>, Map<K,V>, intervallo intero a estremi espliciti. Valuta l'espressione una sola volta; snapshot del valore della collezione a ingresso loop; binding immutabile per iterazione, ordine Array crescente, Map insertion order. Map itera tuple (K,V), non hash order. Break/continue/return e propagazione Result seguono il CFG esistente. Tipi non ammessi -> errore statico con span. Elementi non devono contenere Task/resource non duplicabili.

Proporre API pure:
- array.is_empty, array.slice(a,start,end), array.concat(a,b), array.reverse, array.contains con bound Eq; map.len, map.contains_key, map.remove, map.keys, map.values, map.entries.
- Half-open range(start,end): start <= end; altrimenti sequenza vuota; evitare materializzazione dell'intero intervallo; nessun overflow del counter.
- Limiti pre-allocazione e typed IndexError, CollectionError per nuove API bounded; rispettare E-runtime e contratti già esistenti dove applicabili. Non cambiare firme array.get, push, set, map.get, insert.
- Map/Array rimangono value semantics. Rebind di let mut non modifica snapshot osservata da altri binding.

Gate: conformance sul native backend, nesting, break/continue/return, Map order, indice estremo, GC stress con stringhe/record gestiti, checker affine, formatter idempotente, inspector. Benchmark W4: iterazione grande collezione senza buffer duplicato; confrontare output e allocazioni.

## BE-04 — Builder efficienti e buffer

Perimetro completo: builder linearmente posseduti costruiscono Array, Map, String e Bytes con append amortizzato, senza esporre alias mutabili. Conservare value semantics e GC preciso.

- Nuovi tipi nominali builtin ArrayBuilder<T>, MapBuilder<K,V>, TextBuilder, BytesBuilder, non contenitori pubblici generici di risorse. Tipi contenuti rispettano limiti di Array/Map.
- new(capacity: Int), push/append, finish, close (discard esplicito); max byte/elementi documentati. Non inventare borrow syntax: builtin trusted prendono builder in modalità borrow esclusiva come permesso da ADR; finish/close consuma. Nessuna copia, escape, capture, concorrenza, crossing await o container di builder. Diagnostica all'origine e sull'uso invalido.
- Ogni incremento controlla cap prima di allocare; Result<Unit, BuilderError> per failure recuperabile, builder conserva contenuto precedente. Finish restituisce valore immutabile, nessun riferimento a buffer ancora mutabile. OOM segue policy runtime stabilita.
- Typed cleanup su ogni uscita, inclusi errori e cancellazione al checkpoint. Nuovo resource kind richiede inventory native, ABI e MIR verifier validati. Se manca lease runtime, il ticket resta intero in coda.

Gate: append/reallocate, finish, discard, errore cap senza modifica, uso dopo consumo, leak negativo, GC stress, proprietà di equivalenza a costruzione persistente, benchmark W4 su N crescente. Evidenza che builder non ha complessità quadratica su carichi incrementali; costi effettivi e overhead small N.

## BE-06 — First-class functions e closure

Estendere funzione nominale con tipo funzione esplicito, es. fn(Int, String) -> Result<Unit, AppError> effects [Console]; nessun Any, inferenza globale, lifetime sintattico o type erasure non verificata. EBNF e sintassi da ratificare; proposta closure fn(x: Int) -> Int { return x + captured }.

- Effetti inclusi nel tipo; assegnazione/call ammessa solo con compatibilità esplicita di firma ed effect set. Chiamare aggiunge gli effetti verificati al caller. Nessuna function value può occultare Network, Clock, ecc.
- Capture immutable snapshot. Rebind del locale non cambia ambiente closure. Compilatore enumera catture deterministicamente, produce tipo ambiente, descriptor GC e hidden environment arg. No mutable shared cells.
- Named fn conversion, closure non escaping ed escaping, passaggio/ritorno come normale valore; equality/map key per funzioni vietati.
- Resource, Task, builder non catturabili in questa feature. Async function value: firma async esplicita, lazy Task e regole await esistenti; closure async con sole catture ordinarie e frame rooted. Lowering e test completi per casi async necessari a BE-10. Nessuna attivazione parallel API prima P4/P5.
- Generici concreti, closed types, no polimorfismo higher-rank. Interface/cache hash include firma/capture metadata che influenza lowering.

Gate: capture String/Array/record dopo GC, rebind, nested closure, escape in struct, effect mismatch, rejection affine capture, call through value, async Pending/resume, resource/Task discipline. ABI e GC test. Compatibile con P5/P6 (docs/extensions/37).

## BE-07 — Interfacce leggere, statiche ed esplicite

Obiettivo: astrazione repository, clock, mock, backend storage e servizi senza copiare trait solver Rust. Proposta: parole riservate trait, impl con semantica ristretta (contratto nominale, static dispatch). Nome interface solo se approvato da ADR grammar.

- Interface dichiara firme complete; primo parametro è tipo concreto Self. Parametri, return/effects combaciano esattamente dopo sostituzione Self. Dichiarazioni senza corpo/default methods. No ereditarietà, specializzazione, associated types, blanket impl.
- Unico impl per coppia (interface, nominal type) nel grafo dipendenze; ammesso se interface o tipo appartiene al package corrente. Rifiutare duplicati anche da package separati; no scelta implicita per nome né overload.
- Bound esplicito T: Repository; metodi risolti con monomorfizzazione bounded già presente. Risoluzione diretta; né ricerca ricorsiva né inferenza di implementazioni. Invocazione qualificata Repository.find(repo,id) seleziona unico impl verificato. No dispatch dinamica o trait object.
- Mock implementa stessa interfaccia come tipo distinto; test parametrizza con mock. Per risorse applicare checker affine, effetti e divieti escape.
- Metadata contratti/impl in interface serializzate e dipendenze; effetto/firma cambiati invalidano cache e generano incompatibilità.

Gate: implementazione esatta e modulo cross-package; bound mancante, impl duplicato/orphan, return/effect mismatch; ownership e async se firma lo contiene; native code e integration test mock/repository. Limiti monomorfizzazione già normativi.

## BE-05 — Ergonomia di codice quotidiano

Dopo BE-03, BE-07 e revisione grammar:
- Destructuring tuple, struct ed enum nei binding e match. Record pattern con campi elencati e .. esplicito; tipi e accessibilità verificati; branch exhaustive. Binding shadowing resta D004/D006. Non duplicare risorse; nessun partial move affine non autorizzato.
- Record update funzionale: proposta User { ..u, name: new_name }; valuta base una volta, controlla campi duplicati, visibilità e tipi, copia logica non mutazione alias. Escludere struct resource-bearing finché non ha contratto composito approvato.
- Interpolazione con delimitatori/escape di docs/01; primitive/String e tipi che implementano interfaccia pure Format. No I/O durante interpolazione; lunghezza checked e output cap, API di formatting con TextError; errore esplicito per tipo non formattabile. ADR decide comportamento del superamento limite in syntax coerente con le normali primitive e API checked.
- Result<T,E> continua a richiedere tipo E esatto per propagazione. Helper map_err / with_context con closure tipizzata e ADT contestuale: nessuna eccezione o stack string globale, nessuna serializzazione automatica di input/env/secret.
- Chiudere G026 con main() -> Result<Unit,E> e variante async: E implementa contratto esplicito pure ErrorDisplay (stringa pubblicabile e bounded fornita dall'app). Ok -> exit 0, Err -> exit 1 e messaggio stderr, senza build/run confusion; main Unit preservato. Cleanup prima dell'uscita. Rifiutare firme diverse e parametri.

Gate: EBNF/formatter, type coverage/privacy/ownership, native stdout/stderr/exit, interpolation Unicode e cap, exhaustive check, nessuna conversione errori implicita, docs e feature gate allineati.

## BE-08 — Codec tipizzati, schema e refinement

Collegare M5.1 e M5.5 ai dati applicativi. Il tipo opaco `Value` conserva
l'accesso dinamico. [ADR 0167](../../adr/0167-json-typed-decoding.md) e
[ADR 0170](../../adr/0170-json-typed-encoding.md) implementano `decode<T>` ed
`encode<T>` per tipi concreti Scatto. [ADR 0173](../../adr/0173-service-contract-json-codecs.md)
aggiunge il profilo wire ServiceContract v1 e la verifica con l'SDK TypeScript generato.

- json.encode<T>(value: T) -> Result<String, JsonError>, json.decode<T>(text: String) -> Result<T, JsonError> con descriptor derivati dal tipo concreto; primitive, String, Bytes, Array/Map<String,V>, tuple, struct/enum pubblici nominali, Option/Result, distinct/refinement ammessi, composizioni finite e concretamente istanziate. Risorse, Task, funzioni, builder e tipi aperti non serializzabili.
- `encode_service<T>`, `decode_service_request<T>` e `decode_service_response<T>` selezionano esplicitamente le regole ServiceContract. I64 usa stringhe decimali canoniche, I32 conserva il valore matematico esatto e gli errori riportano percorsi RFC 6901.
- Request strict (campi sconosciuti rifiutati), response consumer tollerante solo a nuovi campi sconosciuti; valori noti sempre validati. Option e null mapping secondo profilo, no coercizioni.
- I codec condividono descriptor, layout e radici GC. L'estrazione di uno schema verificato e il legame con il suo hash spettano a BE-09.

Gate: round-trip exact, enum/tag, nominal/refinement, numeric extremes, Unicode/duplicate key/unknown field/null/limits, visibility/type errors, stress GC. Golden cross-language per ServiceContract, nessun codec generico che compila ma ritorna sempre errore.
