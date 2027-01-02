# Status CopyCraft

Stand: 01.01.2027

## Fertig

- **Planung:** [spec.md](spec.md), [kernel-spec.md](kernel-spec.md), [backlog.md](backlog.md): freigegeben am 29.12.2026, Lizenz GPL-3.0-or-later.
- **M1 (Gerüst):** Workspace mit 13 Crates, `core`, Regeln als Test (`unsafe` nur in `scsi-win`, `rip` ohne SCSI und Windows). Einschränkungen unten.
- **M2 (Kernel im Simulator):** CC-020 bis CC-033 umgesetzt. 304 Fehlerpläne, A1–A7 und A9 erfüllt, siehe [kernel-acceptance.md](kernel-acceptance.md). Zwölf Abweichungen und Ergänzungen in [spec.md](spec.md), Abschnitt 8, D9–D20. Freigegeben am 29.12.2026.
- **M3 ohne Hardware:** CC-042 (WAV-Ausgabe) und CC-043 (`copycraft drives`, `probe`, `rip` mit `--simulate`). Eine simulierte CD lässt sich in WAV-Dateien rippen; Windows öffnet sie mit richtiger Länge.
- **CC-040 fertig (29.12.2026):** `scsi-win` findet CD-Laufwerke und reicht die erlaubten Befehle durch; `copycraft drives` listet sie mit eingelegter CD, `--drive` wählt eines.
  - Abgenommen an einem echten Laufwerk (HL-DT-ST BH10LS38) ohne Administratorrechte, siehe [measurement-real-drive.md](measurement-real-drive.md).
  - Vorher geprüft an einem in Windows eingehängten ISO-Abbild: Kennung, Inhaltsverzeichnis und Fehlermeldung kommen an, ohne Administratorrechte. Audio lesen ging damit nicht.
  - Dabei behoben: Dauertöne kosteten Laufwerke ohne nahtlosen Lesestrom das Hundertfache an Lesungen (D36).
- **CC-044 begonnen (29.12.2026):** Erste echte CD zweimal gerippt, alle FLAC-Dateien byte-gleich, je rund 6 Minuten. Kein **(S)**-Wert geändert.
  - 30.12.2026, CD mit Strich präpariert: Kein als sicher eingestufter Track war falsch, ein in beiden Durchgängen falscher Track wurde gerettet. Nach 55 Minuten von Hand abgebrochen, 1 % der Sektoren noch unsicher.
  - Dabei gefunden: Neulesen zu langsam und ohne Anzeige, keine Zeitgrenze je CD, Cache zu klein gemessen, Pausen hinter Kennungen „unbekannt“ (CC-045 bis CC-049).
- **CC-045 fertig am Simulator (30.12.2026):** Beim Neulesen wird je Runde kein Sektor mehrfach gelesen, siehe D37 in [spec.md](spec.md), Abschnitt 8.
  - Bei verstreuten Schäden und großem Cache rund fünfmal so schnell. Liegen sehr viele Stellen nur 100 Sektoren auseinander, dauert es im Simulator bis zu 2,7-mal so lang, dafür bleiben weniger Sektoren unsicher.
  - Am echten Laufwerk bestätigt: Die präparierte CD war nach 32 Minuten fertig, vorher nach 55 noch nicht.
