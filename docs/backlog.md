# CopyCraft: Backlog

Stand: 29.12.2026 · Status: **freigegeben** · [spec.md](spec.md) · [kernel-spec.md](kernel-spec.md)

**Priorität:** P0 blockiert den Meilenstein · P1 gehört zum MVP · P2 danach · P3 später. **Größe:** S klein · M mittel · L groß.
**Fertig** heißt: Abnahme erfüllt, automatisch getestet, `STATUS.md` aktuell.
**HW** = braucht echte Hardware. Kürzel wie R-K3 stehen in `spec.md`, A1–A11 und Abschnittsnummern (KS) in `kernel-spec.md`.

## M0: Parallel

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-001 | Laufwerk und CDs beschaffen | USB-Laufwerk mit C2, zweites Laufwerk, saubere und zerkratzte CD liegen bereit | P0 | S | |
| CC-002 | Zustimmung für AccurateRip anfragen | Antwort liegt vor und ist in `spec.md` 4 vermerkt | P0 | S | |

## M1: Gerüst

**Stand 29.12.2026:** CC-012 fertig. CC-010 fertig bis auf `AGENTS.md`, `CLAUDE.md` und `.gitattributes`. CC-011 geschrieben, aber nie gelaufen, weil es kein GitHub-Repository gibt.

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-010 | Git, Cargo-Workspace mit allen MVP-Crates, Lizenz, `AGENTS.md`, `CONTEXT.md` | `cargo test --workspace` läuft; `unsafe` nur in `scsi-win` möglich | P0 | M | |
| CC-011 | CI: Windows x64 und ARM64, Linux für den Kern; fmt, clippy, Tests, `cargo deny` | Alle Ziele grün; eine GPL-unverträgliche Lizenz lässt CI scheitern | P0 | M | CC-010 |
| CC-012 | `core`: Sektor, Position, MSF, TOC, Disc-IDs, Stufen, `RipParams` | Umrechnungen mit Eigenschaftstests; Disc-ID gegen veröffentlichtes Beispiel | P0 | M | CC-010 |

## M2: Kernel im Simulator

**Stand 29.12.2026:** CC-020 bis CC-033 fertig, freigegeben am 29.12.2026 mit D9–D20. Ergebnis der Abnahme: [kernel-acceptance.md](kernel-acceptance.md).

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-020 | `drive`: Traits, SCSI-Befehle und Sense-Daten, Positivliste (KS 3) | Bytefolgen gegen MMC-Norm getestet; nicht gelistete Befehle werden abgewiesen | P0 | L | CC-012 |
| CC-021 | `drive-sim`: CD-Modell, fehlerfreies Laufwerk, virtuelle Uhr, TOML | Erzeugte CD wird über SCSI-Befehle bitgleich gelesen | P0 | L | CC-020 |
| CC-022 | `drive-sim`: alle Störungen aus KS 11 | Je Störung ein Test, der sie nachweist; gleicher Startwert, gleicher Ablauf | P0 | L | CC-021 |
| CC-023 | `rip`: Zustandsautomat mit FastPass, Abbruch, Ereignissen, Prüfer-Attrappe | Saubere CD bitgleich; A9 | P0 | L | CC-021 |
| CC-024 | Offset, Rand und Overread; Samples auffüllen und zählen | Alle Offsets von −1500 bis +1500 ergeben dieselben Daten; Summe der Tracks gleich Image | P0 | M | CC-023 |
| CC-025 | Anschluss ohne Accurate Stream (KS 6.1) | Jitter bis ±588 Samples wird behoben; Naht in Stille wird gemeldet | P0 | M | CC-022, CC-023 |
| CC-026 | Lesespeicher und gemeinsame Abstimmung (KS 7.1, 7.2) | A4; Reihenfolge der Lesungen ist ohne Einfluss | P0 | L | CC-023 |
| CC-027 | SecondPass und Refine mit Fenstern, Tempo, Budget (KS 6) | A2, A5, A6; Tempo steigt nach der Schadstelle wieder | P0 | L | CC-022, CC-026 |
| CC-028 | C2 einbinden (KS 4.2, 7) | Tote, falsche und fehlende C2-Angaben führen zu keinem Fall gegen A1 | P0 | M | CC-027 |
| CC-029 | Vertrauensstufen, Track-Anzeige, Qualität (KS 7.3) | A1, A3; Stufen liegen genau auf den eingebauten Fehlern | P0 | M | CC-027, CC-028 |
| CC-030 | Merkmalstest und Laufwerksprofil (KS 4) | 10 von 10 Läufen erkennen die gesetzten Merkmale; unbestimmter Cache ergibt „unsicher“ | P0 | L | CC-022 |
| CC-031 | Pausen, Indizes, MCN, ISRC, Pre-Emphasis, Kopierschutzbit (KS 9) | Sektorgenau bei sauberem Q; bei gestörtem Q nie falsch ohne Warnung; Ersatzverfahren greift | P1 | L | CC-022 |
| CC-032 | Escalate mit Prüfer-Attrappe (KS 8.1) | Jedes Mittel läuft höchstens einmal, in der festgelegten Folge | P1 | M | CC-029 |
| CC-033 | Abnahmereihe mit mindestens 200 Fehlerplänen; **(S)**-Werte kalibrieren | A1–A7 und A9 in CI; Bericht mit Fehlerrate und Zahl der Lesungen | P0 | L | CC-024 bis CC-032 |

