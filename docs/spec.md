# CopyCraft: Spezifikation

Stand: 29.12.2026 · Status: **freigegeben** · Kernel: [kernel-spec.md](kernel-spec.md) · Reihenfolge: [backlog.md](backlog.md)

## 1. Ziele

- G1. Audio-CDs fehlerfrei auslesen und bei jedem Sektor ehrlich sagen, wie sicher das ist.
- G2. Der Normalfall braucht drei Handgriffe: CD einlegen, Ausgabe prüfen, Start.
- G3. Der Kernel ist ohne Hardware vollständig testbar.
- G4. Ein Kern, drei Bedienungen: Oberfläche, Kommandozeile und später MCP nutzen dieselbe Sitzungslogik.
- G5. Windows ARM64 und x64, beide nativ.

**Nicht in dieser Phase:** Brennen, Wellenform-Editor, andere Betriebssysteme, Zusatzmodule Dritter, Einsenden an Datenbanken.

**Grundsatz:** Was zählt, ist das Ergebnis: Bei sauberer CD und gleichem Offset stimmen die Track-Prüfsummen mit denen anderer genauer Programme überein.

## 2. Architektur

```
apps/desktop (React) ─ Tauri IPC ─> app ─┐
                            cli ─────────┤
                            mcp ─────────┴─> session ─┬─> rip ─────> drive <── scsi-win   (unsafe erlaubt)
                                                      │                    <── drive-sim
                                                      ├─> verify ──┐
                                                      ├─> metadata ┼─> net
                                                      ├─> encode   ┘
                                                      ├─> report
                                                      └─> library
                                   alle ─> core
```

Pfeile zeigen auf die Abhängigkeit. `rip` hängt nur von `core` und dem Trait in `drive` ab.

| Crate | Aufgabe | darf nicht |
|---|---|---|
| `core` | Datentypen: Sektor, Position, TOC, Album, Stufen, Prüfsummen, Parameter | Dateien, Netz, Uhr |
| `drive` | Traits `Drive` und `ScsiTransport`, SCSI-Befehle bauen und deuten, Profil, Merkmalstest | Windows kennen |
| `drive-sim` | simuliertes Laufwerk, Fehlerpläne, virtuelle Uhr | |
| `scsi-win` | Laufwerke finden, SCSI-Durchreiche, An- und Abstecken | Fachlogik. **Einzige Crate mit `unsafe`** |
| `rip` | Zustandsautomat, Nachlesen, Abstimmung, Lesespeicher | SCSI, Windows, Netz, Oberfläche |
| `verify` | CRC-32, AccurateRip, CTDB samt Parität; Rechnen und Protokoll | selbst Verbindungen öffnen |
| `net` | HTTP mit Kennung, Zeitlimit, Drossel, Proxy, Zwischenspeicher | Fachlogik |
| `metadata` | MusicBrainz, Cover, CD-Text, Quellen zusammenführen, Namensschema | |
| `encode` | FLAC, WAV, Tags, Cover einbetten, Warteschlange | |
| `report` | Log (Text und JSON), CUE, Wiedergabeliste | |
| `library` | SQLite: Alben, Rips, Laufwerksprofile, Einstellungen, Warteschlange | |
| `session` | Ablauf vom Einlegen bis zur fertigen Datei; Ereignisse | Oberfläche |
| `cli` | `copycraft` für die Kommandozeile | |
| `mcp` | MCP-Server über `session` (nach dem MVP) | eigene Regeln |
| `apps/desktop/src-tauri` | Tauri-App | Fachlogik |

**Namen:** Pakete heißen `copycraft-<crate>`.

**`unsafe`:** Im Workspace gilt `unsafe_code = "forbid"`. Nur `scsi-win` übernimmt die Workspace-Lints nicht, sondern führt eine eigene Liste: dieselben Regeln, aber `unsafe_code = "allow"` und Pflicht zu `SAFETY`-Kommentaren (`clippy::undocumented_unsafe_blocks`). Ein CI-Schritt prüft, dass es bei dieser einen Ausnahme bleibt.

**Threads:** Die Engine läuft synchron auf einem eigenen Thread je Laufwerk. Kodieren läuft auf Arbeits-Threads mit begrenzter Warteschlange, damit es das Lesen nie bremst. Nur `net`, `mcp` und die App nutzen `tokio`.

**Oberfläche:** zeigt Zustände aus Rust und sendet Befehle. Sie rechnet nichts selbst. TypeScript-Typen entstehen mit `ts-rs`.

## 3. Anforderungen

### 3.1 Laufwerk und Kernel (`drive`, `scsi-win`, `drive-sim`, `rip`)
- R-K1. Es gilt `kernel-spec.md`. Abweichungen brauchen einen Eintrag in Abschnitt 8.
- R-K2. `scsi-win` nutzt `IOCTL_SCSI_PASS_THROUGH_DIRECT`. Zeiger und Längen bleiben in dieser Crate; nach außen gibt es nur sichere Typen.
- R-K3. Öffnen ohne Administratorrechte ist der Normalfall. Verweigert Windows den Zugriff, nennt CopyCraft Ursache und Abhilfe und startet sich nicht selbst mit höheren Rechten.
- R-K4. An- und Abstecken sowie Einlegen werden ohne Neustart erkannt.
- R-K5. Schublade und Sperre sind nach Ende, Abbruch und Absturz frei. Nach einem Absturz löst sie der nächste Start.