- **CC-047 fertig (30.12.2026):** Das Neulesen endet je CD nach 10, 60 oder 240 Minuten, je nach Stufe. `--reread-limit` ändert die Grenze (D38).
- **CC-046 fertig (30.12.2026):** Beim Neulesen zeigt die Kommandozeile alle 9 Sekunden Runde, offene Stellen und offene Sektoren. Jede Runde steht als `reread_round` im JSON. Hängt ein einzelner Befehl, kommt die Zeile erst danach.
- **CC-049 fertig (30.12.2026):** Verdecken nur Kennungen den Beginn einer Pause, stehen ihre kürzeste und längste mögliche Länge in Log und JSON (D40).
- **CC-070 fertig (30.12.2026):** `library` merkt sich Einstellungen, Laufwerksprofile und Rips in SQLite. Vor jeder Umstellung auf eine neue Version entsteht eine Kopie der alten Datei. Kommandozeile und App nutzen das erst mit CC-071.
- **CC-071 fertig (30.12.2026):** `probe` und `rip` merken sich Laufwerk und Rips in der Bibliothek. Ein Laufwerk wird nur einmal gemessen und lernt aus jedem Rip dazu, wie weit seinen C2-Meldungen zu trauen ist. `--library` wählt eine andere Datei. Metadaten kommen mit CC-074 dazu.
- **CC-048 fertig (30.12.2026):** Nachgemessen: Der Cache-Test hatte recht, die Warnungen kamen vermutlich vom Vorauslesen (D39). Bemerkt die Überwachung einen größeren Cache, steht er danach im gemerkten Profil.
- **Stiller Fehler behoben (30.12.2026):** An der präparierten CD waren 251 Sektoren falsch und trotzdem `repeated`, in Tracks, die insgesamt als unsicher galten. Das Laufwerk hatte sie gemeldet. Solche Meldungen zählen jetzt (D43). Ein weiterer Rip zeigt: D43 fängt nicht alles, 4 von 270 falschen Sektoren blieben (nachgerechnet, der Rip lief mit einem veralteten Programm). Eine strengere Regel ist gemessen, aber nicht eingebaut; dafür braucht es eine andere CD ([Messung](measurement-real-drive.md)).
- **CC-072 fertig auf x64 (30.12.2026):** Desktop-App mit Tauri: Laufwerk oder simulierte CD wählen, Tracks auslesen, Fortschritt, Abbruch, Ergebnis je Track. Deutsch und Englisch, hell und dunkel sind angelegt; Gestaltung und axe-Prüfung kommen mit CC-073.
- **CC-073 fertig, CC-077 begonnen (30.12.2026):** Neon-Design, dunkel und hell, Deutsch und Englisch umschaltbar, axe ohne Befund in beiden Designs, alles per Tastatur bedienbar. Die CD erscheint als Spirale unter dem Laser, je Track als Band; die Fehlerkorrektur zeigt Schadstellen, Durchgänge und offene Sektoren. Alles stammt aus Ereignissen der Engine. `window_pass` nennt dafür jetzt auch den Schaden (`damage`), nicht nur den gelesenen Bereich.
  - Dabei aufgefallen und behoben (D46): Die Engine hörte an strittigen Stellen auf, bevor genug gleiche Lesungen für `repeated` da waren. Im Simulator sind jetzt 6.382 statt 2.482 richtige Sektoren belegt, ohne einen zusätzlichen Fehler; die Audiodaten selbst ändern sich nicht. An den bisherigen echten Rips hätte es nichts geändert.
  - Echter Winkel (D47): Ein Schalter zeigt Striche und Kratzer dort, wo sie auf der CD liegen. Geprüft mit den Sektoren aus `rip8` und mit Strichen im Simulator (`stroke` je Fehler, Beispiel `apps/desktop/demo/stroke.toml`). Erster Rip einer echten CD mit der App am 30.12.2026: kein falscher Sektor als `repeated`.
  - Playwright bedient die echte App am simulierten Laufwerk. Das Fenster darf nur die eigenen Befehle und den Dialog zum Öffnen aufrufen.
  - Dabei behoben: Ein abgebrochener Rip brauchte bei voller CD bis zu 10 Sekunden zum Beenden, jetzt unter einer. Gefordert sind 2 (R-U7).
  - Am echten Laufwerk hat die App noch keine CD gelesen. Auf ARM64 startet sie und besteht die Oberflächentests, lokal und in der CI.
- **Fertigstellen und Restzeit (30.12.2026, D51):** Während der Fehlerkorrektur zeigt die App, wie lange sie höchstens noch dauert. „Jetzt fertigstellen“ beendet das Neulesen und speichert alle Tracks. „Jetzt fertigstellen“ ist seit 31.12.2026 auch an einer echten CD geprüft. Die Kommandozeile hat dafür keine Taste.
- **Zweite beschädigte CD, 17 Tracks und ein Datentrack (30.12.2026):** 3 Tracks bestätigt, 14 unsicher, Zahlen in [measurement-real-drive.md](measurement-real-drive.md). CTDB erkennt CDs mit Datentrack. Die Reparatur gelang nicht: zu viele Schäden für 8 Prüfworte je Spalte.
- **Bestätigte Tracks bleiben (30.12.2026, D52):** Verfehlt das Laufwerk seine Stelle, beginnt der Rip neu, behält aber Tracks, die CTDB schon bestätigt hat. Anlass war die zweite beschädigte CD, die so Track 4 und 6 verlor. Geprüft im Simulator, noch nicht an der echten CD.
- **Funkenflug (31.12.2026):** Trifft der Laser auf Schaden, fliegen in beiden Ansichten Funken, die zu Boden fallen und abprallen. Wer in Windows Animationen abschaltet, sieht keine.
- **CC-101 fertig (31.12.2026):** Ein unterbrochener Rip lässt sich fortsetzen (D53), in der App über „Fortsetzen“, auf der Kommandozeile mit `--resume`. Anlass: Windows Update startete den PC mitten im Rip neu.
  - Geprüft im Simulator: an beliebigen Stellen bis zu sechsmal abgeschossen, am Ende dieselben Tracks bestätigt wie ohne Unterbrechung. In der App mit simulierter CD und hart beendetem Programm. An einer echten CD noch nicht.
  - Beim Speichern der Tracks zeigt die App jetzt den Fortschritt. In der Entwicklerfassung dauerte es an einer ganzen CD Minuten, weil fremde Bibliotheken dort nicht optimiert wurden; das ist geändert.
  - Zwei Rips der zweiten beschädigten CD zusammenzuführen (CC-120), brachte nachgerechnet keinen weiteren bestätigten Track, Zahlen in [measurement-real-drive.md](measurement-real-drive.md).
  - Die App merkt sich den Ordner seit CC-091 in der Bibliothek, beim Start jedes Rips.
