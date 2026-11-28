# Audit tecnico indipendente di Scatto

28 novembre 2026 · macOS arm64

> Nota di conservazione: il rapporto è uno snapshot puntuale del checkout
> `e4649405d5b3dc04278b26cc9b1d3c0368d250b9` e della copia M4.1 delle 10:47.
> La directory `../scatto-audit-b58jbw1l/` con le prove grezze (9,1 GiB) è
> mantenuta fuori dal repository Git; i link servono a ritrovare le prove
> locali, non a risolvere su GitHub. Gli interventi successivi sul checkout
> live sono registrati in `STATUS.md`.

## Perimetro e verdetto

I risultati della **baseline committata** si riferiscono a `e4649405d5b3dc04278b26cc9b1d3c0368d250b9`, ABI 0.12.0. I risultati **M4.1** si riferiscono alla copia del lavoro in corso catturata alle 10:47:12 CET, su quello stesso HEAD. Le copie sono isolate dal checkout di sviluppo. Il [manifest dello snapshot](../scatto-audit-b58jbw1l/snapshot.sha256) copre 295 file e ha SHA-256 `61db3c1209ba85152ec4a75e1c809c374e575f82b8c955d2db66bd8d63ad1734`. Il checkout live è avanzato durante l'audit. Tutte le prove sono locali, su un solo host.

Il percorso sincrono produce eseguibili nativi corretti nei workload misurati. I tempi rispettano i target proposti per startup, build 10k e modifiche W2 su questo host. Restano due difetti di correttezza che consentono a `check` di approvare un progetto per cui `build` termina con un errore interno. La compilazione separata prevista dal gate M2 manca ancora nel percorso reale. M4.1 dimostra task lazy e await annidati, con la sospensione riprendibile ancora aperta.

L'analisi incrocia istruzioni, specifica, addendum, roadmap, ADR, stato, implementazione e prove pubbliche. La revisione del sorgente è stata mirata ai percorsi e alle invarianti descritti nel report, senza attestazione riga per riga di tutte le crate. Le prove di sicurezza si limitano alla revisione delle invarianti e alle fixture locali. Il report non attesta memory safety generale, isolamento OS o conformità su Linux.

## Problemi e priorità

| ID | Gravità | Stato | Riscontro |
|---|---|---|---|
| A01 | Alta | Baseline, riprodotto | `let _ = num.checked_add(...)` viola il contratto su `Result`, passa `check` e fallisce `build` con exit 70. |
| A02 | Alta | Snapshot M4.1, riprodotto | Una dichiarazione async valida mai chiamata fa fallire il backend se ha parametri o ritorno non-Unit. |
| A03 | Alta come gate architetturale | Baseline, percorso verificato | Il memo di parsing per file rimane fuori dal percorso check/LSP. Nessuna separazione semantica o nativa fra moduli. |
| A04 | Media | Baseline, riprodotto | Un pattern di tipo errato genera `E9001` e un falso diagnostico di irraggiungibilità oltre all'errore originale. |
| A05 | Media, alta se usato come confine di sicurezza | M3.5, limite documentato | Controllo canonico e I/O sul path avvengono in operazioni distinte. L'uso con directory modificabili da soggetti non fidati richiede una garanzia diversa. |
| A06 | Media | Snapshot M4.1, riprodotto | Due test con aspettative legacy falliscono. Fmt e Clippy bloccano il gate sullo snapshot. |
| A07 | Media | Baseline, costo osservato | Aggiornamenti Array/Map copiano la struttura. Array append ripetuto produce lavoro quadratico. |
| A08 | Media | Baseline, riprodotto | Su una copia pulita la ricetta del benchmark release richiede una dipendenza debug e può selezionare una toolchain incompatibile. |
| A09 | Bassa | Baseline, riprodotto | Stato di disponibilità frammentato fra README, documentazione più recente, ADR e catalogo del CLI. Il setup parziale del compilatore manca del runtime sidecar. |

### A01 · Scarto di un Result accettato dal checker

```scatto
import std.num

fn main() -> Unit {
    let _ = num.checked_add(9223372036854775807, 1)
}
```

