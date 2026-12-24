# gitrs — Specifica tecnica

Stato: 1.0.3 · 2026-12-10 (evoluzioni in `SPEC-EVOLUTIVA.md`)

## 1. Obiettivo

Git provider self-hosted in stile GitLab per uso personale / homelab (1–10 utenti), che gira
come un solo processo con meno di 64 MB di RAM a riposo su un Raspberry Pi o un VPS da 512 MB.

Principi, in ordine di priorità:

1. **Non reinventare.** Protocollo git → binario `git`. Esecuzione CI → `gitlab-runner`
   ufficiale. Client e integrazioni → ecosistema GitLab tramite API v4. Componenti UI →
   `@gitlab/ui`. Crittografia → librerie esistenti.
2. **Poca RAM.** Streaming ovunque, nessuna cache senza limite, lavoro pesante in processi
   figli di breve durata.
3. **Superficie d'attacco minima.** Un solo listener HTTP, niente SSH, niente Node a runtime,
   la password non raggiunge mai il server (OPAQUE).
4. **Compatibilità onesta.** Ciò che è implementato si comporta come GitLab. Ciò che non lo è
   risponde 404 o con un errore esplicito, mai con valori finti.

## 2. Ambito

### 2.1 Dentro la v1

- Hosting repository via HTTPS (smart HTTP), navigazione codice, commit, diff, blame, confronto.
- Utenti, progetti sotto namespace utente e, dalla 2.0, gruppi e sottogruppi (fino a 8 livelli);
  membri con ruoli, branch protetti.
- Issue con label (anche scoped e prioritarie), milestone, assegnatari, commenti in thread, reazioni,
  issue collegate, task cliccabili, quick action, template, cronologia della descrizione, board
  Kanban, filtri con negazione (dalla 1.1).
- Merge request con diff, commenti inline, discussioni risolvibili, approvazioni, merge. Dalla 1.3:
  suggerimenti applicabili, review in bozza con esito, risoluzione dei conflitti in UI, rebase,
  cherry-pick e revert lato server (senza working copy), auto-merge, pipeline di MR, regole di
  approvazione e CODEOWNERS.
- CI/CD con `gitlab-runner` e un sottoinsieme dichiarato di `.gitlab-ci.yml`.
- Release legate a tag, con note e file allegati.
- Webhook di progetto, lista todo in-app (con posticipo, todo manuali, `build_failed`,
  `unmergeable`), ricerca base (progetti, issue, MR per titolo).
- API compatibile con un sottoinsieme della GitLab REST API v4.
- Autenticazione: OPAQUE, passkey/WebAuthn, TOTP, login OIDC esterno, token personali.
- Identità (dalla 1.2): più email di commit (confermate via OIDC, dall'amministratore o
  automaticamente), commit firmati SSH/GPG verificati nel processo, stato e profilo utente.
- Codice (dalla 1.4): ricerca nel codice e nei commit di un progetto (`git grep` / `git log` a
  richiesta), ultimo commit per voce dell'albero, grafo dei commit, contributori, fork con MR tra
  progetti, Git LFS (batch API, trasferimento `basic`), mirror push e pull via HTTPS.
- CI/CD (dalla 1.5): pipeline pianificate, report JUnit, copertura, browser degli artefatti,
  environment e deploy, pipeline figlie e multi-progetto, `parallel`/`matrix`, `rules:changes` ed
  `exists`, `include` da progetto e remoto, `!reference`, runner di progetto.
- Piattaforma (dalla 2.0): gruppi e sottogruppi con membri, label, milestone, variabili CI e runner
  ereditati; wiki di progetto (anche via git); snippet personali e di progetto.

### 2.2 Fuori dalla v1

SSH · email (notifiche e reset) · pages ·
GraphQL · gitrs come provider OAuth2 · PostgreSQL · alta affidabilità e clustering · TLS/ACME
integrato · epic, time tracking · import da altri provider ·
metriche Prometheus · traduzioni (UI solo in inglese) · migrazione a Vue 3.

## 3. Decisioni prese

| Tema | Decisione | Motivo |
|---|---|---|
| Target | Personale / homelab, nodo singolo | Budget <64 MB, permessi semplici |
| Linguaggio backend | Rust | Binario unico, poca RAM |
| Accesso git | `gix` per le letture puntuali; binario `git` per trasporto, merge e ciò che percorre tutta la storia | Stessa divisione di Gitea/GitLab; il lavoro pesante resta fuori dal processo |
| Database | Solo SQLite | Nessun demone in più |
| API | Sottoinsieme GitLab v4 | `glab`, `gitlab-runner`, Renovate funzionano senza client nostri |
| CI/CD | `gitlab-runner` + sottoinsieme `.gitlab-ci.yml` | Zero codice di esecuzione job |
| Frontend | Vue 2.7 + `@gitlab/ui`, compilato in file statici | La libreria richiede Vue ^2.7.16; a runtime resta solo HTML/JS/CSS |
| Password | OPAQUE (RFC 9807) | Il server non vede né conserva la password |
| Altri fattori | OIDC esterno, TOTP, passkey/WebAuthn | Richiesti |
| SSH | Assente | Meno codice e meno superficie d'attacco |
| Namespace | Utenti e, dalla 2.0, gruppi annidati (`/gruppo/sottogruppo/progetto`); gli URL `/utente/progetto` restano validi | Richiesto dalla 2.0; i namespace utente non cambiano |
| Email | Assenti | Nessun SMTP; reset tramite link dell'amministratore |
| Licenza | GPL-3.0-or-later | Copyleft come il kernel Linux, ma compatibile con le dipendenze Apache-2.0 |

## 4. Architettura

```
browser (SPA statica) ──┐
git (HTTPS)  ───────────┤                      ┌─ SQLite (WAL)          /data/gitrs.db
glab, Renovate  ────────┼─► reverse proxy ─► gitrs ─┼─ repo bare          /data/repos/<id>.git ◄─ processi git
gitlab-runner  ─────────┘      (TLS)        (1 proc) └─ file             /data/{artifacts,job-logs,uploads}
```

Un solo processo `gitrs` contiene: router HTTP, API v4, endpoint interni sotto `/-/`, endpoint
git smart HTTP, autenticazione, scheduler CI (assegna i job ai runner che fanno polling), coda di
lavori persistita su SQLite (consegna webhook, scadenza artefatti, manutenzione repo) e gli asset
statici del frontend incorporati nel binario.

Il TLS è terminato da un reverse proxy esterno (Caddy, Traefik, nginx). WebAuthn e i cookie
`Secure` richiedono HTTPS, quindi `external_url` è obbligatorio e deve essere `https://`.

## 5. Stack e librerie

Versioni e licenze lette da crates.io e npm il 2026-12-24.

