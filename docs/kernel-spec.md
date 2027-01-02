# CopyCraft: Kernel-Spezifikation

Stand: 29.12.2026 · Status: **freigegeben** · Rahmen: [spec.md](spec.md)

Diese Datei genügt, um den Kernel zu bauen.

**Startwerte:** Mit **(S)** markierte Zahlen sind im Simulator oder mit echter Hardware noch zu kalibrieren. Sie sind Konstanten an einer Stelle im Code (`RipParams`), nie verstreut.

## 1. Ziel und Grenzen

- K1. Der Kernel liefert zu jedem Sektor Daten **und** eine begründete Vertrauensstufe.
- K2. Er gibt nie „OK“ aus, wenn nur Gleichheit belegt ist. Gleiche Lesungen beweisen keine richtigen Daten.
- K3. Er arbeitet so kurz wie möglich: erst prüfen, dann gezielt wiederholen.
- K4. Er ist ohne Hardware vollständig testbar und bei gleichem Startwert reproduzierbar.

**Was kein Verfahren leistet:** Liefert ein Laufwerk immer denselben falschen Wert, meldet es kein C2 dazu und kennt keine Datenbank die CD, dann ist der Fehler nicht erkennbar. Der Kernel sagt das ehrlich: Stufe „mehrfach gleich gelesen“, Anzeige „ungeprüft“.

## 2. Begriffe

| Begriff | Bedeutung |
|---|---|
| Sektor | 2352 Byte = 588 Samples zu 4 Byte (links, rechts, je 16 Bit, Little Endian), 75 je Sekunde |
| LBA | Sektoradresse, 0 = Beginn von Track 1 bei Standard-Pause. Negativ bis −150 |
| Position | Sample-Position auf der CD **nach** Offset-Korrektur. Der Kernel rechnet innen nur damit |
| Lese-Offset `O` | Samples. Korrigiertes Sample `n` = rohes Sample `n + O` |
| Lesung | ein Ergebnis für einen Sektor: Daten, C2-Bits, Laufwerk, Offset, Tempo, Epoche, Dauer |
| Epoche | Zähler je Laufwerk. Er steigt, wenn seit der letzten Lesung derselben Stelle mindestens `cache_flush` andere Sektoren gelesen wurden |
| unabhängig | Lesungen aus verschiedenen Epochen. Nur sie zählen in der Abstimmung mehrfach |
| Fenster | zusammenhängender Bereich, der beim Nachlesen als Ganzes gelesen wird |

## 3. Schnittstellen des Kernels

```
rip-Engine ──> Drive (Trait) <── MmcDrive ──> ScsiTransport (Trait) <── Windows  (einzige Crate mit unsafe)
     │                                                              <── Simulator
     ├──> Verifier (Trait)  <── verify (AccurateRip, CTDB) oder Attrappe
     ├──> Clock (Trait)     <── Systemuhr oder virtuelle Uhr
     └──> EventSink (Trait) <── CLI, MCP, Tauri, Log
```

### 3.1 `Drive`: alles, was die Engine vom Laufwerk weiß

| Methode | Zweck |
|---|---|
| `identity()` | Hersteller, Modell, Firmware |
| `toc()` | Sitzungen, Tracks, Art, Pre-Emphasis, Kopierschutzbit, Lead-out |
| `read(lba, count, want) -> ReadResult` | Audio, wahlweise C2 und Q-Kanal, dazu die gemessene Dauer |
| `set_speed(speed) -> tatsächliches Tempo` | setzen und zurücklesen |
| `mcn()`, `isrc(track)`, `cd_text()` | Kennungen |
| `lock(bool)`, `eject()`, `ready()` | Schublade und Bereitschaft |

`DriveError` unterscheidet: `Unreadable{lba}`, `Unsupported`, `Timeout`, `NotReady`, `MediumChanged`, `Disconnected`, `Denied`, `Other{sense}`. Die Engine kennt weder SCSI noch Windows.

### 3.2 `ScsiTransport`: die schmale Naht nach unten

Eine Methode: Befehl, Richtung, Puffer, Zeitlimit hinein; Status, Sense, Dauer heraus. Befehle bauen und Antworten deuten ist reiner, sicherer Code in `MmcDrive`.

**Warum die Naht hier liegt:** Der Simulator beantwortet dieselben SCSI-Befehle wie ein echtes Laufwerk. So prüfen die Tests auch den Befehlsaufbau, und die Crate mit `unsafe` bleibt sehr klein.

**Sperrliste nach Positivprinzip:** `MmcDrive` sendet nur die Befehle aus der Tabelle. Schreibende Befehle und Firmware-Befehle gibt es im Kernel nicht; der Transport weist sie ab, auch wenn ein Fehler sie erzeugte.

| Aufgabe | Befehl |
|---|---|
| Bereitschaft, Kennung | TEST UNIT READY `00`, INQUIRY `12`, REQUEST SENSE `03` |
| Merkmale | GET CONFIGURATION `46` (Merkmal `001E`: C2, CD-Text), MODE SENSE(10) `5A` Seite `2A` (Accurate Stream, C2, Puffergröße) |
| TOC, CD-Text | READ TOC/PMA/ATIP `43`, Format 0, 2 und 5 |
| MCN, ISRC | READ SUB-CHANNEL `42`, Format 2 und 3 |
| Audio | READ CD `BE`, Sektorart CD-DA; Kennbyte `10` nur Audio, `12` mit C2 (294 Byte), Subchannel-Wahl 2 für Q (16 Byte) |
| Audio, Ersatz | READ CD MSF `B9`, READ(10) `28` mit passender Blockgröße, READ CD-DA `D8` |
| Tempo | SET CD SPEED `BB`, ersatzweise SET STREAMING `B6` |
| Schublade | PREVENT/ALLOW `1E`, START STOP UNIT `1B` |