- **CC-075 fertig (01.01.2027):** Alle Angaben zur CD und zu den Tracks sind in der App änderbar, auch nur mit der Tastatur: F2 führt zum Titel, Pfeil auf und ab zum nächsten Track. Ein Feld lässt sich für alle angehakten Tracks auf einmal setzen (D55).
  - Die Bibliothek merkt sich die Angaben einer echten CD unter ihrer Disc-ID; beim nächsten Einlegen gehen sie jeder anderen Quelle vor (R-M1). Geprüft ohne echtes Laufwerk.
  - Die Bibliothek hat dafür Version 2. Beim ersten Öffnen entsteht eine Sicherung; ältere Fassungen von CopyCraft öffnen sie danach nicht mehr.
  - Während des Auslesens und im Ergebnis sind die Angaben nur zu lesen. In Dateinamen und Tags stehen sie seit CC-091 und CC-090.
- **CC-076 fertig (01.01.2027):** Mit der gewählten Ausgabe erscheint ihr Titelbild ohne Klick (D62). Ein eigenes Bild aus einer Datei oder per Hineinziehen geht vor und wird für die CD gemerkt, „Entfernen“ ebenso (D63, D64).
  - Echte CDs fragen das Archiv seit dem 01.01.2027 (D65). **Noch nie echt gelaufen:** geprüft nur mit selbst erzeugten Antworten; die Adressen und Weiterleitungen stammen aus der Dokumentation des Dienstes.
  - Hineinziehen ist mit nachgestellten Ereignissen im echten Fenster geprüft, noch nicht von Hand aus Explorer und Browser. WebP wird abgelehnt (CC-111).
  - Eine simulierte CD bringt ihr Bild mit: `cd.cover.jpg` oder `cd.cover.png` neben `cd.toml`.
  - Startet der Rip, bevor das Bild da ist, kommen die Dateien ohne Bild.
  - Die Bibliothek hat dafür Version 3, mit Sicherung beim ersten Öffnen; ältere Fassungen von CopyCraft öffnen sie danach nicht mehr.
- **CC-091 und CC-090 fertig (01.01.2027):** Die Angaben stehen jetzt in Ordnern, Dateinamen und Tags (D56–D61).
  - Die App zeigt vor dem Start, wie die Dateien heißen werden, und rechnet dafür mit derselben Funktion wie der Rip. Schema, Schema für Sampler und Ersatzzeichen sind unter „Dateinamen“ änderbar. Ordner und Schema überstehen den Neustart.
  - `AC/DC: Live?` wird zu `AC-DC - Live`, `CON` zu `CON_`. Eigenschaftstests prüfen mit Zufallstexten, dass kein Name gegen Windows-Regeln verstößt oder den Ordner verlässt.
  - Tags in FLAC mit Umlauten, Japanisch und mehreren Künstlern, gegengelesen mit Symphonia. WAV-Dateien bekommen keine Tags.
  - **Cover:** Dasselbe Bild steht in jeder FLAC-Datei und als `cover.jpg` oder `cover.png` daneben. Auf der Kommandozeile mit `--cover DATEI`, in der App seit CC-076.
  - Die Kommandozeile nimmt die Angaben aus der Bibliothek, wenn sie die CD kennt. `--scheme` ändert das Schema, `--no-names` schaltet Namen ab.
  - **Einschränkung:** Der Stand eines unterbrochenen Rips liegt im gewählten Ordner. Bis er fortgesetzt oder verworfen ist, braucht eine andere CD einen anderen Ordner.
  - Geprüft nur mit simulierten CDs.