| Area | Libreria | Versione | Licenza |
|---|---|---|---|
| HTTP server | `axum`, `tokio`, `tower-http` | 0.8.9, 1.55.0, 0.7.1 | MIT |
| Database | `sqlx` (driver SQLite, pool, migrazioni) | 0.9.1 | MIT OR Apache-2.0 |
| Git, lettura | `gix` | 0.91.0 | MIT OR Apache-2.0 |
| Git, trasporto e merge | binario `git` ≥ 2.40 | — | GPL-2.0, processo separato |
| OPAQUE, server | `opaque-ke` | 4.0.1 | Apache-2.0 OR MIT |
| OPAQUE, browser | `@serenity-kit/opaque` (WASM dello stesso `opaque-ke` 4.0) | 1.1.0 | MIT |
| WebAuthn | `webauthn-rs` | 0.6.3 | MPL-2.0 |
| OIDC client | `openidconnect` | 4.1.0 | MIT |
| TOTP | `totp-rs` | 6.0.0 | MIT |
| Markdown | `comrak` (GFM) | 1.4.0 | BSD-2-Clause |
| YAML per la CI | `serde-saphyr` | 3.1.0 | MIT OR Apache-2.0 |
| Pianificazioni CI (1.5) | `croner` (cron), `jiff` (fusi IANA, database tz incorporato) | 5.1.2, 1.1.1 | MIT; Unlicense OR MIT |
| Report JUnit e artefatti (1.5) | `quick-xml`, `zip`, `flate2` | 0.43.0, 9.10.1, 1.1.11 | MIT; MIT; MIT OR Apache-2.0 |
| Cifratura a riposo | `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT |
| HTTP client (webhook, OIDC) | `reqwest` con `rustls` e backend di default `aws-lc-rs` | 0.13.5, 0.23.49 | MIT OR Apache-2.0; `aws-lc-sys` in parte Apache-2.0 |
| Asset incorporati | `rust-embed` | 8.14.0 | MIT |
| CLI | `clap` | 4.6.10 | MIT OR Apache-2.0 |
| Log | `tracing` | 0.1.45 | MIT |
| UI | `vue` 2.7, `vue-router` 3, `@gitlab/ui`, `@gitlab/svgs`, Tailwind 3 | 147.1.1, 3.177.0 | MIT |
| Build UI | `vite` + `@vitejs/plugin-vue2` | 2.3.4 | MIT |
| Evidenziazione sintassi | `highlight.js`, nel browser | 11.13.0 | BSD-3-Clause |
| Editor di codice | CodeMirror 6 (`@codemirror/view`, `@codemirror/state`, linguaggi `@codemirror/lang-*` e `@codemirror/legacy-modes`), chunk caricati solo dove c'è l'editor | 6.44.5, 6.7.6 | MIT |

Per i fusi orari delle pianificazioni la specifica evolutiva indicava `chrono-tz`: è stato
sostituito da `jiff` perché l'advisory RUSTSEC-2026-0555 segnala `chrono-tz` come non più
mantenuto (`cargo deny` lo rifiuta).

`serde-saphyr` espande le merge key `<<` e ha limiti configurabili (`Budget`) contro l'esaurimento
di risorse: serve perché `.gitlab-ci.yml` è input non fidato. Scartati: `serde_yaml` (deprecato,
`0.9.34+deprecated`), `serde_norway` (gestisce le merge key ma è fermo dal 2024-12), `saphyr` da
solo (non espande le merge key).

Configurazione delle crate, per tenere fuori ciò che non serve:

| Crate | Configurazione |
|---|---|
| `comrak` | Senza feature di default: esclude `syntect` (evidenziazione lato server) e la CLI |
| `sqlx` | Senza feature di default; solo `sqlite`, `runtime-tokio`, `migrate`, `macros` |
| `gix` | Senza feature di default; solo `revision` e `blob-diff`: niente working copy né client di rete |
| `webauthn-rs` | `conditional-ui`, per il login con passkey senza username |
| `opaque-ke` | Versione esatta `=4.0.1` (§8.1) |

## 6. Dati e storage

Tutto lo stato vive in un'unica directory `/data`:

| Percorso | Contenuto |
|---|---|
| `gitrs.db` | Database SQLite in modalità WAL |
| `master.key` | Chiave master (generata al primo avvio, permessi 0600) |
| `repos/<project_id>.git` | Repository bare, indicizzati per id: rinominare un progetto non sposta file |
| `job-logs/<project_id>/<job_id>.log` | Log dei job, file in sola aggiunta |
| `artifacts/<project_id>/<job_id>.zip` | Artefatti dei job |
| `uploads/<project_id>/…` | Allegati markdown e file delle release |

Entità principali:

| Entità | Note |
|---|---|
| `user` | Username, flag admin, stato |
| `namespace` | Utente o gruppo (2.0): path, path completo, genitore, `traversal` (gli id dalla radice) |
| `group_member` | Ruolo in un gruppo, ereditato dai progetti e sottogruppi sottostanti |
| `opaque_record`, `webauthn_credential`, `totp_secret`, `recovery_code`, `oidc_identity` | Credenziali, una riga per metodo |
| `session`, `access_token`, `enrollment_link` | Solo hash SHA-256 del segreto |
| `project` | Id numerico, namespace, path, visibilità (`private`, `internal`, `public`), impostazioni merge |
| `project_member` | `access_level` 10/20/30/40 come GitLab |
| `protected_branch` | Nome o glob, livello push, livello merge, force push |
| `issue`, `merge_request` | `iid` progressivo per progetto, come GitLab |
| `note`, `discussion` | Commenti su issue, MR e commit; posizione nel diff per i commenti inline; note di sistema |
| `label`, `milestone`, `approval`, `todo` | A livello di progetto; label e milestone anche di gruppo (2.0) |
| `snippet`, `snippet_file` | Snippet personali e di progetto, file nel database (2.0) |
| `pipeline`, `job`, `job_artifact`, `runner`, `ci_variable` | CI/CD |
| `release`, `release_link` | Release e file allegati |
| `webhook`, `webhook_delivery` | Configurazione e storico consegne |
| `background_job` | Coda lavori persistita |

Segreti reversibili (variabili CI, segreti TOTP, client secret OIDC, token webhook, stato server
OPAQUE) sono cifrati a riposo con AEAD e chiave master. Segreti verificabili (token, sessioni,
codici di recupero) sono salvati solo come hash.

Backup: `gitrs backup <dir>` produce una copia consistente del database (`VACUUM INTO`); il resto
di `/data` è copiabile a caldo.

## 7. Git

Tutti i comandi e le opzioni di questa sezione sono stati provati con git 2.53.

- **Trasporto.** Solo smart HTTP: `GET /:user/:project.git/info/refs`, `POST …/git-upload-pack`,
  `POST …/git-receive-pack`. gitrs autentica e autorizza, poi collega lo stream HTTP a
  `git upload-pack` o `git receive-pack` con `--stateless-rpc`, più `--http-backend-info-refs` per
  `info/refs`. I pack non vengono mai tenuti in memoria. Il protocollo v2 passa dall'header
  `Git-Protocol` alla variabile `GIT_PROTOCOL`.
- **Credenziali.** HTTP Basic dove la password è un token (personale o di job CI). La password
  dell'account non è mai accettata. I progetti pubblici sono leggibili in anonimo.
- **Hook.** Un'unica directory hook globale (`core.hooksPath`) richiama `gitrs hook …`, che parla
  col server su socket Unix. `pre-receive` applica branch protetti e divieto di force push.
  `post-receive` aggiorna le MR, crea le pipeline, accoda i webhook.
- **Divisione tra `gix` e binario `git`.** La regola è il costo. Le letture il cui costo dipende
  solo da ciò che si restituisce restano nel processo, con `gix`. Tutto ciò che percorre l'intera
  storia, scrive o trasferisce va al binario `git`, in un processo separato che non pesa sul
  budget di RAM.

  | Operazione | Strumento |
  |---|---|
  | Ref, commit, albero, blob, pagina di log, diff di un commit o di una MR entro i limiti della §11.2 | `gix` |
  | Blame | `git blame --porcelain`, in streaming |
  | Storia di un singolo file o directory | `git log -- <path>`, paginato |
  | Merge e controllo conflitti | `git merge-tree --write-tree` |
  | Archivi zip e tar.gz di un ref | `git archive`, in streaming |
  | Trasporto e manutenzione | `git upload-pack`, `git receive-pack`, `git maintenance run --auto` |

- **Merge.** `git merge-tree --write-tree` (git ≥ 2.40, per `--merge-base`) stampa l'albero risultante ed esce con 0,
  oppure esce con 1 ed elenca i file in conflitto. Seguono `commit-tree` e `update-ref`: nessuna
  working copy. Metodi: merge commit, squash, fast-forward, merge commit con sorgente aggiornato
  (`rebase_merge`). Rebase, cherry-pick e revert usano `--merge-base` (vedi `SPEC-EVOLUTIVA.md`).
- **Ref delle MR.** `refs/merge-requests/<iid>/head` resta aggiornato, così la MR è scaricabile e
  i commit sopravvivono alla cancellazione del branch sorgente.
- **Manutenzione.** `git maintenance run --auto` accodato dopo i push.
- **Contenimento.** Semaforo sui processi git concorrenti (`limits.max_git_processes`), timeout,
  `pack.threads=1`, `pack.windowMemory=32m`, `receive.maxInputSize` pari a
  `limits.max_push_size`, ambiente ripulito (`GIT_CONFIG_NOSYSTEM`, `GIT_TERMINAL_PROMPT=0`).
  Un client (utente, o indirizzo se anonimo) non occupa mai tutti i processi: al più tutti meno uno.
  Se tiene fermo git (120 s di pausa, o in tutto 10 minuti più il tempo dei suoi dati a 8 KiB/s) il
  processo è terminato. Le scansioni della storia (ricerca, grafo, contributori) ne usano al più metà.

## 8. Autenticazione

### 8.1 OPAQUE

Registrazione e login avvengono in due scambi ciascuno, su endpoint interni
`/-/auth/opaque/{register,login}/{start,finish}`. Il server conserva solo il record OPAQUE
dell'utente. Per utenti inesistenti risponde con un record finto, come previsto dal protocollo,
per non rivelare quali username esistono.

Parametri, fissati da `@serenity-kit/opaque` e da replicare identici sul server con `opaque-ke`
4.0.x: OPRF Ristretto255, scambio chiavi TripleDH su Ristretto255 con SHA-512, messaggi in
base64url senza padding, nessun `context`. Lo stretching è Argon2id eseguito solo nel browser,
profilo `memory-constrained` (3 iterazioni, 64 MiB, parallelismo 4); il profilo
`rfc-recommended` chiede circa 2 GiB ed è troppo per un browser mobile. Il profilo non si può
cambiare senza far registrare di nuovo le credenziali a tutti gli utenti.

Tra `start` e `finish` il server tiene lo stato del login in memoria per 60 secondi, sotto un
identificatore casuale restituito al browser. Il record di registrazione occupa 192 byte per
utente; un login scambia 96, 320 e 64 byte. Il modulo WASM pesa circa 425 KB ed è caricato solo
dalle pagine di login e registrazione.

Le due librerie si aggiornano solo insieme: `opaque-ke` è fissato a `=4.0.1` e
`@serenity-kit/opaque` a `1.1.0` esatto, e un cambio di versione passa solo se il test end-to-end
della §16 resta verde.

Conseguenze da accettare:

- Git via HTTPS e API **non accettano la password**, solo token. Nessun grant OAuth "password".
- Il server non può reimpostare una password: il reset è una nuova registrazione.
- Un solo meccanismo, il **link monouso di registrazione credenziali** (256 bit casuali, hash nel
  database, scadenza 24 ore), copre tre casi: primo amministratore (link stampato nel log al primo
  avvio), invito di un nuovo utente, reset (`gitrs admin reset-link <utente>` o pagina admin). Il
  reset chiude le sessioni, revoca token personali e MCP e annulla i login iniziati prima.
- L'iscrizione libera è disattivata di default; un'impostazione la apre.

### 8.2 Altri metodi

- **Passkey / WebAuthn.** Usabile come secondo fattore e come login senza password
  (credenziali discoverable).
- **TOTP.** Secondo fattore, con 10 codici di recupero monouso.
- **OIDC esterno.** Authorization code + PKCE verso uno o più provider configurati. Associazione
  per coppia `iss` + `sub`. Creazione automatica dell'utente opzionale. Un utente OIDC può non
  avere credenziali OPAQUE. Il flusso vale solo nel browser che lo ha iniziato (cookie); collegare
  un'identità è un `POST` con CSRF e riautenticazione (`/-/auth/oidc/:provider/link`).

### 8.3 Sessioni e token

- **Sessione web.** Cookie con valore casuale, `HttpOnly`, `Secure`, `SameSite=Lax`; token CSRF
  in header obbligatorio su ogni richiesta mutante autenticata via cookie.
- **Riautenticazione.** Cambiare credenziali (password, TOTP, codici di recupero, passkey, identità
  OIDC, token personali e MCP) o amministrare gli utenti richiede un accesso o una prova (password,
  codice, passkey) negli ultimi 15 minuti: altrimenti 403 con `error: reauth_required`, e la prova va
  a `POST /-/profile/reauth`.
- **Token personali.** Scope `api`, `read_api`, `read_repository`, `write_repository`, scadenza
  opzionale. Mostrati una sola volta.
- **Token di job CI.** Uno per job, valido solo mentre il job è in esecuzione e il suo utente è
  attivo e almeno Developer del progetto: lettura del progetto, pacchetti e immagini, caricamento e
  scaricamento artefatti. Ogni altro endpoint risponde 403.
- **Token runner.** Creato dall'amministratore, da un Owner del gruppo o da un Maintainer del progetto,
  identifica un runner.
- **Limite tentativi.** In memoria, contati prima della verifica: 30 errori in 10 minuti per indirizzo
  (gli IPv6 per /64), 10 password per coppia utente e indirizzo (nessuno blocca l'account altrui), 10
  codici del secondo fattore per utente; 300 login iniziati per indirizzo. L'IP reale è
  letto da `X-Forwarded-For` solo se la richiesta arriva da un proxy dichiarato fidato.

## 9. Autorizzazione

Visibilità del progetto: `private` (solo membri), `internal` (ogni utente autenticato), `public`
(anche anonimi). Il proprietario di un namespace utente è Owner dei suoi progetti; gli altri utenti
entrano come membri. Dalla 2.0 il ruolo su un progetto è il massimo tra quello diretto e quelli sui
gruppi che lo contengono; la visibilità di un progetto o sottogruppo non supera quella del gruppo
genitore. Un gruppo di primo livello lo crea ogni utente o solo un amministratore
(`groups.creation`); un sottogruppo un Maintainer del genitore; un progetto in un gruppo un
Maintainer di quel gruppo.

| Azione | Guest 10 | Reporter 20 | Developer 30 | Maintainer 40 | Owner 50 |
|---|---|---|---|---|---|
| Vedere e creare issue, commentare | ✓ | ✓ | ✓ | ✓ | ✓ |
| Leggere codice, pipeline, artefatti (progetto privato) | | ✓ | ✓ | ✓ | ✓ |
| Gestire label, milestone, assegnatari | | ✓ | ✓ | ✓ | ✓ |
| Push su branch non protetti, creare MR, avviare pipeline, creare release | | | ✓ | ✓ | ✓ |
| Push e merge su branch protetti (default) | | | | ✓ | ✓ |
| Impostazioni, membri, variabili CI, webhook, branch protetti | | | | ✓ | ✓ |
| Cambiare visibilità, rinominare, eliminare il progetto | | | | | ✓ |

Il branch di default nasce protetto (push e merge: Maintainer, force push vietato). Gli
amministratori gestiscono utenti, runner e impostazioni d'istanza.

## 10. API

### 10.1 Regole di compatibilità

- Versione di riferimento: **GitLab 19.6** (API e `gitlab-runner` 19.6.x). `GET /api/v4/version`
  dichiara `19.6.0-gitrs`.
- Prefisso `/api/v4`, stessi path, parametri e nomi di campo di GitLab per le risorse implementate.
- Autenticazione con header `PRIVATE-TOKEN`, `Authorization: Bearer`, oppure cookie di sessione
  più token CSRF (usato dal frontend).
- `:id` di progetto accetta l'id numerico o il path codificato (`utente%2Fprogetto`,
  `gruppo%2Fsottogruppo%2Fprogetto`); `:id` di gruppo l'id o il path completo codificato.
- Paginazione a offset con `page`, `per_page` (massimo 100) e header `X-Total`, `X-Page`,
  `X-Per-Page`, `X-Next-Page`, `Link`.
- Errori nel formato GitLab (`{"message": …}`), date ISO 8601 UTC.
- Endpoint non implementati: 404. Campi non supportati: assenti o `null`.
- Un solo campo in più rispetto a GitLab: `author` e `committer` (utente o `null`) nell'oggetto
  commit, trovati per `public_email` o per l'indirizzo `<utente>@users.noreply.<host>` con una
  query per pagina. I client GitLab lo ignorano.
- Niente GraphQL: i comandi dei client che lo richiedono non funzionano.
- Il frontend usa la stessa API v4. Gli endpoint che GitLab non ha (OPAQUE, cerimonie WebAuthn,
  sessione) stanno sotto `/-/` e non sono un'API pubblica.

### 10.2 Risorse

| Gruppo | Copertura |
|---|---|
| Istanza | `version`, `markdown`, `search` (scope `projects`, `issues`, `merge_requests`) |
| Utenti | `user`, `users`, token personali propri, email, chiavi SSH di firma e GPG, stato |
| Progetti | CRUD, membri, branch protetti, variabili, webhook, `initialize_with_readme` |
| Repository | Branch, tag, commit, albero, file (lettura, anche contenuto LFS), blame, confronto, archivio, contributori, ricerca di progetto (`blobs`, `commits`, `issues`, `merge_requests`), fork, mirror |
| Issue | CRUD, note, discussioni, label, milestone, reazioni, link tra issue, MR correlate, riordino, statistiche, template, board |
| Merge request | CRUD, modifiche/diff, commit, note, discussioni, approvazioni, merge, pipeline (anche di MR), bozze di review, revisori, suggerimenti, rebase, auto-merge, regole di approvazione |
| CI | Pipeline (lista, dettaglio, crea, annulla, riprova), job (log, artefatti, riprova, annulla, avvio manuale), stati dei commit |
| Runner | Gestione per admin; API interna del runner (§11.3) |
| Release | CRUD, link ai file |
| Todo | Lista, segna come fatto, todo manuale su issue e MR |
| Gruppi (2.0) | CRUD, sottogruppi, progetti, membri, label, milestone, variabili CI, runner, issue e MR aggregate, trasferimento di progetti |
| Wiki e snippet (2.0) | Pagine wiki (CRUD, allegati), snippet personali e di progetto con più file |

`namespaces` restituisce il namespace dell'utente e i gruppi di cui è membro. L'elenco
completo degli endpoint è nell'Appendice A. La gestione degli utenti da parte
dell'amministratore e la creazione dei token personali passano dall'interfaccia (endpoint
interni), non dall'API v4.

## 11. Funzionalità

### 11.1 Issue

Titolo, descrizione markdown, stato aperto/chiuso, label, milestone, assegnatari, scadenza,
commenti, note di sistema per i cambi di stato (rese come markdown). Riferimenti `#iid`, `!iid`,
`~label`, `%milestone`, `@utente` resi come link. Menzioni e assegnazioni generano un todo, anche
verso sé stessi; modificare un testo notifica solo le menzioni aggiunte; agire su una issue risolve
i propri todo su di essa. Una modifica valida tutti i campi prima di scrivere e scrive in una sola
transazione. Nomi di label con virgole, `None`, `Any` o solo cifre sono rifiutati; un `order_by`
sconosciuto risponde 400.