**Befehlswahl**: READ CD zuerst. Ein Ersatzbefehl kommt nur zum Zug, wenn READ CD auf drei Teststellen mit „nicht unterstützt“ endet. Der gewählte Befehl steht im Laufwerksprofil und im Log.

**Blockgröße:** `min(26, abrunden(64 KiB / Bytes je Sektor))`. Das ergibt 26 Sektoren nur mit Audio und 24 mit C2 oder mit C2 und Q. Meldet der Adapter eine kleinere Grenze, gilt sie.

## 4. Laufwerksprofil

Das Profil gilt je Hersteller, Modell und Firmware. Es entsteht bei der Einrichtung mit einer beliebigen Audio-CD ab 10 Minuten. Gemeldete Merkmale sind nur Hinweise; gemessen wird immer.

| Feld | Bestimmung | Vorgabe, wenn unbekannt |
|---|---|---|
| `read_command` | siehe 3.2 | Rip nicht möglich |
| `accurate_stream` | 20 Stellen je dreimal mit Sprung dazwischen lesen; Versatz jeder Lesung gegen die erste suchen. Immer 0 = ja | nein |
| `cache_sectors` | siehe 4.1 | unbestimmt, Laufwerk **unsicher** |
| `c2` | siehe 4.2: `trusted`, `untrusted`, `none` | `untrusted` |
| `offset` | siehe 4.3 | 0, sichtbar als „nicht bestimmt“ |
| `overread_in`, `overread_out` | siehe 4.4 | nein |
| `speeds` | Stufen setzen und zurücklesen | nur Höchsttempo |
| `q_shift` | mittlerer Abstand zwischen angefragter Adresse und Q-Adresse | 0 |

### 4.1 Cache messen

1. Block bei `x` lesen, dann `n` Sektoren an entfernter Stelle, dann Block bei `x` erneut mit Zeitmessung.
2. `n` durch Verdoppeln, dann Halbieren eingrenzen, von 0 bis **4096 Sektoren** (rund 9,6 MB) **(S)**. Je Stufe 5 Messungen, Median.
3. Eine Antwort gilt als „aus dem Cache“, wenn sie schneller ist als **die Hälfte** der Zeit, die das Laufwerk bei seinem Höchsttempo für den Block braucht **(S)**.
4. `cache_sectors` ist das größte `n` mit Cache-Antwort. Ist auch bei 4096 noch Cache im Spiel oder schwankt das Ergebnis, bleibt der Wert unbestimmt.

Daraus folgt `cache_flush = aufrunden(1,25 · cache_sectors) + 26`, mindestens 64 **(S)**.

**Wächter im Betrieb:** Kommt eine Wiederholung schneller als physikalisch möglich, zählt sie nicht als unabhängig. Beim dritten Mal in einem Rip wird `cache_flush` verdoppelt und das im Log vermerkt. So fällt ein falsch gemessener Cache auf.

Die höchste so erreichte Zahl kommt als größerer `cache_sectors` ins gemerkte Profil. Eine neue Messung senkt ihn nicht, ein unbestimmter Cache bleibt unbestimmt.

**Unsicheres Laufwerk:** Ohne externe Bestätigung endet jeder Sektor höchstens bei „unsicher“.

> **Warum messen?** Ein Fenster fester Größe übersieht größere Caches.

### 4.2 C2 prüfen

C2 ist nur dann `trusted`, wenn eine **beschädigte** CD zeigt, dass Meldungen und tatsächliche Fehler zusammenpassen. Vergleichsmaßstab ist das Ergebnis nach dem Nachlesen.

- Mindestens 50 fehlerhafte Sektoren **(S)**, davon mindestens **95 %** mit C2-Meldung **(S)**.
- Fehlen beschädigte Stellen, bleibt C2 `untrusted`. Das ist kein Fehler: Der Rip ist dann nur vorsichtiger.
- Das Profil lernt mit: Nach jedem Rip mit Fehlern werden die Zählungen fortgeschrieben.

| Stand | Wirkung |
|---|---|
| `trusted` | Eine Meldung senkt das Gewicht der Bytes und begrenzt die Stufe (7.3). Schweigen spart trotzdem **keine** zweite Lesung |
| `untrusted` | Eine Meldung löst Nachlesen aus und senkt das Gewicht nur halb. Schweigen hat keine Bedeutung |
| `none` | nur Datenvergleich |

> **Warum so streng?** Wer sich auf C2 verlässt und nur einmal liest oder Meldungen verwirft, sobald Wiederholungen gleich sind, erzeugt stille Fehler.

### 4.3 Offset bestimmen

1. Eine bekannte CD lesen, Umgebung von ±5 Sektoren mitlesen.
2. Kandidaten aus AccurateRip (Prüfsumme von Sektor 450 jedes Tracks über alle Verschiebungen) und aus CTDB (kleine Prüfwort-Probe in der Antwort, aus der sich der Versatz berechnen lässt) sammeln.
3. Ein Offset gilt als **bestimmt**, wenn 3 verschiedene CDs ihn unabhängig ergeben. Bei einer CD heißt er „vorläufig“, weil Pressungen sich unterscheiden.
4. Handeingabe ist immer möglich.

CTDB prüft unabhängig vom Offset. Ein unbekannter Offset verhindert deshalb keine Bestätigung, nur die Gleichheit der Prüfsummen mit anderen Programmen.

### 4.4 Overread

Je 10 Sektoren vor LBA 0 und nach dem Lead-out-Beginn lesen, dreimal, jeweils mit Audio in der Nachbarschaft. „Kann es“ heißt: kein Fehler, gleiche Daten und stimmiger Anschluss. Erst dann wird Overread benutzt. Sonst füllt der Kernel **nur** die fehlenden Samples (höchstens `|O|`) mit Stille und zählt sie.

> **Am Rand sektorweise lesen:** Sonst kostet ein verweigerter Overread den ganzen Block.

## 5. Zustandsautomat des Rips

