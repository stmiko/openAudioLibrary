# openAudioLibrary

Windows-Desktop-App (Rust, egui) mit eingebettetem Amazon-Music-Webplayer,
einer Aufgabenliste für vorgemerkte Titel und einer manuell gestarteten
Aufnahme des Webplayer-Tons als WAV oder FLAC.

## Funktionen

- **Musik:** Der offizielle Amazon-Music-Webplayer läuft in einer
  WebView2-Ansicht mit Startseite, Zurück, Vorwärts und Neu laden. Die
  Anmeldung erfolgt im Webplayer selbst.
- **Titelerkennung:** Auf Wunsch erkennt die App Titellinks auf der
  angezeigten Seite. Titel lassen sich einzeln oder über eine Seitenanalyse
  in Mehrfachauswahl vormerken.
- **Aufgaben:** Vorgemerkte Titel stehen in der Aufgabenansicht. Dort
  erscheint auch der beobachtete Wiedergabezustand des Webplayers.
- **Aufnahme:** In den Einstellungen startet und stoppt der Benutzer eine
  Aufnahme. Aufgenommen wird der Ton des WebView2-Prozessbaums, nicht der
  Systemmix. Lücken, Unterbrechungen und reine Stille gelten als Fehler und
  werden mit Messwerten gemeldet.
- **Ausgabe:** WAV oder FLAC in einem wählbaren Ordner. FLAC wird nach der
  Kodierung mit der WAV verglichen.
- **Verlauf:** Abgeschlossene Aufnahmen, durchsuchbar.
- **Protokoll:** Ein eigenes Fenster zeigt Meldungen aller Bereiche mit
  Uhrzeit, Stufe (INFO/DEBUG) und Bereich, filterbar und kopierbar.

## Grenzen

- Eine Aufnahme startet nur auf ausdrückliche Aktion des Benutzers. Es gibt
  keine automatische Aufnahme vorgemerkter Titel.
- Die App liest weder Zugangsdaten noch Streams aus und umgeht keine
  Schutzmaßnahmen. Aufgenommen wird nur, was über die Audioausgabe läuft.
- Titelanfang, -ende und -identität einer Aufnahme werden nicht automatisch
  geprüft.
- Die Titelerkennung hängt vom Aufbau der Webplayer-Seiten ab und ist nicht
  auf allen Ansichten getestet.

Ob und wofür Aufnahmen erlaubt sind, richtet sich nach den Nutzungsbedingungen
des Dienstes und dem geltenden Recht. Das ist vom Benutzer selbst zu prüfen.

## Voraussetzungen

- Windows 10 oder 11 mit Microsoft Edge WebView2 Runtime
- Rust 1.99.1 (wird über `app/rust-toolchain.toml` automatisch gewählt)
  mit `rustfmt` und `clippy`
- Node.js für die JavaScript-Tests
- `cargo-audit` und `cargo-deny` für die Abhängigkeitsprüfung

## Bauen und starten

```cmd
app\build.cmd
```

Das Skript führt zuerst alle Prüfungen aus (`app\check.ps1`), schließt
laufende Instanzen aus diesem Ordner regulär, erhöht die Patch-Version in
`app/Cargo.toml` und legt die EXE unter
`app\builds\openAudioLibrary-v<Version>.exe` ab. Die EXE bindet die
C-Laufzeit fest ein und enthält keine lokalen Pfade des Build-Rechners.

Es läuft immer nur eine Instanz; eine zweite meldet das und endet.

## Tests und Prüfungen

```powershell
powershell -NoProfile -File app\check.ps1
```

Geprüft werden PowerShell- und JavaScript-Syntax, `cargo fmt --check`,
`cargo clippy` mit `-D warnings`, die Rust-Tests, die JavaScript-Tests unter
`app/tests/`, `cargo audit` und `cargo deny check`. Einige Aufnahmetests
nutzen das echte Windows-Audiosystem.

## Daten

Alle Daten liegen lokal unter `%LOCALAPPDATA%\AudioLibrary`:

- `WebView2`, `WebView2-Recording`: Browserprofile des Webplayers. Sie
  enthalten Anmeldedaten und gehören nicht weitergegeben.
- `tasks.json`: vorgemerkte Titel
- `history`: Verlauf der Aufnahmen
- `output-folder.txt`, `output-format.txt`: Ausgabeeinstellungen
- `instance.lock`: Sperre gegen eine zweite Instanz

Das Protokoll wird nur im Arbeitsspeicher gehalten.

## Projektstruktur

- `app/src/main.rs`, `app/src/app.rs`: Fenster, Ansichten, Bedienung
- `app/src/tracks.rs`, `app/src/webplayer_tracks.js`: Anbindung des
  Webplayers und Titelerkennung
- `app/src/exclusive_webview.rs`, `app/src/recording_profile.rs`:
  WebView2-Umgebung und Aufnahmeprofil
- `app/src/process_capture/`, `app/src/process_loopback.rs`,
  `app/src/loopback.rs`: Aufnahme über Windows-Audio-Loopback
- `app/src/flac.rs`, `app/src/output_folder.rs`: Formate und Ausgabe
- `app/src/task_store.rs`, `app/src/history_store.rs`: Speicherung
- `app/src/app_log.rs`: Protokoll
- `app/src/single_instance.rs`: Sperre gegen eine zweite Instanz
- `app/tests/`: JavaScript-Tests des Webplayer-Skripts

## Lizenz

Wahlweise unter der [MIT-Lizenz](LICENSE-MIT) oder der
[Apache-Lizenz 2.0](LICENSE-APACHE). Ohne Gewährleistung.