## M3: Echte CD per Kommandozeile

**Stand 29.12.2026:** CC-040, CC-042 und CC-043 fertig; CC-040 ist an einem echten Laufwerk ohne Administratorrechte abgenommen. CC-044 begonnen: Messprotokoll in [measurement-real-drive.md](measurement-real-drive.md), zwei Rips derselben CD sind gleich. Am 30.12.2026 kam eine präparierte CD dazu: Kein als sicher eingestufter Track war falsch, das Neulesen dauert aber viel zu lange und der Cache-Test misst falsch. Daraus sind CC-045 bis CC-049 entstanden, danach folgt der Rest von CC-044. CC-041 ist offen. CC-045 ist am 30.12.2026 am Simulator fertig geworden (D37), und am echten Laufwerk bestätigt: 32 statt über 55 Minuten. CC-046, CC-047 und CC-049 sind fertig (D38, D40). CC-048 ist fertig: Der Cache-Test maß richtig, der Wächter lag falsch (D39). Dabei fielen 251 falsche Sektoren mit der Stufe `repeated` auf, behoben mit D43.

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-040 | `scsi-win`: Laufwerke finden, SCSI-Durchreiche, sichere Typen | Kennung und TOC eines echten Laufwerks; läuft **ohne** Administratorrechte oder nennt die Ursache | P0 | L | CC-020, HW |
| CC-041 | An- und Abstecken, Einlegen, Sperre, Auswerfen, Aufräumen nach Absturz | Liste ändert sich ohne Neustart; Schublade ist nach Absturz und Neustart frei | P1 | M | CC-040, HW |
| CC-042 | WAV-Ausgabe über vorläufige Datei, Platzprüfung, Regeln fürs Überschreiben | Öffnet in üblichen Programmen; volle Platte wird vor dem Start gemeldet | P0 | M | CC-023 |
| CC-043 | `cli`: `drives`, `probe`, `rip`, `--simulate`, `--json`, Rückgabewerte | Simulierte CD per Kommandozeile gerippt; alle Rückgabewerte getestet | P0 | M | CC-030, CC-042 |
| CC-044 | Erste echte CD: Zeitwerte, Cache, Tempo, C2 messen; **(S)**-Werte anpassen | Messprotokoll in `docs/`; zwei Rips derselben CD sind gleich | P0 | L | CC-040, CC-043, HW |
| CC-045 | Nahe Schadstellen beim Neulesen zusammenfassen, sobald das Leeren des Caches größere Bereiche braucht | Im Simulator mit 287 Stellen und 1024 Sektoren zum Leeren wird kein Bereich je Durchgang mehrfach gelesen; Ergebnis gleich gut | P0 | M | CC-027 |
| CC-046 | Fortschritt beim Neulesen: offene Stellen, offene Sektoren, Durchgang | Kommandozeile zeigt es mindestens alle 10 s; Ereignis im JSON | P1 | S | CC-043 |
| CC-047 | Zeitgrenze für die ganze CD, je Stufe, abschaltbar | Rip endet geordnet mit Dateien und Log; offene Sektoren sind „unsicher“; Grenze steht im Log | P1 | S | CC-027 |
| CC-048 | Cache-Test berichtigen: auch mit nahen Stellen messen; Ergebnis der Überwachung ins Profil übernehmen | BH10LS38 ergibt einen Wert, bei dem das Neulesen keine Cache-Warnung mehr auslöst | P0 | M | CC-030, HW |
| CC-049 | Pause genauer melden, wenn nur Kennungen (MCN, ISRC) die Grenze verdecken | Statt „unbekannt“ steht „keine Pause oder höchstens n Sektoren“ in Log und JSON; geraten wird weiterhin nie | P2 | S | CC-031 |