```mermaid
stateDiagram-v2
    [*] --> Prepare
    Prepare --> Structure: CD, TOC und Profil in Ordnung
    Structure --> FastPass
    FastPass --> Verify
    Verify --> Finalize: alles bestätigt
    Verify --> SecondPass: unbestätigte Tracks
    SecondPass --> Refine: Abweichungen oder C2
    SecondPass --> Verify2: alles gleich
    Refine --> Verify2
    Verify2 --> Finalize: bestätigt oder unbekannt und stabil
    Verify2 --> Escalate: Datenbank widerspricht oder Reste
    Escalate --> Verify2: neue Lesungen
    Escalate --> Repair: Parität vorhanden
    Repair --> Verify2
    Escalate --> Finalize: Mittel erschöpft
    Finalize --> [*]
    Prepare --> Failed
    FastPass --> Aborted
    SecondPass --> Aborted
    Refine --> Aborted
    Escalate --> Aborted
```

`Aborted` und `Failed` sind aus **jedem** Zustand erreichbar. Beide speichern, was schon gelesen ist, geben die Schublade frei und schreiben ein Log.

| Zustand | Eintritt | Arbeit | Weiter |
|---|---|---|---|
| **Prepare** | Auftrag | bereit?, TOC, Profil, Platz für Zwischen- und Zieldateien, alle Rückfragen **vorab**, Schublade sperren | Structure oder Failed |
| **Structure** | TOC gelesen | Pausen, Indizes, MCN, ISRC (Abschnitt 9). Scheitert das, läuft der Rip mit Hinweis weiter | FastPass |
| **FastPass** | | jeden gewählten Sektor einmal mit C2 lesen, Höchsttempo, Prüfsummen fortlaufend | Verify |
| **Verify** | Durchgang fertig, je Track sobald möglich | `Verifier` fragen, Ergebnis auf Sektoren abbilden (7.4) | Finalize oder SecondPass |
| **SecondPass** | Tracks ohne Bestätigung | diese Tracks einmal ganz lesen, neue Epoche, mit Lesung 1 vergleichen | Refine oder Verify2 |
| **Refine** | verdächtige Sektoren | Fenster nachlesen und gemeinsam auswerten (Abschnitt 6, 7) | Verify2 |
| **Verify2** | neue Daten | wie Verify | Finalize oder Escalate |
| **Escalate** | Datenbank widerspricht oder Sektoren „unsicher“/„fehlend“ | nächstes Mittel aus Abschnitt 8 | Verify2, Repair oder Finalize |
| **Repair** | ganze CD gelesen, Parität verfügbar | CTDB-Reparatur (8.2) | Verify2 |
| **Finalize** | | Stufen festschreiben, Ergebnis übergeben, Schublade frei | Ende |

**Verdächtig** ist ein Sektor, wenn: Lesungen sich unterscheiden, C2 gemeldet wurde, der Lesebefehl scheiterte, der Anschluss an den Nachbarn nicht stimmt oder die CTDB-Parität ihn als falsch benennt.

**Kein Netz oder CD unbekannt:** Verify liefert „unbekannt“. Der Ablauf geht über SecondPass, der Rip ist also von selbst sicher. Zeitlimit für die Abfrage: 10 s, sie läuft parallel zum Lesen.

**Betriebsarten**

| Art | Ablauf |
|---|---|
| **Automatik** (Vorgabe) | wie oben |
| **Immer sicher** | SecondPass auch für bestätigte Tracks. Beide Prüfsummen stehen im Log |
| **Nur schnell** | endet nach Verify. Unbestätigte Sektoren bleiben „unsicher“ |

> Die Prüfung entscheidet, ob Wiederholen überhaupt nötig ist.

## 6. Lesen und Nachlesen

### 6.1 Anschluss zwischen Blöcken

- Mit `accurate_stream`: Blöcke schließen lückenlos an. Alle 1000 Sektoren wird mit 1 Sektor Überlappung geprüft **(S)**.
- Ohne: Jeder Block überlappt den vorigen um 3 Sektoren. Der Versatz wird im Bereich ±588 Samples gesucht **(S)**. Eindeutig ist er, wenn genau ein Versatz über mindestens 588 Samples passt.
- Verfehlt das Laufwerk trotz `accurate_stream` seine Stelle, beginnt der Rip neu, jetzt mit Überlappung. Tracks, die eine Datenbank bestätigt hat, bleiben erhalten (D52). Bedingung: Sie liegen dort, wo das Laufwerk meistens landet; das zeigen mehrere Lesungen von 8 Sektoren. Was davor und dahinter neu gelesen wird, schließt samplegenau an sie an.
- Ist die Überlappung still oder periodisch und deshalb mehrdeutig, wird sie verdoppelt, höchstens auf 48 Sektoren. Ob mehr Überlappung hilft, zeigt schon der bekannte Ton: Wiederholt er sich bis zur größten Länge, bleibt es bei 3 Sektoren. Bleibt sie mehrdeutig, gilt der kleinste Versatz, und die Naht wird als „Anschluss unsicher“ gemeldet.

### 6.2 Fenster

- Vor dem Nachlesen prüft der Kernel den Cache: Er liest eine heile Strecke zweimal, die den Cache gerade leeren müsste. Kommt sie beim zweiten Mal schneller, als sich die CD dreht, wächst `cache_flush`, bis das aufhört. Sonst verdeckt die Kopfbewegung zwischen kurzen Fenstern einen zu klein gemessenen Cache.
- Den Cache leert die **ganze Runde**, nicht jedes Fenster für sich (D37). Ein Fenster umfasst mindestens 128 Sektoren **(S)** und wächst nur so weit, dass alle offenen Fenster zusammen `cache_flush` erreichen.
- Fenster einer Runde überlappen sich nie. Nachbarn teilen sich die Strecke zwischen ihren Schadstellen.
- Verdächtige Stellen mit weniger als 64 Sektoren Abstand teilen sich ein Fenster.
- Eine Runde beginnt mit den schnellen Fenstern und endet mit den langsamsten. So wechselt das Tempo höchstens einmal je Stufe.
- Der Startpunkt wechselt je Durchgang um 0 bis 25 Sektoren (aus dem Startwert des Rips), damit eine Schadstelle an wechselnder Blockposition liegt.
- Fenster werden **reihum** bearbeitet, nicht eines bis zum Ende. Leichte Fälle sind schnell erledigt, schwere kosten nur ihr eigenes Budget.
- Sektoren außerhalb eines Fensters werden nicht erneut gelesen. Der zweite Versuch kostet Zeit nach Fehlern, nicht nach Tracklänge.