### 3.2 Prüfung (`verify`, `net`)
- R-V1. CTDB und AccurateRip sind getrennte Prüfer hinter einer Schnittstelle. Jeder ist einzeln abschaltbar.
- R-V2. **AccurateRip bleibt ab Werk aus und ohne Netzzugriff, bis die Zustimmung des Betreibers vorliegt** (Abschnitt 4). Rechnung und Dateiformat werden gebaut und mit eigenen Testdaten geprüft.
- R-V3. Gesendet wird nur, was die Abfrage braucht: bei CTDB und MusicBrainz das Inhaltsverzeichnis, bei AccurateRip daraus berechnete Kennungen. Kein Laufwerksmodell, kein Name, keine Nutzerkennung.
- R-V4. Ohne Netz bleibt jeder Rip vollständig nutzbar. Fehlende Prüfungen lassen sich später nachholen, weil das JSON alle Prüfsummen enthält.
- R-V5. Antworten gelten als nicht vertrauenswürdig: Größe, Anzahl und Länge begrenzen, Fuzz-Tests für jeden Parser.

### 3.3 Metadaten und Cover (`metadata`)
- R-M1. Quellen in dieser Reihenfolge: eigene Datenbank, MusicBrainz, CD-Text (nach dem MVP), Handeingabe.
- R-M2. MusicBrainz-Suche über die Disc-ID. Ohne Treffer: unscharf über das Inhaltsverzeichnis.
- R-M3. Bei mehreren Ausgaben entscheidet der Nutzer mit Land, Jahr, Label, Katalognummer und Strichcode.
- R-M4. Cover aus dem Cover Art Archive, aus einer Datei oder per Hineinziehen. Kein Auslesen von Shopseiten.
- R-M5. Namensschema mit Platzhaltern, Vorschau und Regeln für Windows (verbotene Zeichen, `CON`, Punkt am Ende, lange Pfade).
- R-M6. Das Genre fällt bei MusicBrainz nicht unter die freien Kerndaten. Es wird nur angezeigt und getaggt, nie gesammelt weitergegeben.

### 3.4 Ausgabe (`encode`, `report`)
- R-E1. Dateien entstehen unter vorläufigem Namen und werden erst nach Prüfung umbenannt. Es bleibt nie eine halbe Datei mit fertigem Namen.
- R-E2. **Jede FLAC wird zurückgelesen** und bitweise mit den gelesenen Daten verglichen.
- R-E3. Tags: Vorbis Comments (FLAC), ID3v2.4 (MP3), MP4. Mehrere Künstler als mehrere Werte.
- R-E4. Log auf Englisch, eigenes Format, dazu JSON mit Schema-Version.
- R-E5. CUE in UTF-8 mit allen Indizes, ISRC, MCN und Pre-Emphasis-Kennzeichen.
- R-E6. Pre-Emphasis wird gekennzeichnet, nie herausgerechnet.

### 3.5 Oberfläche (`apps/desktop`)
- R-U1. Ansichten: **CD** (Cover, Metadaten, Trackliste), **Rip** (Fortschritt und Fehlerkarte), **Laufwerk** (Assistent und Profil), **Verlauf**, **Einstellungen**.
- R-U2. Die Fehlerkarte zeigt die CD als Band mit den vier Stufen. Ein Klick nennt Zeit, Lesungen, C2 und Grund. Stufen unterscheiden sich nicht nur durch Farbe.
- R-U3. Einrichtung in drei Schritten: Laufwerk, Offset, Ziel und Format. Ohne Offset geht es weiter, mit sichtbarem Hinweis.
- R-U4. Einfache Ansicht ab Werk; Expertenoptionen einzeln erklärt.
- R-U5. Deutsch und Englisch, Umschalten ohne Neustart.
- R-U6. Hell und dunkel, Tastatur, Bildschirmleser, 200 % Skalierung. Automatische axe-Prüfung in beiden Designs.
- R-U7. Fortschritt mindestens 4-mal je Sekunde, Abbruch binnen 2 s.
- R-U8. **Wortwahl:** „OK“ kommt nicht vor. Es gelten die Anzeigen aus `kernel-spec.md` 7.3.

### 3.6 Kommandozeile und MCP
- R-C1. `copycraft rip`, `drives`, `probe`, `verify`; `--json` für Maschinen. Rückgabewerte: 0 bestätigt, 1 fertig, aber ungeprüft, 2 unsicher oder unvollständig, 3 Bedienfehler, 4 Laufwerksfehler, 5 abgebrochen.
- R-C2. `--simulate <datei>` nutzt das simulierte Laufwerk, auch in der App.
- R-C3. MCP (nach dem MVP): stdio sowie HTTP auf 127.0.0.1 mit Token, ab Werk aus. Werkzeuge spiegeln `session`. Dateien überschreiben und Auswerfen sind als eingreifend gekennzeichnet.

### 3.7 Datenhaltung (`library`)
- R-L1. SQLite unter `%LOCALAPPDATA%\CopyCraft`. Migrationen mit Sicherung davor.
  Eine Datei, `library.sqlite`. Fremde Dateien und solche aus einer neueren Version bleiben unberührt.