`check --json` restituisce `success: true`, exit 0 e diagnostici vuoti. `build --release --offline --locked` restituisce exit 70, `checked numeric result has no layout`. Il contratto pubblicato vieta lo scarto di un `Result` con `_`. Il ramo `HirStmt::Let` controlla lo scarto dei valori con risorse e qui accetta un `Result<Int, NumericError>`. Aggiungere il controllo statico con il diagnostico pubblico previsto per lo scarto e span esatto. Coprire sia lo scarto vietato sia il lowering di un risultato correttamente gestito. Riferimenti [linguaggio](docs/01-language.md), [regole e diagnostici](docs/02-types-and-checks.md), [checker](crates/scatto-types/src/checker.rs#L1100), [backend](crates/scatto-cranelift/src/backend.rs#L3090), [risultati del probe](../scatto-audit-b58jbw1l/evidence/probe.json).

### A02 · Wrapper async senza tipo del payload

Nello snapshot M4.1, il programma che dichiara `async fn double(value: Int) -> Int { return value * 2 }` senza chiamarla e stampa `42` da un `main` sincrono supera `check --json`. `build --offline --locked` termina con exit 70 e `async poll payload type is missing`. `declare_async_polls` inserisce tutte le funzioni async fra i target e quando trova `TaskCreate` registra il relativo tipo del payload. Un target privo di creazione può quindi arrivare a `define_async_poll` con dati incompleti. Allineare i wrapper alle creazioni effettive includendo l'entry indipendente, oppure derivare il payload dalla firma con un'unica regola. Testare una dichiarazione inutilizzata e il passaggio da inutilizzata a chiamata. Riferimenti [repro](../scatto-audit-b58jbw1l/evidence/m41-unused/src/main.scatto), [log](../scatto-audit-b58jbw1l/evidence/m41-unused.log), [backend M4.1](../scatto-audit-b58jbw1l/current/crates/scatto-cranelift/src/backend.rs#L371).

### A03 · Compilazione incrementale

`parsed_source` memorizza hash, conteggio nodi e diagnostici. `analyzed_workspace` legge il testo di tutti i file e invoca `scatto_hir::analyze`, che riparsa ogni modulo. Gli overlay LSP invocano lo stesso snapshot di analisi/check. Il test di riuso chiama direttamente `WorkspaceState::parse`, quindi può passare anche se un edit reale riparsa i moduli immutati. La cancellazione e il rifiuto delle richieste con revisione obsoleta hanno evidenza di test. La cancellazione osservata è quella delle richieste in coda, con analisi a granularità di pacchetto.

Il build valida sorgenti ed entry prima del lookup dell'eseguibile. Il cache hit salta MIR, oggetto e link. Una modifica privata che conserva le interfacce invalida comunque la revisione intera e produce un nuovo oggetto di programma. Gli hash di superficie, layout, corpi generici e codice privato sono distinti, ma oggi non abilitano il riuso downstream. Il ledger descrive correttamente il limite HIR/check a pacchetto. Il risultato sulla memoizzazione per file vale per la query isolata e va esplicitato nel gate M2.4.

Collegare il parsing per file al percorso di analisi, con test LSP/check che conti i parse e confronti diagnostici warm/clean. Mantenere esplicito il gate M2 di riuso downstream fino a misurazione o decisione architetturale approvata. L'invalidazione per funzione è già documentata come futura. Riferimenti [query DB](crates/scatto-db/src/lib.rs#L35), [analisi HIR](crates/scatto-hir/src/analysis.rs#L100), [LSP](crates/scatto-lsp/src/lib.rs#L431), [build](crates/scatto-build/src/project.rs#L292), [gate](docs/12-roadmap.md).

### A04–A09 · Diagnostici, runtime, verifiche e documentazione

- **A04.** In un `match` su `Option<String>`, `Ok(input)` riceve correttamente `E2018`. Il riferimento a `input` nello stesso braccio produce `E9001 local read has no inferred type`, mentre il braccio successivo riceve anche `E2011`. Conservare il diagnostico primario, propagare il tipo di recupero attraverso il binding invalido ed escludere quel pattern dall'analisi di raggiungibilità. Aggiungere il test completo con codice e span. [Sorgente della prima prova JSON](../scatto-audit-b58jbw1l/evidence/json-first.scatto), [checker](crates/scatto-types/src/checker.rs#L4395).
- **A05.** Gli adapter read/open autorizzano un percorso canonico e lo usano con `File::open`. Il write canonizza la directory padre e usa un file temporaneo nella stessa directory più rename. La finestra di race è già dichiarata per il read nell'API. La verifica dell'autorità tramite path e l'uso successivo restano distinti anche nel write. Per usare il restricted run come confine contro modifiche concorrenti del filesystem, fissare il riferimento alla directory durante le operazioni o respingere l'operazione quando questa garanzia manca. Fino a quel punto mantenere esplicita la garanzia di preflight e policy applicativa. [Contratto effetti](docs/05-effects-concurrency.md), [runtime](crates/scatto-runtime/src/lib.rs#L454), [read](adr/0020-m3.5-file-read-path-policy.md), [write](adr/0022-m3.5-atomic-write.md).
- **A06.** `parse_fixtures.rs:143` si aspetta `E0003` da `examples/http.scatto` al parsing. `resolution.rs:797` usa il vecchio gate per provare lo stop della fase HIR. Mantenere il test di perdita zero del CST, dare al test HIR un costrutto ancora gated e verificare la fase reale di rifiuto per gli adapter HTTP. Sullo snapshot `cargo fmt --check` termina 1 e Clippy termina 101 con tre `collapsible_if` e un `unnecessary_cast` in `task.rs`. Sono esiti della copia delle 10:47, non dello stato live. [Test completi](../scatto-audit-b58jbw1l/evidence/test-current-all.log), [Clippy](../scatto-audit-b58jbw1l/evidence/clippy-current.log).
- **A07.** `array.push` alloca un array e copia il prefisso. `map.insert` cerca la posizione, rialloca, copia e ricostruisce la tabella. Preservano alias immutabili ma hanno costo lineare per aggiornamento. In una prova con N = 2k/4k/8k/16k append, RSS di picco 17,7/36,9/52,9/53,0 MiB, un processo per N; tutti gli output corrispondono a N. Usare campioni più lunghi prima di fissare una soglia di performance e documentare subito la complessità effettiva. [Implementazione Array](crates/scatto-runtime/src/lib.rs#L2437), [Map](crates/scatto-runtime/src/lib.rs#L2731), [misure grezze](../scatto-audit-b58jbw1l/evidence/probe.json).
- **A08.** Su copia pulita la build release del CLI e dell'harness riesce. Il primo `scatto-bench run` si ferma cercando `target/debug/deps/libgetrandom-*.rlib`. Dopo la build debug, selezionare esplicitamente il rustc Rustup ha prodotto `E0514` con un rlib compilato dal rustc Homebrew della stessa versione. Con rustc Homebrew effettivo la run è riuscita. Passare all'harness un archivio Cargo già costruito o eliminare il lookup implicito di rlib debug. [Ricetta](benches/README.md), [runner](benches/scatto-bench/src/runner.rs#L1119).
- **A09.** README ed esempi conservano avvertenze della specifica iniziale. Il README di stato si ferma a M3.5 nella quickstart e documenta M3.6 più avanti. `cli search` individua flag reali, mentre disponibilità delle firme, esempi e prerequisiti di installazione richiedono letture separate. Favorire una pagina di avvio marcata con revisione/ABI e due esempi eseguiti dalla CI già prevista. La guida dovrebbe chiarire come ottenere il sidecar con una build selettiva del CLI. [README](README.md), [guida esempi](docs/15-examples-guide.md), [API](docs/17-library-api.md).

## Prestazioni

Mac16,8, Apple M4 Pro, 12 core, 24 GiB, macOS 27.3 (26C5047e), AC, SSD, Rust 1.97.1, Go 1.26.1, Apple clang 21.0.0, Cranelift 0.138.0. CLI Scatto release. Il benchmark ufficiale misura la build Scatto di default, il confronto Rust con `rustc -O` e Go con `go build`. Cache di artefatti Scatto isolata, filesystem page cache del sistema non controllata. L'agente sul checkout live poteva usare la stessa macchina. RSS sempre massimo osservato da `time -l`; per compilazioni con subprocess non rappresenta la somma delle RAM contemporanee dell'intero albero. I p95 su 3 o 10 campioni sono fragili.

### W0–W4, 22/22 casi corretti

| Caso | N | p50 / p95 ms | RSS picco MiB | Eseguibile byte |
|---|---:|---:|---:|---:|
| Startup CLI | 20 | 6,43 / 6,51 | 2,5 | — |
| W0 Scatto check | 20 | 6,45 / 6,51 | 3,8 | — |
| W0 Scatto build, cache vuota | 20 | 57,83 / 67,85 | 45,4 | 409.120 |
| W0 Scatto build, cache hit | 20 | 18,59 / 22,69 | 4,1 | 409.120 |
| W0 Scatto run nativo | 20 | 6,46 / 6,61 | 1,6 | 409.120 |
| W0 Rust compile | 10 | 80,64 / 147,51 | 87,4 | 431.432 |
| W0 Rust run nativo | 20 | 6,47 / 6,57 | 1,6 | 431.432 |
| W0 Go compile | 10 | 159,01 / 2.167,03 | 317,5 | 2.492.450 |
| W0 Go run nativo | 20 | 6,45 / 6,50 | 4,0 | 2.492.450 |
| W1 10k check | 20 | 24,46 / 25,35 | 24,6 | — |
| W1 10k build, cache vuota | 20 | 99,22 / 104,79 | 45,5 | 409.120 |
| W1 100k check | 3 | 179,12 / 188,76 | 198,6 | — |
| W2 no-op, 100 moduli | 20 | 24,65 / 25,13 | 7,0 | 433.136 |
| W2 modifica foglia | 20 | 69,73 / 75,16 | 45,3 | 433.136 |
| W2 modifica interfaccia | 20 | 74,40 / 78,71 | 46,3 | 433.136 |
| W3 generics, build + run | 20 | 93,21 / 165,14 | 5,4 | 431.440 |
| W4 dati/JSON, run | 20 | 30,90 / 31,60 | 9,1 | 491.936 |
| W4 dati/JSON, run GC stress | 20 | 482,77 / 654,58 | 2,4 | 491.936 |

W0 verifica lo stesso stdout aritmeticamente banale (`42`) anche in Rust e Go. I profili di ottimizzazione e le condizioni di cache tra compilatori sono diversi. Il p95 Go include il riempimento della cache Go. W4 deve stampare `33856\n5\n1146880\n`, verificato su tutti i campioni. Il report grezzo identifica la revisione come `unknown` perché la copia è un export Git privo di `.git`; il commit di origine è registrato separatamente. [JSON grezzo](../scatto-audit-b58jbw1l/evidence/bench-full.json), [tutti i casi](../scatto-audit-b58jbw1l/evidence/bench-full.md).

Sul cold W0 le mediane interne sono 34,17 ms link, 8,46 ms lookup/identità e 0,31 ms Cranelift. Sul warm W0, 8,69 ms lookup/identità e 0,17 ms check. Sul cold W1 10k, 35,81 ms link, 18,91 ms codegen e 18,18 ms check. Sul W2 il check interno cambia poco fra no-op (4,88 ms) e modifica foglia (4,73 ms), mentre quella modifica aggiunge 8,53 ms di codegen e 34,42 ms di link. La rehash di compilatore/runtime/linker concorre al lookup e si può misurare separatamente prima di introdurre una memorizzazione sicura dell'identità. Il budget daemon di 50 ms non è stato misurato.

Distribuzione CLI/archivio Cargo 9.458.368 + 7.401.400 = 16.859.768 byte, SDK escluso. Il sidecar prodotto dall'harness misura 7.599.416 byte e porta il totale con quello specifico archivio a 17.057.784 byte. Cache logica del singolo W0 409.748 byte e dist 409.120; W2 no-op 433.764 byte e dist 433.136; W2 edit 9.109.044 byte per caso a fine campionamento. Zero package bytes per questi workload. `cache prune` è esplicito, ha test LRU/dry-run/entry in uso e soft limit da 512 MiB. Nessuna saturazione a 512 MiB misurata. [Identità cache](crates/scatto-build/src/project.rs#L525), [LRU](crates/scatto-cache/src/lib.rs#L478), [ADR 0030](adr/0030-m3.6-package-resolution-and-cache-limits.md).

### Confronto indipendente con lavoro effettivo

Loop intero di 2 milioni di iterazioni, risultato atteso derivato con `pow(48271, 2000000, 2147483647) = 24123260`. 3 warmup, 10 compilazioni e 20 run per lingua, ordine delle lingue randomizzato con seed 401. Compilazioni release; Rust controlla overflow esplicitamente e Go controlla il prodotto prima della moltiplicazione. Il divisore e il limite inferiore del contatore sono fissi. Scatto usa una cache hit, Go riusa le dipendenze compilate e Rust esegue ogni volta `rustc` sulla singola unità. Il confronto tempi build rappresenta questi percorsi effettivi.

| Linguaggio | Build p50 / p95 ms | Build RSS MiB | Run p50 / p95 ms | Run RSS MiB | Byte |
|---|---:|---:|---:|---:|---:|
| Scatto | 20,70 / 32,84 | 4,2 | 42,67 / 122,12 | 1,6 | 431.552 |
| Rust | 84,12 / 113,30 | 93,9 | 40,44 / 126,95 | 1,6 | 431.736 |
| Go | 42,87 / 57,81 | 25,7 | 10,93 / 33,59 | 4,0 | 2.492.466 |

Il loop Go è sensibilmente più rapido in questo campione. La dispersione lascia poco margine per ordinare Rust e Scatto. Il backend Scatto invoca helper nativi per le operazioni intere checked; misurare il costo con un profilo prima di cambiare codegen. Sottrarre al massimo la latenza di startup con un protocollo dedicato, e preservare la semantica dei trap. [Script](../scatto-audit-b58jbw1l/evidence/bench-loop.py), [sorgenti](../scatto-audit-b58jbw1l/evidence/apps/loop), [campioni](../scatto-audit-b58jbw1l/evidence/bench-loop.json).

## Runtime, ABI e sistema dei tipi

- **Architettura nativa.** Lexer/CST lossless, risoluzione HIR, controllo tipizzato, MIR, verifica separata, Cranelift e linker di sistema hanno confini identificabili. I test negativi MIR coprono forma CFG, tipi e usi invalidi, con il C harness al confine nativo. Le parti più concentrate sono checker, backend, runtime e verifier. A01 e A02 mostrano invarianti di lowering oggi verificate tardi. Aggiungere accertamenti sui valori prodotti e sui tipi dei payload al confine checked IR/MIR, con test end-to-end che affianchino `check` e `build`. [Pipeline](docs/03-compiler.md), [verifier](crates/scatto-mir/src/verify.rs#L43), [test nativi](crates/scatto-conformance/tests/native_mir.rs).
- **Precisione e durata delle root.** Il collector è mark/sweep non-moving, con frame espliciti, descrittori e soglia iniziale di 4 MiB che cresce col live set. I test Rust coprono un ciclo costruito al confine interno e la sua raccolta, root bilanciate, payload annidati, adattatori stringhe e container sotto stress. Scatto sorgente non espone un costruttore di cicli in questa fase. Il backend registra slot di valori gestiti e li ispeziona attraverso i frame. Misurare la ritenzione con frame longevi e molti slot gestiti prima di attribuire crescita RSS a leak. [Collector](crates/scatto-runtime/src/lib.rs#L1491), [test dei cicli](crates/scatto-runtime/src/lib.rs#L4347), [generazione root](crates/scatto-cranelift/src/backend.rs).
- **Smoke su memoria.** Un loop esegue `to_utf8`/ `from_utf8` di una stringa Unicode 50.000 e 500.000 volte. Produce rispettivamente 300.000 e 3.000.000, con e senza stress. Nel campione il picco RSS resta circa 10,7 MiB in modalità normale e 1,6 MiB in stress a entrambe le cardinalità. Il test copre un live set sostanzialmente fisso. Heap di lunga durata, allocator nativo e input massimi non sono stati profilati con strumenti di leak detection. [Probe e log](../scatto-audit-b58jbw1l/evidence/probe.json).
- **Controlli statici.** Type mismatch fra larghezze intere `E2001`, match Bool non esaustivo `E2010`, accesso a campo inesistente `E2005`, Console da funzione pura `E3001` e scarto di valore affine `E4003` verificati via CLI con diagnostico e span registrati. L'overflow aritmetico generato stampa il trap e termina 70. 100 espressioni deterministiche con cinque operazioni, segni misti sul dividendo e risultato calcolato da un oracolo Python corrispondono esattamente. Questo campione non rimpiazza i casi limite per tutte le larghezze o l'equivalenza MIR/native. [Probe](../scatto-audit-b58jbw1l/evidence/probe.py).
- **Affinità e ABI.** Il checker traccia proprietà e riconcilia i rami. Il lowering inserisce cleanup di `using` al fallthrough e prima di return, break, continue e propagazione errore. Il runtime nativo usa handle con generazione e un archivio separato. Sono presenti fixture per più aperture della capacità della tabella e per gli edge di cleanup. Il runtime usa puntatori intra-process con precondizioni ABI e descrittori del compilatore. Il passaggio a native adapter di terze parti resta subordinato al suo gate. Prima del gate M4, pretendere rationale e test per i nuovi punti unsafe di `task.rs`; i blocchi di allocazione/copia in `AlignedPayload` non hanno rationale locale, anche se la firma esportata documenta la precondizione. [Cleanup MIR](crates/scatto-mir/src/lower.rs#L1567), [ABI](docs/04-runtime-abi.md), [task runtime](../scatto-audit-b58jbw1l/current/crates/scatto-runtime/src/task.rs#L23), [istruzioni](AGENTS.md).
- **Task e GC.** Nel nativo di M4.1 passano entry async, lazy execution, await annidati e aggregati. I test runtime coprono Pending/Ready via callback di prova, transizioni, validazione dei descrittori, handle e cancellazione prima dell'avvio. Il codice emesso chiama il corpo ordinario e restituisce sempre Ready. Un await annidato drena il task mantenendo il caller sullo stack nativo. L'ADR provvisorio dichiara esplicitamente questo confine. Lo snapshot delle root scorre gli slot della tabella a ogni GC; il costo con molti task resta da misurare. La roadmap M4.1 richiede già frame sospendibile. Verificare una sospensione generata dal compilatore che restituisca Pending, raccolga con catture gestite vive e riprenda nello stato corretto. [ADR M4.1](../scatto-audit-b58jbw1l/current/adr/0031-m4.1-lazy-task-runtime.md), [poll wrapper](../scatto-audit-b58jbw1l/current/crates/scatto-cranelift/src/backend.rs#L412), [tabella task](../scatto-audit-b58jbw1l/current/crates/scatto-runtime/src/task.rs#L77).
- **Offline e autorizzazioni.** Resolver locale exact/caret con backtracking limitato, lock canonico, verifica archivi e test contro manomissione ed estrazione non valida. CLI richiede esplicitamente `env` anche con richiesta nel manifest. LSP non carica i package come check/build, limite già dichiarato da M3.6. Per le promesse del motore semantico unico su progetti con dipendenze, serve parità di input prima di pubblicizzare parità di diagnostica. [Contratto](docs/06-toolchain-packages.md), [package](crates/scatto-package/src), [policy](crates/scatto-build/src/permission.rs).

## Test, copertura e fuzzing

| Copia | Workspace test | Fmt check | Clippy con `-D warnings` |
|---|---|---|---|
| Baseline | 466 passati, 0 falliti, 9 helper ignorati dal runner | 0 | 0 |
| M4.1 alle 10:47 | 484 passati, 2 falliti, 9 helper ignorati dal runner | 1 | 101 |

Gli helper ignorati sono invocati come processi figli da test genitore. Nello snapshot M4.1 entrambi i test in `native_mir` passano. In baseline unit, fixtures, CLI, C ABI e native sono stati eseguiti; non ho eseguito test su un secondo host/target. [Log baseline](../scatto-audit-b58jbw1l/evidence/test-baseline.log), [log M4.1](../scatto-audit-b58jbw1l/evidence/test-current-all.log).

Copertura baseline con `-C instrument-coverage`, eseguibili Cargo workspace, 227 profili raccolti e LLVM 22.1.8. Aggregazione dei soli sorgenti `src/` delle crate e del benchmark, incluse unit inline. LLVM ha segnalato 38 funzioni con dati non corrispondenti nella fusione delle mappature; questi dati sono indicativi e vanno ripetuti con una configurazione che elimini il warning prima di usarli come gate. [Conteggi](../scatto-audit-b58jbw1l/evidence/coverage-summary.json), [warning](../scatto-audit-b58jbw1l/evidence/coverage.log).

| Modulo | Righe | Regioni |
|---|---:|---:|
| Workspace | 24.156/34.592 (69,8%) | 69,8% |
| Syntax | 87,8% | 90,0% |
| HIR | 82,4% | 81,7% |
| Types | 78,9% | 77,3% |
| MIR | 68,5% | 73,7% |
| Cranelift | 52,4% | 50,8% |
| Runtime | 88,7% | 86,5% |
| DB | 65,4% | 64,1% |
| Build | 61,7% | 64,6% |
| CLI | 44,6% | 39,7% |
| Package | 67,7% | 75,2% |

Il repository ha smoke deterministici del parser ASCII e del parser JSON, quest'ultimo con 4.096 input. Il probe indipendente ha eseguito 240 mutazioni riproducibili di un programma breve, inclusi caratteri non ASCII, con 32 check validi, 208 invalidi, zero crash o E9xxx in quel corpus. Il caso A04 è emerso separatamente dalla prova applicativa. La strategia della specifica include fuzz per cache/manifest/checker/ABI, sanitizzatori e un interprete di riferimento MIR. Il corpus e la ricerca nel checkout non forniscono evidenza di una pipeline di fuzzing/sanitizzazione continuativa o di un confronto generale MIR/native. Prima di M4.5 concentrare la conformance sui nuovi confini async/ABI e sui casi maturi di checker/backend divergenti. [Test parser](crates/scatto-syntax/tests/parser.rs#L259), [test JSON](crates/scatto-runtime/src/json.rs#L1243), [protocollo](docs/11-testing-benchmarks.md).

## Prova agentic coding con la sola documentazione pubblica

Ho congelato i sorgenti della prova prima di consultare il backend, usando README, guida esempi, grammatica, specifica del linguaggio, firme pubbliche e documenti degli argomenti/JSON. Nessuna ricerca del sorgente del compilatore per dedurre sintassi o firme. Le correzioni della prima prova usano il diagnostico e il contratto pubblico. Il protocollo B/W7 e A1/A2 su held-out tasks richiede un campione più ampio. Questa è una prova locale di un agente e tre programmi.

| Programma | Esito |
|---|---|
| Esempio pubblico Result | (42), exit 0. Ricompilato in progetto manifest minimo. |
| Estrazione JSON da argomento | Primo tentativo confonde `array.get` con un'operazione che ritorna Result. L'API `docs/17-library-api.md` specifica Option e permette la correzione. Importi `42`, decimale `-2`, argomento mancante `-1`, permesso mancante `E3002`, input valido con GC stress `42`. |
| Loop numerico nativo | (24123260), exit 0. Lo stesso sorgente Scatto è stato usato nel confronto Rust/Go. |

La frizione principale è trovare lo stato effettivo fra documenti marcati DESIGN e firme già attive, più il requisito del sidecar quando si compila solo il CLI. Il diagnostico A04 complica la correzione di un errore di pattern altrimenti locale. Da mantenere la distinzione fra un'istruzione di scoperta (`cli search`) e l'evidenza che l'esempio corrisponde all'ABI corrente. [Programmi](../scatto-audit-b58jbw1l/evidence/apps), [primo log](../scatto-audit-b58jbw1l/evidence/docs-only-first.log), [run corrette](../scatto-audit-b58jbw1l/evidence/docs-only.log).

## Gate prima di proseguire oltre M4

1. Chiudere A01/A02 con regole o rappresentazioni coerenti, più prove congiunte check/build/run. Sistemare il recupero A04 e rendere verdi workspace, fmt e Clippy sullo stesso commit.
2. Chiudere il gate di sospensione di M4.1 secondo ADR. Verificare frame e root su Pending/Ready reali, cleanup, proprietà affine e gestione delle cancellazioni previste per ciascuna fase. Reactor, scope e timeout restano M4.2.
3. Correggere o riesaminare formalmente A03. Richiedere evidenza di produzione sul riuso per file, equivalenza cold/warm e classificazione esplicita del riuso downstream rispetto al gate M2. Tenere A08 nella stessa serie di controlli riproducibili.
4. Prima di dichiarare M4 verificata, eseguire client e server HTTP locali, TLS verificato, limiti/chiusura e conformance su Apple arm64 e Linux x86_64 come da M4.3–M4.5. Misurare la distribuzione reale con entrambi i target kit. Documentare il limite sui path concorrenti o implementare una garanzia coerente prima di usarli come confine ostile. L'isolamento Linux/macOS completo è già governato da X4.2/X4.3.
5. Lasciare le lacune nei loro gate. `std.path` (G019) e il subset CLI/testkit (G025) sono decisioni M3.5 ancora aperte. Refinement, typed holes, MCP semantico e rewrite restano M5. Doc generator e audit lock sono X1.1/X1.2 pianificati. Interop/Go SDK, registri remoti firmati e pacchetti avanzati mantengono i rispettivi prerequisiti. [Roadmap](docs/12-roadmap.md), [blocchi noti](docs/19-implementation-plan.md), [addendum](docs/extensions/25-roadmap-integration.md).

## Riproduzione

Dalla copia isolata conservata accanto al repository. `AUDIT_ROOT` individua la directory che contiene `baseline`, `current` ed `evidence`. Entrambe le copie hanno usato una cache locale duplicata via copia APFS, con dipendenze già installate. Gli artefatti Rust, le cache degli eseguibili e i programmi di prova sono all'esterno del checkout principale.

```sh
export AUDIT_ROOT=/Volumes/SSD/Codex/scatto/scatto-audit-b58jbw1l
export SCATTO_CACHE_ROOT="$AUDIT_ROOT/.cache"

for snapshot in baseline current; do
  cd "$AUDIT_ROOT/$snapshot" || exit 1
  ./scripts/cargo test --workspace --offline --locked --no-fail-fast
  ./scripts/cargo fmt --all -- --check
  ./scripts/cargo clippy --workspace --all-targets --offline --locked -- -D warnings
done

cd "$AUDIT_ROOT/baseline" || exit 1
./scripts/cargo build --offline --locked --release -p scatto-cli -p scatto-bench
./scripts/cargo build --offline --locked --release -p scatto-runtime
export TMPDIR="$AUDIT_ROOT/evidence/tmp"
mkdir -p "$TMPDIR"
export RUSTC="$(command -v rustc)"
target/release/scatto-bench run --profile full \
  --scatto "$PWD/target/release/scatto" \
  --output "$AUDIT_ROOT/evidence/bench-full.json"
target/release/scatto-bench report --input "$AUDIT_ROOT/evidence/bench-full.json" \
  --format markdown --output "$AUDIT_ROOT/evidence/bench-full.md"

sh "$AUDIT_ROOT/evidence/run-apps.sh"
python3 "$AUDIT_ROOT/evidence/bench-loop.py"
python3 "$AUDIT_ROOT/evidence/probe.py"
```

Per A02, dopo i test del CLI della copia corrente.

```sh
cd "$AUDIT_ROOT/evidence/m41-unused" || exit 1
export SCATTO_HOME="$PWD/home"
export SCATTO_RUNTIME_ARCHIVE="$AUDIT_ROOT/current/target/tmp/cli-m1.5-runtime/libscatto_runtime.a"
"$AUDIT_ROOT/current/target/debug/scatto" check --json
"$AUDIT_ROOT/current/target/debug/scatto" build --offline --locked
unset SCATTO_HOME SCATTO_RUNTIME_ARCHIVE
```

Per la copertura, usando una directory profili vuota per ogni ripetizione.

```sh
cd "$AUDIT_ROOT/baseline" || exit 1
CARGO_TARGET_DIR="$AUDIT_ROOT/target-cov" \
RUSTFLAGS="-C instrument-coverage" \
LLVM_PROFILE_FILE="$AUDIT_ROOT/evidence/profiles/%m-%p.profraw" \
  ./scripts/cargo test --workspace --offline --locked --no-fail-fast \
  --message-format=json > "$AUDIT_ROOT/evidence/coverage-tests.log" 2>&1
python3 "$AUDIT_ROOT/evidence/coverage.py" /opt/homebrew/opt/llvm@22/bin
```

Le segnalazioni A01–A04, con i riproduttori, sono state inviate alla chat di implementazione durante l'audit. Nessun fix è stato applicato direttamente dal revisore.