### 6.3 Lesefehler, Zeitlimit, Tempo

- **Fehler im Block:** halbieren, bis der unlesbare Sektor allein steht. Die übrigen bleiben gültig.
- **Unlesbar:** 3 Versuche je Tempostufe. Danach „fehlend“ und in die Warteschlange für Escalate.
- **CD gar nicht lesbar:** Wurde noch kein Sektor gelesen und schlägt ein Lesebefehl fehl, fragt der Kernel einzelne Sektoren an bis zu 16 verteilten Stellen aller Audiotracks, ab der zweiten mit dem langsamsten Tempo. Ist einer lesbar, geht es normal weiter und die Frage stellt sich nie wieder. Sonst endet der Rip: nach 16 Stellen, oder sobald 20 s um und 5 Stellen versucht sind **(S)**. Die Laufwerksmessung (4) prüft vorab 5 Stellen und endet ebenso. Zeitüberschreitungen lösen die Suche nicht aus, für sie gilt die nächste Regel.
- **Zeitlimit je Befehl:** 15 s **(S)**, beim ersten Zugriff 60 s. Nach 2 Zeitüberschreitungen hintereinander Bereitschaft prüfen; nach 4 endet der Rip geordnet mit Teilergebnis.
- **Tempo**: Höchsttempo, dann 16×, 8×, 4×, je nach Laufwerk. Wechsel nach 6 Durchgängen eines Fensters ohne Fortschritt **(S)**. Nach dem Fenster gilt wieder das Höchsttempo. Jeder Wechsel steht mit Sektor im Log.
- **Fertigstellen von Hand** (D51): beendet das Nachlesen sofort, wie eine abgelaufene Zeitgrenze. FastPass und SecondPass laufen zu Ende, Prüfung und Reparatur folgen noch.
- **Zeitgrenze je CD** (D38): Das Nachlesen aller Stellen zusammen endet je Stufe nach 10, 60 oder 240 Minuten **(S)**, einstellbar und abschaltbar. FastPass und SecondPass zählen nicht mit. Danach folgen noch Prüfung und Reparatur, der Rip endet geordnet. Was offen blieb, ist „unsicher“, Grenze und Zahl stehen im Log. Ein laufender Befehl wird nicht abgebrochen.
- **Abbruch:** wird vor jedem Befehl geprüft. Die Oberfläche meldet ihn binnen 2 s, auch wenn ein Befehl noch hängt; dieser wird im Hintergrund beendet, erst dann ist das Laufwerk wieder frei.
- **CD gewechselt oder abgezogen:** sofort anhalten. Nie Daten zweier CDs mischen: Vor dem Fortsetzen werden TOC und drei gespeicherte Sektoren verglichen.

## 7. Auswertung

### 7.1 Lesungen speichern

Von gleichen Lesungen liegt der Inhalt nur einmal vor, dazu eine Liste der Umstände. Volle Kopien gibt es nur bei Abweichungen. Der erste Durchgang geht in eine Zwischendatei, nicht in den Arbeitsspeicher.

### 7.2 Gemeinsame Abstimmung

Für jedes Bit zählen **alle** unabhängigen Lesungen dieses Sektors, aus allen Durchgängen:

- Gewicht 1 ohne C2-Meldung für das Byte, **0,1** mit Meldung bei `trusted`, **0,5** bei `untrusted` **(S)**.
- `Abstand` = Gewicht für den führenden Wert − Gewicht für den anderen.
- Je Laufwerk zählt der Abstand höchstens 8 **(S)**. Ein Laufwerk allein kann ein zweites also nicht beliebig überstimmen.
- **Klar** ist ein Sektor, wenn jedes Bit den Mindestabstand erreicht. Das Nachlesen dieses Sektors endet, wenn er klar ist und genug ganze Lesungen dem Ergebnis gleichen (D46). Hat ein C2 mit `trusted` dort je gemeldet, genügt „klar“: Die Stufe ist nicht mehr zu retten. Auf Lesungen **ohne** Meldung wird nie gewartet.
- Gleichstand am Ende: Wert der Lesung mit den wenigsten C2-Meldungen, sonst der frühesten. Der Sektor ist „unsicher“.

| Stufe | Mindestabstand | höchstens Lesungen je Sektor | gleiche Lesungen für „mehrfach gleich“ | Zeit je Fenster | Nachlesen je CD |
|---|---|---|---|---|---|
| schnell | 4 | 16 | 2 | 1 min | 10 min |
| **gründlich** (Vorgabe) | 5 | 48 | 3 | 5 min | 60 min |
| hartnäckig | 8 | 80 | 4 | 20 min | 240 min |

Alle Werte **(S)**. In einem Sektor ohne jede Abweichung und ohne C2 genügen die zwei Lesungen aus FastPass und SecondPass, unabhängig von der Stufe.

**Warum diese Werte?** Rechnung mit 4000 Sektoren zu 60 strittigen Bits, unabhängige Bitfehler, gleiche Obergrenze an Lesungen. „Runden“ ist eine einfache Mehrheitsregel zum Vergleich: 10 von 16 je Bit, jede Runde für sich.

