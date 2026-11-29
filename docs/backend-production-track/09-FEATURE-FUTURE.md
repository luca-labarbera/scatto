# Catalogo di nuove feature future

Queste sono feature **autonome**, volontariamente fuori dal perimetro della prima release backend. Non sono parti mancanti di una feature BE dichiarata completa. Nessun package, comando, opzione, stub o export anticipato. Ognuna deve avere un proprio ADR, contratto completo e gate quando viene assegnata.

| Feature | Deliverable completo | Dipendenza | Acceptance futura |
|---|---|---|---|
| F-01 | gRPC/Protobuf client/server typed e interoperabili | BE-09/25, M4.3 | protocolli standard, codegen, streaming, local integration con almeno due linguaggi, schema evolution |
| F-02 | HTTP/3 e server TLS diretto se non presenti nella base | BE-10 | protocol conformance, verified TLS, fallback dichiarato, real target tests |
| F-03 | Password login + MFA | BE-12 | password hashing audited, enrollment, verification, recovery, session rotation, secure account lifecycle e test |
| F-04 | Broker NATS/AMQP/MQTT | BE-14 | adapter per broker reale, ack/ordering/retry semantics, reconnect/backpressure, bounded delivery |
| F-05 | WASM per logica pure/shared DTO | BE-08, backend decision | native AOT preservato, cross-backend equivalence, effects/sandbox contract, real host runtime |
| F-06 | Frontend UI framework Scatto | BE-09/16/24, F-05 se richiesto | component model, routing, hydration/state, accessibility, build e browser tests; no app "mock UI" |
| F-07 | Cross compilation macOS -> Linux e Windows | BE-19 | toolchain/SDK license, conformance per target, execute real binaries |
| F-08 | Advanced memory optimisation | P6/P7, BE-04 | profiling bottleneck, GC/allocator correctness e measured improvement; nuovo ABI se necessario |
| F-09 | Optimizer avanzato / SIMD pubblico | P5/P6, M7.2 | exact scalar differential, overflow/NaN/CPU feature checks, conformance e benefit reale |
| F-10 | Native Rust/C library export ABI stabile | X3.1, M7 | ABI review, explicit lifetime/ownership, versioned C header/interface, two consumer targets |
| F-11 | Distributed workflow integration | X3.3/4, BE-14 | typed process bridge e orchestration workflow reale con crash/retry test |
| F-12 | DAP debugger interattivo | BE-17 | source breakpoints/stepping, async frames, safe inspection, supported adapters per target |
| F-13 | API streaming SDK generators | BE-13/16 | TS/Swift/Kotlin/Python realtime client con cancellation, backpressure/reconnect, real service tests |
| F-14 | Estensione interfacce dinamiche | BE-07 | explicit object representation, effect/GC/ownership metadata, coherence, performance |
| F-15 | Static assets/full SSR client routing | BE-24 | typed render/router, cache/asset versioning, browser e server-native test |

Priorità: una volta chiuso il gate backend, selezionare feature in base a utenti reali, benchmark e necessità di interoperabilità. Restare native-first: non inseguire l'intero ecosistema di Rust per settori low-level incompatibili col GC.