## M4: Prüfung und Ausgabe

**Stand 29.12.2026:** Fertig am Simulator und mit selbst erzeugten Antworten: CC-050 bis CC-052, CC-054, CC-056 bis CC-061. CC-053 fertig am 30.12.2026. Offen sind CC-055 und CC-062; sie brauchen ein Laufwerk, CC-055 auch die Zustimmung des Betreibers.

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-050 | CRC-32 je Track und CD, Spitzenpegel | Fortlaufend berechnet und gleich dem Wert aus der fertigen Datei | P0 | S | CC-024 |
| CC-051 | `net`: Kennung, Drossel, Zeitlimits, Proxy, Zwischenspeicher, Attrappe | Nie mehr als 1 Abfrage je Sekunde an MusicBrainz; keine privaten Daten in Anfragen | P0 | M | CC-010 |
| CC-052 | CTDB: Abfrage, Antwort lesen, Prüfsummen für CD und Tracks, Versatz | Selbst erzeugte Antworten; Randsektoren richtig ausgenommen; Fuzz-Test | P0 | L | CC-050, CC-051 |
| CC-053 | Abgleich mit **einer** echten CTDB-Antwort, nach Freigabe | Bekannte CD bestätigt; Format der Prüfworte in `kernel-spec.md` 8.2 festgehalten | P0 | S | CC-044, CC-052, HW |
| CC-054 | AccurateRip v1 und v2: Kennungen, Rechnung, Datei lesen; Netzzugriff ab Werk aus | Eigene Testdaten, erster und letzter Track, Sektor 450; ohne Zustimmung keine Anfrage | P1 | M | CC-050 |
| CC-055 | AccurateRip freischalten | Bekannte CD bestätigt | P1 | S | CC-002, CC-051, CC-054, HW |
| CC-056 | Echte Prüfer an die Engine anbinden | Im Simulator: bekannte CD nach einem Durchgang fertig, unbekannte wird sicher gelesen | P0 | M | CC-032, CC-052 |
| CC-057 | Offset aus bekannten CDs bestimmen (KS 4.3) | 3 simulierte CDs ergeben den gesetzten Offset; eine CD ergibt „vorläufig“ | P1 | M | CC-052, CC-054 |
| CC-058 | FLAC schreiben und gegenlesen; Wahl des Encoders mit Messung | Bitgleich über 1000 Zufallsdateien; Encoder-Wahl in `spec.md` 5 begründet | P0 | M | CC-042 |
| CC-059 | Kodieren im Hintergrund mit begrenzter Warteschlange | Lesezeit im Simulator mit und ohne Kodieren gleich | P1 | M | CC-058 |
| CC-060 | `report`: Log als Text und JSON, auch nach Abbruch | Nachspielen des JSON ergibt dieselben Stufen; Text immer Englisch | P0 | L | CC-029, CC-050 |
| CC-061 | CUE für Einzeldateien und drei Arten, Pausen zu behandeln | Aufteilung lässt sich wiederherstellen; Tracklängen stimmen in allen drei Arten | P1 | M | CC-031, CC-042 |
| CC-062 | Vergleich mit einem anderen, unabhängigen Programm: saubere und beschädigte CD | A10 und A11 dokumentiert | P0 | M | CC-044, CC-050, HW |

## M5: Oberfläche

**Stand 01.01.2027:** CC-070 und CC-071 fertig. CC-072 fertig auf x64 und ARM64. CC-073 fertig (D45). CC-077 fertig am 31.12.2026, auch der Klick auf eine Stelle (R-U2). CC-074 fertig am 31.12.2026 mit selbst erzeugten Antworten; echte Anfragen warten auf eine Projektadresse (D54). CC-075 fertig am 01.01.2027 (D55). CC-076 fertig am 01.01.2027 mit selbst erzeugten Antworten (D62–D64); echte Anfragen warten wie bei CC-074.

