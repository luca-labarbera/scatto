# Scatto — Risposta tecnica revisionata alle 24 decisioni

**Data:** 29 novembre 2026  
**Baseline verificata:** `luca-labarbera/scatto`, `main`, commit `4871b65b7ba703c0965f10dc6b3bc9d3f0711498`. ABI runtime attuale: `0.18.0`.  
**Stato:** raccomandazioni per l'owner, non ADR già approvati. Questa revisione sostituisce la risposta preliminare. Non costituisce un report di test eseguiti.

Le milestone M5.2, M3.5, M4.2 e M4.5 sono ancora aperte. Non reimplementare quanto già presente. Le nuove scelte devono essere registrate in ADR, applicate alle specifiche, al decision register, alla roadmap e ai feature gate; chiudere una milestone solo con criteri verificati. Usare l'inglese per i contratti canonici nel repository.

## M5.2 — Typed holes e semantic CLI

### 1. Identificatore hole

**Mantenere `modulo#ordinale`, con il nome sorgente separato.** ADR 0057 ha esplicitamente scelto l'ordinale e rifiutato l'identità basata solo sul nome. Il codice HIR rappresenta già `HoleId { module, index }`, con nomi ripetuti ammessi. Non cambiare la semantica e non introdurre il divieto di duplicati senza un'esigenza dimostrata.

Per il formato pubblico usare il percorso logico canonico del modulo (con namespace del package se necessario) e l'ordinale decimale, mai il numero interno `ModuleId`. L'ID è deterministico **nella stessa revisione**, non persistente attraverso inserimenti, riordinamenti o rinomine. L'utente vede anche il nome scritto dopo `??`. Nessuna ambiguità tra due hole omonimi.

### 2. Contratto `inspect-hole --json`

Approvare un envelope indipendente versionato, inizialmente v1. Campi obbligatori proposti:

- `schema_version`, `revision`, `hole` (id, name, expected_type, span), `function` (identità e firma, oppure null), `bindings`, `moved_bindings`, `effects_allowed`, `resource_obligations`, `task_obligations`, `candidates`, `truncated`, `next_page`.
- Tipi canonici, `expected_type: null` se ignoto; nessun tipo di recupero interno esportato.
- Span nel contratto diagnostico corrente: path logico, start_byte, end_byte, UTF-8 normalizzato, intervallo semiaperto.
- Binding con ID locale revision-bound, nome, tipo, span, mutabilità e stato di disponibilità. Obblighi derivati dal CFG/checker, non da euristiche testuali. Stati sconosciuti/incompleti distinguibili da liste vuote.
- Candidati con identità, firma/effetti, origine e modo di consumo; nessun suggerimento dichiarato applicabile quando non verificabile.
- Limiti di default già specificati in docs/07: 200 simboli e 64 KiB, paginazione con cursore opaco vincolato a revisione e query. Non tagliare JSON a metà. Ordine deterministico. Validare con JSON Schema e fixture.

**Nota implementativa:** `TypedHole` oggi conserva solo id, name, expected_type e span. Registrare i dati semantici nel checker al punto del hole, anche se non esiste un CheckedProgram valido. Evitare analisi separate e registrare correttamente i contesti generici; una specializzazione non deve alterare arbitrariamente il record della sorgente.

### 3. `check --json`

Preservare l'envelope v1 esistente per default: lo schema in `schemas/diagnostics.schema.json` è chiuso (`additionalProperties: false`), e `DiagnosticReport` viene riutilizzato. Aggiungere **v2 esplicitamente selezionabile**, ad esempio `scatto check --json --schema-version 2`, con array `holes`. Definire v2 in un file/schema distinto e non cambiare il comportamento dei consumatori v1. Conservare E5001, expected, span ed exit code 1 in entrambe le versioni.

Ogni elemento di `holes` contiene ID pubblico, nome, tipo atteso nullable, span, con stesso ordinamento della diagnostica. Per output molto grandi, definire il limite dell'inventario e la segnalazione esplicita di troncamento; non sopprimere errori indipendenti. In v2 l'inventario deve essere presente anche quando vuoto. L'elenco completo/contesto dettagliato passa da query paginabili. Non duplicare le diagnostiche.

