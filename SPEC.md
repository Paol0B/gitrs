# gitrs — Specifica tecnica

Stato: 1.0 · 2026-12-02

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
- Utenti, progetti sotto namespace utente, membri con ruoli, branch protetti.
- Issue con label, milestone, assegnatari, commenti.
- Merge request con diff, commenti inline, discussioni risolvibili, approvazioni, merge.
- CI/CD con `gitlab-runner` e un sottoinsieme dichiarato di `.gitlab-ci.yml`.
- Release legate a tag, con note e file allegati.
- Webhook di progetto, lista todo in-app, ricerca base (progetti, issue, MR per titolo).
- API compatibile con un sottoinsieme della GitLab REST API v4.
- Autenticazione: OPAQUE, passkey/WebAuthn, TOTP, login OIDC esterno, token personali.

### 2.2 Fuori dalla v1

SSH · gruppi e sottogruppi · fork e MR tra progetti · email (notifiche e reset) · container e
package registry · Git LFS · mirror · wiki · pages · snippet · ricerca nel codice · editor web ·
GraphQL · gitrs come provider OAuth2 · PostgreSQL · alta affidabilità e clustering · TLS/ACME
integrato · board, epic, time tracking · pipeline di MR, pipeline pianificate, pipeline figlie ·
runner di progetto · risoluzione conflitti in UI · rebase lato server · import da altri provider ·
metriche Prometheus · traduzioni (UI solo in inglese) · ultimo commit per ogni file nella vista
albero · migrazione a Vue 3.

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
| Namespace | Solo utenti (`/utente/progetto`) | Il più semplice |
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

Versioni e licenze lette da crates.io e npm il 2026-12-02.