**Aus M6, Stand 01.01.2027:** CC-091 fertig (D56–D60). CC-090 fertig (D61), das Cover in der App seit CC-076.

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-070 | `library`: SQLite, Migrationen, Profile, Einstellungen, Rips | Migration mit Sicherung; Einstellungen überstehen den Neustart | P0 | M | CC-012 |
| CC-071 | `session`: Ablauf vom Einlegen bis zur Datei | Vollständiger Rip gegen Simulator ohne Oberfläche; CLI nutzt dieselbe Logik | P0 | L | CC-056, CC-058, CC-060, CC-070 |
| CC-072 | Tauri-App, erzeugte Typen, Rechte auf das Nötige, simuliertes Laufwerk wählbar | App startet auf beiden Zielen; Playwright läuft gegen Simulator | P0 | L | CC-071 |
| CC-073 | Design, hell und dunkel, Deutsch und Englisch, Tastatur | axe ohne Befund in beiden Designs; Test findet fehlende Texte | P0 | M | CC-072 |
| CC-074 | MusicBrainz: Disc-ID, unscharfe Suche, Auswahl der Ausgabe | Selbst erzeugte Antworten; Vorschläge nach dem Einlegen ohne Klick | P0 | L | CC-051, CC-071 |
| CC-075 | CD-Ansicht: Trackliste, Bearbeiten, Mehrfachauswahl | Alle Felder per Tastatur änderbar | P0 | L | CC-073, CC-074 |
| CC-076 | Cover: suchen, zeigen, ersetzen, hineinziehen | Titelbild erscheint von selbst; eigenes Bild geht vor | P1 | M | CC-075 |
| CC-077 | Rip-Ansicht mit Fortschritt, Abbruch, Fehlerkarte | 4 Aktualisierungen je Sekunde bei 350.000 Sektoren; Karte zeigt die eingebauten Fehler | P0 | L | CC-073 |
| CC-078 | Laufwerk: Assistent in drei Schritten, Profil, Offset | Neuer Nutzer kommt ohne Anleitung zum ersten Rip | P0 | L | CC-057, CC-073 |
| CC-079 | Einstellungen, einfache Ansicht und Expertenansicht | Normalfall braucht keine Expertenoption | P1 | M | CC-073 |
| CC-080 | Verlauf als Liste, Wiedererkennen beim Einlegen | Gerippte CD wird sofort erkannt, Ergebnis und Log sind einsehbar | P1 | M | CC-070, CC-073 |

## M6: Übrige MVP-Features

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-090 | Tags schreiben, Cover einbetten und ablegen | Umlaute, Japanisch, mehrere Künstler; Datei und Tag enthalten dasselbe Bild | P0 | M | CC-058, CC-076 |
| CC-091 | Namensschema, Schema für Sampler, Vorschau, Windows-Regeln, Zielordner | `AC/DC: Live?` und `CON` ergeben gültige Namen; Vorschau gleich Pfad | P0 | M | CC-075 |
| CC-092 | Hilfe zu jeder Kerneloption, Info mit Lizenzen aller Bausteine | Jede Option hat eine Erklärung; Lizenzliste wird erzeugt | P1 | M | CC-079 |
| CC-093 | Installer für x64 und ARM64 | Installation, Start und Entfernen auf beiden Zielen ohne Emulation | P0 | M | CC-072 |
| CC-094 | Abnahme des MVP: alle Einträge P0 und P1 | Liste mit Nachweis je Eintrag; Ungeprüftes steht in `STATUS.md` | P0 | L | alle P0 und P1 |