### 11.2 Merge request

- Branch sorgente e destinazione nello stesso progetto. Stato bozza, assegnatari, revisori, label,
  milestone.
- Diff tra merge-base e testa del sorgente, calcolato a richiesta. Limiti iniziali configurabili:
  300 file per MR, 5.000 righe o 500 KB per file; oltre, il file è mostrato come "troppo grande".
- Commenti inline con la struttura `position` di GitLab (`base_sha`, `start_sha`, `head_sha`,
  path, righe). Dopo nuovi push il commento resta ancorato agli SHA originali ed è marcato come
  obsoleto se la riga non esiste più.
- Discussioni risolvibili, approvazioni (approva / ritira), numero minimo di approvazioni
  opzionale per progetto.
- Controlli prima del merge: nessun conflitto, non in bozza, e — se attivati nel progetto —
  pipeline riuscita e discussioni risolte.
- Metodi: merge commit, squash, fast-forward. Opzione per eliminare il branch sorgente.
- `Closes #N` nella descrizione chiude l'issue al merge sul branch di default.

### 11.3 CI/CD

**Modello.** Un push (branch o tag) su un commit che contiene `.gitlab-ci.yml`, oppure un avvio
manuale da UI o API, crea una pipeline. Il server analizza il file, crea i job e li assegna ai
runner. I job non girano mai nel processo gitrs.