- **CC-077 fertig (31.12.2026):** Nach dem Auslesen nennt ein Klick auf das Bild eines Tracks Zeit, Sektoren, Ergebnis, Lesungen, C2 und Grund dieser Stelle (R-U2). „Vorige“ und „Nächste“ gehen alle auffälligen Stellen durch, auch per Tastatur. Im Simulator sind es genau die eingebauten Fehler. Die Zahl der Lesungen gibt es nur für Sektoren, bei denen etwas auffiel.
- **CC-074 fertig (31.12.2026):** Nach dem Einlegen erscheinen Vorschläge von MusicBrainz ohne Klick, zuerst über die Disc-ID, sonst über ähnliche Tracklängen. Bei mehreren Ausgaben entscheidet der Nutzer mit Land, Datum, Label, Katalognummer und Strichcode. Die Titel stehen danach in der Trackliste, in Dateinamen und Tags.
  - Echte CDs fragen MusicBrainz seit dem 01.01.2027 nach dem Einlegen von selbst (D65). Gesendet wird nur das Inhaltsverzeichnis. **Noch nie echt gelaufen:** geprüft nur mit selbst erzeugten Antworten.
  - Eine simulierte CD bringt ihre Antwort mit: `cd.musicbrainz.json` neben `cd.toml`, Beispiel `apps/desktop/demo/scratched.musicbrainz.json`.
  - Der Schalter „Namen und Titelbild online suchen“ im Bereich „Album“ stellt MusicBrainz und das Cover Art Archive zusammen ab, auch ohne eingelegte CD (D66). Geprüft im echten Fenster mit vorgetäuschtem Laufwerk: Ausgeschaltet wird auch nach einem Neuladen nichts gefragt.
- **CC-100 fertig (30.12.2026):** Reparatur mit CTDB-Parität (D49). Die CD mit dem Strich, frisch gelesen: 13 von 14 Tracks bestätigt und bitgleich mit `rip4`. In Track 1 bleiben 2 falsche Samples in Sektor 5, den CTDB nicht abdeckt; der Sektor ist als unsicher gemeldet. Ohne Reparatur waren es 20.950 Samples. Zahlen in [measurement-real-drive.md](measurement-real-drive.md).
  - Dabei behoben: Die Engine beendete die Reparatur, sobald ein einziger Track repariert war.
  - Die Reparatur läuft als Standard vor dem Neulesen (D50): dieselbe CD in 4:20 statt 30:43 Minuten, Ergebnis bitgleich. Umstellbar in der App („Reparaturversuch zuerst“) und mit `--repair last`.
  - Dass die Reparatur während des Neulesens erneut versucht wird, ist nur im Simulator geprüft. Bei der echten CD reichte der erste Versuch.
  - In der App noch nicht mit einer echten CD gelaufen.
- **CC-053 fertig (30.12.2026):** CTDB an einer echten Antwort geprüft und angeschlossen (D48). `rip4` ist in allen 14 Tracks bestätigt, von 726 Rips. Zwei Tracks, mit der Kommandozeile neu gelesen, waren nach einem Durchgang und 27 Sekunden bestätigt.
  - Dabei behoben: Am Ende der CD zählt mehr nicht mit als angenommen. Der letzte Track hätte sonst bei neun von zehn CDs als abweichend gegolten.
  - App und Kommandozeile fragen CTDB bei echten CDs von selbst, abschaltbar in der App und mit `--no-ctdb`. Simulierte CDs nie. Gesendet wird nur das Inhaltsverzeichnis, unverschlüsselt: Das Zertifikat des Servers gilt nicht für `db.cuetools.net`.
  - Der BH10LS38 liegt nach dieser CD um 667 Samples daneben. Eine zweite CD ergab denselben Wert. Das ist vorläufig, bis drei CDs es bestätigen.
  - In der App noch nicht mit einer echten CD gelaufen.
- **M4 ohne Hardware und ohne Dienste (29.12.2026):** CC-050 bis CC-052, CC-054 und CC-056 bis CC-061, außer CC-053 und CC-055.
  - Ausgabe: FLAC und WAV, jede Datei wird vor dem Benennen gegengelesen. Log als Text und JSON immer neben den Dateien, CUE, drei Arten für Pausen.
  - Prüfung: CTDB und AccurateRip v1/v2 an die Engine angebunden, auch bei anderer Pressung. Offset aus drei bekannten CDs. Alles nur mit selbst erzeugten Antworten geprüft, es ging keine Anfrage hinaus.
  - AccurateRip ist aus. CTDB fragt seit CC-053 von selbst.
  - Abweichungen D27–D35 in [spec.md](spec.md), Abschnitt 8.