| Area | Libreria | Versione | Licenza |
|---|---|---|---|
| HTTP server | `axum`, `tokio`, `tower-http` | 0.8.9, 1.54.1, 0.7.1 | MIT |
| Database | `sqlx` (driver SQLite, pool, migrazioni) | 0.9.1 | MIT OR Apache-2.0 |
| Git, lettura | `gix` | 0.91.0 | MIT OR Apache-2.0 |
| Git, trasporto e merge | binario `git` ≥ 2.38 | — | GPL-2.0, processo separato |
| OPAQUE, server | `opaque-ke` | 4.0.1 | Apache-2.0 OR MIT |
| OPAQUE, browser | `@serenity-kit/opaque` (WASM dello stesso `opaque-ke` 4.0) | 1.1.0 | MIT |
| WebAuthn | `webauthn-rs` | 0.6.2 | MPL-2.0 |
| OIDC client | `openidconnect` | 4.1.0 | MIT |
| TOTP | `totp-rs` | 6.0.0 | MIT |
| Markdown | `comrak` (GFM) | 1.2.0 | BSD-2-Clause |
| YAML per la CI | `serde-saphyr` | 2.2.0 | MIT OR Apache-2.0 |
| Cifratura a riposo | `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT |
| HTTP client (webhook, OIDC) | `reqwest` con `rustls` e backend di default `aws-lc-rs` | 0.13.5, 0.23.46 | MIT OR Apache-2.0; `aws-lc-sys` in parte Apache-2.0 |
| Asset incorporati | `rust-embed` | 8.14.0 | MIT |
| CLI | `clap` | 4.6.10 | MIT OR Apache-2.0 |
| Log | `tracing` | 0.1.44 | MIT |
| UI | `vue` 2.7, `vue-router` 3, `@gitlab/ui`, `@gitlab/svgs`, Tailwind 3 | 143.1.0, 3.175.0 | MIT |
| Build UI | `vite` + `@vitejs/plugin-vue2` | 2.3.4 | MIT |
| Evidenziazione sintassi | `highlight.js`, nel browser | 11.12.0 | BSD-3-Clause |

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
| `user` | Username (= namespace), flag admin, stato |
| `opaque_record`, `webauthn_credential`, `totp_secret`, `recovery_code`, `oidc_identity` | Credenziali, una riga per metodo |
| `session`, `access_token`, `enrollment_link` | Solo hash SHA-256 del segreto |
| `project` | Id numerico, proprietario, path, visibilità (`private`, `internal`, `public`), impostazioni merge |
| `project_member` | `access_level` 10/20/30/40 come GitLab |
| `protected_branch` | Nome o glob, livello push, livello merge, force push |
| `issue`, `merge_request` | `iid` progressivo per progetto, come GitLab |
| `note`, `discussion` | Commenti su issue, MR e commit; posizione nel diff per i commenti inline; note di sistema |
| `label`, `milestone`, `approval`, `todo` | A livello di progetto |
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

- **Merge.** `git merge-tree --write-tree` (git ≥ 2.38) stampa l'albero risultante ed esce con 0,
  oppure esce con 1 ed elenca i file in conflitto. Seguono `commit-tree` e `update-ref`: nessuna
  working copy. Metodi: merge commit, squash, fast-forward.
- **Ref delle MR.** `refs/merge-requests/<iid>/head` resta aggiornato, così la MR è scaricabile e
  i commit sopravvivono alla cancellazione del branch sorgente.
- **Manutenzione.** `git maintenance run --auto` accodato dopo i push.
- **Contenimento.** Semaforo sui processi git concorrenti (`limits.max_git_processes`), timeout,
  `pack.threads=1`, `pack.windowMemory=32m`, `receive.maxInputSize` pari a
  `limits.max_push_size`, ambiente ripulito (`GIT_CONFIG_NOSYSTEM`, `GIT_TERMINAL_PROMPT=0`).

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
  avvio), invito di un nuovo utente, reset (`gitrs admin reset-link <utente>` o pagina admin).
- L'iscrizione libera è disattivata di default; un'impostazione la apre.

### 8.2 Altri metodi

- **Passkey / WebAuthn.** Usabile come secondo fattore e come login senza password
  (credenziali discoverable).
- **TOTP.** Secondo fattore, con 10 codici di recupero monouso.
- **OIDC esterno.** Authorization code + PKCE verso uno o più provider configurati. Associazione
  per coppia `iss` + `sub`. Creazione automatica dell'utente opzionale. Un utente OIDC può non
  avere credenziali OPAQUE.

### 8.3 Sessioni e token

- **Sessione web.** Cookie con valore casuale, `HttpOnly`, `Secure`, `SameSite=Lax`; token CSRF
  in header obbligatorio su ogni richiesta mutante autenticata via cookie.
- **Token personali.** Scope `api`, `read_api`, `read_repository`, `write_repository`, scadenza
  opzionale. Mostrati una sola volta.
- **Token di job CI.** Uno per job, valido solo mentre il job è in esecuzione: lettura del repo
  del progetto, caricamento e scaricamento artefatti.
- **Token runner.** Creato dall'amministratore, identifica un runner.
- **Limite tentativi.** Su login e token errati, per IP e per utente, in memoria. L'IP reale è
  letto da `X-Forwarded-For` solo se la richiesta arriva da un proxy dichiarato fidato.

## 9. Autorizzazione

Visibilità del progetto: `private` (solo membri), `internal` (ogni utente autenticato), `public`
(anche anonimi). Il proprietario del namespace è Owner; gli altri utenti entrano come membri.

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
- `:id` di progetto accetta l'id numerico o il path codificato (`utente%2Fprogetto`).
- Paginazione a offset con `page`, `per_page` (massimo 100) e header `X-Total`, `X-Page`,
  `X-Per-Page`, `X-Next-Page`, `Link`.
- Errori nel formato GitLab (`{"message": …}`), date ISO 8601 UTC.
- Endpoint non implementati: 404. Campi non supportati: assenti o `null`.
- Niente GraphQL: i comandi dei client che lo richiedono non funzionano.
- Il frontend usa la stessa API v4. Gli endpoint che GitLab non ha (OPAQUE, cerimonie WebAuthn,
  sessione) stanno sotto `/-/` e non sono un'API pubblica.

### 10.2 Risorse

| Gruppo | Copertura |
|---|---|
| Istanza | `version`, `markdown`, `search` (scope `projects`, `issues`, `merge_requests`) |
| Utenti | `user`, `users`, token personali propri |
| Progetti | CRUD, membri, branch protetti, variabili, webhook, `initialize_with_readme` |
| Repository | Branch, tag, commit, albero, file (lettura), blame, confronto, archivio |
| Issue | CRUD, note, label, milestone |
| Merge request | CRUD, modifiche/diff, commit, note, discussioni, approvazioni, merge, pipeline |
| CI | Pipeline (lista, dettaglio, crea, annulla, riprova), job (log, artefatti, riprova, annulla, avvio manuale), stati dei commit |
| Runner | Gestione per admin; API interna del runner (§11.3) |
| Release | CRUD, link ai file |
| Todo | Lista, segna come fatto |

`namespaces` restituisce solo namespace utente. Gli endpoint `groups` non esistono. L'elenco
completo degli endpoint è nell'Appendice A. La gestione degli utenti da parte
dell'amministratore e la creazione dei token personali passano dall'interfaccia (endpoint
interni), non dall'API v4.

## 11. Funzionalità

### 11.1 Issue

Titolo, descrizione markdown, stato aperto/chiuso, label, milestone, assegnatari, scadenza,
commenti, note di sistema per i cambi di stato. Riferimenti `#iid`, `!iid`, `@utente` resi come
link. Menzioni e assegnazioni generano un todo.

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