Il checker restituisce già `CheckResult.holes`; `scatto-build::CheckOutput` non lo conserva. Propagarlo invece di estrarre ID da messaggi umani. **Unificare il contratto revisionale**: oggi CLI Project e semantic database calcolano hash differenti. Per le nuove query usare una stessa snapshot, con sorgenti normalizzate, dipendenze/lock, edition, compiler identity e scope; definire migrazione del contratto v1 se necessario. Rifiutare ID/cursori/revisioni obsolete con errore esplicito.

### 4. Candidati

Funzioni visibili, builtin e costruttori compatibili, inclusi generici **solo se già supportati e concretamente istanziabili dal solver esistente senza ambiguità o effetti extra**. Niente async generici oggi vietati. Nessun backtracking illimitato o nuova capacità di inferenza.

Verificare tipo nominale esatto, visibilità, effetti ammessi, obblighi affine, disponibilità dei valori e contesto async. Distinguere funzioni che possono produrre il tipo richiesto da chiamate già costruibili con binding disponibili. Nessuna garanzia di correttezza comportamentale. Ordinamento stabile per package/modulo/nome/identità; niente ranking LLM.

### 5. MCP

MCP dopo il contratto CLI/semantic snapshot. Non scegliere SDK/versione ad intuito: ticket dedicato con protocollo supportato, versione esatta del crate, licenza, footprint e test di negoziazione. Solo stdio, query read-only, parità col CLI, limiti e stale revision; nessuna shell, rete implicita, esecuzione test o applicazione automatica delle proposte. La CLI resta utilizzabile senza MCP.

**M5.2 non è completa finché il gate MCP e gli altri semantic command previsti dalla roadmap non sono implementati**, salvo scorporo esplicito della milestone.

## M3.5 — Standard library

### 6. Tipo Path

Per il primo slice: funzioni pure su `String` e enum chiuso `PathError { Invalid, TooLong }`; nessun nuovo Path nominale. Un wrapper nominale resta un'eventuale evoluzione via ADR.

### 7. Semantica POSIX

Solo macOS/Linux, UTF-8 (già garantito da String), separatore `/`. Backslash è un carattere ordinario, non un separatore. Rifiutare NUL, stringa vuota e valori oltre il limite. Nessuna consultazione di filesystem, cwd, symlink o ambiente; nessun effetto FileRead/FileWrite.

Normalizzare lessicalmente slash ripetuti, `.` e coppie segmento/`..`; preservare `..` iniziali nei relativi, non salire sopra la radice negli assoluti. `a/..` diventa `.`, `/..` diventa `/`, il trailing slash si elimina salvo radice. Nessun significato speciale per `//` iniziale in questo subset.

**La normalizzazione lessicale non è una verifica di autorizzazione:** conservare integralmente i controlli canonici e i grant di `std.fs` (ADR 0020–0022). Non sostituirli con prefix check sul risultato di normalize.

### 8. API minima proposta (G019)

```text
std.path.normalize(path: String) -> Result<String, PathError>
std.path.join(base: String, child: String) -> Result<String, PathError>
std.path.parent(path: String) -> Result<Option<String>, PathError>
std.path.file_name(path: String) -> Result<Option<String>, PathError>
std.path.extension(path: String) -> Result<Option<String>, PathError>
std.path.stem(path: String) -> Result<Option<String>, PathError>
std.path.is_absolute(path: String) -> Result<Bool, PathError>
```

Tutte pure. `join` combina e normalizza; child assoluto sostituisce base (entrambe validate). Le funzioni di scomposizione operano sul percorso normalizzato. Parent di `/` o `.`: None; parent di `a`: Some("."); parent di `..`: None. file_name di radice, `.` o segmento finale `..`: None. Extension senza punto, o solo punto iniziale (dotfile): None; ultimo punto separa stem ed extension, anche vuota in `name.`. `is_absolute` verifica slash iniziale dopo la validazione.

Limite iniziale proposto: 1 MiB UTF-8 per ciascun input e risultato, calcoli checked e limite verificato prima dell'allocazione. `TooLong` per superamento; `Invalid` per input malformato. Nessuna promessa di essere accettato dal filesystem OS. Test golden per tutti i casi, Unicode, NUL e limiti. Se implementato tramite intrinsic native, riesaminare inventario simboli, layout errori, GC roots, compatibilità runtime e versione ABI prima di esporli.