**Runner.** Runner d'istanza, creati dall'amministratore, e dalla 1.5 runner di progetto, creati da
un Maintainer (`POST /user/runners` con `runner_type=project_type`) e abilitabili su altri suoi
progetti (`P/runners`): prendono solo i job dei loro progetti. Un runner di progetto o di gruppo
lavora finché chi lo ha registrato (e chi lo ha abilitato lì) è Maintainer del progetto o Owner del
gruppo; un altro lo rileva con `POST /runners/:id/reset_authentication_token`. Un progetto con
`shared_runners_enabled = false` non dà job ai runner d'istanza. La scelta avviene tramite `tags`. Si usa
il `gitlab-runner` ufficiale 19.6.x con il flusso a token di autenticazione. Il contratto che
segue è letto dal sorgente del runner v19.6.1 (`network/gitlab.go`, `common/network.go`,
`common/spec/spec.go`).

| Endpoint | Autenticazione | Richiesta | Risposte che il runner gestisce |
|---|---|---|---|
| `POST /runners/verify` | `token` nel corpo | `token`, `system_id`, `info` | 200 con `id`, `token`, `token_expires_at`; 403 |
| `DELETE /runners/managers` | `token` nel corpo | `token`, `system_id` | 204; 403 |
| `POST /jobs/request` | header `RUNNER-TOKEN` e `token` nel corpo | `token`, `system_id`, `info`, `last_update` | 201 con il job; 204 nessun job; 403; 429; 503. Header `X-GitLab-Last-Update` |
| `PUT /jobs/:id` | header `JOB-TOKEN` e `token` nel corpo | `state`, `failure_reason`, `exit_code`, `output.checksum`, `output.bytesize` | 200 registrato; 202 riprova più tardi; 412 log non valido; 403 e 404 fanno abbandonare il job |
| `PATCH /jobs/:id/trace` | header `JOB-TOKEN` | Corpo `text/plain`, header `Content-Range: <inizio>-<fine>` | 202 con header `Range`; 416 con il `Range` reale se l'offset non coincide; 404 |
| `POST /jobs/:id/artifacts` | header `JOB-TOKEN` | Multipart, campo `file`; query `artifact_format`, `artifact_type`, `expire_in` | 201; 403; 413 troppo grande; 503 |
| `GET /jobs/:id/artifacts` | header `JOB-TOKEN` | Query `direct_download` | 200 con il file; 401; 403; 404 |
| `GET /runners/router/discovery` | header `RUNNER-TOKEN` | — | gitrs risponde 501, che il runner tratta come "non configurato" |

