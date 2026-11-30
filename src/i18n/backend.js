// Translation rules for messages produced by the Rust backend (download log,
// export results, provider errors). Applied in order by tBackend() in ./index.js.
// Exact strings live in the locale dictionary; these rules cover messages with
// dynamic parts. Unmatched text stays in English.

const it = [
  // marker used to open the Spotify token prompt: never show it
  [/\[spotify-token-expired\]\s*/g, ''],

  // download results
  [/^Synced lyrics downloaded from (.+?) \(title (\d+)%, duration (n\/a|\d+%)\)/, 'Testo sincronizzato scaricato da $1 (titolo $2%, durata $3)'],
  [/^Instrumental marker downloaded from (.+?) \(title (\d+)%, duration (n\/a|\d+%)\)/, 'Segnata come strumentale da $1 (titolo $2%, durata $3)'],
  [/^AI-synced with Whisper \((\d+)% words matched, plain lyrics from (.+?)\)/, 'Sincronizzato con Whisper ($1% di parole riconosciute, testo semplice da $2)'],
  [/^Plain lyrics downloaded from (.+)$/, 'Testo semplice scaricato da $1'],
  [/^Synced lyrics downloaded/, 'Testo sincronizzato scaricato'],
  [/^Plain lyrics downloaded/, 'Testo semplice scaricato'],
  [/^Marked track as instrumental/, 'Traccia segnata come strumentale'],
  [/^Synced lyrics saved from (.+)$/, 'Testo sincronizzato salvato da $1'],
  [/^Plain lyrics saved from (.+)$/, 'Testo semplice salvato da $1'],
  [/^Instrumental marker saved from (.+)$/, 'Segnata come strumentale da $1'],
  [/This track does not exist in LRCLIB database/, 'Questa traccia non esiste nel database di LRCLIB'],
  [/^(.+?) returned no lyrics for this track$/, '$1 non ha restituito testi per questa traccia'],

  // export outcomes appended to download messages ("; LRC export completed")
  [/; (TXT|LRC|Embedded) export completed/g, '; esportazione $1 completata'],
  [/; (TXT|LRC|Embedded) export skipped: /g, '; esportazione $1 saltata: '],
  [/; (TXT|LRC|Embedded) export failed: /g, '; esportazione $1 non riuscita: '],
  [/no plain lyrics available/g, 'nessun testo semplice disponibile'],
  [/no synced lyrics available/g, 'nessun testo sincronizzato disponibile'],
  [/unsupported audio format \(MP3\/FLAC only\)/g, 'formato audio non supportato (solo MP3/FLAC)'],
  [/experimental embedding disabled or unavailable/g, 'incorporamento sperimentale disattivato o non disponibile'],
  [/^saved (.+)$/, 'salvato $1'],

  // scan progress
  [/^Processing files: (\d+)/, 'Elaborazione file: $1'],

  // provider / HTTP errors
  [/: network error: /g, ': errore di rete: '],
  [/\(check the credentials in LRCGet\+\+ settings\)/g, '(controlla le credenziali nelle impostazioni di LRCGet++)'],
  [/\(rate limited, retry later\)/g, '(troppe richieste, riprova più tardi)'],
  [/\(not found\)/g, '(non trovato)'],
  [/Spotify: rate limited, retry in a minute/, 'Spotify: troppe richieste, riprova tra un minuto'],
  [/Your Spotify token has expired \(it lasts about an hour\): paste a new one/, 'Il token Spotify è scaduto (dura circa un\'ora): incollane uno nuovo'],
  [/Spotify rejected the token \(expired\): paste a new one/, 'Spotify ha rifiutato il token (scaduto): incollane uno nuovo'],
  [/Spotify refused the token \(403\): copy a fresh one from the web player/, 'Spotify ha rifiutato il token (403): copiane uno nuovo dal web player'],
  [/Spotify lyrics need a token from the web player \(about one hour validity\): paste it in LRCGet\+\+ settings/, 'I testi di Spotify richiedono un token del web player (valido circa un\'ora): incollalo nelle impostazioni di LRCGet++'],
  [/Spotify needs a token from the web player: paste it in LRCGet\+\+ settings/, 'Spotify richiede un token del web player: incollalo nelle impostazioni di LRCGet++'],
  [/This doesn't look like a Spotify token: copy the value after "Bearer " \(it starts with BQ\.\.\.\)/, 'Non sembra un token Spotify: copia il valore dopo "Bearer " (inizia con BQ...)'],
  [/Spotify developer app: session expired, log in again in LRCGet\+\+ settings/, 'App sviluppatore Spotify: sessione scaduta, accedi di nuovo nelle impostazioni di LRCGet++'],
  [/Spotify login timed out \(5 minutes\)/, 'Accesso a Spotify scaduto (5 minuti)'],
  [/TIDAL: not logged in — use "Log in to TIDAL" in LRCGet\+\+ settings/, 'TIDAL: accesso non effettuato — usa "Accedi a TIDAL" nelle impostazioni di LRCGet++'],
  [/TIDAL session expired, please log in again/, 'Sessione TIDAL scaduta, accedi di nuovo'],
  [/Deezer lyrics need your ARL cookie: add it in LRCGet\+\+ settings/, 'I testi di Deezer richiedono il tuo cookie ARL: aggiungilo nelle impostazioni di LRCGet++'],
  [/Deezer: the ARL cookie is invalid or expired/, 'Deezer: il cookie ARL non è valido o è scaduto'],
  [/Apple Music lyrics need your media-user-token cookie: add it in LRCGet\+\+ settings/, 'I testi di Apple Music richiedono il cookie media-user-token: aggiungilo nelle impostazioni di LRCGet++'],
  [/Musixmatch needs your personal user token: add it in LRCGet\+\+ settings/, 'Musixmatch richiede il tuo token utente personale: aggiungilo nelle impostazioni di LRCGet++'],
  [/This is a Musixmatch guest token \(all zeros\): its lyrics are scrambled\. Use the token of a logged-in account/, 'Questo è un token ospite di Musixmatch (tutti zeri): i suoi testi sono offuscati. Usa il token di un account registrato'],
  [/Musixmatch asked for a captcha \(too many requests\)\. Wait a few minutes and retry\./, 'Musixmatch ha chiesto un captcha (troppe richieste). Attendi qualche minuto e riprova.'],
  [/has no album lookup: use "match track by track" instead/, 'non ha la ricerca per album: usa "Traccia per traccia"'],
  [/The Whisper model is not downloaded yet: download it in LRCGet\+\+ settings → AI sync/, 'Il modello Whisper non è ancora scaricato: scaricalo nelle impostazioni di LRCGet++ → Sincronizzazione AI'],
  [/This model is already being downloaded/, 'Il download di questo modello è già in corso'],
]

export const backendPatterns = { it }
