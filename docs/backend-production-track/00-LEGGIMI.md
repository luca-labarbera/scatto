# SCATTO — Backend & Web Production Track
## Piano di espansione per un secondo agente di sviluppo

**Revisione:** 1.0 — 29 novembre 2026  
**Repository:** https://github.com/luca-labarbera/scatto  
**Baseline consultata:** `main`, commit `e558d044fafeb82d60067c680fc01fe4b9c74b71` (test(multicore): model frozen external roots)

### Mandato

Trasformare Scatto in un'alternativa realmente utilizzabile a Go e Rust per backend web, API, applicazioni mobili, servizi asincroni e software di rete. Conservare la sua identità: compilazione nativa Cranelift, tipi rigorosi, valori immutabili, risorse affini, effetti espliciti, toolchain semantica utilizzabile da agenti, dipendenze e runtime trasparenti.

Questo pacchetto è una proposta di estensione concreta del progetto, non una seconda roadmap che annulla quella esistente. I ticket con prefisso **BE** sono nuovi deliverable o integrazioni delimitate; M, P, X e B mantengono autorità e significato. Il codice oggi presente resta la base. Le decisioni proposte devono passare il processo ADR del repository; l'approvazione del piano non autorizza automaticamente una nuova sintassi, un ABI, licenze di terzi o una pubblicazione.

### Istruzione fondamentale: niente implementazioni parziali

Ogni ticket definisce una feature utilizzabile integralmente nel proprio perimetro. Si consegna codice completo, integrazione reale, test positivi e negativi, documentazione e benchmark ove pertinenti. Un ticket con prerequisiti non soddisfatti resta una **feature in coda**, senza API fittizie, comandi fantasma, cartelle di pacchetti vuote o esiti di successo simulati. Non si sostituisce una funzionalità con uno stub per far avanzare il ledger. Non esiste la categoria «implementato, si completerà poi».

Un perimetro v1 è deliberatamente limitato: un contratto completo per un subset preciso è una feature; un contratto pubblicato che non fa ciò che promette è un difetto. Le estensioni additive hanno ticket distinti, e sono complete al momento della loro implementazione.

### Mappa dei documenti

| File | Scopo |
|---|---|
| `01-HANDOFF-AGENTE.md` | Prompt da dare direttamente al secondo agente, collaborazione, ownership e release gate |
| `02-BASELINE-E-DIPENDENZE.md` | Cosa esiste già, cosa è in roadmap, cosa si aggiunge |
| `03-LINGUAGGIO.md` | Ergonomia, iterazione, builder, funzioni, interfacce, errori e codec |
| `04-CONTRATTI-E-SDK.md` | Primo filone indipendente: contratto versione 1, OpenAPI, SDK, compatibilità e integrazione col compilatore |
| `05-WEB-DATA-RUNTIME.md` | Backend HTTP, runtime, database, SQL tipizzato, sicurezza web |
| `06-ECOSISTEMA.md` | Librerie applicative, pacchetti, progetti completi |
| `07-TOOLCHAIN-DEPLOY-QUALITA.md` | Developer experience, deploy, misurazioni reali, gate di produzione |
| `08-PIANO-TICKET.md` | Sequenza, responsabilità, dipendenze e ordine di lavoro |
| `09-FEATURE-FUTURE.md` | Feature additive autonome fuori dalla prima release backend |
| `tickets.json` | Grafo machine-readable dei ticket |
| `contracts/contract-v1.schema.json` | Schema JSON proposto del contratto portabile |
| `contracts/example.service.json` | Esempio di contratto completo, non un'API oggi implementata |

### Come usarlo

1. Estrai l'archivio fuori dalla radice del repository. Non sovrascrivere AGENTS.md.
2. Dai al nuovo agente il file `01-HANDOFF-AGENTE.md`, tutti gli altri file dell'archivio e l'accesso al repository.
3. L'agente riallinea la baseline a HEAD corrente, verifica le ownership col principale ed esegue il primo ticket indipendente autorizzato.
4. I documenti sono in italiano per scelta progettuale; ADR, specifiche normative, codice, diagnostica canonica e documentazione da integrare nel repository vanno redatti in inglese come D028.

**Risultato dimostrativo richiesto:** un servizio di gestione progetti con utenti, PostgreSQL, API versionata, autorizzazioni, file, eventi in tempo reale, job persistiti, telemetria e client React/Expo generato. Deve essere realmente compilato e distribuito; non una dashboard che usa un mock al posto del backend.

La baseline è stata verificata tramite documenti e inventario del repository, non tramite una nuova esecuzione di test. Nessun file del repository è stato modificato per produrre questo pacchetto.