**Runner.** Solo runner d'istanza, creati dall'amministratore, selezionati tramite `tags`. Si usa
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
| `artifacts[]` | `name`, `paths`, `when`, `expire_in`, `artifact_type` = `archive`, `artifact_format` = `zip`, `untracked` = `false`, `exclude` vuoto |
| `cache[]` | `key`, `paths`, `policy`, `when`, `untracked`, `fallback_keys` |
| `dependencies[]` | `id`, `token`, `name`, `artifacts_file.filename`, `artifacts_file.size` |
| `features` | `trace_sections` = `true`, `token_mask_prefixes`, `failure_reasons` |
| `credentials[]`, `inputs`, `secrets`, `hooks`, `run` | Vuoti o assenti |

**Sottoinsieme di `.gitlab-ci.yml` supportato.**

| Livello | Parole chiave |
|---|---|
| Globale | `stages`, `variables`, `default`, `workflow:rules`, `include:local` |
| Job | `stage`, `image`, `services`, `script`, `before_script`, `after_script`, `variables`, `tags`, `when`, `allow_failure`, `needs`, `dependencies`, `timeout`, `retry` (intero), `extends` |
| `rules` | `if` e `when`. Espressioni: `==`, `!=`, `=~`, `!~`, `&&`, `||`, parentesi, variabili, stringhe, regex, `null` |
| `artifacts` | `paths`, `name`, `when`, `expire_in` |
| `cache` | Passata al runner così com'è (la cache è locale al runner) |
| YAML | Ancore, alias, merge key `<<`, job nascosti `.nome` |

Non supportati: `include` remoto / template / da altro progetto, `trigger`, `parallel` e matrici,
`environment`, `only` / `except`, `rules:changes` e `rules:exists`, `!reference`,
`artifacts:reports`, `release`, `pages`, `secrets`, `id_tokens`, `resource_group`.

**Una parola chiave sconosciuta o non supportata fa fallire la creazione della pipeline con un
errore che la nomina.** Mai ignorarla: un file accettato si comporta come su GitLab.

**Variabili.** Variabili di progetto con flag `masked` e `protected`, più un sottoinsieme delle
predefinite: `CI`, `CI_COMMIT_SHA`, `CI_COMMIT_REF_NAME`, `CI_COMMIT_BRANCH`, `CI_COMMIT_TAG`,
`CI_DEFAULT_BRANCH`, `CI_PROJECT_ID`, `CI_PROJECT_PATH`, `CI_PROJECT_URL`, `CI_REPOSITORY_URL`,
`CI_PIPELINE_ID`, `CI_PIPELINE_SOURCE`, `CI_JOB_ID`, `CI_JOB_NAME`, `CI_JOB_STAGE`,
`CI_JOB_TOKEN`, `CI_SERVER_URL`.

**Stati.** `created`, `pending`, `running`, `success`, `failed`, `canceled`, `skipped`, `manual`.
Gli stage sono sequenziali; `needs` permette l'avvio anticipato.

**Log e artefatti.** Il log arriva a blocchi e viene aggiunto a un file; la UI lo legge a
intervalli. Oltre `limits.max_job_log_size` il file si chiude con una riga di avviso e i blocchi
successivi sono accettati e scartati. Gli artefatti sono uno zip per job, con scadenza
(`ci.default_artifact_expiry`) e limite di dimensione (`limits.max_artifact_size`, oltre il quale
il caricamento riceve 413); si scaricano interi, senza navigazione interna. Un job di cui il
runner non dà più notizie oltre il timeout è marcato fallito.

### 11.4 Release

Una release è legata a un tag esistente o lo crea. Contiene nome, note markdown e link a file
caricati o esterni. Gli archivi sorgente sono generati a richiesta.

### 11.5 Webhook

Webhook di progetto per gli eventi `push`, `tag_push`, `issue`, `merge_request`, `note`,
`pipeline`, `job`, `release`, con payload e header (`X-Gitlab-Event`, `X-Gitlab-Token`) nel
formato GitLab. Consegna dalla coda persistita, con ritentativi e storico. Le destinazioni
loopback e link-local sono sempre bloccate; le reti private sono bloccate salvo
`webhooks.allow_local_network = true`.

### 11.6 Markdown

Reso dal server con `comrak` (GFM, HTML grezzo disattivato) ed esposto da `POST /api/v4/markdown`.
Liste di attività, tabelle, allegati caricati. Niente Mermaid né formule.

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
  | `oidc.<nome>.{issuer,client_id,client_secret_file,auto_create}` | — | Provider OIDC |
  | `limits.max_git_processes` | `4` | Processi git concorrenti |
  | `limits.max_push_size` | `1GiB` | Dimensione massima di un push |
  | `limits.max_artifact_size` | `100MiB` | Artefatti di un job |
  | `limits.max_upload_size` | `100MiB` | Allegati markdown e file di release |
  | `limits.max_job_log_size` | `16MiB` | Log di un job |
  | `limits.max_blob_render_size` | `1MiB` | Oltre, un file si può solo scaricare |
  | `ci.default_job_timeout` | `1h` | Timeout di un job senza `timeout` |
  | `ci.default_artifact_expiry` | `30d` | Scadenza degli artefatti senza `expire_in` |
  | `webhooks.allow_local_network` | `false` | Webhook verso reti private |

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

