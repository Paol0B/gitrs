# gitrs — Specifica evolutiva

Stato: 1.0 · 2026-12-10 · estende `SPEC.md` 1.0 e `SPEC-MCP.md`, parte da gitrs 1.0.2

## 1. Obiettivo

Portare gitrs da "v1 funzionante" a uno strumento di lavoro quotidiano: prima si correggono i
difetti segnalati (To-Do vuota, pagina issue, avatar mancanti), poi si potenzia l'area issue, poi
si aprono le aree oggi fuori ambito scelte dal committente (identità, merge request, codice, CI,
gruppi, wiki, registry).

I quattro principi di `SPEC.md` §1 restano validi e hanno la precedenza su questa specifica: non
reinventare, poca RAM, superficie d'attacco minima, compatibilità onesta. Dove questa specifica
cambia una decisione di `SPEC.md`, lo dice nella §3.

## 2. Ambito

### 2.1 Dentro, per fase

Ogni fase è rilasciabile da sola e lascia il sistema coerente. L'ordine è vincolante solo dove
indicato in "Dipende da".

| Fase | Versione | Contenuto | Dipende da |
|---|---|---|---|
| 0 — Correzioni | 1.0.3 | 29 difetti verificati nel codice: To-Do, pagina issue, avatar nei commit (§5) | — |
| 1 — Issue e To-Do | 1.1 | Label scoped e priorità, reazioni, allegati, cronologia descrizione, thread, issue collegate, task, quick action, template, filtri e ordinamento, board Kanban, To-Do completi (§6) | 0 |
| 2 — Identità | 1.2 | Email di commit, avatar ovunque, commit firmati SSH/GPG, profilo e stato (§7) | 0 |
| 3 — Merge request | 1.3 | Suggerimenti, review in bozza, conflitti in UI, rebase, cherry-pick/revert, auto-merge, pipeline di MR, regole di approvazione e CODEOWNERS (§8) | 1 (quick action), 2 (email) |
| 4 — Codice | 1.4 | Ricerca nel codice, ultimo commit per file, grafo, contributori, fork, Git LFS, mirror (§9) | — |
| 5 — CI/CD | 1.5 | Pipeline pianificate, report test, browser artefatti, environment, YAML esteso, runner di progetto (§10) | 3 (pipeline di MR) |
| 6 — Piattaforma | 2.0 | Gruppi e sottogruppi, wiki, snippet, package registry, container registry (§11) | 4 (fork), 5 (runner) |

### 2.2 Fuori

Scartate esplicitamente dal committente in fase di raccolta: modifica massiva delle issue · peso,
stima e time tracking · issue confidenziali · sottoscrizioni e livelli di notifica · email SMTP ·
feed attività e calendario dei contributi · accesso SSH per clone/push · metriche Prometheus ·
audit log · import da GitLab/GitHub · traduzione dell'interfaccia.

Restano fuori come in `SPEC.md` §2.2: GraphQL · gitrs come provider OAuth2 · PostgreSQL · alta
affidabilità · TLS integrato · epic · pages · migrazione a Vue 3.

Fuori anche, perché non richieste e non necessarie alle funzioni sopra: board di gruppo · lock dei
file LFS · firma X.509 · push rule · ambienti protetti · `artifacts:reports` diversi da `junit` ·
`include:template` e `include:component` · token trigger delle pipeline · badge SVG · pacchetti
Maven, PyPI, Conan, Composer, Helm · pacchetti simbolo NuGet · nuovi tool MCP per le risorse
introdotte qui (i tool esistenti devono continuare a funzionare, §4).

## 3. Decisioni prese

| Tema | Decisione | Motivo |
|---|---|---|
| Namespace (cambia `SPEC.md` §3) | Dalla fase 6: utenti **e** gruppi annidati. Gli URL `/utente/progetto` esistenti restano validi | Richiesto; i namespace utente non cambiano |
| SSH (conferma `SPEC.md` §3) | Assente. Le chiavi SSH nel profilo servono **solo** a verificare le firme dei commit | Non richiesto; nessun secondo listener |
| Email (conferma `SPEC.md` §3) | Assenti. Un indirizzo di commit si conferma via OIDC o dall'amministratore | Nessun SMTP |
| Endpoint non GitLab | Sotto `/-/`, come da `SPEC.md` §10.1. Elenco in Appendice B | Regola esistente |
| Campi aggiuntivi nell'API v4 | Uno solo: `author` e `committer` (utente o `null`) nell'oggetto commit | Evita una seconda chiamata per ogni lista di commit; additivo, i client GitLab lo ignorano |
| Avatar di default | Iniziali colorate di `GlAvatar` (`@gitlab/ui`), colore derivato dall'id. `avatar_url` resta `null` | Già nella libreria, zero codice server |
| Drag & drop (board, allegati) | API HTML5 native, più alternativa da tastiera | Nessuna dipendenza npm nuova |
| Grafici (grafo commit, contributori) | SVG e barre CSS scritti a mano | `echarts` resta fuori dal bundle (`SPEC.md` §12) |
| Ricerca nel codice | `git grep` sul ref, a richiesta, senza indice | Nessun demone, nessuna RAM a riposo |
| Rebase, cherry-pick, revert | `git merge-tree --write-tree --merge-base` + `commit-tree`, senza working copy | Provato (§16). `git replay` scartato: sperimentale, in 2.53 aggiorna i ref da solo |
| Risoluzione conflitti | Albero con marcatori prodotto da `merge-tree`, ricomposto con indice temporaneo (`GIT_INDEX_FILE`) | Provato (§16), nessuna working copy |
| Versione minima di git | **≥ 2.40** (era 2.38) | `merge-tree --merge-base` |
| Firme dei commit | `ssh-key` per SSHSIG, `pgp` (rPGP) per OpenPGP, nel processo | Niente `gpg` né `ssh-keygen` nell'immagine. `sequoia-openpgp` scartato: LGPL, fuori elenco licenze |
| Reazioni | Nomi validati contro gli shortcode di `emojis` (feature `shortcodes` di `comrak`) | Stesso elenco usato per `:nome:` nel markdown |
| File "visti" nella review | `localStorage`, chiave MR + SHA del blob | Nessun dato server; si azzera quando il file cambia |
| Snippet | Nel database, non repository git: massimo 10 file da 1 MiB. `http_url_to_repo` è `null` | Un repository per snippet costa troppo per l'uso previsto |
| Container registry | Autenticazione HTTP Basic con token, nessun servizio JWT | `docker`, `podman` e `containerd` accettano la sfida Basic |
| Pianificazioni CI | Un lavoro in coda per pianificazione, accodato per `next_run_at` | Usa la coda persistita esistente, nessun timer nuovo |
| Rete in uscita (mirror, `include:remote`) | Stesse regole dei webhook (`SPEC.md` §11.5), chiave `outbound.allow_local_network` | Un solo controllo SSRF |
| Chi approva le proprie MR | L'autore non può approvare; un nuovo push azzera le approvazioni. Entrambe configurabili per progetto | Default di GitLab |

## 4. Regole trasversali

- **API.** Ogni risorsa nuova segue path, parametri e campi di GitLab 19.6. L'Appendice A elenca gli
  endpoint; quelli non presenti nell'OpenAPI pubblicato sono marcati.
- **Permessi.** La tabella di `SPEC.md` §9 resta la base. Ogni funzione qui sotto dichiara il ruolo
  minimo; l'interfaccia mostra un controllo solo se l'API lo accetterebbe.
- **Budget.** `SPEC.md` §14 resta invariato: RSS a riposo < 64 MB. Tutto ciò che è pesante è in
  streaming, in un processo `git` figlio o in `spawn_blocking` con limiti dichiarati.
- **Liste.** Sempre paginate, massimo 100 elementi.
- **Migrazioni.** Una per fase, da `0006` in avanti, solo additive salvo dove indicato.
- **Scritture.** Ogni modifica che tocca più tabelle valida prima e scrive in una sola transazione
  (difetto C22).
- **Note di sistema.** Ogni cambio di stato visibile all'utente produce una nota di sistema nel
  formato di GitLab.
- **MCP.** I tool di `SPEC-MCP.md` continuano a funzionare senza modifiche di contratto; dalla
  fase 6 accettano path di progetto con gruppi.
- **Documenti.** A fine fase si aggiornano `SPEC.md` (§2, §3, §10.2, Appendice A) e il README.

## 5. Fase 0 — Correzioni (1.0.3)

Difetti letti nel codice il 2026-12-10. "Statico" = percorso letto per intero ma non riprodotto in
esecuzione.

### 5.1 To-Do

