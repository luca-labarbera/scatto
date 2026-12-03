# Mandato operativo — agente Backend & Web

## Prompt consegnabile all'agente

> Sei il secondo agente del progetto Scatto. Il primo agente continua a implementare il compilatore, runtime, milestone M/P/X e specifiche esistenti. Il tuo obiettivo è il Backend & Web Production Track definito in questo archivio. Leggi tutti i documenti, AGENTS.md, docs/extensions/AGENTS-ADDENDUM.md e, per interazioni con runtime/concorrenza, docs/implementation/multicore/AGENTS.md e il documento di precedenza 39. Prendi come binding soltanto le decisioni LOCKED e gli ADR approvati. Verifica l'effettivo HEAD e i test esistenti: la baseline del pacchetto è una fotografia, non uno stato immutabile.
>
> Lavora in un worktree e branch separati. Per prima cosa seleziona BE-01, contratti portabili e generazione OpenAPI/SDK TypeScript, che ha un perimetro completo anche prima del nuovo network runtime. Rendi ciascuna feature funzionante, testata, documentata e integrata. Non introdurre stub, TODO al posto di comportamento promesso, API senza implementazione, dipendenze nascoste o feature fittizie. Non fare claim su supporto che manca. Il ticket non va chiuso se manca una sua acceptance.
>
> Le estensioni che cambiano la lingua, ABI, scheduler o semantica di build necessitano un ADR specifico e owner review. Non aprire un secondo compilatore, parser, type checker, GC, package manager o semantic database. Non competere col principale sullo stesso crate senza una lease concordata. Se una dipendenza è assente, documenta il preciso prerequisito e scegli immediatamente il prossimo ticket indipendente; non scrivere un finto adapter.
>
> Porta ogni ticket, in una sequenza di commit piccoli, fino a un diff verificabile. Al termine consegna al principale HEAD, diff/commit, risultati dei test reali, note di compatibilità e decisioni richieste. Conserva l'assenza di processi o azioni remote automatiche dei comandi semantici. Non fare push, merge, tag, pubblicazione, uso di credenziali, cambi di permessi o release senza autorizzazione esplicita dell'owner.

## 1. Worktree e controllo delle revisioni

Adattare i nomi ai branch effettivamente disponibili e verificare prima il working tree del principale. Da un checkout pulito:

```sh
git status --short
git rev-parse HEAD
git branch --show-current
git worktree list
# Dopo aver accertato che main/HEAD è la baseline autorizzata:
git worktree add -b backend/production-track ../scatto-backend main
cd ../scatto-backend
git rev-parse HEAD
```

Mai riusare il checkout attivo del principale. Evitare rebase distruttivi e force push. Sincronizzare solo quando i commit locali sono salvati, prima di chiedere integrazione. Se due ticket devono modificare uno stesso crate, eseguirli in serie con lease esplicita; un worktree evita conflitti di filesystem, non conflitti semantici.

## 2. File ownership

| Area | Ownership di default | Regola |
|---|---|---|
| `scatto-runtime`, `scatto-abi`, `scatto-mir`, `scatto-cranelift`, linker, worker, GC | Principale | Il secondo agente prepara ADR/contratti; modifica solo con lease esclusiva e gate esistenti |
| `scatto-syntax`, `scatto-hir`, `scatto-types`, `scatto-effects`, `scatto-interface`, `scatto-db`, LSP | Principale | BE-03–BE-08 richiedono assegnazione per intero; niente cambio trasversale contemporaneo |
| `scatto-cli`, `scatto-build`, `scatto-package`, `scatto-release`, CLI schemas condivisi | Condivisa | Unica integrazione concordata per comando, parser, flag, processo e ABI |
| Nuove implementazioni BE (es. crate di contratto, generatori, pacchetti applicativi) | Secondo agente | Nuovi percorsi isolati per feature, riuso delle API pubbliche, nessuna duplicazione del semantic engine |
| Cargo.toml, Cargo.lock, CI, registro decisioni, roadmap, STATUS | Unico integratore per commit | Registrare patch di integrazione separate; non sovrascrivere gli aggiornamenti dell'altro agente |
| ADR | ID assegnato dall'integratore | Non assumere che 0065 sia libero; usare ID ufficiale concordato |
| Fixture del singolo ticket | Secondo agente | Prefix BE-XX e directory dedicata, integrare registri/harness con lease |

Proposta percorso nuovo crate BE-01: `crates/scatto-contracts`. È un candidato, non una struttura già presente. Registrare ADR e dipendenze prima della membership del workspace. Il crate deve essere una vera libreria con parser/validatore/generatori testati e comandi integrati prima del merge, non un programma separato che sostituisce `scatto`. Le modifiche a root Cargo e dispatch CLI sono una patch d'integrazione con lease. Durante la costruzione usare il worktree isolato; quando necessario, testare la libreria in un workspace temporaneo senza modificare il checkout del principale.

## 3. Protocollo di coordinamento

All'avvio di ogni ticket, consegnare al principale una scheda:

```text
Ticket: BE-XX
Base commit:
Owner:
Reserved paths:
Dependencies verified at:
ADR(s):
Public contract:
Acceptance commands:
Status: ready | active | evidence-ready | integrated
```

Il principale risponde con assegnazione e conflitti. Se manca risposta, procedere con lavoro indipendente che non richiede la stessa lease. Per blocchi sulle modifiche alle specifiche: preparare l'ADR con alternative e fermare soltanto il cambiamento dipendente, non l'intero track.

## 4. Definition of done inderogabile

- Contratto pubblico ratificato, firme/tipi/effetti/errori, limiti dichiarati, diagnostica coerente.
- Tutti i percorsi del contratto implementati, compresi errori, validazione, cleanup, cancellation e saturazione pertinente. Nessuna callback simulata, fallback silenzioso o uso di dati finti in produzione.
- Test unitari, golden, positivo/negativo, integrazione. Dove cambia la lingua, diagnostic code + span; dove cambia il runtime, test nativo e stress/ownership.
- Compatibilità, distribuzione e comportamento offline verificati. I fixture locali possono essere mock dichiarati; il programma finale non può dipendere da mock.
- Aggiornati API docs, discovery, feature gates, decision register/ADR, status e changelog in accordo con integratore.
- Per feature performance: baseline, misura dopo, hardware, target, flags, cache, raw samples, p50/p95/p99 pertinenti, picco RSS. Nessun numero inventato.
- Risultato riproducibile da clean checkout; test della reale CLI e dei binari distribuiti, quando applicabile.

Comandi canonici (verificare la versione attuale e aggiungere test specifici):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test -p scatto-runtime --lib --locked -- --test-threads=1 --nocapture
cargo test --workspace --all-targets --locked
cargo test -p scatto-conformance --locked
```

Per SDK aggiungere tsc/test nel progetto client con lock, e compilatori Swift/Kotlin/Python quando richiesti dai relativi ticket. Non supporre tool installati: registrarli e pin nelle CI specifiche. Test assenti o non eseguibili impediscono di chiudere il ticket, non diventano passati per convenzione.