### 9–10. CLI e testkit (G025)

Spostare entrambi a M6.1, con aggiornamento formale della roadmap/acceptance M3.5; non considerarli implementati. `std.cli` / package cli dovrà chiarire il confine fra core e pacchetto, coerentemente con docs/17 (parse di Array<String> e CommandSpec, nessuna exit implicita). Deterministic clock/random in un testkit esplicito, isolamento per processo, nessuna variabile ambiente nascosta e nessuna modifica della sicurezza del CSPRNG in produzione.

M3.5 si chiude dopo `std.path`, re-run integrale dei test e baseline, e aggiornamento delle evidenze; non solo per spostamento della voce.

## M4.2 — Concorrenza strutturata (N=1)

### 11. Scope e tipi Task

**Correzione rispetto alla prima risposta: preferire inizialmente combinatori intrinseci a consumo ristretto di Task**, anziché introdurre subito una nuova grammatica `scope { ... }`. Docs/05 prevedono già combinatori che accettano task, ma il checker vieta parametri, ritorni e container Task per funzioni ordinarie. Un'eccezione esplicita solo per i builtin di `std.task`, verificata dal compiler, permette lo structured scope senza un ampliamento generale dei tipi.

Proposta di superficie minima da formalizzare in ADR:
```text
await std.task.join2(a: Task<A>, b: Task<B>) -> Result<(A, B), TaskError>
await std.task.try_join2(a: Task<Result<A, E>>, b: Task<Result<B, E>>)
    -> Result<Result<(A, B), E>, TaskError>
await std.task.timeout(task: Task<T>, timeout_ms: Int) -> Result<T, TaskError>
```

Notazione di contratto per **intrinseci sospensivi sotto await**, non dichiarazioni di normali async generici (ancora vietati) e non funzioni user-defined che esportano Task. Lowering diretto a un'operazione scope/join con ownership verificata. Entrano entrambi i task, li registra atomicamente prima di avviarli, li consuma una sola volta, non espone handle di scope e li attende/chiude anche in caso di cancellazione del parent. Mantenere tutti i divieti di escape/container/copia e di payload resource non sospension-safe.

Il primo slice a due figli è deliberatamente piccolo, non equivale automaticamente a scope arbitrari o a piena M4.2. Se si decide di adottare `scope { ... }` in seguito, approvare grammatica, forma del risultato, ammissione dei figli, join impliciti/espliciti e semantica di exit in ADR prima di implementarla. Non inventare closure o blocchi-espressione incidentalmente.

### 12–13. Timeout ed errori

`Int` millisecondi, clock monotonic. Enum chiuso preliminare `TaskError { Cancelled, Timeout, InvalidTimeout, Limit }`. Negative o overflow di monotonic deadline -> InvalidTimeout; zero -> Timeout senza iniziare il figlio. Validazione e ammissione fallita devono comunque disporre i task consumati senza perdita di frame/ownership. Timeout positivo: deadline calcolata al momento dell'ammissione/scheduling del figlio, non alla creazione lazy.

Le operazioni scope/timeout ritornano Result; **l'await ordinario continua a ritornare T**. Un `Task<Result<T,E>>` conserva l'errore applicativo E come payload, non lo converte in TaskError. L'errore runtime viene esposto al confine strutturato.

ADR 0052 oggi riusa esattamente stato terminale e resume reason della cancellazione: non basta rinominare Cancelled in Timeout. Introdurre metadato esplicito della causa terminale (deadline, cancellazione esplicita o derivata), validato insieme al cleanup, mantendendo completion-wins già documentato: Ready prima della consegna terminale conserva il risultato. Una deadline è cooperativa e può sforare fino al prossimo checkpoint; niente hard preemption. Se cambia il contratto binario, bump ABI e inventario simboli.

### 14. Sibling cancellation

**Preservare l'ordine di completamento già normativo in docs/05**, usando un numero di sequenza delle transizioni terminali del scheduler. Ordine sorgente soltanto come tie-break quando più completamenti vengono pubblicati nello stesso evento atomico. Il risultato non deve essere sovrascritto da cancellazioni dei fratelli causate dal primo errore.