| Id | Difetto | Dove | Correzione |
|---|---|---|---|
| C01 | **Lista sempre vuota per chi si assegna le proprie issue.** `add_todos` salta l'autore dell'azione | `src/api/mod.rs:670` | Rimuovere il salto: assegnarsi, chiedersi una review o menzionarsi crea il todo, come in GitLab |
| C02 | Le assegnazioni fatte prima della correzione non hanno todo | — | La migrazione `0006` crea un todo `assigned` / `review_requested` per ogni coppia (utente, issue o MR aperta) che non ne ha uno pendente |
| C03 | Il contatore in testata conta todo che la lista poi scarta (progetto non più visibile) | `src/api/mod.rs:553-563` | Alla rimozione di un membro o al cambio di visibilità si eliminano i todo di chi non vede più il progetto; `X-Total` coincide con gli elementi restituiti |
| C04 | Ogni modifica della descrizione ricrea il todo per chi era già menzionato; modificare un commento non lo crea mai | `src/api/issues.rs:859-878`, `src/api/notes.rs:397-425` | Todo solo per le menzioni **aggiunte** rispetto al testo precedente, in entrambi i casi |
| C05 | Chiudere o modificare una issue non risolve il proprio todo | `src/api/issues.rs:830-973` | `resolve_todos` su chiusura, riapertura, modifica, cambio assegnatari |

### 5.2 Pagina issue

