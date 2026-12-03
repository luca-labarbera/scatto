# SCATTO — Backend & Web Production Track
## Piano di espansione per un secondo agente di sviluppo

**Revisione:** 1.0 — 29 novembre 2026\
**Repository:** https://github.com/luca-labarbera/scatto\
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
| [status snapshot, 2026-11-29](STATUS-2026-11-29.md) | Stato dei ticket, prerequisiti e verifiche effettive |

### Come usarlo

1. Leggi il [mandato backend](01-HANDOFF-AGENTE.md) insieme alle [istruzioni del repository](../../AGENTS.md).
2. Usa la baseline storica per ricostruire il contesto e il registro backend per verificare lo stato effettivo.
3. Riallinea la baseline a HEAD corrente, verifica le assegnazioni dei componenti condivisi e scegli il primo ticket indipendente.
4. La proposta originale è in italiano. ADR, specifiche normative, codice, diagnostica canonica e documentazione integrata seguono l'inglese previsto da D028.

**Risultato dimostrativo richiesto:** un servizio di gestione progetti con utenti, PostgreSQL, API versionata, autorizzazioni, file, eventi in tempo reale, job persistiti, telemetria e client React/Expo generato. Deve essere realmente compilato e distribuito; non una dashboard che usa un mock al posto del backend.

La fotografia originale si basava su documenti e inventario del repository. I risultati dei test rieseguiti dopo l'importazione sono nel registro backend.