| Fehler je Lesung und Bit | C2 | Regel (bis 48) | falsche Bits je 1000 | Lesungen im Schnitt |
|---|---|---|---|---|
| 10 % | ohne | Runden 3 × 16 | 0,00 | 16,6 |
| 10 % | ohne | gemeinsam, Abstand 5 | 0,00 | 13,3 |
| 20 % | ohne | Runden 3 × 16 | 2,69 | 38,9 |
| 20 % | ohne | gemeinsam, Abstand 5 | 0,05 | 23,3 |
| 30 % | ohne | Runden 3 × 16 | 49,21 | 48,0 |
| 30 % | ohne | gemeinsam, Abstand 5 | 1,98 | 42,8 |
| 30 % | trifft 90 %, 2 % Fehlalarm | gemeinsam, Abstand 5 | 0,00 | 17,3 |

**Grenze der Rechnung:** Echte Fehler sind weder unabhängig noch gleich verteilt. Bei 30 % ohne C2 erreichten 2,6 % der Sektoren den Mindestabstand **mit** einem falschen Bit. Der Abstand entscheidet deshalb nur, wann das Nachlesen endet, **nicht** über das Vertrauen. Das regelt 7.3.

**Wann endet das Nachlesen?** Gemessen am 30.12.2026 im Simulator, Stufe „gründlich“: 60 Kombinationen aus Schaden und C2 zu je 216 beschädigten Sektoren, dreimal andere Zufallswerte.

| Es wird gelesen, bis | richtig und `repeated` | falsch und `repeated` | falsch insgesamt | Lesungen | Zeit |
|---|---|---|---|---|---|
| der Abstand reicht (bisher) | 2.482 | 1.768 | 2.636 | 203.904 | 5.851 s |
| **auch genug Lesungen gleich sind (D46)** | 6.382 | 1.768 | 2.636 | 389.220 | 13.080 s |
| auch genug davon ohne C2-Meldung sind | 6.392 | 1.776 | 2.636 | 399.456 | 13.797 s |

Die Daten werden durch das längere Lesen nicht besser, nur besser belegt. Die letzte Zeile wartet, bis C2 zufällig schweigt, und lässt so mehr Fehler durch. Die falschen `repeated` stammen alle aus Schäden, die sich gleich falsch lesen, bei fast blindem oder fehlendem C2; dagegen hilft nur eine Datenbank. In `rip5`, `rip7` und `rip8` hätte D46 keinen Sektor betroffen.

### 7.3 Vertrauensstufe je Sektor

Die erste zutreffende Zeile gilt:

| Stufe | Schlüssel | Bedingung |
|---|---|---|
| **extern bestätigt** | `confirmed` | Die Daten sind durch AccurateRip oder CTDB gedeckt (7.4) |
| **fehlend** | `missing` | Keine Lesung lieferte Daten; Inhalt ist Stille |
| **unsicher** | `uncertain` | Eine der Bedingungen unten trifft zu |
| **mehrfach gleich gelesen** | `repeated` | Genug unabhängige, im **ganzen Sektor** gleiche Lesungen ohne C2-Meldung, und das Ergebnis ist genau dieser Wert |

„Unsicher“ ist ein Sektor ohne externe Bestätigung, wenn

- der Mindestabstand fehlt oder zu wenige ganze Lesungen gleich sind,
- das Ergebnis zusammengesetzt ist, also in keiner Lesung genau so vorkam,
- C2 dort **je** gemeldet wurde und C2 `trusted` ist,
- der Anschluss mehrdeutig war,
- das Laufwerk als unsicher gilt oder nur einmal gelesen wurde.

Bei `untrusted` zählen für `repeated` nur gleiche Lesungen **ohne** C2-Meldung. Reichen sie, bleibt eine Meldung in anderen Lesungen als Hinweis am Sektor stehen und senkt die Stufe nicht. Ebenso bleibt vermerkt, wenn Lesungen je voneinander abwichen.

**Anzeige je Track**, immer die schlechteste zutreffende:

| Anzeige | Bedingung |
|---|---|
| bestätigt | alle Sektoren `confirmed`, Randsektoren nach 7.4 |
| bestätigt nach Reparatur | wie oben, aber CTDB-Reparatur hat Daten geändert |
| ungeprüft, mehrfach gleich gelesen | alle mindestens `repeated` |
| unsicher | mindestens ein Sektor `uncertain` |
| unvollständig | mindestens ein Sektor `missing` |

Widerspricht eine Datenbank einem sonst stabilen Track, heißt der Zusatz „weicht von der Datenbank ab“. Das kann eine andere Pressung sein oder ein gleichbleibender Lesefehler. Der Kernel behauptet keins von beiden.

**Qualität**: `100 · geplante Lesungen / tatsächliche Lesungen`, abgerundet auf 0,1. Geplant ist 1 je Sektor und Durchgang. Die Zahl misst nur den **Aufwand** und steht nie ohne die Stufe da.

> Mehrheit allein ist kein Beweis. Ein durch Abstimmung zusammengesetzter Sektor ist nie mehr als „unsicher“, bis eine Datenbank ihn bestätigt.

### 7.4 Was eine Bestätigung abdeckt

| Quelle | gilt als Bestätigung | nicht gedeckt |
|---|---|---|
| AccurateRip v2 | Prüfsumme gleich, Zähler mindestens 2 | erste 2939 Samples des ersten, letzte 2940 des letzten Tracks |
| AccurateRip v1 | wie v2; Log nennt „v1“, weil sie schwächer ist | wie v2 |
| AccurateRip, andere Pressung | gleich bei Verschiebung um höchstens ±5 Sektoren, Log nennt den Versatz | wie oben, verschoben |
| CTDB, ganze CD | CRC-32 gleich, Zähler mindestens 2 | erste 5880 Samples (10 Sektoren); letzte 5880 und dazu der Rest, der keinen vollen Schritt von 10 Sektoren ergibt (D48) |
| CTDB, einzelner Track | Track-Prüfsumme gleich, Zähler mindestens 2 | wie oben |

