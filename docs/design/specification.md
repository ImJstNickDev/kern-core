# Kern — Unified Project Specification

**Versione della specifica:** 0.1.0-draft
**Revisioni iniziali dei formati pubblici:** 1
**Stato:** proposta di implementazione, da ratificare prima della stabilizzazione
**Piattaforma iniziale:** Arch Linux (Linux x86_64; architettura predisposta per aarch64)
**Ambito:** `kern-core` e `kern-utilities`
**Collocazione consigliata:** `kern/KERN-SPECIFICATION.md`

> Kern è una piattaforma locale, modulare e decentralizzata per scoprire, installare, aggiornare, eseguire e disinstallare utility indipendenti. Non è una raccolta di script né un sostituto del package manager di sistema.

## Indice

1. [Obiettivi, vincoli e terminologia](#1-obiettivi-vincoli-e-terminologia)
2. [Organizzazione delle repository](#2-organizzazione-delle-repository)
3. [Architettura di Kern](#3-architettura-di-kern)
4. [Identità, store e repository multiple](#4-identità-store-e-repository-multiple)
5. [Trasporti e autenticazione privata](#5-trasporti-e-autenticazione-privata)
6. [KRS — Kern Registry Specification](#6-krs--kern-registry-specification)
7. [KPS — Kern Package Specification](#7-kps--kern-package-specification)
8. [Tracking, release e aggiornamenti indipendenti](#8-tracking-release-e-aggiornamenti-indipendenti)
9. [Installazioni, transazioni e recovery](#9-installazioni-transazioni-e-recovery)
10. [Persistenza e modello dati](#10-persistenza-e-modello-dati)
11. [KRT — Kern Runtime Specification](#11-krt--kern-runtime-specification)
12. [CLI](#12-cli)
13. [TUI](#13-tui)
14. [KAPI — Kern API Specification](#14-kapi--kern-api-specification)
15. [Sicurezza e modello di fiducia](#15-sicurezza-e-modello-di-fiducia)
16. [Developer tooling](#16-developer-tooling)
17. [Repository kern-utilities e package hello](#17-repository-kern-utilities-e-package-hello)
18. [Test e criteri di accettazione](#18-test-e-criteri-di-accettazione)
19. [Roadmap, consegna e scope futuro](#19-roadmap-consegna-e-scope-futuro)
20. [Riferimenti tecnici](#20-riferimenti-tecnici)

---

## 1. Obiettivi, vincoli e terminologia

### 1.1 Requisiti vincolanti

- Kern e le utility devono risiedere in **due repository Git indipendenti**, con versionamento e pipeline di rilascio separati.
- Kern deve funzionare senza la repository ufficiale e senza alcuna utility installata.
- Lo Store deve aggregare molteplici repository compatibili, pubbliche, private o locali.
- L'accesso a repository private GitHub deve funzionare tramite SSH oppure GitHub CLI (`gh`); nessun token Kern obbligatorio.
- Ogni utility deve avere un'identità, una versione attiva e una politica di tracking indipendenti dalle altre utility della medesima repository.
- L'utente deve poter scegliere release/tag versionati oppure tracking di un branch, incluso `main`. I due modelli devono coesistere nella stessa installazione Kern e nella stessa repository.
- CLI, TUI e API devono condividere il medesimo motore applicativo. La TUI non è opzionale per il completamento della prima release funzionale.
- Installazione user-scoped, funzionamento offline delle utility già installate, nessun daemon obbligatorio, nessun `sudo` implicito.
- Le utility devono essere processi esterni, non librerie dinamiche caricate nel processo Kern. Nessun linguaggio imposto.
- **Non creare una collezione di utility in questa fase.** L'unico package reale da creare in `kern-utilities` è `hello`, a scopo di dimostrazione, integrazione e testing end-to-end. Nessuna utility arbitraria, neppure come placeholder pubblicato nello Store.

### 1.2 Linguaggio normativo

Nel documento, **MUST** indica un requisito necessario per la prima release funzionale; **SHOULD** una scelta raccomandata da derogare con motivazione documentata; **MAY** una possibilità non obbligatoria. Le funzionalità indicate come future non sono requisiti di questa fase. I formati `schema = 1`, `runtime_api = 1` e `api = 1` sono contratti iniziali, non una promessa di stabilità prima della ratifica.

### 1.3 Terminologia

| Termine | Definizione |
|---|---|
| Utility | Strumento eseguibile installato dall'utente. |
| Package | Unità di distribuzione di una utility: manifest e payload. |
| Repository | Fonte Git compatibile, con catalogo di package. |
| Registry | Metadata che identificano la repository e ne descrivono i package. |
| Store | Vista aggregata dei registry configurati, non un server centrale. |
| Release | Versione SemVer pubblicata, con provenienza Git fissata e/o artefatto verificabile. |
| Branch tracking | Politica rolling riferita a un branch Git, non a una versione SemVer. |
| Revision | Snapshot preciso di un package, immutabile dopo la sua installazione. |
| Shim | Launcher opzionale esportato nel PATH dall'utente. |
| Runtime | Contratto di esecuzione dei processi utility. |
| Pin | Blocco dell'aggiornamento automatico nell'ambito di una politica di tracking. |

## 2. Organizzazione delle repository

### 2.1 Workspace esistente

Preservare la struttura fornita:

```text
kern/                          # workspace locale, non una terza repo obbligatoria
├── kern-core/                 # repository Git A
└── kern-utilities/            # repository Git B
```

`kern/` non deve diventare implicitamente un monorepo, un workspace Cargo comune o una repository Git che ingloba entrambe le directory. Non creare submodule, non inizializzare un terzo repository e non sovrascrivere file esistenti senza esplicita necessità. Se le due directory non sono ancora repository Git, inizializzarle separatamente soltanto nel corso dell'implementazione richiesta. Non inventare remote, account GitHub o pubblicare codice senza configurazione/autorizzazione.

Il progetto pubblico dell'applicazione si chiama **Kern**; il suo eseguibile è `kern`; la repository che lo implementa è `kern-core`. Il nome `kern-core` può essere usato anche per il crate motore al suo interno, senza significare che esista una terza repository.

### 2.2 Repository A — `kern-core`

```text
kern-core/
├── Cargo.toml
├── Cargo.lock
├── crates/
│   ├── kern/                  # binary entrypoint
│   ├── kern-spec/             # tipi/formati pubblici e validazione
│   ├── kern-core/             # motore e servizi applicativi
│   ├── kern-cli/              # adapter CLI
│   ├── kern-tui/              # adapter TUI
│   └── kern-api/              # adapter JSON-RPC
├── schemas/                   # JSON Schema e documentazione dei TOML
├── integrations/
│   └── shells/                # fish, bash, zsh
├── packaging/
│   └── arch/                  # PKGBUILD, quando utilizzabile
├── tests/
│   ├── fixtures/              # manifest e repo sintetici NON pubblicati
│   └── integration/
├── docs/                      # guide e riferimento alla specifica unica
├── .github/workflows/         # CI indipendente
├── README.md
└── LICENSE                    # licenza da concordare prima della pubblicazione
```

Le directory sono una proposta di struttura, non un invito a creare moduli vuoti o crate inutili. È consentito partire da pochi crate, preservando i confini logici e separando progressivamente quando necessario. Il motore non importa, non compila e non incorpora il repository `kern-utilities`.

### 2.3 Repository B — `kern-utilities`

```text
kern-utilities/
├── registry.toml
├── index/
│   └── hello.toml
├── packages/
│   └── hello/
│       ├── package.toml
│       ├── bin/
│       │   └── hello
│       ├── README.md
│       └── CHANGELOG.md
├── .github/workflows/         # validate / publish, senza dipendenze relative dal core
├── README.md
└── LICENSE                    # scelta separata dal core
```

Nessun riferimento di produzione a `../kern-core`, né path hardcoded al workspace personale. Il CI delle utility deve usare una versione nota di Kern o un binario esplicitamente fornito. Durante lo sviluppo locale è lecito puntare al binario del core compilato dal developer. Le fixture sintetiche del core possono simulare più package per verificare l'indipendenza degli update, ma non devono apparire nello Store ufficiale.

## 3. Architettura di Kern

### 3.1 Stack proposto

| Area | Scelta |
|---|---|
| Core | Rust, Cargo workspace |
| CLI | clap |
| TUI | ratatui, crossterm |
| Metadata | TOML, serde; API JSON |
| Stato persistente | SQLite, rusqlite |
| Versioni | semver |
| Git | Git CLI come backend iniziale; OpenSSH e gh opzionali secondo sorgente |
| Trasporto HTTP | reqwest con TLS verificato |
| Artefatti | tar.gz, tar/flate2, SHA-256 |
| Concorrenza | tokio dove utile per I/O; separare lavoro bloccante |
| Errori e logging | thiserror, tracing; niente segreti nei log |
| API | JSON-RPC 2.0 su stdio, nessun listener di rete obbligatorio |

Bloccare le versioni realmente utilizzate in `Cargo.lock`; niente dipendenze non necessarie. Rust è la scelta progettuale proposta, non un vincolo imposto alle utility. Verificare le licenze delle librerie prima della distribuzione.

### 3.2 Dipendenze interne

```text
                   kern (binary)
              /          |          \
         kern-cli     kern-tui     kern-api
              \          |          /
                    kern-core
                        |
                    kern-spec
```

`kern-spec` contiene tipi serializzabili, validatori, formati e codici errore condivisi; non dipende da UI, database o rete. `kern-core` implementa use case e servizi: `registry`, `transport`, `catalog`, `resolver`, `package`, `transaction`, `runtime`, `security`, `storage`, `shims`, `config`, `platform`. Gli adapter CLI/TUI/API invocano gli stessi servizi; non eseguono direttamente installazioni, query SQL o comandi Git per aggirare il core.

### 3.3 Modello delle operazioni

Separare le query read-only dai comandi modificativi. Ogni mutazione significativa usa `plan -> apply`:

1. Risolvere gli identificativi e le revisioni esatte.
2. Verificare compatibilità, policy di tracking, trust, dipendenze e collisioni.
3. Produrre un piano con modifiche, warning, fingerprint del catalogo, revisione attiva attesa e scadenza.
4. Confermare attraverso l'interfaccia appropriata.
5. Riesaminare le precondizioni sotto lock prima dell'attivazione.
6. Eseguire, registrare l'esito e pubblicare eventi di avanzamento.

Il piano non è uno script da eseguire: è una struttura dati tipizzata. Nessuna esecuzione di testo arbitrario tramite shell. Una modifica concorrente rende il piano obsoleto; l'applicazione deve restituire `PLAN_STALE`, non scegliere silenziosamente un'altra revisione.

## 4. Identità, store e repository multiple

### 4.1 Identificativi

- Ogni registry dichiara un UUID immutabile `registry.id`, generato una sola volta.
- L'identità interna del package è `(registry_uuid, package_name)`; l'alias locale è soltanto una rappresentazione leggibile.
- L'ID utente è `alias/package`, per esempio `official/hello`.
- Alias e nomi dei package/command ID devono rispettare `^[a-z0-9][a-z0-9._-]{0,63}$`, con divieto di `.` e `..`; i nomi dei comandi esportati devono inoltre essere sicuri come componenti di path. Le riserve del core e le collisioni sono verificate separatamente.
- Un nome breve è accettato soltanto quando risolve univocamente nel dominio dell'operazione (catalogo per install, installati per run/update/uninstall).
- Due fonti diverse possono pubblicare `hello`; Kern non stabilisce precedenze arbitrarie. Un ambiguity error elenca gli ID qualificati disponibili.
- Una repository rinominata localmente conserva package, tracking e dati. Un UUID copiato da una fonte non autorizza automaticamente un cambio di origine.

### 4.2 Ciclo di vita del registry

```bash
kern repo add official git@github.com:OWNER/kern-utilities.git --auth ssh
kern repo add work https://github.com/OWNER/private-tools.git --auth gh
kern repo add local /path/to/committed/repository --auth local
kern repo list
kern repo refresh official
kern repo refresh --all
kern repo disable work
kern repo enable work
kern repo rename work company
kern repo remove company
```

I nomi OWNER sono segnaposto. Un URL accettato viene normalizzato e memorizzato con tipo di trasporto, host, path, UUID, alias, ref di catalogo e configurazione auth non segreta. Lo Store usa l'ultimo snapshot di catalogo valido, indicizzato localmente. `repo refresh` non installa, aggiorna, rimuove o esegue utility.

- `repo add` recupera metadata, mostra origine/UUID e richiede trust esplicito; fallimento lascia invariata la configurazione definitiva. In CLI non interattiva usare `--trust` esplicito, non implicato da `--yes`.
- `repo disable` esclude la fonte da discovery e aggiornamenti, ma non impedisce run, rollback, info o uninstall dei package già installati.
- `repo remove` rimuove la fonte dallo Store e disabilita fetch, mantenendo gli installati e un record di origine (tombstone). Il reinserimento della stessa identità e origine richiede nuova autorizzazione; una fonte con UUID uguale ma origine differente viene rifiutata. Un futuro comando di migrazione esplicita potrà gestire trasferimenti verificati.
- Se refresh fallisce, conservare l'ultimo catalogo valido con stato stale e timestamp/errore, senza sostituirlo con una lista vuota. Nessuna rimozione automatica.
- I package assenti dal nuovo indice diventano non pubblicati/orfani di catalogo: restano eseguibili e gestibili, ma non ricevono update normali finché la pubblicazione non ritorna. La rimozione di un branch o tag non giustifica un fallback.

### 4.3 Snapshot di catalogo

Ogni fonte Git ha un `catalog_ref` esplicito, per default `refs/heads/main` (configurabile con `--catalog-branch`). Un refresh fetch-a le ref necessarie in una cache bare privata, risolve una commit immutabile e legge `registry.toml` e i file `index/` da **quella stessa commit**. Validare l'intero snapshot prima di sostituirlo nel DB. L'indice non segue la revisione attiva di una singola utility.

Rete assente o credenziali scadute non devono impedire consultazione del catalogo cached e uso dei package già installati. Mostrare chiaramente se una fonte è stale, disabilitata o richiede autenticazione. Il catalogo non deve eseguire codice, lanciare hook o importare automaticamente altre repository dichiarate da terzi. Il refresh deve anche aggiornare le ref dei branch effettivamente seguiti dagli installati della fonte, se differenti dal catalog branch. L’assenza di una ref tracciata è uno stato del relativo package, non una ragione per cancellare un catalogo altrimenti valido. I risultati cached di `updates` derivano da queste ref; eventuali ref non ancora recuperate devono risultare sconosciute, non up-to-date.

## 5. Trasporti e autenticazione privata

### 5.1 Modalità supportate

| Modalità | Sorgente | Git catalogo/branch/tag | Asset privati GitHub |
|---|---|---|---|
| `public` | HTTPS Git pubblico | Sì, anonimo | No |
| `ssh` | SSH/SCP-style Git | Sì, tramite OpenSSH | Non tramite la sola chiave SSH |
| `gh` | GitHub HTTPS | Sì, con credenziali di gh | Sì, tramite gh |
| `local` | Path a repository Git locale | Sì, solo commit/ref | Non applicabile |

GitHub è il provider privato obbligatorio; Git SSH e HTTPS pubblici non devono dipendere da GitHub e devono funzionare anche con altri server Git compatibili. GitHub Enterprise supportabile con host esplicito se verificato; non dichiararlo disponibile senza test. Per repository private di provider non GitHub è sufficiente SSH in questa fase.

### 5.2 SSH

Usare Git CLI e OpenSSH con credenziali già predisposte dall'utente: `ssh-agent`, chiavi personali, deploy key, `~/.ssh/config` e `known_hosts`. Non copiare le chiavi nella configurazione Kern, non chiedere passphrase attraverso input non sicuri e non disabilitare host-key checking. Onboarding diagnostico:

```bash
ssh -T git@github.com
kern repo add official git@github.com:OWNER/kern-utilities.git --auth ssh
kern repo doctor official
```

Il test effettivo della disponibilità della repository è una richiesta Git read-only, non il solo exit code di `ssh -T` (un servizio Git può rifiutare l'accesso a una shell pur autenticando correttamente). In operazioni non interattive usare `BatchMode=yes`, timeout e `GIT_TERMINAL_PROMPT=0`; eventuale onboarding della chiave/host deve essere esplicito. È vietato accettare automaticamente nuove o mutate host key per superare un errore.

### 5.3 GitHub CLI (`gh`)

L'utente esegue `gh auth login --hostname github.com` e configura l'account autorizzato. Kern può controllare lo stato senza stampare il token e deve verificare l'accesso alla repository, non solo il login generico. Per il trasporto Git HTTPS usare `gh` come credential helper per le sole invocazioni di Kern e il solo host autorizzato, oppure la configurazione esplicitamente predisposta dall'utente con `gh auth setup-git`. Non riscrivere globalmente Git config, non eseguire `gh auth switch` o login automatico, non cambiare account a sorpresa. Il provider deve verificare identità/account atteso se configurato; se cambia, richiedere nuova autorizzazione. Token d'ambiente (es. `GH_TOKEN`) possono cambiare l'identità effettiva: verificare la sessione realmente usata.

```bash
kern repo add work https://github.com/OWNER/private-tools.git --auth gh
kern repo doctor work
```

`gh` non è una dipendenza del core per le altre modalità. La sua assenza deve essere segnalata solo per sorgenti/asset che la richiedono. Delegare le credenziali al provider; non memorizzare token in DB, TOML, URL, argomenti, cronologia, log o output di errore. Non invocare `gh auth token` salvo una necessità progettuale documentata e implementazione sicura (preferire non farlo).

### 5.4 Asset delle GitHub Releases

SSH consente di leggere oggetti Git, **non** autentica da solo le richieste HTTPS/API necessarie per scaricare gli asset di una GitHub Release privata. Perciò il package manager deve distinguere credenziali Git e credenziali per artefatti:

- Una release distribuita come tree Git funziona integralmente tramite SSH, anche su repository privata.
- Una release con asset GitHub usa il provider `gh`. Se la repo Git usa SSH, l'utente può configurare separatamente `--asset-auth gh`; non richiede la conversione del trasporto Git a HTTPS.
- `gh release download <tag> --repo <host/owner/repo> --pattern <asset> --dir <staging>` è una possibile implementazione: usare tag esatto, repository esplicita, nome asset validato senza metacaratteri glob, staging vuoto e controllare che sia presente esattamente il file atteso. Verificare SHA-256 e dimensione prima dell'estrazione. Non usare il generico latest release della repository.
- In modalità `gh`, l’asset auth `gh` è il default; con `ssh` è disabilitata fino a esplicito opt-in. Il provider GitHub degli asset è consentito per la stessa origine configurata. Non inoltrare token verso URL arbitrari del catalogo, redirect non autorizzati o un'altra repository.
- Gli asset HTTP(S) pubblici, se supportati dal resolver, usano un trasporto anonimo HTTPS e host esplicitamente ammesso, senza token gh né header sensibili su redirect.
- Se l'asset privato non è accessibile, restituire errore di auth/accesso, conservando la revisione installata. Non passare automaticamente da artifact a Git o da SSH a gh; offrire un cambio esplicito se pubblicato e compatibile.

Esempio ibrido:

```bash
kern repo add private git@github.com:OWNER/kern-utilities.git \
  --auth ssh --asset-auth gh
```

### 5.5 Cache Git e sicurezza dei trasporti

Usare repository bare gestite da Kern; non fare checkout nelle directory dell'utente, non usare `git pull` sugli installati, non eseguire submodule, hook, filter/smudge, LFS automatico, remote helper arbitrari o configurazioni ricevute dalla fonte. Per i registry locali leggere soltanto commit/ref Git, non il working tree sporco. Il path locale è autorizzato dall'utente e non può essere imposto da metadata remoti. Limitare protocolli consentiti, sanitizzare ambiente/config Git non necessari, rifiutare URL con credenziali incorporate e nomi ref/path pericolosi, usare argomenti separati anziché stringhe interpolate. Impostare `GIT_NO_REPLACE_OBJECTS=1` per letture degli oggetti; isolare config della cache. Preservare soltanto la configurazione SSH/credential esplicitamente necessaria. Non permettere a rewrite URL o redirect di cambiare l'origine autorizzata senza verifica.

L'estrazione degli snapshot avviene da oggetti Git raw, senza filtri/attributi del working tree. `git rev-parse`, `git ls-tree -rz` e `git cat-file --batch` costituiscono un possibile backend. È necessario limitare oggetti e output, anche se il clone/fetch iniziale può essere più grande del singolo package; ottimizzazioni partial clone sono future.

## 6. KRS — Kern Registry Specification

### 6.1 Struttura del catalogo

La root della commit di catalogo contiene `registry.toml` e `index/`, con un file `<package>.toml` per package. Non ricercare manifest arbitrari nell'intera repository. Ogni directory di package è autonoma e non sovrapposta alle altre; non è consentito usare la root della repository come payload v1. In questa fase la posizione standard è `packages/<name>/`.

```toml
# registry.toml
schema = 1

[registry]
id = "550e8400-e29b-41d4-a716-446655440000"
name = "Kern Utilities"
description = "Official example utilities for Kern"
maintainer = "Kern contributors"

[index]
path = "index"
```

L'UUID qui è esclusivamente esemplificativo: `kern dev repo init` genera quello reale, da non rigenerare a ogni release. Nomi/descriptions sono dati non fidati e non devono contenere sequenze di controllo terminale non filtrate.

### 6.2 Record di package

Il seguente indice illustra tutti i meccanismi, con una release Git e una seconda release che offre anche un asset. Gli hash sotto sono segnaposto volutamente non validi: prima della pubblicazione `kern dev` deve generare valori effettivi. La seconda release è un esempio di evoluzione di `hello`, non un obbligo di pubblicare una release remota senza accesso autorizzato.

```toml
# index/hello.toml
schema = 1

[package]
name = "hello"
description = "Demonstrate the Kern runtime and package lifecycle"
category = "examples"
tags = ["demo", "runtime"]
path = "packages/hello"

[tracking]
default = "release"
branches = ["main"]
default_branch = "main"
default_distribution = "git"

[[releases]]
version = "1.0.0"
tag = "hello/v1.0.0"
commit = "<full-git-commit-oid>"
path = "packages/hello"
prerelease = false
yanked = false
git_source = true
kern = ">=0.1.0, <2.0.0"
runtime_api = 1
platforms = ["any-linux"]

[[releases]]
version = "1.1.0"
tag = "hello/v1.1.0"
commit = "<full-git-commit-oid>"
path = "packages/hello"
prerelease = false
yanked = false
git_source = true
kern = ">=0.1.0, <2.0.0"
runtime_api = 1
platforms = ["any-linux"]

[[releases.artifacts]]
platform = "any-linux"
provider = "github-release"
asset = "hello-1.1.0-any-linux.tar.gz"
sha256 = "<64-lowercase-hex-digits>"
size = 1234
```

### 6.3 Regole di validazione

- `schema` è obbligatorio; non interpretare un major sconosciuto. Validare campi obbligatori, tipi, valori, unicità e limiti. I campi di estensione possono vivere in `[extensions]` senza alterare la semantica v1; rifiutare chiavi sconosciute con effetti esecutivi.
- Nome file, `package.name` e nome del manifest del payload devono coincidere. `path` è relativo, normalizzato, non ambiguo, dentro la root e non sovrapposto a un altro package. Le release storiche possono conservare un path differente, esplicito nella propria entry; il path di branch non può essere cambiato silenziosamente per un'installazione esistente.
- `tracking.default` è `release` o `branch`; per branch deve esistere `default_branch` nella allowlist `branches`. Una repo con solo tracking branch può avere `releases = []` e default branch. Una repo con release e nessun branch può usare `branches = []` e omettere `default_branch`.
- Il tracking di branch v1 usa la allowlist per package, non branch arbitrari digitati che contengano codice non pubblicato. `main` è raccomandato, non l'unico nome valido. Validare il formato ref con Git, proibire shorthand ambigui e risolvere sempre `refs/heads/<branch>` o `refs/tags/<tag>` in namespace locali controllati.
- Ogni `(package_name, version)` è unica; SemVer 2.0.0. V1 non ammette build metadata `+...` nelle versioni pubblicate, per evitare precedenze ambigue. La flag `prerelease` deve coincidere con il suffisso SemVer. Il tag raccomandato e obbligatorio nella repo ufficiale è `<package>/v<version>`; tag generici sono permessi in registry esterni se dichiarati senza ambiguità.
- `commit` è l'OID Git completo (algoritmo del repository, non assumere sempre SHA-1). Risolvere il tag (annotato o lightweight) a commit e confrontarlo con `commit`. Ogni tag/versione già osservato non può cambiare provenienza, path, manifest/compatibilità dichiarata o digest di un artefatto già pubblicato. `yanked` può cambiare; nuove piattaforme/asset possono essere aggiunti solo come nuove entry immutabili senza sostituire i precedenti, se la policy del publisher lo consente. Metadata descrittivi del catalogo possono essere aggiornati senza reinstallare.
- `git_source = true` significa che la directory taggata è eseguibile come payload, senza build. Per soli asset, `git_source = false` e almeno un artefatto compatibile obbligatorio.
- `default_distribution` è `git` o `artifact` per tracking release; l'utente può sceglierla esplicitamente. Una scelta salvata non cambia automaticamente quando il catalogo cambia default. Branch usa sempre Git raw.
- Artefatto: `platform`, `provider`, nome asset o URL HTTPS secondo provider, `sha256` di 64 hex lowercase, `size` positivo in byte. Piattaforme supportate `linux-x86_64`, `linux-aarch64`, `any-linux`. Preferire corrispondenza esatta all'architettura, poi `any-linux`; più artefatti equivalenti sono un errore di catalogo. Non tentare esecuzione di architetture incompatibili.
- `yanked = true` esclude installazioni/update normali; non disinstalla una revisione esistente. Installazione esplicita yanked richiede `--allow-yanked`; il pin e il rollback locale restano possibili con warning.
- Il manifest finale è sempre validato. Metadata di compatibilità nell'indice sono un pre-filtro e devono risultare coerenti con il payload. Se incoerenti, abortire; non rilassare i requisiti.

## 7. KPS — Kern Package Specification

### 7.1 Payload

```text
<package-root>/
├── package.toml
├── bin/
├── lib/            # opzionale
├── assets/         # opzionale
├── README.md       # raccomandato
├── CHANGELOG.md    # raccomandato
└── LICENSE         # oppure riferimento di licenza valido
```

Un payload è una directory autonoma, ottenuta dal tree Git di un package o da un archivio `.tar.gz` con `package.toml` alla root dell'archivio. Tutti i file runtime necessari devono essere interni alla directory o dipendenze esterne dichiarate. Niente riferimenti a file fratelli o root della repo. Niente symlink, hardlink, gitlink/submodule, device, FIFO, setuid/setgid o install hook nel formato v1. Il runtime deve supportare file regolari eseguibili, directory e risorse ordinarie. LFS pointer non idratato è un payload non valido quando riconosciuto; non fare fetch automatico. I file non eseguibili non devono essere resi eseguibili per magia: rispettare il mode Git/archivio valido.

### 7.2 Manifest di `hello`

```toml
schema = 1

[package]
name = "hello"
version = "1.0.0"
description = "Demonstrate Kern's utility contract"
category = "examples"
tags = ["demo", "runtime"]
license = "MIT" # solo se la licenza MIT è stata effettivamente scelta

[compatibility]
kern = ">=0.1.0, <2.0.0"
runtime_api = 1
os = ["linux"]
architectures = ["any"]

[runtime]
default_command = "hello"

[[commands]]
name = "hello"
entrypoint = "bin/hello"
interactive = false
description = "Print a greeting and demonstrate runtime metadata"

[dependencies]
commands = ["sh", "cat"]

[permissions]
network = false
clipboard = false

[[examples]]
args = ["World"]
description = "Print a greeting"

[[examples]]
args = ["--env"]
description = "Show the Kern runtime environment"
```

Il manifest reale deve dichiarare la licenza scelta dal maintainer; non assegnare d'ufficio la MIT. Per branch, `package.version` è un indicatore SemVer informativo del sorgente, non l'identità della revisione rolling: può restare `1.0.0` tra più commit. Per release deve coincidere esattamente con la versione del catalogo.

### 7.3 Contratto manifest

`package.name`, `version`, `description`, `compatibility.kern`, `runtime_api`, `runtime.default_command` e almeno un record `commands` sono obbligatori. I command ID sono univoci nel package e puntano a file relativi regolari eseguibili. Il comando di default deve esistere. I parametri sono argomenti letterali, non template di shell. Più comandi possono condividere lo stesso entrypoint se il manifest li dichiara, ma non possono risolvere a file esterni.

`compatibility.kern` è un range SemVer valutato con regole documentate e testate; `runtime_api` deve essere supportata; `os` e `architectures` devono ammettere l'host. `dependencies.commands` elenca eseguibili da cercare nel PATH. Dipendenze mancanti: è consentita installazione con stato `missing_dependencies`, warning e suggerimenti non eseguiti; run deve fallire con errore chiaro prima del lancio, se ancora mancanti. Nessuna installazione automatica via pacman/AUR/pip/npm/cargo, nessuna compilazione durante install. Un package può includere dipendenze vendorizzate nella propria directory. Il resolver di dipendenze tra package Kern è fuori scope iniziale.

`permissions` è **solo metadata informativo**, non una sandbox. Anche una dichiarazione `network = false` non impedisce tecnicamente al processo di usare la rete. Mostrare questo limite in TUI, CLI e documentazione.

## 8. Tracking, release e aggiornamenti indipendenti

### 8.1 Tre politiche di installazione

| Policy | Input | Aggiornamento normale |
|---|---|---|
| Release rolling | `--release` (opz. `--prerelease`) | Versione SemVer più alta compatibile, non yanked; prerelease solo opt-in. |
| Release fixed | `--version 1.0.0` | Nessun avanzamento finché l'utente non cambia selector. |
| Branch rolling | `--branch main` | Ultimo snapshot compatibile del tree della singola utility sul branch. |

In mancanza di opzioni usare il default dichiarato dal package. `--release`, `--version` e `--branch` sono mutuamente esclusivi. `--distribution git|artifact` vale solo per release; viene salvato per l'installazione. Una release fixed non equivale al pin: il selector resta esatto anche dopo `unpin`. `pin` è un hold separato, applicabile a qualsiasi policy.

```bash
kern install official/hello --release
kern install official/hello --version 1.0.0
kern install official/hello --branch main
kern install official/hello --release --distribution artifact
kern track official/hello --branch main
kern track official/hello --release --distribution git
kern track official/hello --version 1.0.0
kern pin official/hello
kern unpin official/hello
```

Gli esempi sono alternative, non una sequenza da eseguire cumulativamente. V1 consente una sola installazione **attiva** per identità di package, con più snapshot conservati per rollback. Cambiare modalità/distribuzione richiede `kern track` o un'operazione esplicita equivalente; un `install` ripetuto con policy diversa deve indirizzare a `track`, non sostituirla implicitamente. `track` risolve la destinazione e cambia policy e revisione in un'unica transazione; se incompatibile, non cambia nulla. Pin presente: bloccare cambio/update salvo un esplicito unpin o override autorizzato.

### 8.2 Release e tag immutabili

Per install/update release:

1. Leggere le entry del singolo package, non `git describe` della repository e non l'ultima release globale GitHub.
2. Ordinare con SemVer e filtrare prerelease, yanked, compatibility, piattaforma e distribuzione scelta. Non fare downgrade automatico se la versione attiva sparisce o una nuova release è incompatibile.
3. Risolvere il tag esplicito a commit, verificando corrispondenza con l'OID dichiarato e con eventuali osservazioni precedenti.
4. Per distribuzione Git, leggere il tree a `commit:path` e materializzare il payload immutabile. Per asset, recuperare il file identificato da tag/repo/nome, verificarne digest e dimensione e validare il manifest.
5. Registrare versione, tag, OID tag raw se disponibile (anche lightweight), commit, tree o SHA-256 dell'asset, payload digest e origine.

Un tag Git **non è intrinsecamente immutabile**. Conservare un ledger append-only delle identità già osservate, anche dopo uninstall e GC; bloccare tag spostati, release riscritte o asset sostituiti per stessa versione, restituendo `IMMUTABLE_RELEASE_CHANGED`. Non considerare attendibile il primo contatto solo perché l'hash coincide: il trust della fonte rimane necessario. Abilitare immutabilità delle GitHub Releases quando disponibile è raccomandato, ma non è condizione per supportare Git puro. L'immutabilità lato Kern è una policy applicata rispetto alle osservazioni e metadata fidati, non una garanzia crittografica contro una fonte compromessa al primo contatto.

### 8.3 Branch tracking: algoritmo normativo

**L'unità dell'aggiornamento è il package, non la repository.** Il branch HEAD è solo un puntatore da risolvere. Non reinstallare un package perché è cambiato un commit estraneo.

Per ogni package branch-tracked:

1. Fetch del branch autorizzato (condivisione della cache permessa); risolvere l'OID completo `C` di `refs/heads/<branch>`.
2. Recuperare il `package_path` salvato per quel package; se il catalogo lo cambia, richiedere migrazione esplicita (non supportata automaticamente in v1). Verificare che `C:path` sia un tree `T` e contenga un manifest valido.
3. Determinare il `tree_oid` completo del subtree. Per esempio, una lettura equivalente a `git rev-parse <commit>:packages/hello` restituisce l'identità Git della directory. Il backend deve anche verificare che l'oggetto sia di tipo tree.
4. Confrontare `T` con il `tree_oid` della revisione attiva dello **stesso package**. Se uguale, stato `up_to_date`: non scaricare/materializzare nuovamente il payload, non modificare l'attivazione, non creare una falsa release. Aggiornare solo `last_observed_commit`, stato della verifica e timestamp, dopo aver verificato che non ci sia un rewind non autorizzato. Se diverso, validare manifest, requisiti e payload; mostrare update disponibile se compatibile.
5. Il piano fissa `C`, `T`, path, registry UUID e revisione attiva attesa. Apply usa esclusivamente quegli oggetti, mai una seconda lettura implicita del branch HEAD.
6. Pubblicare il nuovo snapshot e cambiare soltanto il puntatore attivo del package richiesto. Gli altri package della repository restano invariati.

Tutti i file del subtree, compresi README, manifest, contenuti, nomi, struttura e bit eseguibile, concorrono all'identità della revisione v1. Modifiche all'indice di catalogo, file root o altri package non cambiano la revisione del subtree. Le dipendenze runtime condivise non possono essere ereditate dalla root, proprio per mantenere questa proprietà. Il confronto del tree è conservativo: anche una modifica soltanto documentale interna può risultare update.

Se due commit diversi contengono lo stesso tree, il package è identico. Mostrare commit di origine della **revisione attiva** e commit osservata più di recente separatamente. Una versione manifest invariata non impedisce un update rolling; un confronto SemVer non deve decidere la freschezza di un branch. La UI può mostrare `main@<short-commit>` più `tree:<short-oid>` e la versione dichiarata come informazione secondaria.

### 8.4 Esempio di aggiornamento indipendente

I nomi `fixture-a` e `fixture-b` rappresentano esclusivamente fixture sintetiche del test suite, non utility da aggiungere a `kern-utilities`.

| Commit di main | Tree fixture-a | Tree fixture-b | Azione |
|---|---|---|---|
| C1 | A1 | B1 | Entrambe installate. |
| C2 | A2 | B1 | Solo A ha update. |
| C3 | A2 | B2 | A e B possono avere update, secondo le loro revisioni attive. |

Se l'utente esegue `kern update test/fixture-a` a C3, A attiva A2 e B resta B1. Un successivo `kern update test/fixture-b` può attivare B2. Lo stesso vale se A segue main e B segue release, o se entrambe seguono release diverse. Un unico fetch e indice condivisi non implicano un unico checkout installato, una sola versione per repo o aggiornamenti accoppiati.

### 8.5 Rewind, branch scomparsi, incompatibilità

- Conservare `last_observed_commit` per package e branch (ultimo head accettato), separato dall’eventuale head candidata bloccata. Non avanzare questo riferimento quando si rileva un rewind non autorizzato. Se la nuova head non discende dall'ultima head osservata, segnalare `BRANCH_REWIND` e richiedere `--allow-rewind` esplicito per accettare la nuova linea di storia. Non confondere un normale avanzamento contenente revert di codice con un force-push: il primo è un update di branch valido.
- Un branch, path o manifest mancante/invalido non provoca uninstall o fallback. Stato blocked con motivazione e ultima revisione attiva conservata.
- Se la head è incompatibile, non cercare silenziosamente un vecchio commit compatibile. Attendere una head compatibile o permettere all'utente di cambiare tracking/ripristinare.
- Una commit approvata tramite piano può essere applicata anche se il remote avanza dopo la creazione del piano; non cambiare destinazione. Se gli oggetti non sono più disponibili, fallire. Una ref riscritta rilevata prima dell'apply richiede nuova conferma/piano.
- Conservare gli oggetti necessari durante operazioni pendenti mediante ref interne protette o altro meccanismo equivalente; la cache non è il payload installato.

### 8.6 Update, pin e rollback

`kern updates` usa catalogo/ref cached salvo `--refresh`; `kern update <id>` sincronizza di default solo la fonte interessata e pianifica solo il package richiesto; `kern update --all` sincronizza ciascuna fonte al massimo una volta per operazione e congela le ref usate da tutti i piani della fonte. `--offline` proibisce rete del manager e usa soltanto oggetti/artefatti locali completi, con indicazione esplicita di freschezza; non sandboxa le utility eseguite.

Update --all è una sequenza di transazioni per package con report dei successi, saltati e falliti; non è una transazione globale all-or-nothing. Una fonte in errore non blocca le altre. Non applicare un piano normale da catalogo remoto stale in seguito a un refresh fallito, salvo richiesta esplicita offline/cache. `pin` conserva la revisione attiva; `unpin` non esegue subito un update. `rollback` riattiva una revisione locale precedente verificata, ripristina la relativa policy e mette il package in hold di default, affinché il prossimo update --all non annulli il rollback. Nessun rollback dei dati creati/modificati dall'utility. La revisione precedente è determinata dalla cronologia delle attivazioni, non dal semplice ordine SemVer.

## 9. Installazioni, transazioni e recovery

### 9.1 Pipeline di install/update

```text
Resolve -> Plan -> Confirm -> Fetch -> Verify -> Stage -> Publish -> Activate
                |                                |                    |
                +---- nessuna mutazione attiva --+                Record outcome
```

- Verificare origine, compatibilità, manifest, integrità, limiti di dimensione e percorsi prima dell'attivazione.
- Staging sotto il medesimo filesystem dei package installati, con permessi privati. Il download cached non deve essere direttamente eseguibile.
- Calcolare un digest SHA-256 deterministico del payload materializzato per verifiche locali (vedi §9.2); per asset verificare prima il digest dell'archivio. Installare snapshot separati dal checkout Git, non symlink verso una cache mutable.
- Pubblicare tramite rename atomico della directory completa, con scritture sincronizzate ove richiesto dalla garanzia di recovery. Non sovrascrivere snapshot esistenti con contenuto diverso.
- Attivare mediante transazione SQLite con revisione precedente attesa e stato delle operazioni. Il puntatore attivo è l'unica fonte di verità per runtime e shim.
- Non eseguire entrypoint, test script, hook o comandi del package durante install/update. La riuscita dell'installazione non implica che l'utility sia sicura o funzioni correttamente.

### 9.2 Identità locale di payload e integrità

Per Git, il `tree_oid` serve al confronto di revisione. A parte, `payload_sha256_v1` identifica il contenuto materializzato: SHA-256 di `KERN-PAYLOAD-V1\0` seguito dai record dei file regolari ordinati lessicograficamente per byte del path UTF-8 normalizzato. Ogni record: lunghezza path u32 big-endian, bytes path, byte executable (`0`/`1`), lunghezza file u64 big-endian, bytes file. Rifiutare nomi invalidi, duplicate entry e file oltre i limiti prima del calcolo. Directory vuote non fanno parte del digest v1 e non sono richieste dal runtime. Escludere metadata del manager esterni al payload. Usare l'identico algoritmo in pack, install, doctor e verifica. Il digest locale non autentica un publisher; rileva alterazioni del payload rispetto allo snapshot registrato.

Revision ID interno può essere un hash di record canonico comprendente package ID, tipo sorgente, identità tree o versione+digest artifact e distribuzione. Conservare sempre i campi di provenienza separati. Un tree identico tra commit può riutilizzare i file immutabili, senza perdere la provenienza dell'attivazione. Non usare tag, branch, URL o alias raw come componenti del path: usare UUID, slug validati e revision ID sicuri.

### 9.3 Atomicità e concorrenza

Una transazione SQL non rende atomici i file. Il core MUST usare lock interprocesso, journal di operazioni e recovery idempotente. Definire stati `planned`, `fetching`, `staged`, `published`, `activated`, `committed`, `failed`, `cancelled`; memorizzare stato e ID nel DB, e se necessario un journal persistente per i passaggi filesystem. Il vecchio snapshot resta intatto fino a nuova attivazione durabile. Se il processo muore dopo la pubblicazione ma prima dell'attivazione, il recovery riconcilia la directory non attiva e la registra come recuperabile/orfana; non promuoverla arbitrariamente. Se muore dopo l'attivazione, recuperare lo stato dal DB e completare il bookkeeping, senza revert automatico. Rifiutare install/uninstall concorrente incompatibile; revalidare piani sotto lock, mantenere lock order documentato.

I processi già in esecuzione devono continuare con lo snapshot da cui sono partiti. Acquisire una lease/lock condiviso sulla revisione prima di rilasciare il lock che protegge l'attivazione; trattenerla fino alla fine del processo gestito. GC e purge devono ottenere lock esclusivo. Utility che lanciano processi detached sono fuori garanzia della lease del processo gestito: documentare che non devono fare affidamento su file della revisione oltre la loro esecuzione, oppure tenerli in data dir. Implementare supervisione e signal handling senza eliminare revisioni ancora in uso. Non tenere un lock globale durante tutta l'esecuzione di una utility.

### 9.4 Uninstall e GC

```bash
kern uninstall official/hello
kern uninstall official/hello --purge
kern gc --dry-run
kern gc
kern doctor
```

Uninstall disattiva il package, rimuove solo gli shim posseduti da Kern e conserva config/data/state/cache dell'utility salvo purge. Le revisioni non più necessarie diventano eleggibili a GC; uninstall e purge non cancellano file in uso (differire o restituire errore chiaro). `--purge` richiede conferma esplicita della rimozione dei dati gestiti da Kern (`--confirm-purge` in modalità non interattiva), non di file arbitrari creati dall'utility in altri luoghi. Non cancellare ledger di immutabilità, trust tombstone o file estranei. GC rimuove staging, cache e revisioni orfane/non attive non protette; mantenere almeno le due ultime revisioni precedentemente attive per package, configurabile, oltre a quella attiva. Revisioni referenced da piani, lease o protezioni esplicite restano intatte. Mostrare l'impatto nel dry-run.

## 10. Persistenza e modello dati

### 10.1 Layout XDG

Usare directory assolute secondo XDG Base Directory, con fallback standard per variabili assenti/vuote/non assolute. Il path degli eseguibili utente è configurabile, default `$HOME/.local/bin`.

```text
~/.local/bin/
├── kern                       # binario principale
└── hello                      # solo se esportato esplicitamente

$XDG_CONFIG_HOME/kern/          # default ~/.config/kern
├── config.toml
└── utilities/<registry-uuid>/<package>/

$XDG_DATA_HOME/kern/            # default ~/.local/share/kern
├── kern.db
├── packages/<registry-uuid>/<package>/<revision-id>/
│   ├── payload/
│   └── revision.json          # metadata Kern, fuori dal payload
├── staging/
└── utilities/<registry-uuid>/<package>/

$XDG_STATE_HOME/kern/           # default ~/.local/state/kern
├── locks/
├── logs/
├── transactions/
└── utilities/<registry-uuid>/<package>/

$XDG_CACHE_HOME/kern/           # default ~/.cache/kern
├── git/<registry-uuid>/
├── artifacts/
└── utilities/<registry-uuid>/<package>/
```

La cache può essere eliminata senza perdere le utility attive o i dati utente. Il DB e gli snapshot installati non sono cache. Config/data/state persistono attraverso update, pin, cambio di tracking e rollback; non dipendono dall'alias o dalla versione. Applicare permessi privati (directory 0700, file sensibili 0600) alle aree gestite, comprese cache e metadata di repo private. I lock che garantiscono la concorrenza devono risiedere in una posizione stabile e condivisa da tutte le istanze, non in una cache liberamente cancellabile.

Esempio di configurazione globale (valori raccomandati, limiti configurabili dal solo utente):

```toml
schema = 1

[manager]
retain_previous_revisions = 2
confirm_changes = true

[network]
timeout_seconds = 60

[limits]
max_artifact_bytes = 268435456
max_payload_bytes = 536870912
max_package_files = 10000

[ui]
color = "auto"
mouse = true

[privacy]
usage_statistics = false
```

Nessuna telemetria di rete. Eventuale storico operativo locale esclude argomenti, input/output delle utility e credenziali; non raccogliere statistiche di utilizzo salvo opt-in. Non aggiungere URL ufficiali inventati nella config predefinita.

### 10.2 Modello logico SQLite

| Entità | Campi essenziali |
|---|---|
| `repositories` | UUID, alias, URL normalizzato, transport/auth modes, catalog ref, trust, stato, snapshot catalogo e last refresh. |
| `packages` | UUID repo + nome, path corrente, metadata, stato published/unpublished. |
| `releases` | package ID, SemVer, tag, commit, compatibilità, yanked, Git source. |
| `artifacts` | release ID, platform, provider, asset/URL, SHA-256, size. |
| `release_ledger` | origine, package, version, tag raw/commit, path, digest e immutabilità osservata; persiste dopo uninstall. |
| `revisions` | package ID, revision ID, source kind, Git commit/tree o release/asset digest, payload digest, path snapshot e stato. |
| `installations` | package ID, revisione attiva, policy, selector/distribution, path branch, last observed head, hold, stato dipendenze. |
| `activations` | cronologia delle revisioni attive e relative policy per rollback. |
| `shims` | nome, package ID, command ID, path gestito, ownership fingerprint. |
| `transactions` | operation/plan ID, precondizioni, stato, timestamp, errori redatti. |
| `favorites` | ID persistente di package, se implementato. |

Le revisioni e il ledger possono usare tabelle normalizzate aggiuntive; questa non è una DDL obbligatoria. Definire chiavi primarie/esterne, migrazioni transazionali, schema version, unicità di alias e nomi shim. Attivare foreign keys; usare WAL e busy timeout su filesystem locali compatibili, evitando assunzioni su filesystem remoti. Testare recovery e migrazioni. Non ricostruire automaticamente una installazione da metadata non verificati se il DB è corrotto: `doctor` deve diagnosticare e offrire una procedura esplicita di ripristino.

## 11. KRT — Kern Runtime Specification

### 11.1 Esecuzione

Il runtime risolve esclusivamente una revisione locale attiva, non il branch remote, la cache Git o un path di sorgente. Nessun aggiornamento o accesso alla rete da parte di Kern durante run. Risolvere command ID, manifest, compatibilità e dipendenze essenziali; avviare entrypoint assoluto con argomenti separati. Non usare `sh -c` o `eval` sugli argomenti utente. Gli script possono avere uno shebang valido; il relativo interprete deve essere disponibile. Conservare CWD e streams del chiamante. Il processo deve ricevere i segnali appropriati e il supervisore deve propagare l'exit status (convenzione 128 + signal per terminazione da segnale). Per programmi interattivi verificare il corretto comportamento di foreground process group, Ctrl+C, Ctrl+Z/job control e TTY su Linux. Non promettere supporto job control finché i test PTY non passano.

```bash
kern run official/hello -- World
kern run official/hello --command hello -- --env
kern hello World
printf 'data\n' | kern run official/hello -- --stdin
```

`--` separa gli argomenti di Kern da quelli del processo. Lo shorthand deve inoltrare tutti gli argomenti dopo il nome utility senza reinterpretarli. Nel caso `kern hello --help`, `--help` appartiene a hello; `kern run --help` documenta invece il core. I nomi riservati sono sempre risolti come comandi Kern; `kern run <id>` disambigua.

### 11.2 Variabili d'ambiente

| Variabile | Valore |
|---|---|
| `KERN_VERSION` | Versione del manager. |
| `KERN_RUNTIME_API` | Versione del runtime contract, inizialmente `1`. |
| `KERN_PACKAGE_ID` | ID stabile `<registry-uuid>/<package>`. |
| `KERN_PACKAGE_NAME` | Nome package. |
| `KERN_PACKAGE_VERSION` | SemVer del manifest (informativo su branch). |
| `KERN_COMMAND` | Command ID eseguito. |
| `KERN_TRACKING` | `release`, `branch` o `dev` nel contesto di sviluppo esplicito. |
| `KERN_REVISION_ID` | Identità locale della revisione attiva. |
| `KERN_SOURCE_COMMIT` | OID completo della commit di origine, vuoto per uno snapshot dev senza commit esatta. |
| `KERN_SOURCE_REF` | Tag o branch associato alla revisione, `working-tree` per dev. |
| `KERN_PACKAGE_DIR` | Root assoluta del payload immutabile. |
| `KERN_CONFIG_DIR` | Config persistente dell'utility. |
| `KERN_DATA_DIR` | Dati persistenti dell'utility. |
| `KERN_CACHE_DIR` | Cache dell'utility. |
| `KERN_STATE_DIR` | Stato persistente dell'utility. |

Sovrascrivere valori `KERN_*` previsti dal contratto eventualmente ereditati, senza affidarsi a input non verificati; non esporre token/auth provider del manager. Ereditare le variabili necessarie all'ambiente utente (PATH, locale, HOME, sessione desktop, ecc.) e i flussi standard; evitare di inoltrare `GH_TOKEN`, `GITHUB_TOKEN` e altri segreti specifici al trasporto Kern per default. Il processo gira con i privilegi dell'utente, non costituisce isolamento; può leggere file o credenziali dell'utente se accessibili dal sistema operativo. Le variabili `KERN_*` sono contesto di esecuzione, non prove di autenticazione.

### 11.3 Contratto I/O e codice di uscita

- stdout della utility deve rimanere byte-for-byte disponibile a pipeline e redirection; output di stato Kern su stderr o soppresso.
- Stdin deve essere inoltrato al processo nel runtime CLI/shim; niente letture nascoste per conferme durante run.
- Restituire il codice di uscita del figlio se avviato; se fallisce la risoluzione/exec, errore Kern su stderr. Per evitare collisioni, distinguere errori Kern dai codici utility tramite diagnostica e non promettere uno spazio numerico esclusivo.
- Runtime RPC è separato: non usare stdout della utility come framing JSON-RPC, non supportare TTY nel primo protocollo. Vedi §14.

### 11.4 Shims e PATH

```bash
kern expose official/hello
kern expose official/hello --as kern-hello
kern expose official/hello --command hello --as greetings
kern shims list
kern unexpose greetings
```

Gli shim non sono obbligatori, non vengono creati automaticamente in install v1. Devono puntare a un'identità **stabile**, non all'alias mutabile né alla revisione specifica, e delegare allo stesso runtime. Implementazione raccomandata: launcher generato atomicamente, con argomenti preservati e riferimento sicuro al binario `kern`, oppure dispatcher nativo che risolve lo shim dal proprio nome; scegliere un meccanismo e testare relocazione/upgrade del binario. Il manager non deve assumere che la sua posizione sia per sempre immutabile. `doctor` rileva launcher non più funzionanti, mancanti o modificati.

Non sovrascrivere file utente o symlink esistenti, comandi riservati, alias del core o altri shim senza una procedura di conflitto esplicita. Controllare collisioni sul PATH; eventuali funzioni/alias della shell non sono sempre rilevabili dal processo Kern e vanno documentati. Disinstallazione e unexpose rimuovono soltanto i file la cui ownership/fingerprint coincide con quanto registrato. Uno shim modificato manualmente va segnalato e preservato. Aggiornare un package non deve cambiare il path dello shim. Se un update elimina un command ID esportato, bloccare l'attivazione oppure richiedere rimozione esplicita dello shim nel piano; non lasciarlo rotto in silenzio.

## 12. CLI

### 12.1 Comandi pubblici v1

| Comando | Comportamento |
|---|---|
| `kern` / `kern tui` | TUI fullscreen su terminale interattivo; senza TTY, help leggibile, niente raw mode. |
| `kern search <query>` | Ricerca store cached per nome, alias, descrizione, categoria/tag. |
| `kern list` | Utility attive installate; `--available` per catalogo, `--repo <alias>` per filtro. |
| `kern info <id>` | Metadata, provenienza, tracking, stato, versioni, dipendenze, esempi. |
| `kern versions <id>` | Release note del package e branch dichiarati. |
| `kern install <id> [selector]` | Installa una utility; default dal catalogo. |
| `kern track <id> <selector>` | Cambia policy/distribuzione e attiva la destinazione atomicamente. |
| `kern uninstall <id> [--purge]` | Disattiva package e rimuove shim gestiti, conservando dati salvo purge. |
| `kern updates [--refresh]` | Update check; non installa nulla. |
| `kern update <id>` / `kern update --all` | Update esplicito, indipendente per package. |
| `kern pin <id>` / `kern unpin <id>` | Gestione hold. |
| `kern rollback <id>` | Torna a revisione locale precedente verificata; hold. |
| `kern run <id> [--command <name>] -- [args...]` | Esegue la revisione attiva. |
| `kern <utility> [args...]` | Shorthand solo se non riservato e univoco. |
| `kern expose`, `kern unexpose`, `kern shims list` | Gestione comandi indipendenti. |
| `kern repo add/list/info/refresh/enable/disable/rename/remove/doctor` | Gestione repository e autenticazione. |
| `kern doctor [<id>]` | Diagnosi core, path, DB, revisioni, trust, dipendenze, shim. |
| `kern gc` | Garbage collection esplicita. |
| `kern completion <fish|bash|zsh>` | Genera completions senza modificare shell config automaticamente. |
| `kern api serve --stdio` | Server JSON-RPC locale, su richiesta. |
| `kern dev ...` | Toolchain per autori di package e repository. |

Nessun comando di auto-update del binario core obbligatorio: Kern è distribuito/aggiornato separatamente (ad esempio da Cargo, pacchetto Arch o binario release). `kern update --all` aggiorna le utility, non Kern stesso.

### 12.2 Opzioni e comportamenti comuni

`--json`, `--quiet`, `--verbose`, `--no-color`, `--offline`, `--dry-run`, `--yes`, `--help`, `--version` (versione core solo nel contesto globale; `install/track --version <semver>` nel contesto del selector). Implementare opzioni solo dove semanticamente valide: `--dry-run` non promette zero scritture di cache se un refresh è richiesto, ma deve garantire nessuna modifica alle installazioni/policy/dati/shim; indicare eventuali scritture di cache. Le operazioni read-only non devono chiedere conferme. In assenza di TTY una modifica che richiede consenso fallisce con istruzioni per un flag esplicito. `--yes` non equivale a `--trust`, `--allow-rewind`, `--allow-yanked` o `--confirm-purge`: le autorizzazioni specifiche non si aggirano implicitamente.

Output `--json` per operazioni del manager, non per l'output arbitrario di `run`. Non mescolare progress bar con stdout JSON. Shape stabile: `{"schema":1,"ok":true,"result":...}` oppure `{"schema":1,"ok":false,"error":{"code":"...","message":"...","details":{...}}}`. Output di update --all contiene risultati individuali. Definire exit code manager documentati (0 successo, nonzero errore/partial failure; ad es. 2 uso invalido, 3 risoluzione/compatibilità, 4 fetch/auth, 5 integrità/trust, 6 conflitti o transazione, 7 successo parziale); per run prevale l'exit code del processo lanciato. TUI/API usano gli stessi codici errore simbolici.

## 13. TUI

### 13.1 Obiettivo

La TUI è un vero Store e package manager navigabile da tastiera, non soltanto un menu fzf. Deve essere veloce, fullscreen e funzionare con repository cached senza Internet. Non invocare un processo CLI per ogni click: usare direttamente le funzioni del core.

Mockup testuale, non un'implementazione richiesta identica pixel per pixel:

```text
┌─ Kern ────────────────────────────  v0.1.0 ──┐
│ Dashboard  Store  Installed  Updates  Repos   │
├───────────────────────┬──────────────────────┤
│ Search: hello         │ hello                │
│                       │ official / examples  │
│ > hello     Installed │                      │
│                       │ Tracking: main       │
│                       │ Active: 1.0.0        │
│                       │ Commit: 8ab...       │
│                       │ Update: available    │
│                       │ Source: private SSH  │
│                       │ Trust: user-approved │
│                       │                      │
│                       │ Run / Update / Track │
├───────────────────────┴──────────────────────┤
│ / Search  Tab Focus  Enter Open  ? Help  q   │
└──────────────────────────────────────────────┘
```

I valori sono dimostrativi. Non mostrare credenziali, indirizzi di repo contenenti token, output ANSI non filtrato o metadata con controllo del terminale.

### 13.2 Schermate obbligatorie

| View | Contenuto e azioni |
|---|---|
| Dashboard | Installati, update disponibili, stato delle fonti, warning e operazioni recenti. |
| Store | Ricerca, filtri per repo/tag/categoria, dettagli package e scelta di installazione. |
| Installed | Run, expose, track, pin/unpin, update, rollback, uninstall. |
| Updates | Release/versione o commit/tree candidati, motivazione, selezione singola/multipla, update all. |
| Repositories | Add con alias/URL/auth/catalog branch, trust, refresh, enable/disable, rename/remove, auth doctor. |
| Package details | README testuale sicuro, manifest, source, compatibilità, dipendenze, versioni, tracking, storia e metadata informativi delle permissions. |
| Activity / Diagnostics | Operazioni in corso, esito, errori e stato di integrità, recovery. |
| Settings | Configurazione supportata e informazioni su privacy, retention e percorsi XDG. |

Se l'utente installa/modifica il tracking di un package dalla TUI, deve poter scegliere: release rolling, release specifica, branch dichiarato, distribuzione disponibile (Git/asset) e opzioni applicabili. Mostrare differenza tra tracking e revisione attiva; non nascondere la possibilità di scegliere main. Repo private: indicare auth mode e diagnostica; non implementare form che memorizzano token/passphrase.

### 13.3 UX e lifecycle

- Tastiera first: `/` search, Tab/Shift+Tab focus, frecce o j/k, Enter, Esc, `?` help, `q` quit; mouse opzionale. Visualizzare i binding effettivi. Layout responsive a terminali stretti, focus evidente, nessuna dipendenza da solo colore per gli stati.
- I/O e operazioni lunghe non bloccano rendering/event loop; mostrare progress reali, stati di cache e errori recuperabili. Evitare refresh automatici a ogni navigazione; manual refresh, senza aggiornamenti automatici. All'avvio mostrare prima lo stato locale.
- Ogni mutazione usa piano e dialog di conferma; trust, rewind e purge richiedono approvazione distinta. L'utente deve vedere esattamente quali package cambiano. Un fallimento conserva selezione, stato precedente e motivazione.
- Cancel è disponibile fino a un punto sicuro prima dell'attivazione; dopo il commit non presentarlo come annullamento garantito. Un update interrotto rimane recuperabile.
- Per eseguire un'utility che usa il terminale, sospendere TUI, uscire da alternate screen e raw mode, cedere TTY al processo e ripristinare lo stato della TUI alla fine. Per output non interattivo si può offrire output viewer, ma rispettare i limiti e filtrare escape sequence. Ripristinare il terminale su errori/panic e terminazione gestita.
- CLI concorrente: ricaricare/invalidare query e piani in base alle revisioni DB; TUI non deve operare su una versione stantia ignorando conflitti.

## 14. KAPI — Kern API Specification

### 14.1 Superfici di integrazione

1. Native Rust: API tipizzata `kern-core` per consumer Rust; non promettere ABI binaria stabile. Esporre DTO pubblici, non dettagli di DB.
2. CLI machine-readable: `--json` per automazioni semplici.
3. API locale language-agnostic: JSON-RPC 2.0 su stdio, avviata esplicitamente con `kern api serve --stdio`. Nessun daemon o server HTTP di rete necessario.

Unix socket locale e systemd socket activation sono estensioni future, non prerequisiti. L'API eseguita dall'utente ha i suoi privilegi: non è una separazione di sicurezza tra processi dello stesso UID. Non offrire invocazione via rete nella v1.

### 14.2 Framing e versionamento

Un oggetto JSON UTF-8 per riga (newline del trasporto, senza formattazione multilinea); richieste, risposte e notifiche sono JSON-RPC 2.0. Supportare anche batch JSON-RPC 2.0 entro limiti documentati, senza obbligo di esecuzione parallela; le notifiche non generano risposte individuali. Stdio stdout riservato al protocollo, log su stderr; limiti di messaggi, timeout e richieste pendenti. Nessuna esecuzione di testo arbitrario ricevuto come metodo. Identificativi request ID e operation ID distinti. `system.capabilities` annuncia versione del manager, versioni API/spec/runtime supportate e feature. Client deve rifiutare una major API incompatibile.

```json
{"jsonrpc":"2.0","id":1,"method":"packages.search","params":{"query":"hello","limit":20}}
```

```json
{"jsonrpc":"2.0","id":1,"result":{"items":[{"id":"official/hello","registry_id":"550e8400-e29b-41d4-a716-446655440000","name":"hello","installed":true,"tracking":{"kind":"branch","ref":"main"},"declared_version":"1.0.0","update_available":true}],"next_cursor":null}}
```

I campi sono esempi minimi; definire e validare gli schema dei DTO effettivi, inclusi ID stabili e revisioni, prima di stabilizzare. Search/list devono supportare un limite e paginazione coerente.

### 14.3 Metodi principali

| Namespace | Metodi |
|---|---|
| `system` | `capabilities`, `version`, `health` |
| `repositories` | `list`, `info`, `doctor` |
| `packages` | `search`, `list`, `info`, `versions`, `history` |
| `updates` | `list` |
| `shims` | `list` |
| `config` | `get` (soli campi non segreti) |
| `transactions` | `plan`, `apply`, `status`, `cancel` |
| `runtime` | `run` (non interattivo, limitato) |

Tutte le mutazioni di repository, package, tracking, config e shim passano per `transactions.plan/apply` con tipo di azione esplicito. Refresh è una mutazione dei metadata/cache, non delle installazioni. `plan` può restituire un `plan_id`, target immutabili, conferme richieste, precondizioni e warning; `apply` riceve `plan_id` e approvazioni esplicite, avvia operation, restituisce operation ID; `status` consente polling. Le notifiche `transactions.progress` MAY fornire avanzamento (non usare solo notifiche per stato durevole). Plan ID non può rappresentare un comando arbitrario; invalidare se scaduto, applicato o divenuto stale. La risposta di accettazione non è una conferma di successo: distinguere `running`, `succeeded`, `failed`, `cancelled`.

### 14.4 Runtime RPC

Esecuzione esplicita di package installati con `id`, `command`, `args` (array), eventuale input limitato e timeout. Niente PTY, non esporre generic shell execution, nessun install implicito; rifiutare command dichiarati interattivi. Catturare stdout/stderr separati con limiti documentati, rappresentazione binaria base64 se necessario, gestione truncation, exit code e timeout. Il processo figlio non deve ereditare il canale stdio del protocollo. Su cancellazione/chiusura del server, gestire i figli supervisionati e rilasciare lease in modo sicuro.

### 14.5 Errori

Usare errori JSON-RPC standard per parse/request/method/params/internal; gli errori dominio usano un intervallo server-defined documentato (es. -32010/-32020) e `error.data.code` simbolico. Esempio:

```json
{"jsonrpc":"2.0","id":2,"error":{"code":-32020,"message":"Repository authentication failed","data":{"code":"AUTH_REQUIRED","repository":"work","retryable":true}}}
```

Codici minimi: `PACKAGE_NOT_FOUND`, `AMBIGUOUS_PACKAGE`, `REPOSITORY_DISABLED`, `AUTH_REQUIRED`, `AUTH_FAILED`, `HOST_KEY_MISMATCH`, `NETWORK_ERROR`, `TRUST_REQUIRED`, `REGISTRY_ID_CONFLICT`, `SCHEMA_UNSUPPORTED`, `CATALOG_INVALID`, `INCOMPATIBLE`, `DEPENDENCY_MISSING`, `INTEGRITY_ERROR`, `IMMUTABLE_RELEASE_CHANGED`, `BRANCH_REWIND`, `PINNED`, `PATH_MIGRATION_REQUIRED`, `PLAN_STALE`, `SHIM_CONFLICT`, `BUSY`, `IO_ERROR`, `CANCELLED`. Non includere token o errori provider raw non redatti. Tutti gli adapter devono esporre motivazione e azione successiva coerente.

## 15. Sicurezza e modello di fiducia

### 15.1 Threat model

Kern tratta registry, manifest, README, archivi, nomi, metadata e output provider come input non fidato. TLS/SSH autenticano il trasporto secondo le relative configurazioni; l'UUID identifica un registry, non è una firma; SHA-256 garantisce integrità rispetto al digest atteso, non sicurezza del contenuto. Una utility autorizzata gira con i privilegi dell'utente e può accedere ai suoi dati. V1 non è una sandbox e non garantisce protezione da un publisher malevolo già considerato fidato, da compromissione del suo account o da alterazione locale da parte dello stesso UID.

### 15.2 Requisiti prima della prima release funzionale

- Trust esplicito per fonte e associazione stabile UUID/origine. Nessuna installazione automatica da fonti sconosciute. Mostrare publisher dichiarato separatamente dall'origine autenticata, modalità di trasporto e limiti di verifica.
- Catalogo letto senza esecuzione di codice; nessun hook pre/post-install/update/uninstall o script di build automatico. Nessun `sudo` implicito.
- Estrazione in staging privato, verificando path assoluti, `..`, `.`, separatori inattesi, NUL, duplicati, path non UTF-8, componenti riservati e conflitti file/directory. Non seguire link; rifiutare symlink/hardlink, special files, traversal e Git submodule. Non applicare proprietari, permessi speciali, xattr o capabilities dell'archivio. Usare primitive no-follow e operazioni filesystem ancorate alla directory gestita; verificare anche la sicurezza delle directory antenate controllate da Kern. Applicare limiti a dimensioni compresse/estratte, numero file e lunghezza path; non estrarre decompression bomb. Staging e output sono puliti soltanto entro path di ownership verificata.
- Parametri Git/gh/HTTP gestiti come argomenti strutturati; sanitizzare ref, URL e nome asset, vietare protocolli/remote helper non ammessi, nessuna interpolazione di shell. Non lasciare che una repo scelga provider credenziali o server diverso da quello autorizzato.
- TLS verification e SSH host-key verification attive, niente bypass automatici; credenziali private delegate a SSH/gh. Output e log redatti; evitare token negli errori, history, file, command line e API.
- Per repo private, cache, catalogo, artefatti e DB confinati all'utente. Non sincronizzare o caricare contenuto privato verso servizi di terzi. No network telemetry. Rimuovere cache di una repo privata solo su azione esplicita/GC sicuro, senza toccare installazioni attive.
- Verifica degli asset e ledger di release immutabili; bloccare tag/release riscritti già osservati, errori di trust e incompatibilità. Non degradare autenticazione/distribuzione a un'alternativa non autorizzata.
- Sanitizzare metadata/README contro terminal escape injection; non lanciare link, codice Markdown, sequenze OSC o shell da metadata. Le utility eseguite intenzionalmente hanno accesso al terminale e restano fuori da questa garanzia sui metadata.
- Testare lock, atomicità, interruzioni, shims, purge e source binding. Non sostituire file estranei o cancellare percorsi esterni a Kern.

### 15.3 Firma, sandbox e hardening futuro

Predisporre metadati di trust estensibili; eventuali firme del registry/release (ad esempio TUF o altro standard verificato) e sandbox per runtime sono miglioramenti successivi. Non inventare uno schema di firma incompleto né presentare permissions come isolamento. Prima di dichiarare la piattaforma stabile per distribuzione pubblica non fidata, definire e verificare una strategia contro compromissione publisher, rollback/freeze e rotazione chiavi. Le funzionalità sperimentali devono essere etichettate. L'utente può scegliere sorgenti private già conosciute senza richiedere un account Kern.

## 16. Developer tooling

Kern deve fornire strumenti per creare e mantenere una utility senza modificare o ricompilare il core. I tool sono parte di `kern-core` e operano su un path esplicito/CWD, non introducono utility nello Store ufficiale per iniziativa propria.

| Comando | Contratto |
|---|---|
| `kern dev init <name> [--path <dir>]` | Genera skeleton minimale in directory non occupata, manifest e entrypoint di esempio. Non pubblica. |
| `kern dev validate [<path>]` | Verifica manifest e struttura package, senza eseguirlo. |
| `kern dev pack [<path>] --output <file>` | Genera tar.gz con manifest alla root, file ammessi, mode validi; restituisce digest e size. |
| `kern dev install <path>` | Importa uno snapshot locale del working tree esplicitamente approvato sotto un registry `dev` stabile separato, non sostituisce installazioni remote con lo stesso nome. |
| `kern dev run <path> -- [args...]` | Esegue consapevolmente il working tree in sviluppo con contesto runtime dev; niente mutazioni dei registry normali. |
| `kern dev repo init [<path>]` | Crea registry UUID e struttura minima, non aggiunge package inventati. |
| `kern dev repo validate [<path>]` | Verifica catalogo, riferimenti, versioni, tag/provenienza quando disponibili. Distingue offline/remote non verificabili. |
| `kern dev repo index <package-path> --tag <tag>` | Genera/aggiorna entry del package specificato a partire da manifest e commit taggato; non riscrive entry immutabili esistenti. |

Nel contesto dev, `KERN_TRACKING=dev`, `KERN_SOURCE_REF=working-tree` e `KERN_SOURCE_COMMIT` è vuota se non esiste una commit esatta rappresentativa del payload; `KERN_REVISION_ID` deriva dallo snapshot locale, non da una presunta commit. `dev install` e `dev run` non sono normali registry locali: questi ultimi leggono commit Git, mentre la modalità dev consente esplicitamente modifiche non committate e le isola. Il core non deve hardcodare comportamenti speciali per `hello`; la utility dimostrativa usa gli stessi meccanismi di qualsiasi package.

Il pack SHOULD essere deterministico per input identici: ordine stabile, mtime/uid/gid normalizzati, metadata gzip deterministici, esclusione dei file esterni al payload. Non includere credenziali o file del workspace per errore; manifest/pack devono usare la medesima validazione di install. Nessun upload o creazione di release implicita in `pack/index`. Non assegnare licenze automaticamente.

## 17. Repository kern-utilities e package hello

### 17.1 Scope rigoroso della repository

La prima implementazione crea e mantiene **solo `hello`** in `kern-utilities`. Non creare share, gpu, networking, project manager o altre utility, nemmeno come demo pubblicata. README, documentazione del ciclo di sviluppo, registry, indice, CI e tool di publishing sono ammessi perché supportano `hello`. Fixture per test di indipendenza possono essere generate in directory temporanee o in `kern-core/tests/fixtures` e non essere distribuite.

`hello` non è una utility privilegiata: è il primo consumer esterno delle specifiche KRS, KPS, KRT e KAPI. Il suo scopo è rendere verificabile l'intero contratto del core. Deve essere leggibile da un nuovo autore e non richiedere servizi esterni, credenziali, root o librerie complesse per l'esecuzione.

### 17.2 Comportamento di hello

Implementazione proposta: uno script POSIX `sh` eseguibile (mode 100755), con manifest e README. Il codice non deve chiamare API remote, modificare configurazioni del sistema o stampare l'intero ambiente. Deve supportare almeno:

| Invocazione della utility | Comportamento atteso |
|---|---|
| `hello` | Stampa `Hello from Kern!` con newline, exit 0. |
| `hello World` | Stampa `Hello, World!` con newline, exit 0. |
| `hello --help` | Documenta argomenti ed esempi, exit 0. |
| `hello --version` | Mostra `KERN_PACKAGE_VERSION` o versione del manifest nel contesto dev previsto. |
| `hello --env` | Stampa solo le variabili runtime documentate in §11.2, con nomi e valori; mai token, variabili arbitrarie o contenuto di file. |
| `hello --args [args...]` | Mostra gli argomenti preservando confini (ad es. uno per record con escaping documentato), per testare spazi, Unicode, quote, flag e argomenti vuoti. |
| `hello --stdin` | Copia stdin su stdout senza decorazioni, per dimostrare pipeline. |
| `hello --exit-code <n>` | Restituisce intenzionalmente `n`, limitato a 0–125; input invalido con errore. |

Aggiungere un'azione `--paths` opzionale per mostrare CWD e percorsi runtime; una modalità dimostrativa di persistenza, se implementata, deve scrivere esclusivamente in `KERN_DATA_DIR` e solo su comando esplicito. Il test di cessione del terminale può essere coperto da fixture PTY nel core senza creare altri package reali. Nessun codice in hello deve dipendere dal layout di sorgente di `kern-core`.

### 17.3 Workflow locale end-to-end

Una volta compilato e disponibile `kern` nel PATH, dalla directory workspace `kern/`:

```bash
# La repository kern-utilities deve già contenere un commit con registry e hello.
kern repo add official "$PWD/kern-utilities" --auth local
kern search hello
kern info official/hello
kern install official/hello --branch main
kern run official/hello -- World
kern hello --env
printf 'test\n' | kern run official/hello -- --stdin
kern run official/hello -- --exit-code 7
kern expose official/hello
hello World
kern list
kern tui
```

Il ramo `main` deve esistere; se la repository usa un nome differente, creare/configurare esplicitamente il ramo di catalogo e pubblicarlo nell'allowlist del package. L'utente approva la fonte durante repo add. Le invocazioni successive allo shim presuppongono che la directory export sia nel PATH. Il comando `--exit-code 7` deve produrre exit 7; non inserirlo senza gestione in una CI con `set -e`.

Modificare successivamente solo una stringa nel payload hello, fare commit nel branch; senza aumentare necessariamente la versione manifest, verificare `kern repo refresh official`, `kern updates`, `kern update official/hello`, run e rollback. Un commit che modifica soltanto README alla root della repo non deve produrre update hello. `kern rollback official/hello` deve riattivare la versione precedente in hold, poi `kern unpin` consente un nuovo update. Per testare release fixed/rolling, usare `kern track`, oppure disinstallare/reinstallare intenzionalmente con policy diversa.

### 17.4 Pubblicazione tag/release

Procedura raccomandata, da eseguire solo quando si implementa/pubblica effettivamente la utility:

1. Validare il manifest hello e il relativo payload; impostare `package.version` a `1.0.0`.
2. Committare il contenuto del package. Creare un tag `hello/v1.0.0` sulla commit contenente il payload (il catalogo può essere aggiornato nella commit successiva; niente dipendenza circolare da un hash che si auto-referenzia).
3. Se distribuzione Git, basta rendere disponibile il tag e pubblicare nel catalogo SemVer/tag/commit/path/compatibilità. Il catalogo è aggiornato separatamente e non entra nel tree di hello.
4. Se si offre un asset, eseguire `kern dev pack` sullo snapshot esatto taggato, non un working tree sporco; ottenere SHA-256 e size; creare una GitHub Release sul tag esistente, con immutabilità abilitata se disponibile. Pubblicare l'entry di artifact nel catalogo solo dopo la disponibilità effettiva dell'asset. Non sovrascrivere un asset/versione già pubblicato.
5. In un secondo ciclo, produrre `hello/v1.1.0` (stessa utility, nuova versione), verificare aggiornamento release, installazione fixed, policy branch e cambio di tracking.

Il CI della repo utility valida struttura, catalogo, unicità, manifest e artefatti; il CI release è indipendente dal core e richiede credenziali di publishing configurate esplicitamente. La specifica non richiede una release remota fittizia: se non è disponibile una repo GitHub autorizzata, usare tag reali di repository temporanee/locali e fixture del provider artifact nei test. Una prova privata live deve essere eseguita prima di dichiarare il supporto effettivamente verificato su GitHub.

### 17.5 Prova repository private (ambiente autorizzato)

Dopo aver pubblicato o predisposto una repository GitHub privata di test realmente accessibile, usare due installazioni Kern isolate (directory XDG temporanee) o disinstallare e rimuovere esplicitamente la fonte fra prove: il medesimo UUID non deve essere importato due volte con trasporti diversi nella stessa installazione. Test A: SSH puro, catalogo, branch e release Git. Test B: gh HTTPS, catalogo, branch, tag e asset privato. Test C: SSH per Git + `--asset-auth gh` per asset. Nessuna chiave o token deve essere incluso nel repository o nelle fixture. Testare anche credenziali revocate/non autorizzate con installati ancora eseguibili offline.

## 18. Test e criteri di accettazione

### 18.1 Strategia

Unit test per parser, SemVer, identity, tree comparison, path sanitizer, digest, error mapping. Integration test con Git repository bare/temporanee e fake transport server isolati, XDG temp, SQLite reale, snapshot e lock interprocesso. Test TUI state machine + snapshot terminale/PTY; test protocollo RPC con stream reali. Nessun test automatico deve dipendere dalle credenziali personali del developer o contattare repository remote senza opt-in. I test live privati sono separati, documentati e segnalati come non eseguiti se mancano prerequisiti.

### 18.2 Matrice minima obbligatoria

| ID | Scenario | Esito atteso |
|---|---|---|
| K01 | Core appena installato, nessuna repo | CLI/TUI/API funzionano; Store vuoto. |
| K02 | Due registry con package omonimi | Namespace distinti; short name ambiguo non installa nulla. |
| K03 | UUID duplicato da origine differente | Rifiuto; nessun rebind silenzioso. |
| K04 | Repo disable/remove, rinomina e reattach stessa fonte | Installati utilizzabili; dati e identità conservati; niente update da fonte disabilitata. |
| K05 | Git local/HTTPS pubblico/SSH privato | Catalogo e snapshot Git risolti correttamente per provider. |
| K06 | gh autenticato con repo privata | Catalogo, branch/tag, artifact privato verificati. |
| K07 | SSH Git + gh asset; gh mancante/revocato | Asset accessibile solo con autorizzazione; errore chiaro senza fallback. |
| K08 | Refresh non riuscito / offline | Cache precedente segnalata stale; run offline invariato. |
| K09 | Release latest e fixed, SemVer 1.9 vs 1.10, prerelease/yanked | Resolver deterministico e policy rispettata. |
| K10 | Tag spostato o digest modificato per stessa versione | Blocco `IMMUTABLE_RELEASE_CHANGED`; vecchia revisione attiva conservata, anche dopo reinstall. |
| K11 | Asset corrotto, dimensione falsa o architettura errata | Rifiuto prima di attivazione. |
| K12 | Due fixture A/B sullo stesso main, cambia solo A | Solo A ha update; nessuna modifica di B. |
| K13 | Cambiano A/B; update soltanto A | B continua esecuzione dalla precedente revisione. |
| K14 | A segue main, B segue release; update all | Policy indipendenti; nessun passaggio implicito tra canali. |
| K15 | Commit root/index, tree utility invariato | Nessun update; observed commit aggiornata separatamente. |
| K16 | Tree cambiato, SemVer manifest identica | Update branch disponibile. |
| K17 | Force-push, branch/path cancellato, head incompatibile | Blocco e motivazione; nessuna rimozione/fallback; rewind solo esplicito. |
| K18 | Cambio di tracking e distribuzione | Policy+attivazione atomiche; failure lascia entrambe intatte. |
| K19 | Pin release o branch, rollback e unpin | Hold rispettato, rollback non annullato automaticamente. |
| K20 | Kill durante download, stage, rename, DB commit | Recovery idempotente; vecchia o nuova revisione coerente, mai payload parziale. |
| K21 | CLI/TUI update concorrenti, plan stale | Nessuna perdita di stato; conflitto gestito. |
| K22 | Utility in esecuzione durante update/GC/uninstall | Snapshot in uso non eliminato; processo supervisionato continua. |
| K23 | Archive traversal/link/gitlink/special file/zip bomb equivalente | Rifiuto, nessuna scrittura fuori staging. |
| K24 | Manifest e ref/path/metadata malevoli | Nessuna shell injection, credential leak o terminal control injection. |
| K25 | Shim collisione/rename repo/command rimosso | Nessuna sovrascrittura estranea; alias rename non rompe shim; update con command mancante gestito. |
| K26 | Uninstall vs purge | Dati conservati di default; purge limitato, esplicito e sicuro. |
| K27 | hello pipeline, args, exit code, CWD, environment | Contratto runtime rispettato; stdout pulito; no fetch in run. |
| K28 | Esecuzione interattiva/PTY Ctrl+C e TUI suspend/resume | Terminale ripristinato; segnali e status corretti. |
| K29 | CLI JSON, RPC e TUI su stesso stato | Parità di operazioni e risultati del core; errori strutturati, nessun protocol contamination. |
| K30 | CLI/API senza TTY, conferme trust/rewind/purge | Nessuna mutazione non autorizzata, no prompt sospeso. |
| K31 | Developer tools pack/validate/index e dev dirty tree | Artefatti validi, immutabilità e separazione da fonti installate. |
| K32 | XDG custom, Fish completions e cache cancellata | Installati eseguibili; directory e completions corrette. |
| K33 | Repo utility indipendente dal core | Solo hello pubblicato; CI e specifica riproducibili senza path relativi al core. |

K05/K06/K07 comprendono test di integrazione simulati e, per attestare compatibilità reale GitHub, una prova live autorizzata. Se non è disponibile, registrare esplicitamente quali casi sono simulati/non verificati; non dichiarare l'intero requisito live soddisfatto.

### 18.3 Definition of done

- `cargo fmt --check`, `cargo clippy` e `cargo test` superati con comandi documentati; CI autonoma per entrambe le repo.
- Specifiche e schema implementati coerentemente, README con onboarding Git SSH/gh/local, release/branch, CLI/TUI/API e trust limitations.
- Lifecycle completo di hello testato: install, run, branch update, release selection/update, pin, rollback, expose, uninstall, purge, in CLI e con operazioni equivalenti TUI/API.
- Nessuna regressione nota di sicurezza critica, nessun TODO che lasci non implementato un requisito MUST dichiarato disponibile. Eventuali limitazioni e test non eseguiti riportati nel report di consegna.
- Nessuna utility reale diversa da hello; nessun package ufficiale incorporato nel core. Nessun remote o pubblicazione inventata.

## 19. Roadmap, consegna e scope futuro

### 19.1 Implementare il core prima dei plugin

| Fase | Output e gate |
|---|---|
| A — Foundation | Ispezionare le due directory esistenti, fissare ADR, crate boundaries, spec types/validation, XDG, DB e test harness. Core vuoto avviabile. |
| B — Registry & transport | Cataloghi multi-repo, source binding, cache bare, auth SSH/gh/local/public, refresh e ricerca. Solo fixture sintetiche. |
| C — Package lifecycle | Release/tag + branch tracking per package, distribuzioni Git/artifact, integrità, lock/journal, update/pin/rollback/uninstall/GC. Test A/B prima di proseguire. |
| D — Runtime & CLI | Arg forwarding, process supervision, env, dependencies, shims, completions e CLI completa. |
| E — TUI & API | Store, tracking selection, repo management, progress e JSON-RPC; stessa logica e policy del core. |
| F — Developer tooling | Init/validate/pack/index/test dev, documentazione per publisher. |
| G — Hello integration | Creare esclusivamente `hello` in `kern-utilities`, repository/manifest/indice, CI e test di uso end-to-end. Può essere introdotto prima come fixture temporanea, non espandere il catalogo reale. |
| H — Hardening & release | Matrice di accettazione, test live se autorizzati, packaging, documentazione, verifica sicurezza e limiti dichiarati. |

Le fasi possono essere incrementalmente consegnate; la TUI e il tracking privato/branch non vanno rinviati indefinitamente. Non aggiungere altre utility per compensare carenze del core. Non stabilizzare un formato incompatibile con questa specifica senza aggiornare esplicitamente i contratti e documentare la motivazione.

### 19.2 Non implementare adesso

Marketplace centralizzato/account Kern, GUI, daemon permanente, sandbox/permissions enforcement, runtime WebAssembly o plugin `.so`, dipendenze tra utility, build/install hook, workflow engine, scheduler systemd, telemetria, auto-update del core, repository HTTP-only e profili/lockfile dichiarativi avanzati. Sono idee future, non attività richieste. Supporto di firme e difese avanzate per distribuzione pubblica è da progettare prima di presentare Kern come sicuro per sorgenti non fidate.

### 19.3 Decisioni progettuali proposte e limiti da ratificare

- Rust, Cargo workspace, TOML, SQLite, JSON-RPC stdio, Ratatui/Crossterm sono le scelte proposte per il core; nessuna impone Rust ai package.
- Package Git autonomi, confronto del subtree completo (inclusi file documentali), una sola revisione attiva per package e no hook/build v1 sono scelte intenzionali per indipendenza e riproducibilità.
- Catalogo di default su main, tag per package, supporto a release Git e asset e provider privati distinti sono il contratto proposto. L'asset privato GitHub non è scaricabile con sola auth SSH: serve gh o altro provider API autorizzato in una futura estensione.
- Identità/ledger e checksum non equivalgono a firma digitale; un package gira con privilegi dell'utente. Sandbox e firma non vengono promesse nella prima release.
- La licenza delle due repo, i remote reali, gli account/host autorizzati, la policy di publishing, la strategia di firma e la versione stabile dei formati restano da confermare. Non inventare dettagli mancanti.
- Questo documento descrive il sistema da implementare, non certifica che codice, repository remote o test esistano già. Le versioni/OID/hash/dimensioni esemplificativi non sono metadata reali. Non pubblicare segnaposto non validi nel catalogo.

## 20. Riferimenti tecnici

Fonti primarie per i meccanismi esterni; non sono dipendenze runtime obbligatorie di tutte le modalità.

- Git: [git-rev-parse — specificare un tree tramite commit:path](https://git-scm.com/docs/git-rev-parse), [git-ls-tree — enumerazione del tree](https://git-scm.com/docs/git-ls-tree), [git-cat-file — lettura oggetti raw](https://git-scm.com/docs/git-cat-file).
- GitHub: [Set up Git — autenticazione SSH/HTTPS](https://docs.github.com/en/get-started/git-basics/set-up-git).
- GitHub CLI: [gh auth login](https://cli.github.com/manual/gh_auth_login), [gh auth setup-git](https://cli.github.com/manual/gh_auth_setup-git), [gh release download](https://cli.github.com/manual/gh_release_download), [gh release create — immutabilità](https://cli.github.com/manual/gh_release_create), [gh api](https://cli.github.com/manual/gh_api).
- [Semantic Versioning 2.0.0](https://semver.org/).
- [XDG Base Directory Specification](https://specifications.freedesktop.org/basedir/).
- [JSON-RPC 2.0 Specification](https://www.jsonrpc.org/specification).
- [Ratatui documentation](https://ratatui.rs/), [Crossterm documentation](https://docs.rs/crossterm/).
- [The Update Framework](https://theupdateframework.io/) — riferimento per hardening futuro, non implementato nella v1.

---

**Risultato atteso:** un sistema Kern indipendente e utilizzabile, con Store multi-repository pubblico/privato, gestione indipendente delle revisioni, CLI/TUI/API coerenti e una sola utility reale (`hello`) che dimostra il contratto. Tutte le altre utility saranno progettate e sviluppate in una fase successiva, nella loro repository dedicata.