## Appendice A. Endpoint dell'API v4

Tutti i path sono relativi a `/api/v4`. `P` sta per `/projects/:id`.

| Risorsa | Endpoint |
|---|---|
| Istanza | `GET /version` · `POST /markdown` · `GET /search` |
| Utente corrente | `GET /user` · `GET /personal_access_tokens` · `GET /personal_access_tokens/self` · `DELETE /personal_access_tokens/:id` |
| Utenti e namespace | `GET /users` · `GET /users/:id` · `GET /users/:id/projects` · `GET /namespaces` · `GET /namespaces/:id` |
| Progetti | `GET, POST /projects` · `GET, PUT, DELETE P` · `POST P/uploads` |
| Membri | `GET, POST P/members` · `GET P/members/all` · `GET, PUT, DELETE P/members/:user_id` |
| Branch protetti | `GET, POST P/protected_branches` · `GET, DELETE P/protected_branches/:name` |
| Variabili CI | `GET, POST P/variables` · `GET, PUT, DELETE P/variables/:key` |
| Webhook | `GET, POST P/hooks` · `GET, PUT, DELETE P/hooks/:hook_id` |
| Repository | `GET P/repository/tree` · `GET P/repository/files/:file_path` · `GET …/files/:file_path/raw` · `GET …/files/:file_path/blame` · `GET P/repository/blobs/:sha/raw` · `GET P/repository/compare` · `GET P/repository/archive` |
| Branch e tag | `GET, POST P/repository/branches` · `GET, DELETE P/repository/branches/:branch` · `GET, POST P/repository/tags` · `GET, DELETE P/repository/tags/:tag_name` |
| Commit | `GET P/repository/commits` · `GET P/repository/commits/:sha` · `GET …/commits/:sha/diff` · `GET, POST …/commits/:sha/comments` · `GET …/commits/:sha/statuses` · `POST P/statuses/:sha` |
| Issue | `GET /issues` · `GET, POST P/issues` · `GET, PUT, DELETE P/issues/:issue_iid` · `GET, POST P/issues/:issue_iid/notes` · `GET, PUT, DELETE P/issues/:issue_iid/notes/:note_id` |
| Label e milestone | `GET, POST P/labels` · `GET, PUT, DELETE P/labels/:label_id` · `GET, POST P/milestones` · `GET, PUT, DELETE P/milestones/:milestone_id` |
| Merge request | `GET /merge_requests` · `GET, POST P/merge_requests` · `GET, PUT, DELETE P/merge_requests/:iid` · `GET …/:iid/commits` · `GET …/:iid/diffs` · `GET …/:iid/pipelines` · `PUT …/:iid/merge` · `POST …/:iid/approve` · `POST …/:iid/unapprove` · `GET …/:iid/approvals` |
| Note e discussioni di MR | `GET, POST …/:iid/notes` · `GET, PUT, DELETE …/:iid/notes/:note_id` · `GET, POST …/:iid/discussions` · `PUT …/:iid/discussions/:discussion_id` · `POST …/:iid/discussions/:discussion_id/notes` |
| Pipeline | `GET P/pipelines` · `GET, DELETE P/pipelines/:pipeline_id` · `POST P/pipeline` · `POST P/pipelines/:pipeline_id/retry` · `POST P/pipelines/:pipeline_id/cancel` · `GET P/pipelines/:pipeline_id/jobs` |
| Job | `GET P/jobs` · `GET P/jobs/:job_id` · `GET P/jobs/:job_id/trace` · `GET P/jobs/:job_id/artifacts` · `POST P/jobs/:job_id/retry` · `POST P/jobs/:job_id/cancel` · `POST P/jobs/:job_id/play` |
| Runner, lato admin | `GET /runners/all` · `GET, PUT, DELETE /runners/:id` · `POST /user/runners` |
| Runner, lato runner | Vedi §11.3 |
| Release | `GET, POST P/releases` · `GET, PUT, DELETE P/releases/:tag_name` · `GET, POST P/releases/:tag_name/assets/links` · `GET, PUT, DELETE P/releases/:tag_name/assets/links/:link_id` |
| Todo | `GET /todos` · `POST /todos/:id/mark_as_done` · `POST /todos/mark_as_done` |