## M7: Danach

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-100 | **Fertig 30.12.2026.** Reparatur mit CTDB-Parität, auch mit bekannten Stellen (KS 8.2) | A8; gemischte Fälle bis zur Grenze; Fehlversuch ändert nichts | P2 | L | CC-053, CC-056 |
| CC-101 | **Fertig 31.12.2026.** Rip fortsetzen (KS 7.5) | Abbruch bei 60 % verliert keinen bestätigten Sektor; fremde CD wird abgewiesen | P2 | M | CC-071 |
| CC-102 | Serienmodus mit automatischem Start, Auswerfen und Meldung | 10 simulierte CDs ohne Klick; Zweifelsfälle in einer Liste | P2 | L | CC-071 |
| CC-103 | MCP-Server | Agent rippt eine simulierte CD und liest das Ergebnis; ohne Token kein Zugriff | P2 | L | CC-071 |
| CC-104 | Verlauf und Archiv: Dateien prüfen, frühere Rips einsehen | Absichtlich beschädigte FLAC wird gefunden | P2 | M | CC-080 |
| CC-105 | Verlustbehaftete Formate, zweites Format, Warteschlange, Profile | Ein Rip ergibt zwei Formate; offene Aufträge überstehen einen Absturz | P2 | L | CC-059, CC-090 |
| CC-106 | Image mit CUE, versteckter Track, Bereich, nur testen | Image ist trackgenau abspielbar; Bereich hat exakte Länge | P2 | L | CC-061 |
| CC-107 | CD-Text als Quelle | Zeichensätze und mehrere Blöcke; Fuzz-Test | P2 | M | CC-074 |
| CC-108 | Andere Pressungen über AccurateRip | Verschobene Pressung wird mit Versatz bestätigt | P2 | M | CC-055 |
| CC-109 | ReplayGain und R128 | Höchstens 0,1 dB Abweichung vom Referenzwerkzeug | P2 | M | CC-090 |
| CC-110 | Metadaten-Komfort: Umformen, Sortieren, Nummern über mehrere CDs, Kommentar | Jede Umformung ist rückgängig zu machen | P2 | M | CC-075 |
| CC-111 | Cover verkleinern und wandeln, Wiedergabeliste | Kein Bild über der Grenze; Liste läuft in zwei Playern | P2 | S | CC-090 |
| CC-112 | Laufwerks-Komfort: Hochdrehen, Abkühlen, Autostart, Notschalter, Merkmalsliste | Simulierter Anlauffehler tritt nicht auf; Merkmalsliste enthält nur eigene Messungen | P2 | L | CC-044 |
| CC-113 | Abspielen: CD-Track und verdächtige Stellen; Glätten nur als Kopie | Stelle spielt mit 2 s Umfeld; Original bleibt unverändert | P2 | M | CC-077 |
| CC-114 | Track bei Fehler überspringen, Zeit in Frames, Prüfsumme im Log | Übersprungener Track ist „unvollständig“; geändertes Log fällt auf | P2 | M | CC-077 |
| CC-115 | Dateien vergleichen | Zwei Rips mit Versatz gelten als inhaltsgleich | P2 | M | CC-050 |
| CC-116 | Proxy mit Anmeldung | Abfrage hinter Windows-Proxy ohne Eingabe; Zugangsdaten nur im Windows-Tresor | P2 | S | CC-051 |

## M8: Später

| ID | Eintrag | Abnahme | Prio | Größe | Hängt ab von |
|---|---|---|---|---|---|
| CC-120 | Durchgänge und Laufwerke zusammenführen (KS 8.3) | Zwei Teilrips mit verschiedenen Fehlern ergeben eine bestätigte CD | P3 | L | CC-101 |
| CC-121 | TOC selbst ermitteln, nach Index kopieren, Pausen auf Stille prüfen | Falsche TOC im Simulator wird berichtigt | P3 | L | CC-106 |
| CC-122 | Ergebnisse und Metadaten einsenden, AcoustID | Nur nach Zustimmung und nur bei fehlerfreien Rips | P3 | M | CC-055 |
| CC-123 | Fremddaten: Logs anderer Programme lesen, Import und Export, Stapelabruf | Fremdes Log wird trackweise verglichen | P3 | M | CC-104 |
| CC-124 | Wellenform mit markierten Stellen, WAV nach CUE teilen, Songtexte | Stelle ist markiert; Teile ergeben das Original | P3 | L | CC-113 |
| CC-125 | Eigener Encoder, Expertenschalter | Fehlercode wird gemeldet, Quelle bleibt; jede Option steht im Log | P3 | M | CC-105 |
| CC-126 | Brennen: Rohling, Layout, Schreiben, CD-Text, Schreib-Offset, Kopie. Eigene Crate, eigene Freigabe | Rückgelesene CD hat dieselben Prüfsummen | P3 | L | CC-106 |