- **Randsektoren:** Die nicht gedeckten Sektoren liest der Kernel immer zweimal. Sie dürfen `repeated` sein, ohne den Track abzuwerten; das Log nennt sie.
- **Zähler 1** genügt nicht: Der Eintrag könnte vom selben Laufwerk des Nutzers stammen, mit demselben Fehler.
- Ein Rest an Unsicherheit bleibt: Eine 32-Bit-Prüfsumme kann in seltenen Fällen zufällig passen.

### 7.5 Sichern und Fortsetzen

- Die erste Lesung jedes Sektors liegt in einer Datei neben den Tracks (`CopyCraft.unfinished`), alles Übrige in `CopyCraft.unfinished.state`: Inhaltsverzeichnis, Auftrag, Laufwerksprofil, weitere Lesungen, Urteile der Datenbanken, Ereignisse, verbrauchte Zeit.
- **Gesichert** wird alle 30 s, höchstens 1/50 der Zeit **(S)**, dazu sofort nach jeder neuen Bestätigung, vor dem Nachlesen, nach einem Neustart (6.1) und am Ende. Der neue Stand ersetzt den alten erst, wenn er vollständig auf der Platte liegt. Scheitert das zweimal nacheinander, warnt der Kernel und liest weiter.
- **Nach einem Stromausfall** kann der Stand neuer sein als manche Audiodaten. Deshalb trägt er zu jedem Sektor eine Prüfsumme. Was nicht passt, wird neu gelesen, und betroffene Tracks verlieren ihre Bestätigung.
- **Dieselbe CD:** Das Inhaltsverzeichnis und mindestens eine von drei Stellen mit Ton müssen übereinstimmen, sonst endet der Rip mit `disc_changed`. Der Stand bleibt dabei unverändert.
- **Unabhängigkeit:** Alles vor der Unterbrechung gilt als eben erst gelesen. Eine Lesung danach zählt nur, wenn der Cache dazwischen geleert wurde.
- Auftrag und Profil kommen aus dem Stand, nicht aus dem neuen Aufruf. Die Zeitgrenze fürs Nachlesen läuft weiter, die Pause zählt nicht.
- Ein fertiger Rip mit allen Dateien löscht beide Dateien.

## 8. Nach fehlgeschlagener Prüfung

### 8.1 Reihenfolge der Mittel

Jedes Mittel läuft höchstens einmal, danach wird erneut geprüft. Das erste, das zum Ziel führt, beendet die Kette.

1. **Verdächtige Sektoren nachlesen**, falls das Budget nicht verbraucht ist, mit halbem Tempo.
2. **CTDB-Parität befragen**, sobald die ganze CD vorliegt. Sie nennt auch die **Stellen** gleichbleibender Fehler, die kein Wiederholen findet.
3. **Diese Stellen gezielt lesen**, mit anderem Tempo. Ergibt eine Lesung den von CTDB erwarteten Wert, ist er vom Laufwerk selbst belegt.
4. **Reparieren** (8.2).
5. **Anderes Laufwerk** vorschlagen (8.3).
6. **Ehrlich enden:** Stufen, Stellen und Gründe stehen in Oberfläche und Log.

**Reparaturversuch zuerst (D50, Standard):** Mittel 4 läuft zusätzlich vor dem Nachlesen, gleich nach dem zweiten Durchgang. Gelingt es nicht für alle Tracks, wird nachgelesen und die Reparatur nach 1, 2, 4, 8 … Minuten erneut versucht. Bestätigte Tracks werden nicht mehr nachgelesen. Einstellbar ist auch „zuletzt“, dann gilt nur die Reihenfolge oben. Sie belegt mehr Sektoren durch das Laufwerk selbst, kostet bei einer stark beschädigten CD aber viel Zeit.

Findet AccurateRip oder CTDB die CD, stimmt aber nur ein Track nicht, betrifft die Kette nur diesen Track.

### 8.2 Reparatur mit CTDB

**Verfahren:** Die CD wird als Folge von 16-Bit-Worten in Spalten mit Abstand 11.760 Worte (10 Sektoren) zerlegt, erster und letzter Abschnitt ausgenommen. Je Spalte gibt es `npar` Reed-Solomon-Prüfworte über GF(2¹⁶), Polynom `0x1100B`. Die Prüfdaten umfassen etwa 180 KB bei `npar` = 8, bei verbreiteten CDs das Doppelte.

| Vorgehen | korrigierbar je Spalte | zusammenhängend bei `npar` = 8 |
|---|---|---|
| Stellen unbekannt (üblich) | `npar / 2` | 4 · 10 = 40 Sektoren |
| Stellen bekannt | bis `npar` | bis 80 Sektoren |

**Unser Vorteil:** Der Kernel kennt die unsicheren und fehlenden Sektoren und kann sie als **bekannte** Stellen übergeben. Gemischt gilt `2 · unbekannt + bekannt ≤ npar`.

**Regeln**

- Zuerst ohne bekannte Stellen versuchen, dann mit.
- Gültig ist eine Reparatur nur, wenn danach die CRC-32 des Eintrags stimmt. Sonst wird sie **vollständig** verworfen. Das ist Pflicht, weil bei voller Ausnutzung keine Prüfworte übrig bleiben.
- Eintrag mit Zähler mindestens 2.
- Automatisch erlaubt, abschaltbar. Das Log nennt jede geänderte Stelle; die ursprünglichen Werte stehen im JSON.
- Ein Eintrag passt nur bei gleicher Länge. Der Versatz zur Pressung wird vorher aus der Prüfwort-Probe der Antwort berechnet.

**Format der Prüfworte**, an einer echten Antwort nachgerechnet (CC-053, 30.12.2026):