`jobs/request` risponde subito: nessuna connessione tenuta aperta. Le risposte a `PUT /jobs/:id`
e `PATCH …/trace` portano gli header `Job-Status` (con `canceling`, `canceled` o `failed` il
runner interrompe il job: è così che arriva l'annullamento) e `X-GitLab-Trace-Update-Interval`
(secondi tra un invio di log e il successivo). Non implementati: `POST /runners` e
`DELETE /runners` (registrazione con token legacy), `POST /runners/reset_authentication_token`.

Corpo della risposta 201 di `jobs/request`:

| Campo | Contenuto |
|---|---|
| `id`, `token` | Id del job e token di job |
| `allow_git_fetch` | `true` |
| `job_info` | `name`, `stage`, `tag_list`, `pipeline_id`, `project_id`, `project_name`, `project_full_path`, `user_id` |
| `git_info` | `repo_url` con `gitlab-ci-token:<token>@`, `ref`, `sha`, `before_sha`, `ref_type` (`branch` o `tag`), `refspecs`, `depth`, `repo_object_format` (`sha1`), `protected` |
| `runner_info` | `timeout` in secondi |
| `variables[]` | `key`, `value`, `public`, `masked`, `file`, `raw` |
| `steps[]` | Due step: `script` (con `before_script` concatenato in testa) e `after_script`; ciascuno con `script[]`, `timeout`, `when`, `allow_failure` |
| `image`, `services[]` | `name`, `alias`, `entrypoint`, `command`, `variables` |
| `artifacts[]` | `name`, `paths`, `when`, `expire_in`, `artifact_type` = `archive`, `artifact_format` = `zip`, `untracked` = `false`, `exclude` vuoto; con `reports:junit` un secondo elemento `artifact_type` = `junit`, `artifact_format` = `gzip`, `when` = `always` |
| `cache[]` | `key`, `paths`, `policy`, `when`, `untracked`, `fallback_keys` |
| `dependencies[]` | `id`, `token`, `name`, `artifacts_file.filename`, `artifacts_file.size` |
| `features` | `trace_sections` = `true`, `token_mask_prefixes`, `failure_reasons` |
| `credentials[]`, `inputs`, `secrets`, `hooks`, `run` | Vuoti o assenti |

**Sottoinsieme di `.gitlab-ci.yml` supportato.**

| Livello | Parole chiave |
|---|---|
| Globale | `stages`, `variables`, `default`, `workflow:rules`, `include` (`local`; dalla 1.5 `project` + `file` + `ref`, che richiede Reporter sul progetto, e `remote`: solo HTTPS, 1 MiB, 10 s, regole di rete dei webhook; al più 50 inclusioni e 10 livelli) |
| Job | `stage`, `image`, `services`, `script`, `before_script`, `after_script`, `variables`, `tags`, `when`, `allow_failure`, `needs`, `dependencies`, `timeout`, `retry` (intero), `extends`; dalla 1.5 `coverage`, `environment`, `parallel` (N fino a 200, o `matrix`), `trigger` |
| `rules` | `if`, `when`; dalla 1.5 `changes` (`paths`, `compare_to`: confronta il push, o la base della MR; su un branch nuovo vale vero), `exists` (al più 10.000 path), `variables`, `allow_failure` (non in `workflow`). Espressioni: `==`, `!=`, `=~`, `!~`, `&&`, `||`, parentesi, variabili, stringhe, regex, `null` |
| `artifacts` | `paths`, `name`, `when`, `expire_in`; dalla 1.5 `reports:junit` |
| `cache` | Passata al runner così com'è (la cache è locale al runner) |
| YAML | Ancore, alias, merge key `<<`, job nascosti `.nome`; dalla 1.5 `!reference [job, chiave]`, risolto dopo le inclusioni fino a 10 livelli |

Non supportati: `include:template`, `include:component`, `include:artifact` fuori da `trigger`,
`only` / `except`, gli altri `artifacts:reports`, `release`, `pages`, `secrets`, `id_tokens`,
`resource_group`, ogni altro tag YAML.

**Trigger (1.5).** Un job con `trigger` non va mai a un runner: quando sarebbe accodato passa a
`running` e un job della coda crea la pipeline a valle, a nome di chi ha avviato quella a monte.
Pipeline figlie (`include` locale, da progetto, o da artefatto di un job della stessa pipeline;
un `include` da artefatto deve essere l'unico) con sorgente `parent_pipeline`; pipeline di altri
progetti (`project`, `branch`, di default il branch di default) con sorgente `pipeline`, solo se
l'utente può fare push su quel branch. `strategy: depend` fa prendere al job lo stato finale della
pipeline a valle; senza, il job riesce appena questa è creata. `forward`: `yaml_variables` (di
default sì) e `pipeline_variables` (di default no). La catena di pipeline a monte è lunga al più 2:
vale per le figlie e ferma anche i cicli tra progetti. Come su GitLab, i trigger non compaiono in
`P/jobs` e `P/pipelines/:id/jobs` ma in `P/pipelines/:id/bridges`, con `downstream_pipeline`
(nascosta se il progetto a valle è privato).

**Environment e deploy (1.5).** Un job con `environment` (azione `start`) crea all'avvio della
pipeline l'ambiente, se nuovo, e un deployment che segue lo stato del job; un deploy riuscito rende
l'ambiente `available`, aggiorna l'URL e fissa `auto_stop_at` da `auto_stop_in`. Lo stop esegue il
job `on_stop` dell'ultimo deploy riuscito (avviandolo se manuale, rieseguendolo se già finito) e
lascia l'ambiente `stopping` finché il job non termina; senza `on_stop`, o con `force`, l'ambiente
è subito `stopped`. Eliminare un branch ferma gli ambienti il cui ultimo deploy viene da lì;
`auto_stop_at` scaduto ferma l'ambiente dalla manutenzione periodica. Un ambiente si elimina solo
da fermo. Lo slug è unico nel progetto (suffisso numerico in caso di conflitto).

**Pianificazioni (1.5).** Cron a 5 campi (`croner`) nel fuso IANA scelto (`jiff`). Ogni
pianificazione attiva ha un job nella coda persistita all'ora del prossimo avvio; la pipeline nasce
con sorgente `schedule` a nome del proprietario, con le variabili della pianificazione cifrate a
riposo. Se il proprietario non può più avviare pipeline sul ref, la pianificazione si disattiva.

**Una parola chiave sconosciuta o non supportata fa fallire la creazione della pipeline con un
errore che la nomina.** Mai ignorarla: un file accettato si comporta come su GitLab.

**Variabili.** Variabili di progetto con flag `masked` e `protected`, più un sottoinsieme delle
predefinite: `CI`, `CI_COMMIT_SHA`, `CI_COMMIT_REF_NAME`, `CI_COMMIT_BRANCH`, `CI_COMMIT_TAG`,
`CI_DEFAULT_BRANCH`, `CI_PROJECT_ID`, `CI_PROJECT_PATH`, `CI_PROJECT_URL`, `CI_REPOSITORY_URL`,
`CI_PIPELINE_ID`, `CI_PIPELINE_SOURCE`, `CI_JOB_ID`, `CI_JOB_NAME`, `CI_JOB_STAGE`,
`CI_JOB_TOKEN`, `CI_SERVER_URL`. Dalla 1.5 anche `CI_COMMIT_REF_SLUG`, `CI_COMMIT_SHORT_SHA`,
`CI_COMMIT_BEFORE_SHA`, `CI_COMMIT_TITLE`, `CI_COMMIT_MESSAGE`, `CI_PROJECT_NAME`,
`CI_PROJECT_NAMESPACE`, `CI_PIPELINE_IID`, `CI_PIPELINE_URL`, `CI_JOB_URL`, `CI_API_V4_URL`,
`CI_SERVER_HOST`, `CI_NODE_INDEX` e `CI_NODE_TOTAL` (job paralleli), `CI_ENVIRONMENT_NAME`,
`_SLUG`, `_URL`, `_TIER` (job con `environment`).

**Stati.** `created`, `pending`, `running`, `success`, `failed`, `canceled`, `skipped`, `manual`.
Gli stage sono sequenziali; `needs` permette l'avvio anticipato.

**Log e artefatti.** Il log arriva a blocchi e viene aggiunto a un file; la UI lo legge a
intervalli. Oltre `limits.max_job_log_size` il file si chiude con una riga di avviso e i blocchi
successivi sono accettati e scartati. Gli artefatti sono uno zip per job, con scadenza
(`ci.default_artifact_expiry`) e limite di dimensione (`limits.max_artifact_size`, oltre il quale
il caricamento riceve 413). Dalla 1.5 si navigano (`P/jobs/:id/artifacts/tree`, singoli file, ultimo
artefatto di un ref): l'indice dello zip è letto in `spawn_blocking` e ogni file è servito come
allegato con `nosniff`, così un artefatto HTML non gira mai nell'origine di gitrs. Il report JUnit
(gzip, al più `limits.max_junit_size`) è riassunto al caricamento; il dettaglio si rilegge a
richiesta (`test_report`, widget della MR con fallimenti nuovi, esistenti e risolti rispetto
all'ultima pipeline del branch di destinazione). `coverage: '/regex/'`: l'ultima corrispondenza nel
log dà la copertura del job; quella della pipeline è la media. Un job di cui il runner non dà più
notizie oltre il timeout è marcato fallito; un trigger che attende la sua pipeline a valle no.

### 11.4 Release

Una release è legata a un tag esistente o lo crea. Contiene nome, note markdown e link a file
caricati o esterni. Gli archivi sorgente sono generati a richiesta.

### 11.5 Webhook

Webhook di progetto per gli eventi `push`, `tag_push`, `issue`, `merge_request`, `note`,
`pipeline`, `job`, `release` e dalla 1.5 `deployment` (deploy avviato, riuscito, fallito o annullato), con payload e header (`X-Gitlab-Event`, `X-Gitlab-Token`) nel
formato GitLab. Consegna dalla coda persistita, con ritentativi e storico. Le destinazioni
loopback e link-local sono sempre bloccate; le reti private sono bloccate salvo
`webhooks.allow_local_network = true`. Cambiare l'URL senza reinserire il token lo elimina: un segreto
non segue una destinazione nuova.

### 11.6 Markdown

Reso dal server con `comrak` (GFM, HTML grezzo disattivato) ed esposto da `POST /api/v4/markdown`.
Liste di attività, tabelle, allegati caricati. Niente Mermaid né formule. `~label` / `~"nome"` e
`%milestone` / `%"nome"` portano alla lista issue filtrata, anche se la label non esiste.
`@utente` e, dalla 2.0, `@gruppo` / `@gruppo/sottogruppo` sono link al path; solo gli utenti
menzionati ricevono un todo.

### 11.7 Gruppi e sottogruppi (2.0)

Utenti e gruppi condividono lo spazio dei path (`namespaces`): un gruppo di primo livello non può
chiamarsi come un utente, e valgono gli stessi nomi riservati. Un gruppo ha fino a 8 livelli; ogni
namespace conserva in `traversal` gli id dalla radice, così i controlli sugli antenati non usano
ricorsione. I gruppi non si spostano; rinominare il path di un gruppo rinomina quelli sottostanti.
I progetti esistenti sono migrati nel namespace del loro proprietario mantenendo id, URL e remote.

- URL: progetti `/<gruppo>/<sottogruppo>/<progetto>/-/…` e `…/<progetto>.git` (il server riscrive
  i path git annidati prima del routing); pagine di gruppo `/groups/<path>/-/…`. Un path senza
  `/-/` è risolto dal frontend con `GET /-/namespaces/resolve`.
- Ruoli: il massimo tra il ruolo diretto sul progetto e quelli sui gruppi antenati; un gruppo di
  primo livello conserva sempre almeno un Owner. Un gruppo si elimina solo vuoto (prima vanno
  eliminati o trasferiti progetti e sottogruppi): scelta più prudente di GitLab, che elimina tutto.
- Ereditati dai progetti sottostanti: label e milestone (usabili in issue e MR, la label del
  progetto vince su quella di gruppo con lo stesso nome), variabili CI (quella più vicina vince),
  runner `group_type`. Liste aggregate di issue e MR.
- `@gruppo` in CODEOWNERS e nelle regole di approvazione indica i membri diretti Developer o
  superiori.
- `PUT P/transfer` sposta un progetto in un namespace dove l'utente può creare progetti; l'id e
  quindi il repository restano gli stessi. Rifiutato se il progetto ha immagini nel container
  registry o se il path è già occupato.

### 11.8 Wiki (2.0)

Repository `<project_id>.wiki.git`, creato al primo uso, clonabile e aggiornabile via HTTPS come
`<path>.wiki.git` (lettura per chi vede il progetto, push da Developer; i push sul wiki non generano
eventi di progetto). Pagine markdown `<slug>.md` a qualsiasi profondità; `_sidebar` è una pagina
come le altre. Le modifiche da API sono commit fatti con l'indice temporaneo, senza working copy.
Allegati in `uploads/<hash>/<nome>` nel repository, serviti da `/-/projects/:id/wikis/-/raw/…`
(immagini inline, il resto come download, sempre `nosniff`). Cronologia e diff per pagina, evento
webhook `wiki_page`, scope di ricerca `wiki_blobs`. Formati diversi da markdown: 400.

### 11.9 Snippet (2.0)

Personali e di progetto, visibilità `private`, `internal`, `public` (quelli di progetto non più
visibili del progetto; i privati solo ai membri). Nel database, al più 10 file da 1 MiB: niente
repository né clone (`http_url_to_repo` è `null`). Il contenuto si legge come testo semplice con
`nosniff`; l'interfaccia lo evidenzia e rende i file markdown.

### 11.10 Container registry (2.0)

API OCI Distribution su `/v2/` dello stesso host; il nome immagine è `<host>/<path progetto>[/<nome>]`
con al più due livelli in più, e il progetto è il prefisso più lungo che esiste. Autenticazione
HTTP Basic, senza servizio di token JWT (docker, podman e containerd accettano la sfida Basic):
token personale (`read_registry` per il pull, `write_registry` o `api` per il push) oppure, nei
job, `gitlab-ci-token` con il token del job (push e pull sul proprio progetto, sola lettura altrove
con i permessi dell'utente del job). Pull: Reporter o progetto non privato; push: Developer.
Variabili `CI_REGISTRY`, `CI_REGISTRY_IMAGE`, `CI_REGISTRY_USER`, `CI_REGISTRY_PASSWORD` nei job.

I blob sono indirizzati per digest in `/data/registry/blobs/sha256/<aa>/<hex>` e condivisi tra
repository; i caricamenti, anche a pezzi, vanno in streaming su `/data/registry/uploads/<uuid>` (al
più `limits.max_registry_blob_size`, oltre: 413) e il digest si verifica rileggendo il file alla
chiusura. Il montaggio tra repository ricade sul caricamento normale. Manifest OCI (image e index)
e Docker v2 schema 2 (manifest e manifest list), salvati byte per byte; lo schema 1 è rifiutato.
Un manifest che resta senza tag e senza indici che lo citano (tag eliminato o spostato, come
`:latest` a ogni push della CI) è eliminato, così i suoi layer diventano candidati alla pulizia: chi
fa pull per digest di un'immagine non più taggata riceve 404. Un lavoro in coda, ogni ora, marca i
blob non referenziati da alcun manifest e li elimina dopo 24 ore, con le sessioni di caricamento
più vecchie di 24 ore. API REST: `GET P/registry/repositories`, `DELETE …/:repository_id`,
`GET …/:repository_id/tags`, `GET, DELETE …/tags/:tag_name` (eliminazioni: Maintainer). Un progetto
con immagini non si trasferisce. `_catalog`, referrers e l'eliminazione diretta dei blob non sono
implementati.

### 11.11 Package registry (2.0)

File in `/data/packages/<project_id>/<package_file_id>`, ricevuti in streaming in un file temporaneo
mentre se ne calcolano SHA-256 e SHA-1 (oltre `limits.max_package_size`: 413), poi rinominati; i
download sono in streaming. Autenticazione: token personale (`api`; `read_api` basta in lettura) in
`PRIVATE-TOKEN`, `Authorization: Bearer`, HTTP Basic, `X-NuGet-ApiKey` o token nudo in
`Authorization` (Cargo); token di job in `JOB-TOKEN`, Basic `gitlab-ci-token:<token>` o Bearer.
Lettura: Reporter (chiunque veda il progetto se non è privato); agli anonimi senza accesso si
risponde 401 con sfida Basic, così i client riprovano con le credenziali. Pubblicazione: Developer
(un job usa il ruolo del suo utente); eliminazione: Maintainer. Una versione pubblicata non si
sovrascrive (409), tranne nei pacchetti generici (un file in più; in download vince l'ultimo);
eliminare l'unico file di una versione npm, NuGet o Cargo elimina la versione.

| Formato | Copertura |
|---|---|
| Generic | `PUT`, `GET P/packages/generic/:name/:version/:file` |
| npm | Pubblicazione, packument, tarball, dist-tag, a livello di progetto e d'istanza (`/packages/npm/…`, lo scope è il namespace radice); integrità sha512 verificata |
| NuGet v3 | Indice dei servizi, push multipart, registrazione, flat container, ricerca; id senza distinzione di maiuscole, versioni normalizzate e minuscole |
| Cargo | Registro sparse con radice `P/packages/cargo/` (anche sotto `…/cargo/index/`): `config.json`, indice, download, pubblicazione, yank (stato `hidden`) |

Con `packages.enabled = false` tutto risponde 404. Eliminare un progetto ne elimina i pacchetti.
Non implementati: deprecate, unpublish e audit di npm, ricerca e owner di Cargo, API v2 e pacchetti
simbolo di NuGet. Il client `dotnet` non è stato provato: il protocollo NuGet è verificato con
`curl`.

## 12. Frontend

- SPA Vue 2.7 con `vue-router` 3 e `@gitlab/ui`, compilata da Vite in file statici durante la
  build dell'immagine. I file sono incorporati nel binario e serviti precompressi con cache lunga.
  **A runtime non esistono Node, npm né rendering lato server.**
- Stessa struttura di URL di GitLab: `/:utente/:progetto/-/issues/1`, `/-/merge_requests/1`,
  `/-/tree/<ref>/<path>`, `/-/blob/…`, `/-/commits/…`, `/-/pipelines`, `/-/jobs/1`, `/-/releases`,
  `/-/settings/…`. Un elenco di username riservati (`api`, `admin`, `assets`, `-`, …) evita
  collisioni.
- L'evidenziazione della sintassi avviene nel browser, non sul server.
- Niente websocket: aggiornamento a intervalli per pipeline, job e log.
- CSP restrittiva: `default-src 'self'`, script solo da `'self'` più `'wasm-unsafe-eval'` per il
  modulo OPAQUE, nessuno script inline. L'HTML del markdown è già sanificato dal server e viene
  ripassato da DOMPurify nel browser.
- Si importa solo l'entry principale di `@gitlab/ui`. I grafici (`@gitlab/ui/dist/charts`, che
  portano `echarts`) non servono nella v1 e restano fuori dal bundle.
- **Vue 2 è un vincolo accettato.** È fuori manutenzione dal 2023, ma `@gitlab/ui` 143 richiede
  `vue ^2.7.16`. Le contromisure: si distribuisce la build runtime-only (il compilatore di
  template non è nel bundle), la CSP qui sopra, nessun `v-html` su contenuto non sanificato, e
  nessuna API rimossa in Vue 3 dove esiste un'alternativa (niente filtri, niente `$listeners`,
  niente bus di eventi su istanza Vue). La versione di `@gitlab/ui` è fissata.

Pagine: login e registrazione credenziali · elenco progetti · todo · profilo (token, 2FA, passkey)
· progetto (README, albero, file, blame, commit, confronto, branch, tag) · issue, label, milestone
· merge request (panoramica, commit, modifiche, pipeline) · pipeline e job · release ·
impostazioni progetto (generale, membri, branch protetti, variabili CI, webhook) · admin (utenti,
runner, impostazioni).

## 13. Configurazione e distribuzione

- **Binario unico** `gitrs` con sottocomandi `serve`, `admin reset-link`, `backup`, `hook` (uso
  interno). Dipendenza a runtime: il solo binario `git`.
- **Configurazione**: un file TOML, ogni chiave sovrascrivibile da variabile d'ambiente.

  | Chiave | Default | Significato |
  |---|---|---|
  | `external_url` | obbligatoria | URL pubblico, `https://` |
  | `listen` | `0.0.0.0:8080` | Listener HTTP |
  | `data_dir` | `/data` | Radice dello stato |
  | `trusted_proxies` | vuoto | Proxy da cui accettare `X-Forwarded-For` |
  | `registration.open` | `false` | Iscrizione libera |
  | `identity.auto_confirm_emails` | `false` | Email di commit confermate all'aggiunta (1.2) |
  | `oidc.<nome>.{issuer,client_id,client_secret_file,auto_create}` | — | Provider OIDC |
  | `limits.max_git_processes` | `4` | Processi git concorrenti |
  | `limits.max_push_size` | `1GiB` | Dimensione massima di un push |
  | `limits.max_artifact_size` | `100MiB` | Artefatti di un job |
  | `limits.max_upload_size` | `100MiB` | Allegati markdown e file di release |
  | `limits.max_job_log_size` | `16MiB` | Log di un job |
  | `limits.max_junit_size` | `10MiB` | Report JUnit compresso (1.5) |
  | `groups.creation` | `users` | Chi crea gruppi di primo livello: `users` o `admins` (2.0) |
  | `registry.enabled`, `limits.max_registry_blob_size` | `true`, `2GiB` | Container registry su `/v2/` (2.0) |
  | `limits.max_registry_project_size` | `50GiB` | Immagini di un progetto, caricamenti in corso inclusi |
  | `packages.enabled`, `limits.max_package_size` | `true`, `512MiB` | Package registry (2.0) |
  | `limits.max_blob_render_size` | `1MiB` | Oltre, un file si può solo scaricare |
  | `ci.default_job_timeout` | `1h` | Timeout di un job senza `timeout` |
  | `ci.default_artifact_expiry` | `30d` | Scadenza degli artefatti senza `expire_in` |
  | `outbound.allow_local_network` | `false` | Webhook, mirror e `include:remote` verso reti private (alias `webhooks.allow_local_network`) |
  | `search.code_timeout` | `10s` | Durata massima di una ricerca nel codice (1.4) |
  | `lfs.enabled`, `limits.max_lfs_object_size` | `true`, `2GiB` | Git LFS (1.4) |
  | `mirrors.min_interval` | `30m` | Intervallo dei mirror pull (1.4) |

- **Immagine Docker** multi-stage: Node (build frontend) → Rust (build binario con asset
  incorporati) → base minima con `git`. Architetture `linux/amd64` e `linux/arm64`. Utente non
  root, filesystem radice in sola lettura, un solo volume `/data`, una sola porta.
- **Osservabilità**: log strutturati su stdout, `GET /-/health`.

## 14. Budget di risorse

| Voce | Vincolo |
|---|---|
| RSS del processo a riposo | < 64 MB con 100 repository e 1.000 issue |
| Thread worker tokio | 2 di default, configurabile |
| Cache pagine SQLite | 8 MB (`PRAGMA cache_size`) |
| Cache oggetti `gix` | 4 MB per repository aperto, al massimo 4 aperti, chiusi dopo 60 s di inattività |
| Corpo delle richieste | Sempre in streaming per git, artefatti, upload, download |
| Liste | Sempre paginate, massimo 100 elementi |
| Lavori in background | Un solo esecutore sequenziale |

La memoria dei processi `git` figli è fuori dal budget a riposo ma è contenuta dal semaforo e
dalle impostazioni di pack della §7.

## 15. Licenza

gitrs è distribuito sotto **GPL-3.0-or-later**: copyleft come il kernel Linux, ma compatibile con
le dipendenze Apache-2.0, cosa che GPL-2.0-only non è.

Licenze ammesse per le dipendenze, applicate in CI da `cargo-deny` (insieme agli avvisi di
sicurezza) e da un controllo equivalente su npm:

`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `0BSD`, `Zlib`, `MPL-2.0`, `Unicode-3.0`,
`Unicode-DFS-2016`, `CDLA-Permissive-2.0`.

Una dipendenza con licenza fuori elenco fa fallire la build: si sostituisce la dipendenza.

Inventario del 2026-12-02:

- **npm.** 162 pacchetti nell'albero risolto del frontend: MIT 145, ISC 6, BSD-3-Clause 4,
  Apache-2.0 3, 0BSD 1, doppia licenza 2. `@vue/compiler-sfc` non dichiara il campo ma fa parte di
  Vue, che è MIT. Nessuno fuori elenco.
- **Rust.** 495 crate nell'albero delle dipendenze della §5 per Linux: 433 sono MIT, Apache-2.0 o
  entrambe, 6 MPL-2.0, le altre BSD, ISC, Zlib, Unicode o loro combinazioni, una
  CDLA-Permissive-2.0 (i certificati radice, che sono dati). Nessuna licenza copyleft forte,
  nessuna proprietaria, nessuna fuori elenco. L'albero è stato risolto dall'indice di crates.io
  con uno script, non da cargo: può differire di qualche crate da quello reale, che `cargo-deny`
  controlla a ogni build.

Conseguenze della scelta:

- L'HTTPS in uscita (webhook, OIDC) usa `rustls` con il backend di default `aws-lc-rs`. Con
  GPL-2.0-only non sarebbe stato utilizzabile: `aws-lc-sys` 0.47.0 e `ring` 0.17.14 hanno parti
  solo Apache-2.0.
- `echarts` (Apache-2.0), dipendenza di `@gitlab/ui`, non è un problema di licenza.
- Il binario `git` (GPL-2.0-only) è un processo separato e non è toccato dalla scelta.

## 16. Criteri di accettazione

1. RSS a riposo < 64 MB dopo 10 minuti di inattività, con 100 repository e 1.000 issue.
2. Clone e push via HTTPS con token personale; il clone di un repository da 1 GB non fa crescere
   l'RSS di gitrs di più di 16 MB.
3. Nessuna richiesta HTTP contiene la password dell'utente, in registrazione, login o reset
   (verificato catturando il traffico).
4. Test end-to-end OPAQUE tra il pacchetto npm e il server gitrs: registrazione, login, login con
   password errata (rifiutato), login di utente inesistente (indistinguibile dal precedente),
   conferma contraffatta (rifiutata). Le chiavi di sessione dei due lati coincidono.
5. Con `glab` e un token personale funzionano: elenco e clone dei progetti, creazione ed elenco
   issue, creazione, elenco e merge di MR, stato della pipeline.
6. Un `gitlab-runner` 19.6.x si registra ed esegue una pipeline a due stage con artefatti passati
   tra i job; log e stato sono visibili in UI; l'annullamento da UI interrompe un job in corso.
7. Un `.gitlab-ci.yml` con una parola chiave non supportata produce una pipeline fallita con un
   errore che la nomina.
8. Ogni endpoint dell'Appendice A risponde secondo lo schema OpenAPI pubblicato da GitLab, per i
   campi implementati.
9. Un push su branch protetto da parte di un Developer è rifiutato dall'hook `pre-receive`.
10. Un push oltre `limits.max_push_size` è rifiutato; un artefatto oltre
    `limits.max_artifact_size` riceve 413.
11. L'immagine finale non contiene Node né npm, gira come utente non root con radice in sola
    lettura e pesa meno di 100 MB.
12. `cargo-deny` e il controllo delle licenze npm passano.

## 17. Verifiche eseguite

Ogni scelta di questa specifica che dipende da software di terzi è stata controllata il
2026-12-02. Ciò che dipende dal codice di gitrs, che non esiste ancora, è coperto dai criteri
della §16.

| Cosa | Come | Esito |
|---|---|---|
| Versioni e licenze delle librerie della §5 | Registri crates.io e npm | Come in tabella |
| Flusso OPAQUE | Eseguito in Node 22 con `@serenity-kit/opaque` 1.1.0, client e server entrambi compilati da `opaque-ke` 4.0 | Registrazione, login, password errata, utente inesistente e conferma contraffatta si comportano come atteso |
| Suite crittografica del client OPAQUE | Sorgente di `@serenity-kit/opaque` | Come in §8.1 |
| Comandi git della §7 | Eseguiti con git 2.53 su un repository di prova | `--stateless-rpc`, `--http-backend-info-refs`, `merge-tree --write-tree` con uscita 0 e 1, chiavi di configurazione |
| Contratto con il runner | Sorgente di `gitlab-runner` v19.6.1 | Endpoint, header, codici di stato e payload della §11.3 |
| Endpoint dell'Appendice A | Confronto con l'OpenAPI pubblicato da GitLab | 142 metodi su 142 presenti |
| Albero delle dipendenze npm | Risolto con npm; licenza letta dal registro per ogni pacchetto | 162 pacchetti, nessuno fuori elenco |
| Albero delle dipendenze Rust | Risolto dall'indice di crates.io con le feature della §5; licenza letta per ogni crate | 495 crate, nessuna fuori elenco |
| Entry principale di `@gitlab/ui` | File pubblicati su npm | Non importa i grafici |
| Librerie YAML | Sorgenti e README | Come in §5 |
| Migrazione `0012` (2.0) | Binario 2.0 avviato su una copia dei dati dell'istanza di prova 1.5 (2026-12-10) | Righe di tutte le 64 tabelle invariate, `foreign_key_check` vuoto; `/alice/demo-app`, API e `git clone` invariati |
| Client reali dei registri (2.0) | `npm` 9.2, `cargo` 1.100, `podman`, `docker` 29.10 contro un'istanza locale | `npm publish`/`install`, `cargo publish`/`add`/build/`yank`, `podman` e `docker` push e pull (OCI, v2s2, index con attestazione). `dotnet` non eseguito: NuGet verificato con `curl` |
| RSS a riposo (1.5) | Immagine 1.5 con 100 progetti e 1.000 issue in più, 10 minuti di inattività | 16,5 MB (picco 21,7 MB) |
| Client reali sull'istanza 2.0 | `git`, `git-lfs`, `podman`, `npm` e `curl` in un job del runner, via HTTPS dietro nginx | Push di una pagina su `<path>.wiki.git`, poi presente nell'API; push e push LFS su `acme/tools/cli` (sottogruppo) e LFS riletto da un clone; `podman` push e pull; `npm publish`; nel job, `CI_REGISTRY_USER` e `CI_REGISTRY_PASSWORD` fanno login, pull e push sul registry. `glab` e `dotnet` assenti sull'host: verificate le chiamate API che usano, e NuGet solo con `curl` |
| RSS a riposo (2.0) | Immagine 2.0 sui dati dell'istanza di prova con 100 progetti e 1.000 issue in più, 10 minuti di inattività | 23,2 MB |
| Endpoint dell'Appendice A (2.0) | `tests/openapi/validate.py` contro l'istanza 2.0 dietro nginx, con un `gitlab-runner` 19.6.2 (2026-12-10) | 322 metodi su 322 chiamati; risposte conformi all'OpenAPI di GitLab 19.6 salvo le deviazioni elencate nello script, ciascuna verificata sul sorgente Grape di GitLab |
| git nell'immagine (2.0) | `git --version` nell'immagine | 2.54.1; rebase, cherry-pick e revert eseguiti con quel binario dal controllo OpenAPI |

## Appendice A. Endpoint dell'API v4

Tutti i path sono relativi a `/api/v4`. `P` sta per `/projects/:id`.

| Risorsa | Endpoint |
|---|---|
| Istanza | `GET /version` · `POST /markdown` · `GET /search` |
| Utente corrente | `GET /user` · `GET /personal_access_tokens` · `GET /personal_access_tokens/self` · `DELETE /personal_access_tokens/:id` · `GET, POST /user/emails` · `GET, DELETE /user/emails/:id` · `GET, POST /user/keys` · `GET, DELETE /user/keys/:id` · `GET, POST /user/gpg_keys` · `GET, DELETE /user/gpg_keys/:id` · `GET, PUT, PATCH /user/status` |
| Utenti e namespace | `GET /users` · `GET /users/:id` · `GET /users/:id/projects` · `GET /users/:id/keys` · `GET /users/:id/gpg_keys` · `GET /users/:id/status` · `GET /namespaces` · `GET /namespaces/:id` |
| Progetti | `GET, POST /projects` · `GET, PUT, DELETE P` · `POST P/uploads` |
| Membri | `GET, POST P/members` · `GET P/members/all` · `GET, PUT, DELETE P/members/:user_id` |
| Branch protetti | `GET, POST P/protected_branches` · `GET, DELETE P/protected_branches/:name` |
| Variabili CI | `GET, POST P/variables` · `GET, PUT, DELETE P/variables/:key` |
| Webhook | `GET, POST P/hooks` · `GET, PUT, DELETE P/hooks/:hook_id` |
| Repository | `GET P/repository/tree` · `GET P/repository/files/:file_path` · `GET …/files/:file_path/raw` · `GET …/files/:file_path/blame` · `GET P/repository/blobs/:sha/raw` · `GET P/repository/compare` · `GET P/repository/archive` · `GET P/repository/contributors` · `GET P/search` |
| Fork e mirror | `POST, DELETE P/fork` · `GET P/forks` · `GET, POST P/remote_mirrors` · `GET, PUT, DELETE P/remote_mirrors/:id` · `POST …/:id/sync` · `GET, PUT, POST P/mirror/pull` · Git LFS: `POST /<path>.git/info/lfs/objects/batch` |
| Branch e tag | `GET, POST P/repository/branches` · `GET, DELETE P/repository/branches/:branch` · `GET, POST P/repository/tags` · `GET, DELETE P/repository/tags/:tag_name` |
| Commit | `GET P/repository/commits` · `GET P/repository/commits/:sha` · `GET …/commits/:sha/signature` · `GET …/commits/:sha/diff` · `GET, POST …/commits/:sha/comments` · `GET …/commits/:sha/statuses` · `POST P/statuses/:sha` |
| Issue | `GET /issues` · `GET /issues_statistics` · `GET, POST P/issues` · `GET P/issues_statistics` · `GET, PUT, DELETE P/issues/:issue_iid` · `GET, POST P/issues/:issue_iid/notes` · `GET, PUT, DELETE P/issues/:issue_iid/notes/:note_id` · `GET, POST P/issues/:issue_iid/discussions` · `POST …/discussions/:discussion_id/notes` · `GET, POST P/issues/:issue_iid/links` · `GET, DELETE …/links/:issue_link_id` · `GET …/related_merge_requests` · `GET …/closed_by` · `PUT …/reorder` · `POST …/todo` |
| Reazioni | `GET, POST …/award_emoji` · `GET, DELETE …/award_emoji/:award_id` su issue, MR e loro note |
| Board | `GET, POST P/boards` · `GET, PUT, DELETE P/boards/:board_id` · `GET, POST …/lists` · `GET, PUT, DELETE …/lists/:list_id` |
| Template | `GET P/templates/:type` · `GET P/templates/:type/:name` (`issues`, `merge_requests`) |
| Label e milestone | `GET, POST P/labels` · `GET, PUT, DELETE P/labels/:label_id` · `GET, POST P/milestones` · `GET, PUT, DELETE P/milestones/:milestone_id` · `GET …/:milestone_id/issues` · `GET …/:milestone_id/merge_requests` |
| Merge request | `GET /merge_requests` · `GET, POST P/merge_requests` · `GET, PUT, DELETE P/merge_requests/:iid` · `GET …/:iid/commits` · `GET …/:iid/diffs` · `GET …/:iid/pipelines` · `PUT …/:iid/merge` · `POST …/:iid/approve` · `POST …/:iid/unapprove` · `GET …/:iid/approvals` · `POST …/:iid/todo` · `POST …/:iid/pipelines` · `PUT …/:iid/rebase` · `POST …/:iid/cancel_merge_when_pipeline_succeeds` · `GET …/:iid/reviewers` · `GET …/:iid/approval_state` · `GET, POST …/:iid/draft_notes` · `GET, PUT, DELETE …/draft_notes/:id` · `PUT …/draft_notes/:id/publish` · `POST …/draft_notes/bulk_publish` |
| Suggerimenti e regole | `PUT /suggestions/:id/apply` · `PUT /suggestions/batch_apply` · `GET, POST P/approval_rules` · `GET, PUT, DELETE P/approval_rules/:id` · `PATCH P/protected_branches/:name` · `POST P/repository/commits/:sha/cherry_pick` · `POST …/revert` |
| Note e discussioni di MR | `GET, POST …/:iid/notes` · `GET, PUT, DELETE …/:iid/notes/:note_id` · `GET, POST …/:iid/discussions` · `PUT …/:iid/discussions/:discussion_id` · `POST …/:iid/discussions/:discussion_id/notes` |
| Pipeline | `GET P/pipelines` · `GET, DELETE P/pipelines/:pipeline_id` · `POST P/pipeline` · `POST P/pipelines/:pipeline_id/retry` · `POST P/pipelines/:pipeline_id/cancel` · `GET P/pipelines/:pipeline_id/jobs` |
| Job | `GET P/jobs` · `GET P/jobs/:job_id` · `GET P/jobs/:job_id/trace` · `GET P/jobs/:job_id/artifacts` · `POST P/jobs/:job_id/retry` · `POST P/jobs/:job_id/cancel` · `POST P/jobs/:job_id/play` |
| Runner, lato admin | `GET /runners/all` · `GET, PUT, DELETE /runners/:id` · `POST /user/runners` |
| Runner, lato runner | Vedi §11.3 |
| Release | `GET, POST P/releases` · `GET, PUT, DELETE P/releases/:tag_name` · `GET, POST P/releases/:tag_name/assets/links` · `GET, PUT, DELETE P/releases/:tag_name/assets/links/:link_id` |
| Todo | `GET /todos` · `POST /todos/:id/mark_as_done` · `POST /todos/mark_as_done` |
| Pianificazioni (1.5) | `GET, POST P/pipeline_schedules` · `GET, PUT, DELETE …/:pipeline_schedule_id` · `GET …/pipelines` · `POST …/play` · `POST …/take_ownership` · `POST …/variables` · `GET, PUT, DELETE …/variables/:key` |
| Report e artefatti (1.5) | `GET P/pipelines/:pipeline_id/test_report` · `GET …/test_report_summary` · `GET P/pipelines/:pipeline_id/bridges` · `GET P/jobs/:job_id/artifacts/tree` · `GET P/jobs/:job_id/artifacts/*artifact_path` · `GET P/jobs/artifacts/:ref_name/download` · `GET …/raw/*artifact_path` |
| Environment (1.5) | `GET, POST P/environments` · `GET, PUT, DELETE P/environments/:environment_id` · `POST …/:environment_id/stop` · `GET P/deployments` · `GET P/deployments/:deployment_id` |
| Runner di progetto (1.5) | `GET, POST P/runners` · `DELETE P/runners/:runner_id` |
| Gruppi (2.0) | `GET, POST /groups` · `GET, PUT, DELETE /groups/:id` · `GET /groups/:id/subgroups` · `GET …/descendant_groups` · `GET …/projects` · `GET …/issues` · `GET …/merge_requests` · `GET …/runners` · `GET, POST …/members` · `GET …/members/all` · `GET, PUT, DELETE …/members/:user_id` · `GET, POST …/variables` · `GET, PUT, DELETE …/variables/:key` · `GET, POST …/labels` · `GET, PUT, DELETE …/labels/:label_id` · `GET, POST …/milestones` · `GET, PUT, DELETE …/milestones/:milestone_id` · `PUT P/transfer` |
| Wiki (2.0) | `GET, POST P/wikis` · `GET, PUT, DELETE P/wikis/:slug` · `POST P/wikis/attachments` · git: `/<path>.wiki.git` |
| Pacchetti (2.0) | `GET P/packages` · `GET, DELETE P/packages/:package_id` · `GET …/package_files` · `DELETE …/package_files/:package_file_id` · `PUT, GET P/packages/generic/:package_name/:package_version/:file_name` · `P/packages/npm/…` e `/packages/npm/…` · `P/packages/nuget/…` · `GET P/packages/cargo/config.json`, indice, `…/api/v1/crates/:name/:version/download` · `PUT …/api/v1/crates/new` · `DELETE …/yank` · `PUT …/unyank` |
| Container registry (2.0) | `GET P/registry/repositories` · `DELETE …/:repository_id` · `GET …/:repository_id/tags` · `GET, DELETE …/tags/:tag_name` · OCI: `/v2/…` |
| Snippet (2.0) | `GET, POST /snippets` · `GET /snippets/public` · `GET, PUT, DELETE /snippets/:id` · `GET /snippets/:id/raw` · `GET /snippets/:id/files/:ref/:file_path/raw` · gli stessi su `P/snippets` |