| Id | Difetto | Dove | Correzione |
|---|---|---|---|
| C06 | Non si può creare una label dal selettore | `web/src/components/LabelSelect.vue` | Voce "Create project label" in fondo al selettore (nome, colore dalla palette di GitLab), visibile da Reporter; la label creata viene selezionata. Stato vuoto esplicito se il progetto non ha label |
| C08 | Passando da una issue all'altra restano il form di modifica e la bozza della precedente: salvare sovrascrive la issue sbagliata | `web/src/views/project/Issue.vue:116-127`, `Layout.vue:11` | `key` sul `router-view` per `iid`; stato azzerato a ogni cambio di rotta |
| C09 | Scegliendo due label o assegnatari di seguito resta solo l'ultimo (statico) | `web/src/components/IssuableSidebar.vue:5,15,69-79` | Selezione tenuta in locale, una sola `PUT` alla chiusura del selettore |
| C10 | Dopo una modifica da sidebar o del titolo l'attività non si aggiorna | `Issue.vue:65,163-167` | Ricaricare le note dopo ogni modifica riuscita |
| C11 | Le note di sistema mostrano markdown grezzo (`**…**`, `~"label"`, `%"milestone"`) | `NoteItem.vue:8`, `src/markdown.rs:77-112` | Renderle come markdown; aggiungere i riferimenti `~label` e `%milestone` al renderer |
| C12 | Ctrl+Invio ignora lo stato disabilitato: doppio invio, commento vuoto, titolo vuoto accettati | `MarkdownEditor.vue:22-23`, `Issue.vue:131`, `src/api/notes.rs:412`, `src/api/issues.rs:846` | Guardia sull'invio in corso; l'API risponde 400 a corpo o titolo vuoti |
| C13 | "Comment & close" chiude anche se il commento non è stato salvato | `Issue.vue:155-158` | Chiudere solo dopo il 201 del commento |
| C14 | Gli errori compaiono in cima alla pagina, lontano dall'azione | `Issue.vue:3` | Errore accanto al controllo che l'ha generato |
| C15 | Discussione bloccata: la UI nasconde il commento a tutti, l'API lo consente a Reporter; nessun comando per bloccare | `Issue.vue:109`, `src/api/notes.rs:354` | Allineare la UI all'API, voce "Lock discussion" in sidebar, avviso visibile |
| C16 | Maintainer e Owner non possono eliminare commenti altrui dalla UI (l'API lo consente) | `NoteItem.vue:22,61` | Mostrare "Delete" secondo i permessi reali |
| C17 | Ordinando per scadenza le issue senza scadenza vengono prima | `src/api/issues.rs:321-337` | `NULLS LAST`; direzione predefinita crescente |
| C18 | Il `web_url` di una milestone usa l'`iid`, la pagina lo legge come id | `src/entities.rs:267`, `web/src/router.js:62` | La pagina risolve per `iid` (`GET P/milestones?iids[]=`) |
| C19 | Una issue su milestone chiusa non si può staccare dalla UI | `MilestoneSelect.vue:45` | Caricare anche la milestone corrente; "Remove" sempre disponibile |
| C20 | Filtro assegnatario: utente duplicato nel menu; milestone selezionata non evidenziata | `IssuableList.vue:152-159`, `UserSelect.vue:46-50` | Passare l'oggetto reale al selettore |
| C21 | Risposte lente possono sovrascrivere quelle più recenti (statico) | `IssuableList.vue:180-196`, `Issue.vue:116-127` | Scartare le risposte di richieste superate |
| C22 | Una `PUT` con un campo non valido lascia note e modifiche parziali | `src/api/issues.rs:848-887` | Validazione prima, una transazione |
| C23 | La scadenza si può impostare via API senza il ruolo Reporter | `src/api/issues.rs:506,549,880-884` | Stesso controllo di label e milestone |
| C24 | Nomi di label non validati: una virgola crea due label, `None`/`Any` e nomi numerici confondono filtri e ricerca per id | `src/api/issues.rs:1144-1152,1078` | Rifiutare virgole, `None`, `Any` e nomi solo numerici con 400 |
| C25 | L'editor invita a trascinare file ma non gestisce il rilascio | `MarkdownEditor.vue:46` | Correggere il testo e bloccare il rilascio predefinito; il trascinamento vero arriva con E1.3 |
| C26 | Titoli lunghi senza spazi sbordano (statico) | `Issue.vue:35`, `IssuableList.vue:48` | `overflow-wrap: anywhere` |
| C27 | Accessibilità: titoli di sidebar non semantici, textarea senza etichetta, tab senza `aria-selected`, ancora `#note_<id>` assente | `IssuableSidebar.vue`, `MarkdownEditor.vue:14`, `NavTabs.vue`, `NoteItem.vue` | Intestazioni e `label` reali, `aria-selected`, `id="note_<id>"` su ogni nota |
| C28 | Milestone accettate con inizio successivo alla scadenza | `src/api/issues.rs:1307-1311,1362-1366` | 400 |
| C29 | `order_by` sconosciuto ricade in silenzio su `created_at` | `src/params.rs:245` | 400 "order_by does not have a valid value" |

`IssuableList`, `IssuableSidebar` e `NoteItem` sono condivisi con le merge request: C09, C11, C12,
C16, C20, C21 si correggono una volta e valgono per entrambe.

### 5.3 Avatar nei commit

| Id | Difetto | Dove | Correzione |
|---|---|---|---|
| C07 | Cronologia, dettaglio commit, blame, ultimo commit dell'albero e ricerca non mostrano l'avatar | `src/entities.rs:237`, `CommitList.vue`, `Commit.vue`, `Blame.vue`, `TreeBrowser.vue:30`, `Search.vue`, `GlobalSearch.vue` | L'oggetto commit porta `author` e `committer`. In questa fase l'utente si trova per `public_email` o per l'indirizzo `<utente>@users.noreply.<host>` che gitrs già scrive nei commit web (`src/git/cmd.rs:150`); la fase 2 aggiunge le email multiple. Le viste usano `UserLink`; autore sconosciuto → iniziali da `author_name` |

La ricerca degli utenti avviene con una sola query per pagina di commit.

## 6. Fase 1 — Issue e To-Do (1.1)

### E1.1 Label scoped e priorità

- Una label il cui nome contiene `::` è scoped; l'ambito è il testo prima dell'ultimo `::`.
  Assegnarne una toglie, nella stessa transazione, le altre label dello stesso ambito dalla issue
  o MR. Vale per API (`labels`, `add_labels`), quick action e board. Badge a due colori
  (`GlLabel` con `scoped`).
- Priorità: nella pagina Labels una stella porta la label tra le "Prioritized", riordinabili
  (`PUT P/labels/:id` con `priority`; la colonna esiste già). Usata dagli ordinamenti `priority` e
  `label_priority`.
- Pagina Labels: ricerca, ordinamento, descrizione, conteggi di issue e MR aperte con link alla
  lista filtrata (`with_counts=true`).

### E1.2 Reazioni

Reazioni emoji su issue, MR e commenti. Tabella `award_emoji`, unica per (oggetto, utente, nome).
`upvotes` e `downvotes` diventano i conteggi reali di `thumbsup` e `thumbsdown`. Selettore con 8
reazioni frequenti e ricerca sull'elenco servito da `GET /-/emojis`. Lo stesso elenco abilita
`:nome:` nel markdown. Ruolo: chi può commentare.

### E1.3 Allegati

Nell'editor markdown: trascinamento, incolla di immagini dagli appunti, più file insieme, barra di
avanzamento, errore accanto all'editor. Usa `POST P/uploads`, che esiste. Le immagini entrano come
`![nome](url)`, il resto come link. Limite `limits.max_upload_size`.

### E1.4 Editor

Barra degli strumenti (grassetto, corsivo, codice, link, elenco, elenco di attività, citazione,
tabella) e completamento automatico: `@` membri, `#` issue, `!` MR, `~` label, `%` milestone, `:`
emoji, `/` quick action a inizio riga. Bozza salvata in `localStorage` per oggetto e ripristinata
alla riapertura; avviso prima di lasciare la pagina con modifiche non salvate.

### E1.5 Cronologia della descrizione e link ai commenti

- Ogni modifica della descrizione salva la versione precedente (ultime 20 per oggetto). La nota di
  sistema "changed the description" offre "Compare with previous version": diff calcolato con la
  funzione `unified` esistente (`src/git/repo.rs:614`).
- L'ora di ogni commento è un link a `#note_<id>`; aprendo l'URL la pagina scorre al commento e lo
  evidenzia. I todo da menzione puntano a quell'ancora.

### E1.6 Thread nelle issue

Risposta a un commento, come nelle MR: `GET, POST P/issues/:iid/discussions` e risposte sulla
discussione. Riusa `DiscussionThread.vue`. Ordinamento dell'attività (più vecchi / più recenti) e
filtro (tutto, solo commenti, solo storico).

### E1.7 Issue collegate

- Relazioni `relates_to`, `blocks`, `is_blocked_by`, anche tra progetti diversi se l'utente legge
  entrambi. Ruolo: Reporter sulla issue di partenza, almeno Guest (membro) sull'altra.
- Sezione "Linked items" raggruppata per tipo; si aggiunge per `#iid`, `progetto#iid` o URL.
- Una issue aperta bloccata da un'altra aperta mostra "Blocked" in lista, board e dettaglio;
  chiuderla chiede conferma.
- Sezione "Related merge requests": MR che menzionano o chiudono la issue
  (`related_merge_requests`, `closed_by`), con stato e pipeline. Il conteggio
  `merge_requests_count`, già calcolato, diventa visibile.
- "Create merge request" (Developer): crea il branch `<iid>-<titolo-slug>` dal branch scelto e apre
  la MR in bozza `Draft: Resolve "<titolo>"` con `Closes #<iid>`. Variante "Create branch".

### E1.8 Task

Le caselle nella descrizione e nei commenti sono cliccabili per chi può modificare: il server
inverte l'n-esima casella nel sorgente (posizioni da `comrak`), così due clic concorrenti non si
sovrascrivono. Nota di sistema "marked the checklist item … as completed". Avanzamento ("2 of 5
checklist items completed") in dettaglio, lista e card della board.

### E1.9 Quick action

Righe che iniziano con `/comando`, fuori dai blocchi di codice, in descrizioni e commenti. Il
server le toglie dal testo e le esegue con i permessi dell'autore; un comando sconosciuto o non
permesso resta come testo. Se il commento conteneva solo comandi non nasce nessuna nota e la
risposta è `202` con `commands_changes` e `summary`.

| Ambito | Comandi |
|---|---|
| Issue e MR | `/assign @u…` (anche `me`) · `/unassign [@u]` · `/reassign @u` · `/label ~a ~"b c"` · `/unlabel [~a]` · `/relabel ~a` · `/milestone %m` · `/remove_milestone` · `/close` · `/reopen` · `/title <testo>` · `/due <data>` · `/remove_due_date` · `/todo` · `/done` · `/lock` · `/unlock` · `/react :emoji:` |
| Solo issue | `/relate #n…` · `/unrelate #n` · `/blocks #n` · `/blocked_by #n` · `/duplicate #n` |
| Solo MR | `/draft` · `/ready` · `/assign_reviewer @u` · `/unassign_reviewer [@u]` · `/approve` · `/unapprove` · `/target_branch <b>` · dalla fase 3: `/merge`, `/rebase` |

`/due` accetta `AAAA-MM-GG`, `today`, `tomorrow`, `in N days`, `in N weeks`.

### E1.10 Template

File `.md` in `.gitlab/issue_templates/` e `.gitlab/merge_request_templates/` del branch di
default. `GET P/templates/issues`, `GET P/templates/issues/:name`, idem `merge_requests`. Il form
di creazione ha "Choose a template"; `Default.md` precompila. Parametri URL `issuable_template`,
`issue[title]`, `issue[description]`. Le quick action di un template sono eseguite alla creazione.

### E1.11 Filtri e ordinamento

Oggi l'API accetta `state`, `labels`, `milestone`, `assignee_id`, `assignee_username`, `author_id`,
`author_username`, `iids`, date, `search` + `in`, `order_by` (4 valori); la UI ne espone una parte.

| Aggiunta all'API (issue e MR) | Valori |
|---|---|
| `not[labels]`, `not[milestone]`, `not[assignee_id]`, `not[assignee_username]`, `not[author_id]`, `not[author_username]` | Come i corrispondenti positivi; più label negate = nessuna di esse |
| `milestone_id` | `None`, `Any`, `Upcoming`, `Started` |
| `due_date` (issue) | `0`, `any`, `today`, `tomorrow`, `overdue`, `week`, `month`, `next_month_and_previous_two_weeks` |
| `my_reaction_emoji` | nome, `None`, `Any` |
| `order_by` | più `priority`, `label_priority`, `milestone_due`, `popularity`, `relative_position` |
| `GET P/issues_statistics`, `GET /issues_statistics` | Conteggi `all`, `opened`, `closed` con gli stessi filtri: sostituisce le tre chiamate in più che la lista fa oggi |

Interfaccia: barra a token con operatori `=` e `!=` per Author, Assignee, Label, Milestone, My
reaction, più `None` / `Any`; milestone chiuse selezionabili; ricerca applicata mentre si scrive
(300 ms); tutti gli ordinamenti; ultime 5 ricerche per progetto in `localStorage`. I filtri restano
nell'URL.

Pagine nuove di dashboard: `/dashboard/issues` e `/dashboard/merge_requests`, sulla stessa lista con
`GET /issues` e `GET /merge_requests`, predefinite su "assegnate a me", con voci nel menu e
contatori in testata.

### E1.12 Board Kanban

- Board di progetto a `/-/boards`; più board per progetto. Liste fisse Open e Closed (nascondibili)
  più liste per label, assegnatario o milestone.
- Spostare una card: tra liste label toglie la label di partenza e aggiunge quella di arrivo
  (`add_labels` / `remove_labels`); verso Closed chiude; da Closed riapre; tra liste assegnatario o
  milestone cambia il campo. L'ordine nella lista è `relative_position`, aggiornato da
  `PUT P/issues/:iid/reorder`.
- Card: titolo, `#iid`, label, avatar assegnatari, scadenza, milestone, avanzamento task, "Blocked".
  Intestazione di lista con conteggio. "New issue" nella lista eredita label, assegnatario o
  milestone della lista. Stessa barra filtri di E1.11. Liste caricate a pagine di 20.
- Trascinamento HTML5; da tastiera, menu della card "Move to…" (lista, cima o fondo).
- Nessun websocket: la board si ricarica al ritorno del focus e con il pulsante di aggiornamento.
- Ruoli: vedere = chi vede le issue; spostare card, creare board e liste = Reporter.

### E1.13 To-Do completi

| Azione | Quando | A chi |
|---|---|---|
| `assigned`, `review_requested` | Assegnazione, richiesta di review (anche a sé) | Assegnatario, revisore |
| `mentioned`, `directly_addressed` | Menzione nel testo; menzione a inizio commento | Utente menzionato |
| `marked` | "Add a to-do" in sidebar, `/todo` | Sé stessi |
| `build_failed` | Fallisce la pipeline di testa di una MR | Autore della MR, chi ha attivato l'auto-merge |
| `unmergeable` | Una MR aperta entra in conflitto | Autore della MR |
| `approval_required`, `review_submitted` | Dalla fase 3: regola che richiede l'utente; review inviata | Approvatore; autore della MR |

- Risoluzione automatica: commentare, reagire, chiudere, riaprire, approvare, unire o cambiare
  assegnazione su un oggetto segna come fatti i propri todo pendenti su di esso.
- Pagina: schede To Do, Snoozed, Done; filtri per progetto, autore, tipo, azione; ordinamento per
  data. Per riga: Mark as done con "Undo", Snooze (un'ora, più tardi oggi, domani; l'istante lo
  calcola il browser), Restore dalla scheda Done. "Mark all as done" rispetta i filtri.
- Sidebar di issue e MR: "Add a to-do" / "Mark as done" (`POST P/issues/:iid/todo`, idem MR).
- `GET /todos` non restituisce i todo posticipati finché non scadono.

### E1.14 Dettagli della pagina issue

Chi ha chiuso e quando · nota di sistema per scadenza e blocco discussione · milestone: barra di
avanzamento e conteggi in elenco, ricerca e ordinamento, eliminazione dalla pagina di dettaglio,
avanzamento calcolato sul server (`GET P/milestones/:id/issues`, `…/merge_requests`) e non sui primi
500 elementi.

## 7. Fase 2 — Identità (1.2)

### E2.1 Email di commit

- Ogni utente ha più indirizzi (`user_emails`). Solo quelli **confermati** attribuiscono commit.
- Conferma, in assenza di SMTP: automatica se l'indirizzo coincide con il claim `email` di
  un'identità OIDC collegata con `email_verified = true`; oppure dall'amministratore in Admin →
  Users; oppure automatica per tutti se `identity.auto_confirm_emails = true` (default `false`).
- La migrazione porta `public_email` in `user_emails`, confermata solo per gli amministratori o se un
  provider OIDC l'ha verificata: nella 1.0 era un testo libero.
- Un indirizzo è di chi lo conferma, non di chi lo inserisce per primo: la conferma elimina le
  richieste non confermate degli altri utenti.
- L'utente sceglie l'indirizzo per i commit web tra i confermati o l'indirizzo noreply; il default
  resta il comportamento attuale.
- `GET, POST /user/emails`, `DELETE /user/emails/:id`; pagina User settings → Emails.
- La ricerca utente per email di C07 passa a `user_emails` più l'indirizzo noreply.

### E2.2 Avatar ovunque

Regola: ogni punto dell'interfaccia che nomina un utente usa `UserLink` o `GlAvatar` con
`entity-id`. Superfici da coprire oltre a C07: lista e dettaglio pipeline (chi l'ha avviata), job,
todo, risultati di ricerca, completamento `@`, membri, board, release, tag annotati, intestazione
dei file (ultimo commit), elenco branch. Un autore senza utente gitrs ha le iniziali del nome e un
colore derivato dall'email.

### E2.3 Commit firmati

- Chiavi nel profilo: SSH (`usage_type = signing`; `auth` e `auth_and_signing` rispondono 400) e
  GPG. `GET, POST /user/keys`, `GET, DELETE /user/keys/:id`, idem `/user/gpg_keys`,
  `GET /users/:id/keys`, `GET /users/:id/gpg_keys`.
- Verifica nel processo, in `spawn_blocking`: l'header `gpgsig` del commit, il resto come payload.
  SSHSIG con `ssh-key` (namespace `git`), OpenPGP con `pgp`. La chiave si cerca per fingerprint
  (SSH) o per id della chiave emittente, sottochiavi incluse (GPG). Una chiave pubblica può essere
  registrata da più utenti (non prova nulla): vale quella di chi ha l'email del committer.
- `GET P/repository/commits/:sha/signature` con `verification_status`:

  | Stato | Condizione |
  |---|---|
  | `verified` | Firma valida, chiave di un utente, email del committer tra le sue confermate (per GPG anche tra gli UID della chiave) |
  | `same_user_different_email` | Firma valida, chiave dell'utente, email del committer non sua |
  | `other_user` | Firma valida, email del committer confermata da un altro utente |
  | `unknown_key` | Nessuna chiave nota corrisponde |
  | `unverified` | Firma non valida o non leggibile |

- L'esito è memorizzato in `commit_signatures` al primo calcolo e scartato quando l'utente
  aggiunge, rimuove o lascia scadere una chiave, o cambia le proprie email.
- Interfaccia: badge "Verified" / "Unverified" in liste e dettaglio commit, con popover (tipo,
  fingerprint, utente). I commit creati da gitrs via web non sono firmati e non hanno badge.

### E2.4 Profilo e stato

- Stato: emoji, messaggio (100 caratteri), "Busy", scadenza. `GET, PUT, PATCH /user/status`,
  `GET /users/:id/status`. Visibile accanto al nome nei commenti, nel popover utente e, come
  "(Busy)", nei selettori di assegnatario e revisore.
- Profilo: località, organizzazione, ruolo, sito, pronomi.
- Pagina utente: stato e dati, progetti personali, progetti di cui è membro, issue e MR create di
  recente, chiavi pubbliche. Niente calendario dei contributi (§2.2).

## 8. Fase 3 — Merge request (1.3)

### E3.1 Suggerimenti

- Blocco ```` ```suggestion:-N+M ```` in un commento inline sul lato nuovo del diff. Le note
  espongono `suggestions[]` (oggi sempre vuoto).
- `PUT /suggestions/:id/apply` e `PUT /suggestions/batch_apply`: un commit sul branch sorgente,
  autore chi applica, trailer `Co-authored-by` per chi ha suggerito, messaggio modificabile
  (`commit_message`). Usa lo stesso percorso di scrittura dell'editor web.
- Applicabile se: MR aperta, il contenuto originale coincide ancora con il file alla testa del
  sorgente, chi applica può fare push sul branch sorgente. Dopo l'applicazione il suggerimento è
  marcato `applied` e la discussione risolta.

### E3.2 Review in bozza

- "Start a review" salva i commenti come bozze visibili solo all'autore
  (`P/merge_requests/:iid/draft_notes`, `…/:id/publish`, `…/bulk_publish`).
- "Submit review": pubblica tutte le bozze, aggiunge un riepilogo facoltativo e un esito tra
  commento, approvazione e richiesta di modifiche.
- Lo stato di ogni revisore (`unreviewed`, `review_started`, `reviewed`, `requested_changes`,
  `approved`) è in `GET P/merge_requests/:iid/reviewers` e accanto all'avatar. "Re-request review"
  lo riporta a `unreviewed` e ricrea il todo. La richiesta di modifiche è un'informazione nel
  widget, non blocca il merge.
- File segnati "Viewed" nella scheda Changes, compressi e contati ("3 of 12 files viewed").

### E3.3 Conflitti, rebase, cherry-pick, revert

- **Conflitti in UI.** Per ogni file in conflitto: modalità interattiva (per blocco, "Use ours" /
  "Use theirs") e modalità editor. Il risultato è un commit di merge del target nel sorgente, sul
  branch sorgente. Disponibile se i file in conflitto sono al più 20, testo UTF-8 fino a 200 KB
  l'uno, senza conflitti di rinomina o cancellazione; altrimenti la pagina mostra i comandi per
  risolvere in locale. La richiesta porta gli SHA di sorgente e target visti dall'utente: se sono
  cambiati risponde 409.
- **Rebase.** `PUT P/merge_requests/:iid/rebase` risponde 202 e accoda il lavoro; la MR espone
  `rebase_in_progress` e `merge_error`. Ogni commit del sorgente viene riapplicato sul target
  conservando l'autore; al primo conflitto il rebase si annulla senza toccare il branch.
  L'aggiornamento del branch è un compare-and-swap e rispetta la regola di force push dei branch
  protetti. Pulsante "Rebase" nel widget quando il sorgente è indietro. Nuovo metodo di merge di
  progetto `rebase_merge` (merge commit solo se il sorgente è aggiornato).
- **Cherry-pick e revert.** `POST P/repository/commits/:sha/cherry_pick` e `…/revert` (`branch`,
  `dry_run`, `message`). Pulsanti sulla pagina del commit e sulla MR unita, con scelta del branch e
  opzione "Start a new merge request". Conflitto → 400 con `error_code: conflict`; nessuna modifica
  → `error_code: empty`.

### E3.4 Auto-merge, pipeline di MR, regole

- **Auto-merge.** `PUT …/merge` con `auto_merge=true` (alias `merge_when_pipeline_succeeds`)
  mentre la pipeline di testa è in corso: la MR si unisce da sola al successo, a nome di chi l'ha
  chiesto, ricontrollando permessi e condizioni. Pipeline fallita, nuovo push sul sorgente, cambio
  del branch di destinazione o chiusura → annullato, con nota di sistema. `POST …/cancel_merge_when_pipeline_succeeds`.
- **Pipeline di MR.** Sorgente `merge_request_event` sul ref `refs/merge-requests/<iid>/head`,
  creata all'apertura e a ogni push se almeno un job la accetta nelle `rules`. Variabili
  `CI_MERGE_REQUEST_IID`, `_SOURCE_BRANCH_NAME`, `_TARGET_BRANCH_NAME`, `_TITLE`, `_PROJECT_ID`,
  `_DIFF_BASE_SHA`. `POST P/merge_requests/:iid/pipelines` la avvia a mano. Evitare il doppione
  con la pipeline di branch è compito di `workflow:rules`, come in GitLab.
- **Regole di approvazione.** `P/approval_rules`: nome, approvazioni richieste, utenti idonei (dalla
  fase 6 anche gruppi), branch protetti a cui si applica. `approvals_before_merge` esistente
  diventa una regola `any_approver`. `GET P/merge_requests/:iid/approval_state` mostra lo stato
  regola per regola. Impostazioni di progetto `merge_requests_author_approval` (default `false`) e
  `reset_approvals_on_push` (default `true`, anche alla riapertura se il sorgente è avanzato).
  CODEOWNERS ha al più 20.000 voci, con pattern fino a 1 KiB: oltre, la MR non si unisce.
  Un'approvazione conta finché chi l'ha data potrebbe ancora darla. I membri di un gruppo privato
  sono mostrati solo a chi vede il gruppo.
- **CODEOWNERS.** Primo file trovato tra `CODEOWNERS`, `docs/CODEOWNERS`, `.gitlab/CODEOWNERS` sul
  branch target, fino a 1 MiB. Sintassi: `pattern @utente email`, sezioni `[Nome]`, sezioni
  facoltative `^[Nome]`, numero di approvazioni `[Nome][2]`; in una sezione vince l'ultimo pattern
  che corrisponde. Pattern: `/` iniziale ancora alla radice, `/` finale copre tutto il contenuto,
  senza `/` corrisponde al nome a qualsiasi profondità, `**` ammesso. La MR mostra una regola
  `code_owner` per sezione con i file che l'hanno attivata. Se il branch protetto ha
  `code_owner_approval_required`, ogni sezione non facoltativa deve essere approvata da un suo
  proprietario. La vista di un file mostra i suoi code owner.

## 9. Fase 4 — Codice (1.4)

### E4.1 Ricerca nel codice

- `GET P/search?scope=blobs` e `scope=commits`, più gli scope `issues` e `merge_requests` già
  presenti a livello d'istanza. `ref` facoltativo (default: branch di default).
- `blobs`: sottostringa letterale, senza distinzione di maiuscole, con filtri `filename:`, `path:`,
  `extension:`. Esegue `git grep -n -I -i -F` sul ref, in streaming, dentro il semaforo dei
  processi git. Limiti: termine di almeno 2 caratteri, 10 secondi, 1.000 risultati, righe troncate a
  2.000 caratteri; a pagina piena il processo viene terminato.
- `commits`: `git log -i -F --grep`; un termine esadecimale di almeno 7 caratteri viene provato
  anche come SHA.
- La ricerca d'istanza non offre il codice (come GitLab senza ricerca avanzata): la scheda Code
  compare quando è scelto un progetto. Nei risultati le corrispondenze sono evidenziate e ogni riga
  porta al file sulla riga.

### E4.2 Albero, grafo, contributori

- **Ultimo commit per voce** nella vista albero (toglie l'esclusione di `SPEC.md` §2.2), caricato
  dopo l'elenco: un solo `git log --name-only` in streaming, terminato quando tutte le voci hanno
  un commit, dopo 5.000 commit o 2 secondi. Le voci non risolte restano vuote. Nessuna cache.
- **Grafo** a `/-/network/<ref>`: 300 commit per pagina di tutti i branch e tag, con genitori e
  ref. Le corsie sono calcolate nel browser, disegno SVG.
- **Contributori** a `/-/graphs/<ref>`: `GET P/repository/contributors` (commit, aggiunte,
  rimozioni per autore, un passaggio di `git log --numstat`, 20 secondi; oltre, 503). Tabella con
  barre. Gli autori sono collegati agli utenti come in E2.1.

### E4.3 Fork

- `POST P/fork`, `GET P/forks`, `DELETE P/fork`. Copia con `git clone --bare` in un lavoro in coda;
  `import_status` segue l'avanzamento. Visibilità non superiore all'origine; serve leggere il
  codice dell'origine. Fino alla fase 6 la destinazione è il proprio namespace.
- **MR tra progetti**: `POST P/merge_requests` sul fork con `target_project_id`. A ogni push sul
  branch sorgente il target recupera i commit in `refs/merge-requests/<iid>/head`; il merge avviene
  nel repository target con le sue regole.
- `allow_collaboration`: chi può unire nel target può scrivere sul branch sorgente del fork
  (rebase, suggerimenti, risoluzione conflitti).
- Le pipeline di una MR da fork girano nel fork. Quelle che altri fanno partire dalla MR (a mano, con
  un rebase, risolvendo conflitti o applicando suggerimenti) girano come autore della MR. Se il fork
  viene eliminato la MR resta aperta e unibile dal ref salvato, senza più aggiornamenti.
- Interfaccia: pulsante Fork con conteggio, "Forked from …" sotto il titolo, scelta del progetto
  target nel form della MR.

### E4.4 Git LFS

- API batch (`POST /<path>.git/info/lfs/objects/batch`), trasferimento `basic`, verifica dopo il
  caricamento. Autenticazione come per git (token personale, token di job).
- Un oggetto già presente in un altro progetto si collega senza ricaricarlo solo se chi fa push può
  leggere quel progetto; altrimenti va caricato, che ne prova il possesso.
- Oggetti in `/data/lfs/`, indirizzati per SHA-256 e condivisi tra progetti (un fork non duplica).
  Caricamento in streaming con verifica dell'hash; limite `limits.max_lfs_object_size`.
- Un puntatore LFS nel browser dei file mostra dimensione e download del contenuto reale. Gli
  archivi contengono i puntatori. Le statistiche di spazio includono LFS.
- Un oggetto viene eliminato quando nessun progetto lo referenzia più (eliminazione del progetto).
- L'API dei lock risponde 404.

### E4.5 Mirror

- **Push**: `P/remote_mirrors` (URL HTTPS con credenziali, `enabled`, `only_protected_branches`,
  `keep_divergent_refs`), `POST …/:id/sync`. Parte dopo ogni push, al più una volta ogni 5 minuti.
- **Pull**: `GET, PUT, POST P/mirror/pull`; aggiornamento ogni `mirrors.min_interval` e a
  richiesta; `mirror_trigger_builds` decide se creare pipeline.
- Le credenziali sono cifrate a riposo e passate a git per ambiente, mai in argomenti. Solo HTTPS.
  L'host viene risolto e controllato da gitrs e fissato con `http.curloptResolve`. Timeout 10
  minuti. I mirror usano la coda sequenziale: mentre uno gira, webhook e altri lavori attendono.
- Un mirror agisce a nome del Maintainer che lo ha salvato per ultimo: se perde il ruolo o è bloccato,
  il mirror si disattiva finché un altro Maintainer non lo salva.
- Stato, ultimo errore e ultima esecuzione in Settings → Repository.

## 10. Fase 5 — CI/CD (1.5)

### E5.1 Pipeline pianificate

`P/pipeline_schedules` con variabili, `play`, `take_ownership`. Espressione cron a 5 campi
(`croner`) e `cron_timezone` IANA (`chrono-tz`). La pipeline nasce con sorgente `schedule` a nome
del proprietario, che deve poter avviare pipeline su quel ref; se non può la pianificazione si
disattiva. Pagina `/-/pipeline_schedules`.

### E5.2 Report dei test e artefatti

- `artifacts:reports:junit`: il runner carica il file come artefatto `junit` (gzip). `job_artifacts`
  passa da un artefatto per job a uno per (job, tipo). I conteggi sono calcolati in streaming al
  caricamento (`quick-xml`); il dettaglio si rilegge a richiesta. Limiti: `limits.max_junit_size`,
  100.000 casi per pipeline, 1.000 elementi annidati.
- `GET P/pipelines/:id/test_report` e `…/test_report_summary`; scheda Tests nella pipeline; nel
  widget della MR i test che falliscono nella pipeline di testa e non in quella del target.
- `coverage: '/regex/'`: l'ultima corrispondenza nel log dà la copertura del job, mostrata in job,
  pipeline e MR.
- **Browser artefatti**: `GET P/jobs/:job_id/artifacts/tree`, `…/artifacts/*artifact_path`,
  `GET P/jobs/artifacts/:ref_name/download`, `…/raw/*artifact_path`. L'indice dello zip è letto con
  `zip` in `spawn_blocking` (al più 100.000 file). I file sono sempre serviti come allegato con `nosniff`: un artefatto
  HTML non viene mai eseguito nell'origine di gitrs.

### E5.3 Environment e deploy

- Keyword `environment`: `name` (con variabili), `url`, `action` (`start`, `stop`), `on_stop`,
  `auto_stop_in`, `deployment_tier`.
- Un job con `environment` crea un deployment che ne segue lo stato. `P/environments`,
  `POST …/:id/stop`, `P/deployments`.
- Stop: esegue il job `on_stop` se esiste, altrimenti segna l'ambiente fermo. Eliminare un branch
  ferma gli ambienti nati da quel branch. `auto_stop_in` accoda lo stop. Il job gira solo se il suo
  utente può ancora avviarlo; altrimenti l'ambiente è solo segnato fermo.
- Variabili `CI_ENVIRONMENT_NAME`, `_SLUG`, `_URL`. Evento webhook `deployment`.
- Pagina `/-/environments` con ultimo deploy, "Open", "Stop", storico e "Re-deploy"; la MR mostra
  dove è stata pubblicata.

### E5.4 YAML esteso

| Keyword | Supporto |
|---|---|
| `parallel: N`, `parallel:matrix` | Fino a 200 job per job e 2.000 in tutto; `CI_NODE_INDEX`, `CI_NODE_TOTAL` |
| `needs`, `dependencies` | Fino a 200 voci per job |
| `rules:changes` (`paths`, `compare_to`), `rules:exists`, `rules:variables`, `rules:allow_failure` | `changes` confronta il push, o la base della MR nelle pipeline di MR; su un branch nuovo vale vero. `exists` controlla al più 10.000 path |
| `trigger` | Verso un altro progetto (`project`, `branch`) e pipeline figlie (`include` locale, da artefatto, da progetto), `strategy: depend`, `forward`. Chi ha avviato la pipeline deve poterla avviare a valle. Figlie fino a 2 livelli. `GET P/pipelines/:id/bridges` |
| `include` | Più `project` + `file` + `ref` (serve Reporter su quel progetto) e `remote` (solo HTTPS, 1 MiB, 10 s, regole di rete della §3). Al più 50 inclusioni, 10 livelli |
| `!reference [job, chiave]` | Risolto dopo le inclusioni, fino a 10 livelli. Ogni altro tag resta un errore |

Variabili predefinite aggiunte (oggi ne esistono 17): `CI_COMMIT_REF_SLUG`, `CI_COMMIT_SHORT_SHA`,
`CI_COMMIT_BEFORE_SHA`, `CI_COMMIT_TITLE`, `CI_COMMIT_MESSAGE`, `CI_PROJECT_NAME`,
`CI_PROJECT_NAMESPACE`, `CI_PIPELINE_IID`, `CI_PIPELINE_URL`, `CI_JOB_URL`, `CI_API_V4_URL`,
`CI_SERVER_HOST`. La pagina della pipeline mostra le pipeline a valle collegate. Una keyword non
supportata continua a far fallire la creazione con un errore che la nomina.

### E5.5 Runner di progetto

Tipo `project_type` accanto a `instance_type`. Un Maintainer crea un runner per il progetto
(`POST /user/runners` con `runner_type=project_type`), lo abilita su altri suoi progetti
(`POST P/runners`) o lo toglie (`DELETE P/runners/:id`). Impostazione di progetto
`shared_runners_enabled`. Pagina Settings → CI/CD → Runners.

## 11. Fase 6 — Piattaforma (2.0)

### E6.1 Gruppi e sottogruppi

- Tabella `namespaces` (utente o gruppo, genitore); `projects.namespace_id` sostituisce
  `owner_id`. Fino a 8 livelli. I nomi riservati valgono anche per i gruppi; si aggiunge `v2`.
- URL `/<gruppo>/<sottogruppo>/<progetto>/-/…` e `…/<progetto>.git`. Per i path senza `/-/` la SPA
  chiede al server che cosa sia il path (Appendice B).
- Il ruolo effettivo su un progetto è il massimo tra quello diretto e quelli sui gruppi antenati.
  La visibilità di un figlio non supera quella del genitore.
- Di gruppo: membri, label e milestone (usabili nei progetti sottostanti), variabili CI ereditate,
  runner `group_type`, liste aggregate di issue e MR, avatar.
- `P/transfer` sposta un progetto in un altro namespace. Spostare un gruppo non è previsto.
- `@gruppo` in CODEOWNERS e nelle regole di approvazione indica i membri diretti Developer o
  superiori. Nei commenti `@gruppo` è un link e non genera todo.
- Creazione di gruppi di primo livello secondo `groups.creation` (`users` o `admins`).
- API: `/groups`, `/groups/:id` con `subgroups`, `projects`, `members`, `labels`, `milestones`,
  `issues`, `merge_requests`, `variables`, `runners`. `namespaces` restituisce anche i gruppi.

### E6.2 Wiki

Repository `<project_id>.wiki.git`, clonabile via HTTPS come `<path>.wiki.git`. Pagine markdown a
qualsiasi profondità, `_sidebar`, cronologia e diff per pagina, allegati. `P/wikis`,
`P/wikis/:slug`, `P/wikis/attachments`; altri formati rispondono 400. Lettura: chi vede il
progetto; scrittura: Developer. Evento webhook `wiki_page`. Scope di ricerca `wiki_blobs`.

### E6.3 Snippet

Personali (`/snippets`) e di progetto (`P/snippets`), visibilità `private`, `internal`, `public`,
più file, evidenziazione, download raw, markdown reso. Nel database (§3): nessun clone.

### E6.4 Package registry

- File in `/data/packages/<project_id>/`, caricati e scaricati in streaming. Autenticazione con
  token personale (`api`, `read_api` in lettura) o token di job. Lettura: Reporter (chiunque sui
  progetti pubblici); pubblicazione: Developer. Limite `limits.max_package_size`. Una versione già
  pubblicata non si sovrascrive, tranne nei pacchetti generici.
- Formati, sotto `P/packages/<formato>/`:

  | Formato | Copertura |
  |---|---|
  | Generic | `PUT` e `GET …/generic/:name/:version/:file` |
  | npm | Pubblicazione, metadati, tarball, dist-tag; a livello di progetto e d'istanza (lo scope è il namespace radice) |
  | NuGet | Protocollo v3: indice dei servizi, push, metadati, download, ricerca |
  | Cargo | Registro sparse: `config.json`, indice, download, pubblicazione, yank |

- Pagina `/-/packages` con elenco, dettaglio, istruzioni d'uso ed eliminazione (`P/packages`,
  `…/package_files`).

### E6.5 Container registry

- OCI Distribution su `/v2/`, stesso host. Nome immagine `<host>/<path progetto>[/<nome>]`, fino a
  2 livelli in più.
- HTTP Basic: token personale con scope `read_registry` / `write_registry` (nuovi) o `api`; nei job
  `gitlab-ci-token` con il token di job. Variabili `CI_REGISTRY`, `CI_REGISTRY_IMAGE`,
  `CI_REGISTRY_USER`, `CI_REGISTRY_PASSWORD`.
- Blob indirizzati per digest in `/data/registry/`, condivisi tra repository. I caricamenti a pezzi
  vanno su file temporaneo; il digest si calcola rileggendo il file alla chiusura. Il montaggio tra
  repository ricade sul caricamento normale. Manifest OCI e Docker v2 schema 2; lo schema 1 è
  rifiutato.
- Pulizia: un lavoro in coda elimina i blob senza riferimenti da più di 24 ore.
- Pagina `/-/container_registry` con repository, tag, dimensioni, eliminazione
  (`P/registry/repositories`).

## 12. Dati e storage

Tabelle nuove, per fase:

| Fase | Tabelle e colonne |
|---|---|
| 0 | Nessuna tabella; `0006` contiene il recupero dei todo (C02) |
| 1 | `award_emoji` · `description_versions` · `issue_links` · `boards`, `board_lists` · `issues.relative_position` · `todos.snoozed_until` · `mr_reviewers.state` |
| 2 | `user_emails`, `users.commit_email_id` · `user_ssh_keys`, `user_gpg_keys`, `gpg_key_ids` · `commit_signatures` · `users.status_*`, campi profilo |
| 3 | `suggestions` · `draft_notes` · `approval_rules` con utenti, gruppi e branch · `merge_requests.{merge_user_id, merge_params, rebase_in_progress, merge_error, source_project_id, allow_collaboration}` · `protected_branches.code_owner_approval_required` · `projects.{merge_requests_author_approval, reset_approvals_on_push}` |
| 4 | `projects.{forked_from_id, import_status, lfs_enabled}` · `lfs_objects`, `lfs_objects_projects` · `remote_mirrors`, `projects.pull_mirror_*` |
| 5 | `pipeline_schedules`, `pipeline_schedule_variables` · `job_artifacts` ricostruita con `file_type`, `file_format` · `job_test_summaries`, `jobs.coverage` · `environments`, `deployments` · `pipelines.{source, parent_pipeline_id}`, `jobs.downstream_pipeline_id` · `runners.runner_type`, `runner_projects`, `projects.shared_runners_enabled` |
| 6 | `namespaces`, `group_members`, `projects.namespace_id` · label, milestone, variabili e runner con `group_id` · `snippets`, `snippet_files` · `packages`, `package_files` · `registry_repositories`, `registry_manifests`, `registry_tags`, `registry_blobs` |

Percorsi nuovi sotto `/data`: `lfs/<aa>/<bb>/<oid>` · `repos/<project_id>.wiki.git` ·
`artifacts/<project_id>/<job_id>.junit.xml.gz` · `packages/<project_id>/…` ·
`registry/{blobs,uploads}/…`. Il backup resta quello di `SPEC.md` §6: copia del database più copia
a caldo di `/data`.

I segreti nuovi reversibili (credenziali dei mirror, variabili di gruppo e di pianificazione) sono
cifrati a riposo come gli esistenti.

## 13. Configurazione

| Chiave | Default | Fase | Significato |
|---|---|---|---|
| `identity.auto_confirm_emails` | `false` | 2 | Conferma automatica delle email di commit |
| `search.code_timeout` | `10s` | 4 | Durata massima di una ricerca nel codice |
| `lfs.enabled` | `true` | 4 | Git LFS |
| `limits.max_lfs_object_size` | `2GiB` | 4 | Oggetto LFS |
| `mirrors.min_interval` | `30m` | 4 | Intervallo dei mirror pull |
| `outbound.allow_local_network` | `false` | 4 | Mirror e `include:remote` verso reti private |
| `limits.max_junit_size` | `10MiB` | 5 | Report JUnit compresso |
| `groups.creation` | `users` | 6 | Chi crea gruppi di primo livello (`users`, `admins`) |
| `packages.enabled`, `registry.enabled` | `true` | 6 | Package e container registry |
| `limits.max_package_size` | `512MiB` | 6 | File di pacchetto |
| `limits.max_registry_blob_size` | `2GiB` | 6 | Layer di immagine |
| `limits.max_registry_project_size` | `50GiB` | 6 | Immagini di un progetto |

Il reverse proxy deve accettare corpi di queste dimensioni sui path LFS, packages e `/v2/`.

## 14. Dipendenze

Versioni e licenze lette da crates.io il 2026-12-10.

| Fase | Crate | Versione | Licenza | Uso |
|---|---|---|---|---|
| 1 | `comrak`, feature `shortcodes` (porta `emojis`) | 1.2.0, già presente | BSD-2-Clause | Emoji |
| 2 | `ssh-key` | 0.7.0 | Apache-2.0 OR MIT | Firme SSH |
| 2 | `pgp` | 0.22.0 | MIT OR Apache-2.0 | Firme OpenPGP |
| 5 | `croner` | 5.0.1 | MIT | Espressioni cron |
| 5 | `chrono-tz` | 0.10.4 | MIT OR Apache-2.0 | Fusi orari delle pianificazioni |
| 5 | `quick-xml` | 0.42.0 | MIT | JUnit |
| 5 | `zip` | 9.9.0 | MIT | Indice degli artefatti |

Nessuna dipendenza npm nuova. L'immagine non acquisisce binari nuovi: resta il solo `git`.

## 15. Criteri di accettazione

Si aggiungono a quelli di `SPEC.md` §16, che devono restare verdi a ogni fase.

**Fase 0**

1. Un utente si assegna una issue: il contatore in testata sale di uno e la issue compare nella
   To-Do List. Dopo la migrazione compaiono anche le issue aperte già assegnate.
2. Tolto un membro da un progetto privato, il suo contatore coincide con le righe della lista.
3. Dal selettore di una issue si crea una label nuova e risulta applicata senza lasciare la pagina.
4. Cronologia, dettaglio commit e blame mostrano l'avatar per un commit fatto dall'editor web e le
   iniziali per un autore sconosciuto.
5. Per ciascuno dei difetti C01–C29 esiste un test che fallisce prima della correzione e passa dopo.

**Fase 1**

6. Applicare `prio::alta` a una issue con `prio::bassa` lascia solo la prima, con una nota di sistema.
7. Un commento che contiene solo `/label ~bug` e `/assign me` risponde 202, non crea note, applica
   entrambe le modifiche.
8. Trascinare un'immagine nell'editor la inserisce nel testo; incollarla dagli appunti fa lo stesso.
9. Una card spostata tra due liste label cambia le label della issue; spostata su Closed la chiude;
   l'ordine resta dopo il ricaricamento. Lo stesso risultato si ottiene da tastiera.
10. `glab issue list` con `--not-label` e `--milestone` restituisce gli stessi elementi della UI.
11. Un todo posticipato di un'ora sparisce dalla lista e dal contatore e ricompare alla scadenza.
12. Una pipeline di MR fallita crea un todo `build_failed` per l'autore.

**Fase 2**

13. Un commit con un'email confermata mostra avatar e link al profilo; con un'email non confermata no.
14. Un commit firmato con una chiave SSH caricata risulta `verified`; lo stesso commit, dopo la
    rimozione della chiave, `unknown_key`. Idem con una chiave GPG.
15. Una firma valida di un altro utente sulla stessa email non risulta mai `verified`.

**Fase 3**

16. Un suggerimento applicato crea un commit sul sorgente con il trailer `Co-authored-by` e risolve
    la discussione; dopo un push che cambia quelle righe non è più applicabile.
17. Le bozze di review non sono visibili ad altri utenti né nell'API prima dell'invio.
18. Un conflitto di contenuto si risolve dalla UI e la MR diventa unibile; con 21 file in conflitto
    la pagina mostra i comandi locali.
19. Il rebase di una MR con 3 commit conserva i 3 autori; con un conflitto lascia il branch intatto
    e valorizza `merge_error`.
20. Con l'auto-merge attivo la MR si unisce al successo della pipeline e viene annullata da un nuovo
    push.
21. Con `code_owner_approval_required`, una MR che tocca un file con proprietario non si unisce
    finché un proprietario non approva.

**Fase 4**

22. La ricerca di una stringa in un repository da 1 GB risponde o scade entro `search.code_timeout`
    senza far crescere l'RSS di gitrs di più di 16 MB.
23. La vista albero di una directory con 100 voci mostra l'ultimo commit di ciascuna.
24. Una MR da fork si apre, si aggiorna a un nuovo push sul fork e si unisce nel target.
25. `git lfs push` e `git lfs pull` funzionano con `git-lfs` di serie e un token personale, senza
    configurazione aggiuntiva; un oggetto con hash sbagliato è rifiutato.
26. Un mirror push verso un indirizzo di loopback è rifiutato; le credenziali non compaiono
    nell'elenco dei processi né nei log.

**Fase 5**

27. Una pianificazione `*/5 * * * *` crea una pipeline entro un minuto dall'orario, nel fuso scelto.
28. Con `gitlab-runner` 19.6.x un job con `artifacts:reports:junit` popola la scheda Tests; un test
    che fallisce solo nella MR compare nel widget.
29. Un file HTML scaricato dal browser artefatti arriva con `Content-Disposition: attachment`.
30. Un job con `environment` e `on_stop` crea l'ambiente; "Stop" esegue il job di stop.
31. `parallel:matrix` 2×2 crea 4 job; `rules:changes` salta un job se i path non sono toccati;
    `trigger` con `strategy: depend` propaga il fallimento della pipeline figlia.
32. Un runner di progetto non riceve job di altri progetti.

**Fase 6**

33. Tutti gli URL `/utente/progetto/…` e i remote git esistenti funzionano dopo la migrazione.
34. Un Developer di un gruppo ha ruolo Developer nei progetti dei sottogruppi; `glab` elenca i
    progetti del gruppo.
35. Una pagina wiki creata dalla UI è presente nel clone di `<path>.wiki.git` e viceversa.
36. `npm publish` e `npm install`, `cargo publish` e `cargo add`, `dotnet nuget push` e
    `dotnet restore`, `curl` su un pacchetto generico funzionano con client di serie.
37. `docker push`, `docker pull` e `podman pull` funzionano con un token; in un job funzionano con
    `CI_REGISTRY_USER` e `CI_REGISTRY_PASSWORD`. Un blob non referenziato sparisce dopo la pulizia.

**Sempre**

38. Ogni endpoint dell'Appendice A risponde secondo l'OpenAPI o la documentazione di GitLab 19.6
    per i campi implementati.
39. RSS a riposo < 64 MB dopo ogni fase, con il carico del criterio 1 di `SPEC.md` §16.
40. `cargo-deny` e il controllo delle licenze npm passano.
41. L'immagine distribuisce git ≥ 2.40 e i criteri 18 e 19 passano con quel binario.

## 16. Verifiche eseguite

Il 2026-12-10, sul codice di gitrs 1.0.2 e con git 2.53.0.

| Cosa | Come | Esito |
|---|---|---|
| Causa di C01, C03, C07, C11, C17, C18 | Lettura diretta del codice ai riferimenti indicati | Confermate |
| Altri difetti della §5 | Revisione statica dell'area issue (frontend e `src/api/issues.rs`, `notes.rs`) | Percorsi letti per intero; nessuno riprodotto in esecuzione, C09, C12 (doppio invio), C21, C26 dipendono da tempi o resa grafica |
| Conflitti senza working copy | `merge-tree --write-tree` su un conflitto, poi `read-tree`, `update-index --cacheinfo`, `write-tree` con `GIT_INDEX_FILE` in un repository bare | Uscita 1 con albero che contiene i marcatori; albero risolto scritto |
| Cherry-pick, revert, rebase | `merge-tree --write-tree --merge-base=<genitore>` | Uscita 0, albero corretto |
| `git replay` | Eseguito in un repository bare | Non stampa comandi: scartato |
| Ricerca nel codice | `git grep -n -I -F -i --max-count` su un ref in un repository bare | Uscita 0 con risultati, 1 senza |
| Ultimo commit per voce, grafo, contributori, ricerca commit | `git log --name-only`, `--format='%H %P' --date-order`, `git shortlog -sne`, `git log -i -F --grep` | Formati utilizzabili |
| Host fissato per i mirror | `git help -c` | `http.curloptResolve` presente |
| Librerie della §14 | Registro crates.io | Come in tabella; `sequoia-openpgp` è LGPL-2.0-or-later |
| Emoji in `comrak` | `Cargo.toml` di `comrak` 1.2.0 | Feature `shortcodes` presente |
| `!reference` | Sorgente e README di `serde-saphyr` 2.2.0 | Il wrapper `Tagged<T>` espone il tag; oggi il parser gira con `reject_unsupported_tags` |
| Endpoint dell'Appendice A | Confronto con `openapi_v2.yaml` di GitLab (ramo `master`) | Presenti tutti quelli non marcati con † |

Non verificato: gli endpoint marcati † non compaiono in quell'OpenAPI e sono presi dalla
documentazione dell'API di GitLab, a memoria; il comportamento di `merge-tree --merge-base` su git
2.40 (provato solo su 2.53); i protocolli npm, NuGet, Cargo, OCI e LFS contro client reali; la
licenza di `emojis`. Tutti sono coperti dai criteri 25, 36, 37, 38, 40 e 41.

## Appendice A. Endpoint dell'API v4 aggiunti

Path relativi a `/api/v4`; `P` = `/projects/:id`, `MR` = `P/merge_requests/:iid`. † = non presente
nell'OpenAPI pubblicato.

| Fase | Endpoint |
|---|---|
| 1 | `GET, POST P/issues/:iid/award_emoji` · `GET, DELETE …/award_emoji/:award_id` · idem su `…/notes/:note_id/award_emoji`, su `MR` e sulle sue note · `GET, POST P/issues/:iid/discussions` † · `POST …/discussions/:id/notes` † · `GET, POST P/issues/:iid/links` · `GET, DELETE …/links/:issue_link_id` · `GET P/issues/:iid/related_merge_requests` · `GET P/issues/:iid/closed_by` · `PUT P/issues/:iid/reorder` · `GET P/issues_statistics` · `GET /issues_statistics` · `GET P/templates/:type` · `GET P/templates/:type/:name` · `GET, POST P/boards` † · `GET, PUT, DELETE P/boards/:board_id` † · `GET, POST …/lists` † · `GET, PUT, DELETE …/lists/:list_id` † · `POST P/issues/:iid/todo` † · `POST MR/todo` † · `GET P/milestones/:id/issues` † · `GET P/milestones/:id/merge_requests` † |
| 2 | `GET, POST /user/emails` † · `DELETE /user/emails/:id` † · `GET, POST /user/keys` † · `GET, DELETE /user/keys/:id` † · `GET, POST /user/gpg_keys` † · `GET, DELETE /user/gpg_keys/:id` † · `GET /users/:id/keys` † · `GET /users/:id/gpg_keys` † · `GET, PUT, PATCH /user/status` † · `GET /users/:id/status` † · `GET P/repository/commits/:sha/signature` |
| 3 | `PUT /suggestions/:id/apply` · `PUT /suggestions/batch_apply` · `GET, POST MR/draft_notes` · `GET, PUT, DELETE MR/draft_notes/:id` · `PUT …/:id/publish` · `POST MR/draft_notes/bulk_publish` · `GET MR/reviewers` · `PUT MR/rebase` · `POST MR/cancel_merge_when_pipeline_succeeds` · `POST MR/pipelines` · `GET MR/approval_state` · `GET, POST P/approval_rules` † · `GET, PUT, DELETE P/approval_rules/:id` † · `PATCH P/protected_branches/:name` · `POST P/repository/commits/:sha/cherry_pick` · `POST …/revert` |
| 4 | `GET P/search` † · `GET P/repository/contributors` · `POST, DELETE P/fork` · `GET P/forks` · `GET, POST P/remote_mirrors` · `GET, PUT, DELETE P/remote_mirrors/:id` · `POST …/:id/sync` · `GET, PUT, POST P/mirror/pull` † |
| 5 | `GET, POST P/pipeline_schedules` · `GET, PUT, DELETE …/:id` · `GET …/:id/pipelines` · `POST …/:id/play` · `POST …/:id/take_ownership` · `POST …/:id/variables` · `GET, PUT, DELETE …/:id/variables/:key` · `GET P/pipelines/:id/test_report` · `GET …/test_report_summary` · `GET P/pipelines/:id/bridges` · `GET P/jobs/:job_id/artifacts/tree` · `GET P/jobs/:job_id/artifacts/*artifact_path` · `GET P/jobs/artifacts/:ref_name/download` · `GET …/raw/*artifact_path` · `GET, POST P/environments` · `GET, PUT, DELETE P/environments/:id` · `POST …/:id/stop` · `GET P/deployments` · `GET P/deployments/:id` · `GET, POST P/runners` · `DELETE P/runners/:runner_id` |
| 6 | `GET, POST /groups` · `GET, PUT, DELETE /groups/:id` · `GET /groups/:id/subgroups`, `/projects`, `/issues`, `/merge_requests`, `/runners` · `GET, POST /groups/:id/members`, `/variables` · `GET, POST /groups/:id/labels` †, `/milestones` † · `PUT P/transfer` · `GET, POST P/wikis` · `GET, PUT, DELETE P/wikis/:slug` · `POST P/wikis/attachments` · `GET, POST /snippets` · `GET, PUT, DELETE /snippets/:id` · `GET /snippets/:id/raw` · `GET /snippets/public` · idem `P/snippets` · `GET P/packages` · `GET, DELETE P/packages/:id` · `GET P/packages/:id/package_files` · `DELETE …/package_files/:file_id` · `PUT, GET P/packages/generic/:name/:version/:file` · `P/packages/npm/…` e `/packages/npm/…` · `P/packages/nuget/…` · `GET P/packages/cargo/config.json`, indice, `…/:name/:version/download` · `PUT P/packages/cargo/api/v1/crates/new` † · `GET P/registry/repositories` · `DELETE …/:repository_id` · `GET, DELETE …/:repository_id/tags/:tag_name` |

Fuori da `/api/v4`, protocolli di terzi: `/<path>.git/info/lfs/…` (Git LFS), `/v2/…` (OCI
Distribution), `/<path>.wiki.git/…` (git smart HTTP).

## Appendice B. Endpoint interni aggiunti

Sotto `/-/`, usati solo dal frontend; non sono un'API pubblica.

| Fase | Endpoint | Uso |
|---|---|---|
| 1 | `GET /-/emojis` | Elenco per selettore e completamento |
| 1 | `GET /-/projects/:id/{issues,merge_requests}/:iid/description_versions` | Cronologia della descrizione |
| 1 | `POST /-/projects/:id/{issues,merge_requests}/:iid/toggle_task` | Inversione di una casella |
| 1 | `POST /-/todos/:id/snooze`, `/unsnooze`, `/restore` · `GET /-/todos/snoozed` | To-Do |
| 2 | `POST /-/admin/users/:id/emails/:email_id/confirm` | Conferma di un'email |
| 3 | `POST /-/projects/:id/merge_requests/:iid/review` | Invio della review con esito |
| 3 | `GET …/merge_requests/:iid/conflicts` · `POST …/conflicts/resolve` | Risoluzione conflitti |
| 4 | `GET /-/projects/:id/logs_tree` | Ultimo commit per voce |
| 4 | `GET /-/projects/:id/network` | Dati del grafo |
| 5 | `GET /-/projects/:id/merge_requests/:iid/test_reports` | Confronto dei test nel widget |
| 6 | `GET /-/namespaces/resolve` | Tipo di un path: utente, gruppo o progetto |