- Der Eintrag nennt `npar` (dort 16, nicht 8), `stride` = 5880 Samples, in `hasparity` die Adresse der Prüfdaten und in `syndrome` eine Probe für die erste Spalte: `npar` Worte zu 16 Bit, das niedrige Byte zuerst, in Base64.
- Wort `i` der Probe ist `S_i`: beginnend mit 0 für jedes Wort der Spalte vom Anfang der CD zum Ende `S_i = S_i · 2^i + Wort`, gerechnet in GF(2¹⁶) mit dem Polynom `0x1100B`. Alle 16 Worte stimmten mit `rip4` überein, beim Versatz von 667 Samples.
- Die Spalten enden dort, wo auch die Prüfsummen enden (7.4).

- **Die Datei hinter `hasparity`** enthält `npar` · 11.760 Worte, niedriges Byte zuerst: erst `S_0` aller Spalten, dann `S_1` und so weiter. Bei `npar` = 16 sind das 376.320 Byte. Die erste Zeile beginnt 5880 Samples nach dem Anfang der CD. Aus `rip4` gerechnet stimmten alle 188.160 Worte.
- Geladen wird nur von `p.cuetools.net` und nur die Adresse, die zur Nummer des Eintrags gehört.

**Mehr Fehler als `npar / 2` in einer Spalte (D49):** Dann muss CopyCraft Stellen vermuten. Verdächtig sind die unsicheren Sektoren und jene, in denen schon ein Fehler gefunden wurde. Das sind viel mehr als `npar`, deshalb zählt die Reihenfolge:

- Eine CD verteilt ihre Daten nach festem Muster, Fehler wiederholen sich darum in bestimmten Abständen. Dieses Muster lernt CopyCraft aus den gelösten Spalten derselben CD.
- Die wahrscheinlichsten Stellen gelten der Reihe nach als bekannt. Eine Lösung zählt nur, wenn auch alle übrigen Fehler in verdächtigen Sektoren liegen. Geraten wird nur, solange ein Zufallstreffer unwahrscheinlicher als 1 zu 1.000 ist.
- Die Zahl der Versuche ist begrenzt. Ab 1.000 offenen Spalten wird nicht mehr geraten.
- Angeboten werden nur Sektoren aus Tracks, deren Prüfsumme danach stimmt. Ein verlorener Track verhindert so nicht die Reparatur der anderen.

### 8.3 Durchgänge und Laufwerke zusammenführen

- Lesungen lassen sich als **Lesespeicher** sichern. Schlüssel: TOC der CD. Jede Lesung trägt ihre Umstände, deshalb gilt überall dieselbe Abstimmung aus 7.2.
- **Vor dem Zusammenführen** werden die Offsets angeglichen und an mindestens 20 verteilten, nicht stillen Stellen geprüft **(S)**. Passt es nicht, wird nicht zusammengeführt.
- Gleiche Lesungen zweier **verschiedener** Laufwerke sind stärker als viele eines einzigen. Sie ergeben trotzdem nur `repeated`: Auch ein Pressfehler liest sich überall gleich.
- Der Stand aus 7.5 enthält bereits alle Lesungen, aber nur die eines einzigen Laufwerks.

Der Speicher gehört von Anfang an zum Kernel. Bedienung und Oberfläche dafür kommen später.

## 9. Pausen, Indizes, Kennungen

**Verfahren**: Zwischen zwei Trackanfängen wird per Halbieren gesucht, wo im Q-Kanal der Track oder Index wechselt. Je Probe werden 24 Sektoren mit Q gelesen.

- Ein Q-Eintrag zählt nur mit gültiger CRC-16. Maßgeblich ist die Adresse **im** Q-Kanal, nicht die angefragte.
- Je Grenze müssen zwei gültige Einträge auf beiden Seiten zueinander passen. Das Ergebnis ist sektorgenau.
- Danach werden Indizes ab 2 mit 8 Stichproben je Track gesucht **(S)**.
- Vor Track 1 wird immer geprüft (Pause mit Inhalt, HTOA).

**Wenn Q gestört ist:** Probe um 1 bis 25 Sektoren verschieben, bis zu 8-mal, dann das Tempo senken. Bleibt die Grenze unklar, meldet der Kernel „Pause unbekannt“ und nutzt den Trackanfang aus der TOC. Er rät nie.

**Wenn Kennungen die Grenze verdecken:** MCN und ISRC stehen statt der Ortsangabe im Q-Kanal. Liegt die Grenze genau dort und hilft auch das Ersatzverfahren nicht, meldet der Kernel, zwischen welchen Längen die Pause liegt, zum Beispiel „keine Pause oder höchstens 2 Sektoren“ (D40). Geschnitten wird weiter am Trackanfang aus der TOC.

**Ersatzverfahren**: lineares Lesen des Q-Kanals um den Trackanfang, danach READ SUB-CHANNEL nach Positionierung. Die Automatik wechselt selbst und nennt das Verfahren im Log.

**MCN und ISRC**: je Kennung drei Lesungen, zwei gleiche gültige genügen. Ungültiges Format oder falsche Prüfziffer wird verworfen. Weil manche Laufwerke die ISRC des Nachbartracks liefern, wird sie in der **Mitte** des Tracks gelesen.

## 10. Ereignisse und Log

Der Kernel meldet Fortschritt mindestens 4-mal je Sekunde und jede Entscheidung als Ereignis:

`StateChanged`, `Progress`, `SpeedChanged`, `SectorSuspect`, `WindowPass`, `SectorResolved`, `VerifyResult`, `RepairApplied`, `Escalated`, `Warning`, `Finished`

Aus diesen Ereignissen entsteht das JSON. **Prüfstein:** Ein Test spielt das JSON eines Rips nach und muss dieselben Stufen erhalten. Die Fehlerkarte nutzt dieselben Daten: Stufen als Bereiche, nicht einzeln je Sektor.

## 11. Simuliertes Laufwerk