- R-L2. Ein Rip speichert Profil, Parameter, Prüfsummen, Stufen als Bereiche und den Pfad der Dateien.
- R-L3. Zwischendateien liegen auf dem Ziellaufwerk und werden nach Erfolg gelöscht. Nach Abbruch bleiben sie bis zur Entscheidung des Nutzers.

## 4. Onlinedienste und ihre Bedingungen

Gelesen am 29.12.2026 auf den Seiten der Betreiber. Keine Rechtsberatung.

| Dienst | Bedingung | Folge für CopyCraft |
|---|---|---|
| **AccurateRip** | Zugriff durch fremde Programme braucht **vorherige Zustimmung**, ausdrücklich auch mit quelloffenen Routinen. Die Datenbank ist urheberrechtlich geschützt und nur für zugelassene Programme. Gewerbliche Nutzung braucht eine Lizenz. [Quelle](https://www.accuraterip.com/3rdparty-access.htm) | Aus bis zur Zustimmung (R-V2). Sie ist noch anzufragen. Offset-Liste und Datenbank werden nicht mitgeliefert |
| **CTDB** | Inhalt gemeinfrei, außer den Einsendeprotokollen. Client-Bibliothek laut Wiki LGPL. Keine veröffentlichten Regeln zu Abfragen. [Quelle](https://cue.tools/wiki/CTDB) | **Erster Prüfer im MVP.** Eigene Programmkennung, eine Abfrage je CD, Zwischenspeicher. Vor der ersten Veröffentlichung den Betreiber informieren |
| **MusicBrainz** | Für nicht gewerbliche Nutzung frei. Im Schnitt höchstens **1 Abfrage je Sekunde** und IP, sonst 503. Aussagekräftiger User-Agent mit Kontakt. [Regeln](https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting) Kerndaten CC0, übrige CC BY-NC-SA 3.0. [Lizenz](https://musicbrainz.org/doc/About/Data_License) | Drossel in `net`, Wartezeit nach 503, Kontakt ist die Projektadresse, nie eine private E-Mail |
| **Cover Art Archive** | Öffentlich, Nutzung auf eigenes Risiko, Rechte liegen bei Künstlern und Labels. [Quelle](https://musicbrainz.org/doc/Cover_Art_Archive) | Bilder nur zum eigenen Album des Nutzers speichern, nie mitliefern |

**Ohne AccurateRip** verliert der Kernel keine Funktion: CTDB prüft ganze CDs und einzelne Tracks und liefert zusätzlich Reparaturdaten. Es fehlt die zweite, unabhängige Bestätigung und CTDB kann ausfallen. Die Offset-Bestimmung stützt sich dann allein auf CTDB.

## 5. Bausteine und Lizenzen

Geprüft am 29.12.2026 auf crates.io. „Kandidat“ heißt: Der erste Backlog-Eintrag, der ihn braucht, bestätigt oder ersetzt ihn.

| Zweck | Kandidat | Lizenz | Anmerkung |
|---|---|---|---|
| Windows-API | `windows-sys` 0.101 | MIT oder Apache-2.0 | nur in `scsi-win` |
| FLAC schreiben | `flac-codec` 1.3 | MIT/Apache-2.0 | CC-058, Messung unten. Braucht Rust 1.88 |
| FLAC gegenlesen | `symphonia` 0.6 | MPL-2.0 | bewusst nicht aus derselben Hand wie der Encoder; prüft auch die MD5-Summe in der Datei |
| Tags | `lofty` 0.26 | MIT oder Apache-2.0 | ID3v2.4 und MP4, erst mit CC-105. FLAC-Tags schreibt `flac-codec` (D61) |
| WAV | selbst geschrieben | | CC-042: Die Länge steht vorher fest, ein fester Kopf von 44 Byte genügt. `hound` entfällt |
| Vorläufige Dateien | `tempfile` 3 | MIT oder Apache-2.0 | CC-042: benennt um, ohne zu überschreiben, und räumt auf |
| CRC-32 | `crc32fast` 1.5 | MIT oder Apache-2.0 | |
| HTTP | `reqwest` 0.13 | MIT oder Apache-2.0 | System-Proxy und TLS von Windows (`native-tls`) |
| Datenbank | `rusqlite` 0.44 | MIT | |
| MCP | `rmcp` 3 | **Apache-2.0** | bestimmt die Lizenzwahl mit, siehe unten |
| App | `tauri` 2, React 19, Tailwind 4, shadcn/ui, i18next, zustand | MIT/Apache-2.0 | |
| R128 (danach) | `ebur128` 0.1 | MIT | |

**Wahl des FLAC-Encoders (CC-058):** gemessen am 29.12.2026 auf Windows ARM64, ein Thread, 4 Minuten künstlich erzeugte, musikähnliche Klänge (keine echte Musik).

| Encoder | Größe | Tempo |
|---|---|---|
| `flac-codec`, Standard | 47,72 % | 124-fach |
| `flac-codec`, `best` | 47,71 % | 117-fach |
| `flac-codec`, `fast` | 50,02 % | 390-fach |
| `flacenc`, Standard | 47,79 % | 263-fach |

`flac-codec` im Standard: Er schreibt fortlaufend statt den ganzen Track im Speicher zu halten, kann Tags und Bilder, und Symphonia liest ihn. Die mit `flacenc` erzeugte Datei konnte Symphonia in dieser Messung nicht öffnen. Beide sind schneller als jedes Laufwerk.

**Selbst geschrieben:** Disc-ID, AccurateRip-Rechnung, CTDB-Protokoll, Reed-Solomon über GF(2¹⁶) mit bekannten Stellen, Kernel. `cd-da-reader` (MIT) liest zwar Audio-CDs, passt aber nicht zu C2, Q-Kanal und unserer Naht.

**Nur zum Verständnis gelesen, kein Code übernommen:** cdparanoia und libcdio-paranoia (GPL 3+), CUETools und CUERipper (GPL 2+; das Wiki nennt für den CTDB-Client LGPL), cyanrip (LGPL 2.1+ mit GPL-Bibliothek). Aus dem CTDB-Client stammen nur Schnittstellen-Angaben wie Parameter und Polynom.

### Lizenz von CopyCraft

| Möglichkeit | Vorteil | Nachteil |
|---|---|---|
| **GPL-3.0-or-later** (gewählt am 29.12.2026) | verträglich mit Apache-2.0-Bausteinen; Code aus CUETools, libcdio und cyanrip wäre später erlaubt; Weiterentwicklungen bleiben offen | keine geschlossenen Ableger |
| GPL-2.0-or-later | auch mit reinem GPL-2-Code verträglich | mit `rmcp` und anderen reinen Apache-2.0-Teilen gilt das fertige Programm ohnehin nur unter Version 3 |
| MIT oder Apache-2.0 | größte Freiheit für andere | GPL-Code bleibt für immer tabu; jemand darf eine geschlossene Fassung verkaufen |

## 6. Qualität

- `cargo fmt --check`, `cargo clippy --workspace --all-targets` ohne Warnung, `cargo test --workspace`.
- Oberfläche: `tsc`, oxlint, Vitest, Playwright mit axe, alles gegen das simulierte Laufwerk.
- CI: Windows x64 und Windows ARM64 nativ, dazu Linux für alle Crates außer `scsi-win` und App. Das hält den Kernel frei von Windows.
- `cargo deny` prüft Lizenzen und bekannte Lücken.
- Kein Test spricht mit einem echten Dienst. Antworten sind selbst erzeugt. Abgleiche mit echten Diensten laufen von Hand und nach Freigabe.
- Tests mit echtem Laufwerk sind gekennzeichnet und laufen nie automatisch.
- Fremde Eingaben (Netz, SCSI, CD-Text, CUE, Pfade) haben Größengrenzen und Fuzz-Tests.
- Kernel-Abnahme: `kernel-spec.md`, Abschnitt 12.

## 7. Meilensteine

| M | Ergebnis | fertig, wenn |
|---|---|---|
| M1 | Gerüst | CI ist auf allen Zielen grün |
| M2 | Kernel im Simulator | A1–A9 ohne A8 bestanden |
| M3 | Echte CD per Kommandozeile | WAV einer echten CD liegt vor |
| M4 | Prüfung und Ausgabe | FLAC, Log, CUE; A10 mit echtem Laufwerk |
| M5 | Oberfläche | Rip mit Fehlerkarte, Einrichtung, Einstellungen, Verlauf |
| M6 | MVP | alle MVP-Einträge des Backlogs abgenommen, Installer für beide Ziele |
| M7 | Danach | weitere Features, zuerst CTDB-Reparatur |
| M8 | Später | nach Bedarf |

M3 und A10, A11 brauchen das Laufwerk. Fehlt es, geht es mit M4 und M5 am Simulator weiter.

## 8. Entscheidungen

| Nr. | Entscheidung | Grund |
|---|---|---|
| D1 | Die Naht zum Gerät liegt auf SCSI-Ebene | Simulator prüft auch den Befehlsaufbau, `unsafe` bleibt klein |
| D2 | Prüfen vor Wiederholen, Vertrauen je Sektor | `kernel-spec.md`, Abschnitt 13 |
| D3 | CTDB ist der erste Prüfer, AccurateRip folgt nach Zustimmung | Abschnitt 4 |
| D4 | Der Lesespeicher gehört ab Beginn zum Kernel | Fortsetzen und Zusammenführen später ohne Umbau |
| D5 | Kein Einsenden an Datenbanken im MVP | Zustimmung und Qualität klären |
| D6 | Log auf Englisch, eigenes Format | auch ohne Deutschkenntnisse lesbar |
| D7 | Der Verlauf ist im MVP eine Liste aus `library`; Archivprüfung folgt danach | Reihenfolge der Meilensteine |
| D8 | Lizenz: **GPL-3.0-or-later** | Abschnitt 5 |

### Abweichungen aus der Umsetzung

Stand: 29.12.2026. D9 bis D20 mit M2 freigegeben am selben Tag; D21 bis D26 aus CC-042 und CC-043 danach freigegeben am selben Tag. Abschnittsnummern (KS) verweisen auf [kernel-spec.md](kernel-spec.md).

| Nr. | Abweichung oder Ergänzung | Grund |
|---|---|---|
| D9 | KS 6.1: Der Versatz wird im Bereich ±1176 statt ±588 Samples gesucht. Die Überlappung wächst nur, soweit sie in einen Befehl passt, nicht bis 48 Sektoren | Beide verglichenen Lesungen können um je 588 danebenliegen. Über mehrere Befehle verteilt wäre die Überlappung selbst nicht lückenlos |
| D10 | KS 6.1, neu: Ohne Accurate Stream wird der erste Block bis zu 12-mal gelesen. Seine Lage gilt, wenn mindestens 4 Lesungen und mehr als die Hälfte übereinstimmen **(S)**. Sonst warnt der Kernel „Lage unsicher“ | Der erste Block bestimmt die Lage aller weiteren. Vorher war manchmal ein ganzer Track um einige Samples verschoben, ohne Hinweis |
| D11 | KS 6.1, neu: Nach einem Lesefehler wird der Cache geleert, bevor überlappend weitergelesen wird | Sonst kommt die Überlappung aus dem Cache und der Rest nach einem Kopfsprung. Der Versatz dazwischen bliebe unbemerkt |
| D12 | KS 7.3: Randsektoren, die das Laufwerk nur teilweise lesen kann, tragen den Vermerk „mit Stille aufgefüllt“, bleiben aber `repeated`. Ist ein Sektor ganz aufgefüllt (Offset ab 588 Samples), ist er `missing` und der Track „unvollständig“ | Nach dem Wortlaut der Tabelle. Ohne den Vermerk wäre die Auffüllung nur in der Summe je Track sichtbar |
| D13 | KS 7.3: Bei `untrusted` zählen gleiche Lesungen auch mit C2-Meldung für `repeated` | Text und Tabelle widersprechen sich; der Text unter der Tabelle gilt. **Aufgehoben durch D43** |
| D14 | KS 7.3, neu: Ein Sektor, dem die Parität widerspricht, ist `uncertain` mit eigenem Grund | A3 verlangt es, die Tabelle nennt es nicht |
| D15 | KS 7.4: Stimmt die Prüfsumme eines Tracks, gelten auch darin liegende Sektoren ohne Lesung (Stille) als bestätigt. Einmal bestätigte Daten ändern spätere Lesungen nicht mehr | Die Prüfsumme deckt genau diesen Inhalt |
| D16 | KS 4.1, 6.2: Hat die CD weniger Audio, als zum Leeren des Caches nötig ist, bleiben die Sektoren `uncertain`, mit Warnung | Wiederholungen lassen sich dann nicht vom Cache unterscheiden |
| D17 | KS 3: READ SUB-CHANNEL auch mit Format 1 (Position) | Das Ersatzverfahren aus KS 9 braucht es |
| D18 | KS 9: Ein Q-Eintrag zählt nur, wenn auch seine Zeit im Track zur TOC passt | Eine falsche Adresse mit gültiger CRC fiele sonst nicht auf |
| D19 | KS 6.3, 8.1: Fehlversuche zählen je Tempostufe über alle Durchgänge. Alle Mittel teilen sich das Zeitbudget eines Fensters | A6 |
| D20 | A2 gilt für wechselnde Fehler. Liefert ein Laufwerk manchmal **denselben** falschen Wert und meldet kein vertrauenswürdiges C2 ihn, können zwei gleiche falsche Lesungen wie zwei richtige aussehen | Bei 90 % richtigen Lesungen trifft das rund 1 von 100 solcher Sektoren. Nur eine Datenbank erkennt es |
| D21 | R-E1: Der Platz wird vor dem Start belegt, nicht nur geprüft: Jede vorläufige Datei hat sofort ihre volle Größe, dazu eine Zwischendatei gleicher Größe | So kann auch ein anderes Programm die Platte während des Rips nicht füllen. Auf Linux wirkt es nicht zuverlässig |
| D22 | Entsteht während des Rips eine Datei mit dem geplanten Namen, wird unter „Name (2)“ gespeichert | Weder die fremde Datei noch der fertige Rip gehen verloren |
| D23 | R-L3: Bricht die Kommandozeile ab, löscht sie die Zwischendateien sofort | Fortsetzen gibt es noch nicht, die Dateien wären nutzlos und bis zu 1,6 GB groß. Gilt neu zu entscheiden, sobald ein Rip fortsetzbar ist. **Ersetzt durch D53** |
| D24 | R-C1, neu: Ohne `--profile` misst `rip` das Laufwerk zuerst. Ist die CD dafür zu kurz, bleibt alles „unsicher“, mit Hinweis | Ohne bekannten Cache ist kein Ergebnis besser. Entfällt, sobald `library` die Profile speichert (CC-070) |
| D25 | R-C1: Volle Platte, vorhandene Dateien und falsche Trackwahl sind 3. Scheitert das Schreiben während des Rips, ist es 2 | Die Liste der Rückgabewerte nennt diese Fälle nicht |
| D26 | Abschnitt 2: `scsi-win` fängt auch Strg+C ab, `cli` nutzt es dafür direkt | Geht nur mit `unsafe`. Ein zweites Strg+C beendet das Programm sofort, falls das Laufwerk hängt |
| D27 | Abschnitt 2: Kodiert wird nach der letzten Lesung, mehrere Tracks gleichzeitig, statt nebenher mit Warteschlange | Erst dann stehen die Daten fest: Nachlesen und Reparatur können jeden Track noch ändern. Das Laufwerk ist da schon frei, Kodieren kann es also nicht bremsen |
| D28 | R-E2: Verglichen werden SHA-1 der gelesenen Daten und der Datei, nicht jedes Bit einzeln | Gleichwertig, ohne die Daten zweimal zu lesen |
| D29 | R-C1: `rip` schreibt ab Werk FLAC, `--format wav` wählt WAV | FLAC ist das Hauptformat |
| D30 | R-E4, R-E5: Log, JSON und CUE heißen `Rip.log`, `Rip.json` und `Rip.cue`, bis es Albumnamen gibt. Zeiten im Log sind UTC | Die Zeitzone verriete den Aufenthaltsort, wenn jemand das Log weitergibt |
| D31 | R-E5: Eine Pause, die in keiner Datei liegt, steht als `PREGAP` im CUE, das Log nennt sie. Das gilt immer für Audio vor Track 1 | Die Aufteilung der CD bleibt so erkennbar; der versteckte Track selbst kommt mit CC-106 |
| D32 | KS 4.3: Den Versatz zu CTDB findet CopyCraft über die CRC-32 der CD und der Tracks an allen 11.761 Stellen, nicht über die Prüfwort-Probe | Exakt und in einem Durchgang; das Format der Probe ist nirgends beschrieben. Ein einzelner passender Track genügt für einen Versatz nicht, er könnte Zufall sein |
| D33 | KS 7.4: Sind beide Datenbanken an und einig, gilt die Vereinigung der gedeckten Sektoren. Widerspricht nur eine, zählt die Bestätigung der anderen | Eine Datenbank kennt vielleicht nur eine andere Pressung |
| D34 | R-V1: Beide Datenbanken sind ab Werk aus. Die Kommandozeile fragt vorerst keine | Simulierte CDs gehören in keine Datenbank; CTDB folgt nach CC-053, AccurateRip nach CC-055 |
| D35 | Abschnitt 5: Die Antwort von CTDB liest ein kleiner eigener Leser für Attribute, kein XML-Baustein. MSRV steigt auf 1.88 | Gebraucht werden vier Attribute eines Elements; 1.88 verlangt `flac-codec` |
| D36 | KS 6.1: Ob eine längere Überlappung den Anschluss klärt, entscheidet der schon gelesene Ton, nicht ein neuer Lesebefehl. Wiederholt er sich durchgehend, bleibt es bei 3 Sektoren | Jeder Versuch leert den Cache. Ein Dauerton kostete so das Hundertfache an Lesungen (480 045 statt 4 584 Sektoren bei 1 000 Sektoren Ton), ohne sicherer zu werden |
| D37 | KS 6.2: Den Cache leert die ganze Runde des Nachlesens, nicht jedes Fenster. Fenster überlappen sich nie, die Runde ist nach Tempo sortiert. Vorher prüft der Kernel an einer heilen Strecke, ob der Cache größer ist als gemessen | Bei 100 Stellen im Abstand von 600 Sektoren und 1 001 Sektoren zum Leeren sinkt die Zeit im Simulator von 1 956 auf 376 Sekunden. Ein großes gemeinsames Fenster wäre bei dichten Schäden schneller, ließ aber 43 statt 1 von 574 Sektoren unsicher und einen falsch |
| D38 | KS 6.3, R-C1: Das Nachlesen hat eine Zeitgrenze für die ganze CD, `--reread-limit` ändert sie, `none` schaltet sie ab. Die beiden vollen Durchgänge zählen nicht mit | Die Grenze je Stelle half bei 287 Stellen nicht: Ein Rip lief nach 55 Minuten noch. Zählte alles mit, wären bei langsamen Laufwerken auch heile Sektoren nur einmal gelesen |
| D39 | KS 4.1: Der Cache-Wächter erhöht `cache_flush` höchstens auf den Wert für einen unbekannten Cache (5 146 Sektoren). Eine schnelle Antwort zählt nur, wenn so wenige Sektoren dazwischen lagen | Sonst galt schon das Vorauslesen im zweiten Durchgang als Cache. An einem echten Laufwerk stieg der Wert so in einer Sekunde auf 32 768 Sektoren |
| D40 | KS 9: Neben „bekannt“ und „unbekannt“ gibt es Pausen mit kürzester und längster möglicher Länge, wenn nur MCN oder ISRC die Grenze verdecken | Auf einer echten CD traf das bis zu vier von 14 Pausen. Die Grenzen sind sicher, geraten wird weiterhin nie |
| D41 | Abschnitt 2: `library` hängt auch von `drive` und `rip` ab. Einzelne Lesungen stehen nur im JSON-Log, nicht in der Datenbank | Profil, Stufen und Parameter behalten so ihre Typen. Bei beschädigten CDs sind es Millionen Lesungen |
| D42 | R-C1: Ohne `--profile` gilt das Profil aus der Bibliothek; nur ein unbekanntes Laufwerk wird gemessen. Damit entfällt D24, außer bei zu kurzer CD. `--library` wählt die Datei, simulierte Laufwerke haben keine Vorgabe. Fällt die übliche Bibliothek aus, läuft der Rip mit Warnung weiter | Messen dauert Minuten. Simulierte CDs gehören nicht in den Verlauf des Nutzers. Ein Rip ist mehr wert als sein Eintrag |
| D43 | KS 7.3, A1: Bei `untrusted` zählen für `repeated` nur gleiche Lesungen ohne C2-Meldung, wie es die Tabelle verlangt. Hebt D13 auf | An der präparierten CD waren 251 Sektoren `repeated` und falsch. Alle hatten in jeder gleichen Lesung eine Meldung. Die Regel fängt alle 251 und kostet 16 richtige Sektoren ihre Stufe. In einem weiteren Rip fing sie 266 von 270. Ein Laufwerk, das ständig falsch meldet, bringt es damit nur noch auf `uncertain` |
| D44 | Abschnitt 5: Die App nutzt vorerst weder shadcn/ui noch Symbole. Playwright steuert das WebView2 der gebauten App über die Schnittstelle für Entwickler, keinen eigenen Browser | Bausteine und Gestaltung gehören zu CC-073. So prüfen die Tests auch Befehle, Rechte und das Schließen des Fensters |
| D45 | Abschnitt 5, R-U6: Neon-Design, dunkel als Vorgabe statt nach dem System, hell umschaltbar. Eigene Bausteine statt shadcn/ui, Schrift Bahnschrift aus Windows | Wunsch des Auftraggebers. Wenige Bausteine, keine weitere Abhängigkeit. Farben haben eine Aufgabe: Cyan liest, Pink ist beschädigt, Gelb ist genug gelesen; Höhe und Lücken unterscheiden die Zustände ohne Farbe |
| D46 | KS 7.2: Das Nachlesen endet erst, wenn auch genug ganze Lesungen gleich sind, nicht schon beim Mindestabstand | 7.2 hörte früher auf, als 7.3 für `repeated` verlangt. Im Simulator 6.382 statt 2.482 richtige Sektoren belegt, kein falscher mehr; beschädigte Stellen dauern im Schnitt gut doppelt so lange |
| D47 | CD-Ansicht der App: Standard bleibt die vereinfachte Spirale. Ein Schalter zeigt Schäden an ihrem echten Winkel. Die Richtung wird aus den Schäden berechnet; ohne klare Richtung erscheinen Ringe statt eines erfundenen Winkels | Kein Laufwerk meldet den Winkel, aber ein Kratzer wird einmal je Umdrehung getroffen. An der CD mit dem Strich geprüft (measurement-real-drive.md) |
| D48 | R-V1, KS 7.4: CTDB ist ab Werk an und abschaltbar, AccurateRip bleibt aus; ersetzt D34 für CTDB. Am Ende der CD lassen die Prüfsummen 10 Sektoren und den Rest über volle 10 aus | An einer echten Antwort belegt (CC-053). Simulierte CDs werden nie abgefragt |
| D49 | KS 8.2: Reicht die Parität einer Spalte nicht, vermutet CopyCraft Fehlerstellen nach dem Muster der schon gefundenen Fehler. Die Reparatur läuft je Track, nicht nur für die ganze CD | Die unsicheren Sektoren sind mehr als die Prüfworte fassen, an der CD mit dem Strich rund 240 je Spalte. Dort hatten 20 Spalten zu viele Fehler, alle 20 ließen sich so lösen |
| D50 | KS 8.1: Der Reparaturversuch kommt vor dem Nachlesen und wird dabei wiederholt; „zuletzt“ ist einstellbar | Wunsch des Nutzers. An der CD mit dem Strich 4:20 statt 30:43 Minuten bei bitgleichem Ergebnis. Die Prüfsumme des Tracks entscheidet in beiden Fällen |
| D51 | KS 6.3: „Jetzt fertigstellen“ beendet das Nachlesen von Hand. Die beiden Durchgänge werden nicht verkürzt, die letzte Reparatur läuft noch, alle Tracks werden gespeichert; offene Stellen bleiben unsicher | Wunsch des Nutzers. Abbrechen verwirft alle Tracks; an einer stark zerkratzten CD dauerte allein das Nachlesen 47 Minuten |
| D52 | KS 6.1: Beim Neustart ohne `accurate_stream` bleiben bestätigte Tracks erhalten. Eine spätere Abweichung nimmt eine Bestätigung nicht zurück | Wunsch des Nutzers. An der zweiten beschädigten CD gingen so zwei richtig gelesene Tracks verloren |
| D53 | R-L3, KS 7.5: Ein unterbrochener Rip bleibt mit seinem Stand im Zielordner liegen und lässt sich fortsetzen, auch nach Absturz oder Stromausfall. Ohne Entscheidung wird dort nichts gelesen: `--resume` setzt fort, `--overwrite` verwirft. Tracks, Aufwand und Laufwerk stehen fest. Ersetzt D23 | Wunsch des Nutzers. Ein Neustart durch Windows Update verwarf einen laufenden Rip. Der Preis sind bis zu 800 MB, bis fortgesetzt oder verworfen wird |
| D54 | R-M2: MusicBrainz wird erst gefragt, wenn das Projekt eine öffentliche Adresse als Kontakt hat. Eine simulierte CD bringt ihre Antwort in einer Datei mit | Der Dienst verlangt eine aussagekräftige Kennung, und private Angaben gehören nicht hinein. So sind Vorschläge und Auswahl trotzdem ganz geprüft |
| D55 | Die Häkchen vor den Tracks sind zugleich die Mehrfachauswahl zum Bearbeiten. Je CD wird eine Fassung der Angaben gespeichert, unter der MusicBrainz-Disc-ID | Eine zweite Art der Auswahl müsste man erklären. Zwei verschiedene CDs mit genau gleichem Inhaltsverzeichnis sind selten; dann zeigt die App die Angaben der anderen, und man ändert sie |
| D56 | Platzhalter stehen in geschweiften Klammern. Ein Teil in eckigen Klammern entfällt, wenn eine Angabe darin fehlt. Als Sampler gilt eine CD, auf der kein Künstler mehr als die Hälfte der Tracks hat. Ohne jede Angabe bleibt es bei `Track 01` direkt im Ordner | So stört weder ein unbekanntes Jahr noch ein Gast auf einem einzelnen Track. Vorschau und Rip rufen dieselbe Funktion auf |
| D57 | Pfade werden auf 259 Zeichen gekürzt, zuerst lange Ordner, dann der Dateiname. Gleiche Namen bekommen eine Nummer | Längere Pfade kann CopyCraft schreiben, aber viele Programme öffnen sie nicht |
| D58 | Der Ordner des letzten Rips ist vorausgefüllt und änderbar, statt zwischen „fragen“ und „fest“ zu wählen. Ordner und Schema stehen in der Bibliothek, das Schema gilt auch für die Kommandozeile | Deckt beide Arten mit einem Feld ab |
| D59 | R-E1: Vorläufige Dateien liegen im gewählten Ordner, nicht im Albumordner, und ziehen erst fertig um. Ob das geht, wird vor dem Start geprüft | Nach einem Absturz muss CopyCraft nur an einer Stelle aufräumen |
| D60 | R-E4, R-E5: Log, JSON und CUE heißen wie das Album und liegen im tiefsten gemeinsamen Ordner der Tracks. Ersetzt die Namen aus D30, außer bei unbekanntem Album | |
| D61 | R-E3: Mehrere Künstler kommen von MusicBrainz einzeln; von Hand trennt sie ein Semikolon. „&“ und Komma trennen nie. FLAC-Tags schreibt `flac-codec`; `lofty` kommt erst mit MP3 und MP4 (CC-105) | „Earth, Wind & Fire“ ist ein Künstler. Der Dateiname behält die Schreibweise der Quelle |
| D62 | R-M4: Aus dem Cover Art Archive kommt das Titelbild der gewählten Ausgabe mit höchstens 1200 Pixeln. Gefragt wird erst mit Projektadresse wie bei MusicBrainz (D54). Das Archiv leitet weiter; erlaubt ist das nur zu `archive.org` und darunter, und nur verschlüsselt | Originale sind oft größer als 10 MB. Ohne MusicBrainz gibt es keine Ausgabe, zu der ein Bild gehört. Andere Dienste dürfen weiterhin nicht umleiten |
| D63 | R-M1: Ein eigenes Bild gehört zur CD, nicht zur Ausgabe, und geht jedem anderen vor; ebenso „Entfernen“. Beides steht in der Bibliothek (Version 3) und gilt auch für die Kommandozeile. „Wieder suchen“ nimmt es zurück. Kein eigener Befehl zum Speichern des Bildes | Der Rip legt das Bild ohnehin neben die Dateien. So braucht das Fenster kein Recht, Dateien zu schreiben |
| D64 | Ein Bild lässt sich überall ins Fenster ziehen, aus dem Explorer oder aus dem Browser. Die Seite bekommt nur die Bytes, nie einen Pfad. Andere Formate als JPEG und PNG werden abgelehnt | Umwandeln ist CC-111. Viele Seiten zeigen WebP; solche Bilder gehen bis dahin nicht |
| D65 | D54, D62: Kontakt ist `https://github.com/christianerbsmehl/CopyCraft`. Damit werden MusicBrainz und das Cover Art Archive bei echten CDs gefragt; die Adresse steht in jeder Anfrage, auch an CTDB | Entscheidung des Nutzers, seit das Projekt ein öffentliches Repository hat |
| D66 | R-V3: Ein gemeinsamer Schalter für MusicBrainz und Cover Art Archive, ab Werk an. Ausgeschaltet gelten auch gespeicherte Antworten der Dienste nicht; eigene Angaben und Bilder bleiben. Eingeschaltet holt er die Suche für die eingelegte CD nach | Ohne MusicBrainz gibt es keine Ausgabe, deren Bild man suchen könnte. CTDB wird erst beim Auslesen gefragt und behält seinen eigenen Schalter |

## 9. Risiken

| Risiko | Gegenmittel |
|---|---|
| AccurateRip lehnt ab oder antwortet nicht | CTDB trägt die Prüfung allein; Schnittstelle bleibt |
| CTDB fällt aus oder ändert das Format | Rip läuft sicher ohne; Prüfung später nachholen |
| Echte Laufwerke weichen vom Simulator ab | früh in M3 testen, Startwerte nur an einer Stelle |
| Windows verweigert den SCSI-Zugriff ohne Administratorrechte | in M3 zuerst prüfen; Microsoft verlangt Lese- **und** Schreibrecht am Gerät, die Vorgabe für CD-Laufwerke ist zu testen |
| USB-Adapter begrenzen Blockgröße oder verschlucken C2 | Grenze abfragen, C2 messen statt glauben |
| Installer ohne Signatur löst Warnungen aus | Kosten einer Signatur vor M6 klären |