`join2` gestisce errori di scheduling/cancellazione mantenendo gli errori applicativi come valori. `try_join2` è il join esplicitamente fail-fast per Result con lo stesso E. Alla prima failure osservata, richiesta di cancellazione ai fratelli ancora vivi, attesa di tutti gli esiti terminali/cleanup, poi restituzione del primo errore. Testare anche il caso in cui un fratello sia già Ready. Non promettere riproducibilità assoluta di quale task completi prima in presenza di tempi reali.

### 15. Risorse composite

Oggi soltanto ReadFile diretto e Result<ReadFile, FsError> sono consentiti (ADR 0019); ADR 0054 chiude soltanto using diretti ai checkpoint. Non abilitare genericamente struct/enum resource-bearing: `contains_resource`, CFG, layout/GC roots, move/match e MIR verifier devono essere estesi specificamente.

Procedere con un ADR separato per aggregati nominali di forma finita, dichiarati affine per transitività, senza copia, con controllo ricorsivo dei campi e della variante attiva. Iniziare con interi aggregati posseduti, senza partial move; vietare Array/Map, ricorsione dinamica, payload Task e crossing di await fino a revisione. Per aggregati: definire ordine inverso di acquisizione costruito e verificato dal compiler, non supporre che ordine dei campi sia cronologia di acquisto; se non dimostrabile, vietare il caso o specificare prima una regola statica alternativa. Cleanup dei soli valori inizializzati/live, esattamente una volta su tutti i confini; nessun destructor utente o unwinding. Se tale contratto viene rinviato, registrare lo scorporo e non dichiarare composite cleanup completato.

### 16–17. Reactor e worker

Timer-only in M4.2; native I/O asincrono in M4.3 previa definizione delle API, dei bounded native buffer e della cancellazione. Riutilizzare timer di wake e deadline separati. N=1 soltanto; P2 è registry/rendezvous del GC, P3 è scheduler M:N e abilitazione N>1. La local TLS identity di ADR 0055 non è un registry. Non fare claim di parallelismo multicore o di I/O non bloccante.

### 18. Limiti numerici

Conservare come hard cap iniziali i limiti esistenti in `crates/scatto-runtime/src/task.rs` e docs/24: 65.536 task vivi, 1 MiB max payload per task, 65.536 timer entry totali (wake + deadline), coda di 65.536 handle i64 (= 512 KiB logici, senza overhead), budget per dispatch 128 unità/1 ms soft quantum. Un solo slot di coda per task live, wake coalesced. Distinguere guard di poll per await dalla fairness budget.

Nuovi limiti proposti per ADR: al massimo 256 figli per scope (primo join2 ne ha due), 64 MiB complessivi di payload/frame trattenuti per runtime, da verificare con benchmark/backpressure. Quote globali e locali indipendenti; no handle senza riserva, no perdita di wake su saturazione, rilascio una sola volta. Non introdurre opzioni pubbliche di configurazione finché non sono testate; in seguito consentire solo valori positivi entro hard cap documentati e validare le relazioni tra quote. Errore di ammissione typed Limit o fallback preesistente esplicitamente documentato prima dell'implementazione.

### 19. Tokio

No nuova dipendenza ora. Scheduler/timer custom rimangono la reference N=1. Rivalutare Tokio solo con il primo adapter I/O reale sulla base di cancel/wake, footprint, compatibilità GC e benchmark; nessuna esposizione dell'executor Rust nella lingua.

## M4.5 — Packaging e distribuzione

### 20. Release layout (G029)

Host-only:
- `scatto-<version>-aarch64-apple-darwin.tar.gz`
- `scatto-<version>-x86_64-unknown-linux-gnu.tar.gz`

Dentro un'unica directory radice versionata: `bin/scatto`, **`bin/libscatto_runtime.a`** (sidecar attualmente richiesto dal resolver), manifest versione/ABI/target, README, notices e licenze disponibili, schemas/documentazione utile al toolchain. `share/scatto/std/` solo con moduli/interfacce effettivi, non directory fittizie: oggi molti std builtin sono incorporati. Non promettere std esterna installabile prima del suo contratto.