Der Simulator beantwortet SCSI-Befehle und führt eine **virtuelle Uhr**. Zeitlimits, Tempo und Cache-Messung lassen sich so in Millisekunden prüfen. Er ist neu geschrieben, nicht vom Messwerkzeug der Analyse übernommen.

**Eine CD** besteht aus TOC, Pausen, Indizes, Kennungen und erzeugten Samples (Rauschen, Ton, Stille, Muster) oder einer WAV-Datei. **Ein Laufwerk** hat Kennung, Offset, Cachegröße, C2-Verhalten, Overread, Tempostufen und Befehlsumfang. **Ein Fehlerplan** beschreibt Störungen je Bereich. Alles steht in einer TOML-Datei; der Startwert bestimmt jeden Zufall.

| Störung | Parameter |
|---|---|
| Jitter | größter Versatz, Häufigkeit, auch bei Stille |
| Cache | Größe, Ersetzung (Ring oder zuletzt benutzt), Antwortzeit |
| C2 | fehlt, tot, trifft x %, Fehlalarm y %, falsche Stelle |
| wechselnder Lesefehler | Anteil je Byte, abhängig vom Tempo, in Schüben |
| gleichbleibender Lesefehler | fester falscher Wert, mit oder ohne C2, wahlweise nur bei bestimmtem Tempo |
| seltener richtiger Wert | richtig in x % der Lesungen |
| unlesbar | dauerhaft, bis Tempo t, oder bis Versuch n |
| Zeitlimit | Befehl hängt n Sekunden |
| Offset, Overread | Samples; verweigert, liefert Stille, liefert Daten |
| Q-Kanal | falsche CRC, verschobene Adresse, falsche ISRC |
| Zustand | nicht bereit, CD gewechselt, abgezogen, Merkmale falsch gemeldet |

## 12. Abnahme des Kernels

Die Testreihe hat mindestens 200 Fehlerpläne, von Hand gebaut und zufällig erzeugt.

| Nr. | Bedingung |
|---|---|
| A1 | **Kein stiller Fehler:** Kein falscher Sektor ist je `confirmed`. `repeated` und falsch ist nur erlaubt, wenn der falsche Wert die Lesungen mit Mindestabstand anführte und kein vertrauenswürdiges C2 ihn meldete. Bei `untrusted` müssen außerdem genug gleiche Lesungen ohne Meldung sein. Der Test weist jeden solchen Fall einzeln aus |
| A2 | **Alles Korrigierbare korrigiert:** Liefert ein Laufwerk jedes Byte in mindestens 90 % der Lesungen richtig (70 % bei `trusted` C2), ist das Ergebnis in der Stufe „gründlich“ bitgleich mit der Quelle |
| A3 | **Jeder erkennbare Rest gemeldet:** Jeder falsche Sektor mit Lesefehler, Meldung eines `trusted` C2, Widerspruch der CTDB-Parität oder ohne klar führenden Wert ist `uncertain` oder `missing`. Widerspricht eine Datenbank nur dem Track, trägt der Track den Zusatz |
| A4 | Bei gleicher Obergrenze an Lesungen macht der Kernel über die Testreihe nicht mehr Fehler als die Rundenregel aus 7.2 |
| A5 | Bei Cache mit 100, 700 und 3000 Sektoren stammt jede gezählte Wiederholung vom Datenträger |
| A6 | Ein unlesbarer Sektor verlängert den Rip um höchstens das Budget seines Fensters |
| A7 | Gleicher Startwert ergibt byte-gleiches Ergebnis und JSON |
| A8 | Reparatur: Fehler innerhalb der Grenzen aus 8.2 werden bitgleich behoben; darüber bleibt alles unverändert |
| A9 | Abbruch in jedem Zustand gibt binnen 2 s Rückmeldung, die Schublade ist frei, das Log liegt vor |
| A10 | Gleicher Offset und saubere CD: Track-CRC gleich der eines anderen, unabhängigen Programms (**echte Hardware**) |
| A11 | Beschädigte CD mit einem anderen, unabhängigen Programm verglichen, Abweichungen dokumentiert (**echte Hardware**) |

A10 und A11 bleiben offen, bis ein Laufwerk da ist, und stehen so in `STATUS.md`.

Zusätzlich prüfen Eigenschaftstests die Abstimmung: Die Reihenfolge der Lesungen ändert das Ergebnis nicht, und eine weitere gleiche Lesung senkt nie die Stufe.

## 13. Grundentscheidungen im Überblick

| Thema | CopyCraft | Grund |
|---|---|---|
| Reihenfolge | prüfen, dann gezielt wiederholen | schneller, deckt gleichbleibende Fehler auf |
| Abstimmung | alle Lesungen gemeinsam, frühes Ende | weniger Fehler bei weniger Lesungen (7.2) |
| Gleiche Lesungen | „ungeprüft, mehrfach gleich gelesen“ | Gleichheit ist kein Beweis |
| C2 | nur Hinweis, Meldung bleibt | vermeidet stille Fehler |
| Cache | gemessen und überwacht | großer Cache bleibt sonst unbemerkt |
| Unlesbarer Sektor | nur das Fenster wird nachgelesen | Zeit |
| Vertrauen | je Sektor | Fehlerkarte, gezieltes Nachlesen |
| Reparatur | eingebaut, nutzt bekannte Stellen | bis doppelte Reichweite |
| Overread | getestet | kein Verlust ganzer Blöcke |

## 14. Offene Punkte

| Punkt | Klärung | Folge, falls anders als angenommen |
|---|---|---|
| Alle **(S)**-Werte | Simulator, dann echte Laufwerke | nur `RipParams` ändern |
| Zeitschwellen der Cache-Messung | echtes Laufwerk | Laufwerk gilt als unsicher, Rip bleibt möglich |
| Verhalten bei gesenktem Tempo | echtes Laufwerk | Reihenfolge in 6.3 |
| Zugriff ohne Administratorrechte | echtes Laufwerk (spec.md, Abschnitt 4) | Hinweis an den Nutzer |
