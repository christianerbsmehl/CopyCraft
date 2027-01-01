# CopyCraft: Messprotokoll am echten Laufwerk

Stand: 30.12.2026 · CC-040 und Teile von CC-044 · Ablauf: [test-real-drive.md](test-real-drive.md)

Ein Laufwerk, drei CDs. Die erste wurde zweimal ganz gerippt, die beiden anderen stehen unter [Weitere CDs](#weitere-cds). Alle lasen sich fehlerfrei. Lesefehler gab es erst mit der [präparierten CD](#präparierte-cd).

## Aufbau

| | |
|---|---|
| Programm | CopyCraft 0.1.0, Commit `32de88b`, Release-Build, Rust 1.101.0 |
| Rechner | Windows 10 Pro 22H2, x64, Remotesitzung, **ohne** Administratorrechte |
| Laufwerk | HL-DT-ST BD-RE BH10LS38, Firmware 1.03, intern an SATA |
| CD 1 | 7 Audiotracks, 79:14, 356.568 Sektoren, keine Datentracks |
| Datenbanken | keine abgefragt |

## Zugriff (CC-040)

| Prüfung | Ergebnis |
|---|---|
| Kennung und Inhaltsverzeichnis | gelesen |
| Größte Übertragung | 65.536 Bytes |
| Lesen hinter dem Ende | abgewiesen mit Begründung: Sense 5, ASC/ASCQ 21/00 |
| Schreibbefehl | von CopyCraft gesperrt, kommt nicht beim Laufwerk an |
| Remotesitzung | Windows verweigert das Öffnen (Fehler 5), bis die Richtlinie `AllowRemoteDASD` gesetzt ist. Die Fehlermeldung von `drives` nennt die Ursache |

## Laufwerksprofil

`probe` dauerte 35 Sekunden.

| Merkmal | Wert | Einordnung |
|---|---|---|
| Lesebefehl | READ CD | |
| Accurate Stream | ja | |
| Cache | 29 Sektoren | nachgemessen, siehe unten |
| C2 | vorhanden, `untrusted` | Auf sauberen CDs kein Nachweis möglich; an der präparierten CD durchgefallen |
| Lese-Offset | nicht bestimmt | braucht bekannte CDs (CC-057) |
| Lesen über den Rand | nicht nachgewiesen, weder am Anfang noch am Ende | Liefert das Laufwerk dort Stille, gilt das auch als „nein“ |
| Tempo | 10×, 16×, 24×, 32×, 40× | Angaben des Laufwerks, einzeln nicht nachgemessen |
| Versatz der Q-Daten | 0 | |

**Zum Cache (CC-048):** Der Wert galt nach dem ersten Rip der [präparierten CD](#präparierte-cd) als zu klein. Eine eigene Messung bestätigt ihn. Block von 26 Sektoren lesen, `n` andere Sektoren lesen, Block erneut lesen, je fünfmal, bei 40× (ein Block dauert von der CD 8,7 ms):

| Dazwischen gelesen | Zeit für den Block |
|---|---|
| nichts | 3 ms, aus dem Cache |
| 26 bis 3.328 Sektoren direkt dahinter | 53 bis 87 ms, von der CD |
| 26 bis 3.328 Sektoren direkt davor | 10 bis 15 ms, von der CD |
| 26 bis 3.328 Sektoren weit entfernt | 119 bis 154 ms, von der CD |
| Stelle bis 104 Sektoren voraus, nach kurzer Pause | 2 bis 5 ms, vorausgelesen |

Mit C2 (Block von 24 Sektoren, 8,0 ms) ist das Bild gleich; direkt davor waren es teils nur 7 ms. Ein Sprung verwirft also den Inhalt, auch bei nahen Stellen. Schnell sind sonst nur vorausgelesene Daten, und die sind neu. Die Warnungen in `rip5` kamen daher vermutlich vom Vorauslesen, das der Wächter bis D39 mit altem Inhalt verwechselte. Der Cache-Test bleibt unverändert.

## Zwei Rips

`rip --profile drive.json`, Einstellungen ab Werk (`thorough`, FLAC).

| | Rip 1 | Rip 2 |
|---|---|---|
| Struktur (Pausen, ISRC) | 20,8 s | 15,0 s |
| Erster Durchgang | 168,7 s, im Mittel 28,2× | 162,6 s, im Mittel 29,2× |
| Zweiter Durchgang | 162,6 s, im Mittel 29,2× | 162,6 s, im Mittel 29,2× |
| Abschluss der Dateien | 6,1 s | 6,1 s |
| Dauer laut Log | 5:58 | 5:46 |
| Lesungen | 713.136, genau 2 je Sektor | 713.136, genau 2 je Sektor |
| Strittige Sektoren | 0 | 0 |
| Tempowechsel nach dem Start | keiner | keiner |

Der ganze Aufruf dauerte 6,3 und 6,1 Minuten.

**Ergebnis: Beide Rips sind gleich.** Alle sieben FLAC-Dateien und die CUE-Datei sind byte-gleich (SHA-256). Log und JSON unterscheiden sich nur in Zeitangaben und Ordnernamen.

| Track | CRC-32 |
|---|---|
| 1 | `2D03B21A` |
| 2 | `2DAD65A8` |
| 3 | `20D71E32` |
| 4 | `86461BF7` |
| 5 | `A6CB30DF` |
| 6 | `2963E657` |
| 7 | `E861D927` |
| alle | `F975E5CD` |

Die Werte gelten für Offset 0. Alle Tracks haben die Stufe `repeated`. Zwei gleiche Rips schließen einen Fehler nicht aus, den das Laufwerk jedes Mal gleich macht.

FLAC-Größe: 456.709.061 von 838.647.936 Bytes, das sind 54,5 %.

## Weitere CDs

Zwei CDs mit sichtbaren Kratzern, gleiches Laufwerk, gleiches Profil. Gesucht waren Lesefehler; **es gab keine.**

| | CD 2, nur Track 12 | CD 3, ganze CD |
|---|---|---|
| Inhalt | 12 Audiotracks (47:20) und 1 Datentrack in zweiter Session, zusammen 61:54 | 14 Audiotracks, 55:57 |
| Kratzer | vor allem außen, dort liegt der Datenteil | vor allem in der Mitte |
| Erster Durchgang | 13,2 s | 126,0 s, im Mittel 26,6× |
| Zweiter Durchgang | 7,0 s | 118,6 s, im Mittel 28,3× |
| Dauer laut Log | 0:23 | 4:48 |
| Lesungen | 35.490, genau 2 je Sektor | 503.558, genau 2 je Sektor |
| Strittige Sektoren | 0 | 0 |
| C2-Meldungen | keine, sonst wären es mehr Lesungen | keine, sonst wären es mehr Lesungen |
| CRC-32 | `0196F265` | `3BDD9B8E` (alle Tracks) |

Inhaltsverzeichnis und Sessions der CD mit Datenteil wurden richtig gelesen.

### Unbekannte Pausen

Bei CD 3 blieb der Beginn der Pause vor Track 4 und Track 11 unbekannt, bei einem zweiten Lauf nur mit diesen Tracks ebenso. Die Prüfsummen beider Tracks waren in beiden Läufen gleich (`8B774E5F`, `229F6F33`).

Ursache ist nicht die gestörte CD, sondern eine Kennung an der Grenze. Drei versetzte Lesungen der Q-Daten ergaben jedes Mal dasselbe:

| Sektor | Track 4 | Track 11 |
|---|---|---|
| 2 vor dem Trackanfang | alter Track | alter Track |
| 1 vor dem Trackanfang | MCN | MCN |
| Trackanfang | MCN | neuer Track, Index 1 |
| 1 danach | neuer Track, Index 1 | neuer Track, Index 1 |

Es gibt also keine Pause oder eine von genau einem Sektor. Der Ton ist nicht betroffen, in Log und CUE fehlt nur die Angabe zur Pause.

Das Ersatzverfahren (READ SUB-CHANNEL nach Positionierung) hilft auf diesem Laufwerk nicht. Es nennt eine Stelle 5 bis 14 Sektoren hinter der angefragten, und seine relative Zeit ist um 150 Sektoren verschoben. CopyCraft verwirft solche Antworten, falsche Pausen entstehen nicht.

## Präparierte CD

CD 3 mit einem Strich eines dunklen, abwischbaren Stifts, nach Vorgabe etwa 2 mm breit (nicht nachgemessen), von innen nach außen auf der Leseseite. `rip5` am 29./30.12.2026, gleiche Einstellungen. Vergleichsmaßstab ist der Rip derselben CD ohne Strich.

| | |
|---|---|
| Erster und zweiter Durchgang | 126,0 s und 118,6 s, nicht langsamer als ohne Strich |
| Schadstellen (Fenster) | 287, alle in Track 1 bis 7 |
| Neulesen | 50 Minuten, dann von Hand abgebrochen; 3.292 Durchgänge, davon 549 mit 16×, Rest mit 40× |
| Lesungen | 2.656.622 |
| Beim Abbruch unsicher | 2.419 Sektoren (1,0 %), davon 2.367 in Track 1 und 2 |
| Strg+C | Log und JSON nach höchstens 5 s geschrieben, keine Tondateien |

| Tracks | Stufe | Prüfsumme gleich wie ohne Strich |
|---|---|---|
| 8 bis 14 | `repeated` | ja, schon in beiden Durchgängen |
| 3 | `repeated` | **ja, beide Durchgänge waren falsch**; das Neulesen hat den Track gerettet |
| 6 | `uncertain` (15 Sektoren) | ja |
| 1, 2, 4, 5, 7 | `uncertain` | nein |

Kein Track mit der Stufe `repeated` war falsch. Ob in den fünf falschen Tracks jeder falsche Sektor als unsicher markiert ist, ließ sich ohne Tondateien nicht prüfen.

**C2:** 7.221 fehlerhafte Sektoren, 842 davon (12 %) zählen als gemeldet. Gemeldet heißt hier: Mindestens 95 % der falschen Bytes waren markiert. Teilweise markierte Sektoren zählen also nicht. Nötig wären 95 % der Sektoren, C2 bleibt `untrusted`. Offen ist, ob das Laufwerk so ungenau meldet oder ob die Markierungen gegen den Ton verschoben sind.

**Cache:** Beim Neulesen kamen Antworten schneller, als die CD sich dreht. CopyCraft erhöhte die Zahl der Sektoren zum Leeren deshalb schrittweise von 64 auf 128, 256, 512 und 1024. Danach kam keine Warnung mehr. Vermutlich war das ein Fehlalarm, siehe [Laufwerksprofil](#laufwerksprofil).

**Dauer:** Ein Durchgang über alle Stellen brauchte anfangs rund 64 s, mit 1024 Sektoren zum Leeren rund 7 Minuten, obwohl weniger Stellen offen waren. Die Bereiche benachbarter Stellen überlappen sich dann und werden mehrfach gelesen. Eine Zeitgrenze gibt es nur je Stelle (5 Minuten), bei 287 Stellen also bis zu 24 Stunden. Während des Neulesens zeigt die Kommandozeile keinen Fortschritt.

### Zweiter Rip bis zum Ende

`rip7` am 30.12.2026, dieselbe CD mit Strich, Stand `dc64a0e` (CC-045 bis CC-047, D39).

| | `rip5` | `rip7` |
|---|---|---|
| Schadstellen (Fenster) | 287 | 219 |
| Eine Runde über alle Stellen | 64 s, später rund 7 Minuten | anfangs 50 bis 70 s |
| Dauer | nach 55 Minuten abgebrochen | **32 Minuten, fertig** |
| Cache-Warnungen | 4 | keine |
| Lesungen | 2.656.622 | 1.864.741 |
| Unsicher | 2.419 Sektoren | 2.094 Sektoren, davon 2.070 in Track 1 und 2 |

Vergleich mit dem Rip ohne Strich (`rip4`), Sektor für Sektor:

| Stufe | Sektoren | davon falsch |
|---|---|---|
| `repeated`, keine C2-Meldung | 245.179 | 0 |
| `repeated`, mit C2-Meldung | 4.506 | **251** |
| `uncertain` | 2.094 | 1.852 |

Die Tracks 3, 4 und 8 bis 14 sind `repeated` und richtig. **In den Tracks 1, 2, 6 und 7 galten aber 251 falsche Sektoren als sicher.** Der Schaden liest sich dort immer gleich; das Laufwerk meldete ihn in jeder dieser Lesungen, CopyCraft gab darauf nichts. Welche Regel hätte geholfen? Nachgerechnet mit den 4.506 Sektoren:

| Regel für `repeated` | bleiben | davon falsch |
|---|---|---|
| wie bisher (D13) | 4.506 | 251 |
| **drei gleiche Lesungen ohne Meldung** | 4.239 | 0 |
| alle gleichen Lesungen ohne Meldung | 4.199 | 0 |
| nie eine Meldung | 0 | 0 |

Seitdem gilt die zweite Zeile (D43). Alle sicheren Tracks blieben es dabei. Regel und Prüfung stützen sich auf dieselbe CD; eine Gegenprobe mit anderer CD und anderem Laufwerk fehlt.

### Dritter Rip: D43 fängt nicht alles

`rip8` am 30.12.2026, dieselbe CD mit Strich, 31 Minuten. Er sollte D43 prüfen, **lief aber versehentlich mit einem veralteten Programm ohne D43**: Die Uhr des Rechners springt, und Cargo hielt den alten Bau für aktuell. Nachgewiesen an einer simulierten CD: Ein frischer Bau nennt `c2_reported`, das Programm von `rip8` nicht. Die Stufen im Log von `rip8` sind deshalb die alten. Die Lesungen selbst sind gültig, D43 ist damit nur nachgerechnet:

| Regel für `repeated`, Sektoren mit C2-Meldung | `rip7`: bleiben / falsch | `rip8`: bleiben / falsch |
|---|---|---|
| vor D43 | 4.506 / 251 | 4.499 / 270 |
| **D43** | 4.239 / 0 | 4.212 / **4** |
| D43, und mindestens ein Drittel aller Lesungen ist gleich und ohne Meldung | 4.221 / 0 | 4.188 / 0 |
| D43, und mindestens die Hälfte | 4.077 / 0 | 4.051 / 0 |

Die vier Sektoren (542, 790, 19825, 23637; Tracks 1 und 2) las das Laufwerk 5- bis 12-mal gleich falsch und **ohne** Meldung. `repeated` heißt also weiterhin nicht „richtig“. Beide Tracks sind auch mit D43 als Ganzes unsicher. Ohne jede C2-Meldung blieb wieder kein falscher Sektor unter 245.173.

Die Regel mit dem Drittel ist nicht eingebaut: Sie ist erst nach dem Ergebnis an derselben CD gefunden, das belegt noch nichts. Zuerst eine andere beschädigte CD.

### Vierter Rip: mit der App, kein falscher Sektor gilt als sicher

Am 30.12.2026, dieselbe CD mit Strich, erster Rip mit der App (D43 und D46 eingebaut), 32 Minuten. Vergleich mit `rip4`:

| | `rip7` | `rip8` | App |
|---|---|---|---|
| `repeated`, richtig | 249.434 | 249.402 | 249.348 |
| `repeated`, **falsch** | 251 | 270 | **0** |
| `uncertain`, falsch | 1.852 | 1.825 | 2.194 |
| `uncertain`, richtig | 242 | 282 | 237 |

`rip7` und `rip8` liefen ohne D43. Tracks 3, 4 und 8 bis 14 sind `repeated` und bitgleich mit `rip4`. Eine andere CD und ein anderes Laufwerk fehlen weiter als Gegenprobe.

Mehrere Rips derselben CD zusammenzulegen lohnt nicht: Von den 2.431 unsicheren Sektoren sind 1.353 in zwei der drei Rips gleich, davon aber nur 353 richtig.

### Fünfter und sechster Rip: Reparatur mit CTDB

Am 30.12.2026 mit der Kommandozeile, dieselbe CD mit Strich, verglichen mit `rip4`:

| | App, ohne Datenbank | mit Reparatur, erster Versuch | mit Reparatur, berichtigt |
|---|---|---|---|
| Tracks bitgleich | 9 | 12 | **13** |
| falsche Samples | 20.950 | rund 20.400 | **2** |
| als sicher eingestuft, aber falsch | 0 | nicht ausgewertet | 0 |
| Dauer | 32 min | 30 min | 31 min |

Der erste Versuch brach nach dem ersten reparierten Track ab. Beim zweiten änderte die Reparatur 1.972 Sektoren. Die 2 übrigen Samples liegen in Sektor 5: Die ersten 12 Sektoren deckt CTDB bei diesem Versatz nicht ab.

**Siebter Rip, Reparaturversuch zuerst (D50):** 4:20 Minuten statt 30:43. Alle 14 Prüfsummen gleichen denen des sechsten Rips, auch die 2 falschen Samples in Sektor 5 sind dieselben. Die Reparatur begann nach 3:51 Minuten, gleich nach dem zweiten Durchgang, und änderte 2.047 Sektoren.

Auf fertige Rips nachträglich angewandt, korrigiert dieselbe Rechnung in dem Bereich, den CTDB abdeckt, alles:

| Rip | falsche 16-Bit-Werte | ohne Vermutung gelöst | mit Vermutung (D49) | falsch geändert |
|---|---|---|---|---|
| App | 20.946 | 20.755 | 20.946 | 0 |
| `rip7` | 19.289 | 19.207 | 19.289 | 0 |
| `rip8` | 18.572 | 18.453 | 18.572 | 0 |

### Zweite beschädigte CD: zu viel für die Reparatur

17 Audiotracks (60:40) und ein Datentrack in zweiter Session, überall zerkratzt. Mit der App, Stufe „gründlich“, Reparatur zuerst.

| Zeit | Ereignis |
|---|---|
| 3:38 | nach dem ersten Durchgang bestätigt CTDB Track 4, 5, 6 und 8 (6 Rips, Versatz 667) |
| 10:36 | das Laufwerk verfehlt seine Stelle, der Rip beginnt neu |
| 30:59 | Beginn des Neulesens: 257 Stellen, 2.186 Sektoren |
| 77:53 | Ende des Neulesens nach 52 Runden, vor der Zeitgrenze |
| 78:03 | fertig: Track 1, 5 und 8 bestätigt, 14 Tracks unsicher, 1.274 Sektoren offen |

- 1.190 der 1.274 offenen Sektoren liegen in Track 14 und 17. In elf Tracks sind es höchstens 10.
- Kein Reparaturversuch änderte etwas. Der Eintrag hat 8 Prüfworte je Spalte, die CD mit dem Strich hatte 16. Die Fehler aller Tracks teilen sich diese Worte.
- Track 4 und 6 waren um 3:38 schon bestätigt. Der Neustart verwarf sie, danach wurden sie nicht wieder richtig gelesen. Seit D52 bleiben solche Tracks erhalten.

**Zweiter Rip derselben CD (31.12.2026, D51 bis D53):** nach 80:31 Minuten von Hand fertiggestellt.

| | erster Rip | zweiter Rip |
|---|---|---|
| bestätigt | 1, 5, 8 | 5, 8, 15, 16 |
| offene Sektoren | 1.274 | 1.291, davon 1.179 in Track 14 und 17 |

- Zusammen sind 1, 5, 8, 15 und 16 bestätigt.
- Auch hier verfehlte das Laufwerk seine Stelle (18:16) und der Rip begann neu. Bis dahin war kein Track bestätigt, D52 kam also nicht zum Zug.
- „Jetzt fertigstellen“ beendete das Nachlesen sofort, vier Sekunden später lag das Ergebnis vor. Danach sprang die Anzeige von 187 auf 214 von 280 Stellen: Statt „genug gelesen“ gilt dann das Endurteil. 22 der 30 neu guten Stellen liegen in bestätigten Tracks, drei gelten umgekehrt als unsicher.
- Unterbrochen wurde nicht, das Fortsetzen (D53) ist an einer echten CD weiter ungeprüft.

**Beide Rips zusammengeführt (31.12.2026, nur nachgerechnet, aus den fertigen Dateien):** kein weiterer Track bestätigt.

| Verfahren | bestätigt |
|---|---|
| je Sektor die bessere Stufe | 1, 5, 8, 15, 16; das ist die Vereinigung beider Rips |
| dazu je Track per Prüfsumme wählen, welcher Rip an welchem Sektor recht hat | keiner mehr |
| dazu CTDB-Parität mit langer Suche: 7.026 von 11.760 Spalten gelöst | keiner mehr |

- In den zehn Tracks 2, 3, 4, 6, 7 und 9 bis 13 sind nur 58 Sektoren in beiden Rips unsicher. Die Parität reicht für sie trotzdem nicht, weil Track 17 sie aufbraucht: In den gelösten Spalten waren dort über 35.000 Wörter falsch, viele in beiden Rips gleich.
- Die eingebaute Reparatur gibt bei mehr als 1.000 offenen Spalten auf. Mit 3.000 Versuchen je Spalte und Fehlerzahl löste die Suche in 88 Sekunden 4.436 von 9.303 offenen Spalten; weitere Runden brachten fast nichts.

### Der Strich lässt sich aus den Daten finden

Ein Strich von innen nach außen trifft einmal je Umdrehung. Aus der Lage der 6.606 strittigen Sektoren von `rip8` wurden Umdrehungslänge und Wachstum des Radius so bestimmt, dass die Winkel möglichst gut zusammenfallen:

| | `rip8` | `rip7` |
|---|---|---|
| Sektoren je Umdrehung am Anfang | 8,499 | 8,499 |
| Übereinstimmung der Winkel (1 = alle gleich) | 0,94 | 0,94 |
| Stärke; zufällige Stellen ergaben 2 bis 3 | 5.873 | 5.865 |

Fast alle Sektoren liegen in einem Viertel der CD. Schmaler wird es so nicht: Ein Sektor belegt innen selbst rund 42°. Damit ließe sich Schaden in der App an seinem echten Winkel zeigen. Bei Schäden ohne feste Richtung gelingt die Rechnung nicht, dann ist der Winkel unbekannt.

## Startwerte (S)

Kein Wert wurde geändert:

| Werte | Stand |
|---|---|
| Cache-Test | Ergebnis bestätigt (CC-048) |
| Accurate Stream, Anschluss der Blöcke | ohne Auffälligkeit |
| C2-Schwellen | C2 deutlich darunter; Lage der Markierungen noch zu prüfen |
| Gewichte, Mindestabstände | kein falscher Track als `repeated`, aber 251 und 270 falsche Sektoren; mit D43 nachgerechnet 0 und 4 |
| Tempoabsenkung | 16× wurde benutzt; ob es mehr rettet als 40×, ist nicht ausgewertet |
| Fenster, Zeit je Fenster | nach CC-045 und CC-047 brauchbar |
| Zeitlimit je Befehl | nicht gefordert |

## Offen für CC-044

- D43 und die Regel mit dem Drittel an einer anderen beschädigten CD gegenprüfen, mit frisch gebautem Programm.
- Lage der C2-Markierungen gegen die falschen Bytes prüfen.
- Tempo der einzelnen Stufen messen.
- Zweites Laufwerk, möglichst per USB.
- Dateien anhören.