Se si preferisce un layout canonico `lib/libscatto_runtime.a`, prima modificare e testare il resolver, il doctor e la scoperta relocabile (precedenza override esplicito, compatibilità sidecar, errori deterministici); non distribuire un archivio che richieda una variabile ambiente manuale per funzionare.

Target kit separato `scatto-target-<target>-abi-<abi>-<version>.tar.gz`: runtime, ABI manifest, eventuali vere interfacce std, requisiti linker/sysroot, hash dei componenti. Nessuna dichiarazione di cross-compilation in questa fase. Smoke test su directory estratta pulita, senza Cargo/Rust installato, con linker di sistema e senza override, per build/check/run di un progetto, doctor e version JSON.

### 21. Firma

Per artifact interni di CI e test privati: SHA-256, manifest di provenienza, source commit, niente claim di release autenticata. Nessuna chiave personale inventata. Per release pubblica: firma verificabile con trust policy/rotazione/revoca approvate, SHA-256, source tag, SBOM, notices, lista target/known issues e report di riproducibilità, secondo docs/13. Pubblicazione solo su autorizzazione dell'owner; firma e permessi del release job separati dalla CI di lettura. Fino alla policy di firma approvata, niente pubblicazione.

### 22. Linux

Baseline verificata ADR 0046: Ubuntu 24.04 x86_64, GCC 13.3, Rust build toolchain 1.97.1. Per utenti gli strumenti Rust non sono un requisito. Linker via CC/cc, glibc development environment e native system libraries richieste. Verificare simboli/versioni effettivamente richiesti dal binario e dichiarare la baseline risultante, senza assumere compatibilità con distro più vecchie. Niente GCC/linker/sysroot redistribuiti.

### 23. macOS arm64

Aggiungere job su runner realmente arm64 per tag e workflow_dispatch; confermare architettura, toolchain, SDK/deployment target e riprodurre conformance + packaging + smoke test. Separare trigger release da CI normale e verificare che i tag attivino correttamente il flusso. Fino al primo run verde, evidenze macOS locali soltanto.

### 24. Licenza (D023)

Raccomandazione: `MIT OR Apache-2.0` per codice originale e materiale per cui il progetto possiede i diritti. **Serve approvazione espressa dell'owner.** Non è autorizzato chiudere D023, aggiungere dichiarazioni di licenza o pubblicare in base a questa raccomandazione. Font, brand, dipendenze e materiale esterno mantengono licenze applicabili e relative notices. D023 comprende anche registry e trademark: separare almeno la decisione licenza dalle altre voci che restano OPEN.

## Riferimenti al repository e verifiche ancora da fare

- ADR 0057: identità ordinale, E5001, deduplicazione, blocco build/run. `crates/scatto-hir/src/model.rs`, `crates/scatto-types/src/model.rs`, `checker.rs`.
- `docs/07-agent-engine.md`, `schemas/diagnostics.schema.json`, `crates/scatto-diagnostics/src/lib.rs`, `crates/scatto-build/src/project.rs`, `crates/scatto-cli/src/lib.rs`, `crates/scatto-db/src/lib.rs`: contratti di query/schema/revision e percorso reale dei dati.
- `docs/17-library-api.md`, `docs/09-stdlib.md`, `docs/02-types-and-checks.md`, G019/G025: API path e limiti del subset affine.
- ADR 0031, 0042, 0043, 0044, 0045, 0051, 0052, 0054, 0055; `docs/05-effects-concurrency.md`, `docs/24-p1-runnable-queue-contract.md`, `docs/26-p2-p3-scheduler-state-contract.md`, `crates/scatto-runtime/src/task.rs`: contratto effettivo scheduler e cleanup.
- ADR 0046, `crates/scatto-build/src/runtime.rs`, `crates/scatto-abi/src/lib.rs`, `.github/workflows/ci.yml`, `docs/06-toolchain-packages.md`, `docs/13-security-release.md`: host support, packaging, firma e governance.
- `docs/00-decisions.md`, `docs/12-roadmap.md`, `docs/19-implementation-plan.md`: aggiornare dopo approvazione owner, tracciando i gap, le scelte che cambiano contratti esistenti e le evidenze.

**Nessun file del repository è stato modificato.** Il confronto è una review statica di specifiche, ADR e codice sul branch main, non una certificazione della correttezza dell'intero compilatore o una nuova esecuzione dei test.