- **CI (01.01.2027):** grün auf Linux, Windows x64 und Windows ARM64: Formatierung, Clippy, Tests, `cargo deny` und die Oberflächentests an der echten App. Geprüft am Stand `39d16dd`.
  - Stand `5aaa88d` war rot, weil Oberflächentests auf langsamen Runnern in ihr Zeitlimit liefen. Die verkratzte Test-CD ist seitdem kürzer, und die Tests warten länger. Die 2 Sekunden für den Abbruch (R-U7) prüft nur noch der Lauf am eigenen Rechner, in der CI gelten 15.
  - Auf den GitHub-Rechnern laufen die Jobs als Administrator. WebView2 nimmt Startargumente dort nur aus einer Windows-Richtlinie an; die CI setzt sie vor den Oberflächentests.

- **Blockiertes Laufwerk (02.01.2027):** Beim Suchen und Einlesen sagt die App, worauf sie wartet, und nach 10 Sekunden, woran es liegen kann. Das Fenster schließt dabei sofort; nur ein Rip wird vorher geordnet beendet.
  - Anlass: Windows las nach dem Einlegen einer CD mit Datenspur neun Minuten lang mit Fehlern am Dateisystem. Zwei Starts von 0.1.0 in dieser Zeit hingen ohne Anzeige.
  - Geprüft mit einer Pipe, die nie antwortet. Am echten Laufwerk nicht nachgestellt; welcher Aufruf dort feststeckte, ist offen.
- **Unlesbare CD (02.01.2027):** Scheitern alle Leseversuche an verteilten Stellen, endet der Rip mit einer Erklärung statt minutenlang je Track nach Pausen zu suchen. Dasselbe gilt für die Laufwerksmessung (Kernel-Spezifikation 6.3).
  - Anlass: eine CD, bei der das echte Laufwerk jeden Lesebefehl nach 5 bis 6 s ablehnte. 0.1.0 suchte dort 43 Minuten nach Pausen.
  - Geprüft am Simulator mit denselben Wartezeiten und am 02.01.2027 mit der echten CD (HL-DT-ST BH10LS38): Rip nach 48 s beendet, Laufwerksmessung nach 32 s. Eine andere CD las dasselbe Laufwerk danach ohne Lücken (Track 1, 45 s), die Ursache liegt also an der CD oder daran, wie das Laufwerk mit ihr zurechtkommt.

## Wartet auf Entscheidung

- **`AGENTS.md`, `CLAUDE.md`, `.gitattributes`:** fehlen noch. Das Anlegen wurde automatisch blockiert und braucht eine ausdrückliche Zustimmung.

## Als Nächstes

- Am PC mit CD-Laufwerk (Anleitung in [test-real-drive.md](test-real-drive.md)): CC-041 und der Rest von CC-044 mit der präparierten CD, CC-055 und CC-062.
- Ebenfalls ohne Laufwerk möglich: M5 am Simulator, als Nächstes CC-078 (Laufwerksassistent) oder CC-079 (Einstellungen).
- Parallel durch den Nutzer: Laufwerk beschaffen (CC-001), Zustimmung für AccurateRip anfragen (CC-002).

## Offen

- Tempoabsenkung, Timeouts, Zeitschwellen des Cache-Tests, Jitter bei Stille, C2-Test, AccurateRip-Werte.
- Gegenprobe mit echtem USB-Laufwerk; gemessen ist bisher nur ein internes an SATA.
- **AccurateRip:** Zugriff nur nach Zustimmung des Betreibers. Bis dahin ab Werk aus.
- Kernel-Abnahme A10 und A11 (Vergleich mit einem anderen Programm): brauchen echte Hardware.
- Startwerte **(S)** in `kernel-spec.md`: im Simulator bestätigt. An einem echten Laufwerk erst teilweise gefordert; D13 hielt dort nicht stand (D43).
- Kernel-Abnahme A8 (Reparatur): mit CC-100 im Simulator und an einer echten CD erfüllt.
- **CTDB:** an zwei CDs geprüft, eine davon mit Datentrack. Offen sind CDs, deren erster Track nicht bei Sektor 0 beginnt, und eine Reparatur mit 8 statt 16 Prüfworten.
- **AccurateRip:** Kennungen bei Enhanced CDs und die Zählung in Sektor 450 sind ungeprüft (CC-055).
- FLAC-Encoder: an echter Musik bisher nur die Größe einer CD gemessen (54,5 %), das Tempo nur an künstlichen Klängen.
- Kennung für alle Dienste, auch CTDB, ist `CopyCraft/0.1.0 ( https://github.com/christianerbsmehl/CopyCraft )`.
