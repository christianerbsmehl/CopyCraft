# CopyCraft: Abnahme des Kernels im Simulator

Stand: 30.12.2026 · nach D43 · Bedingungen: [kernel-spec.md](kernel-spec.md), Abschnitt 12

Den Bericht erzeugt `cargo test -p copycraft-rip --test acceptance -- --nocapture`. Gemessen wurde nur am simulierten Laufwerk.

## Ergebnis

| Nr. | Stand | Wo geprüft |
|---|---|---|
| A1 | erfüllt: kein falscher Sektor ist `confirmed`, jeder falsche mit `repeated` hat einen erlaubten Grund (unten) | `acceptance.rs` |
| A2 | erfüllt, mit der Einschränkung D20 aus [spec.md](spec.md), Abschnitt 8. 26 der 304 Pläne sind beschädigt und fallen unter A2 | `acceptance.rs`, `reread.rs` |
| A3 | erfüllt | `acceptance.rs`, `grades.rs` |
| A4 | erfüllt: 125.341 gegen 370.048 falsche Bits, 15.039 gegen 21.456 Lesungen | `acceptance.rs`, `vote_quality.rs` |
| A5 | erfüllt für 100, 700 und 3000 Sektoren | `reread.rs`, in allen Plänen mitgeprüft |
| A6 | erfüllt, mit und ohne Datenbank | `reread.rs`, `acceptance.rs` |
| A7 | erfüllt: jeder Plan läuft zweimal mit byte-gleichem JSON und Ton | `acceptance.rs` |
| A8 | später: das Rechenverfahren kommt mit CC-100. Ablauf und Rücknahme sind mit einer Attrappe geprüft | `escalate.rs` |
| A9 | erfüllt für alle neun Arbeitszustände, dazu 60 Zeitpunkte über den Rip verteilt | `acceptance.rs`, `engine.rs` |
| A10, A11 | **offen**, brauchen echte Hardware | |

## Testreihe

304 Fehlerpläne: 84 von Hand, 220 zufällig. Zusammen 194.774 Sektoren, im Mittel 5,9 Lesungen je Sektor. Der Wert ist hoch, weil die CDs sehr klein und stark beschädigt sind.

| Stufe | Sektoren | davon falsch |
|---|---|---|
| `confirmed` | 90.853 | 0 |
| `repeated` | 102.987 | 1.227, siehe unten |
| `uncertain` | 714 | 204 |
| `missing` | 220 | nicht gezählt, Inhalt ist Stille |

## Falsch und trotzdem `repeated`

| Ursache | Sektoren | Warum es unvermeidbar ist |
|---|---|---|
| Laufwerk ohne Accurate Stream trifft seine Stelle nicht, Daten um wenige Samples verschoben | 923 in 9 Plänen | Die Lage war nicht zu bestimmen, etwa weil die CD kleiner ist als zum Leeren des Caches nötig. Der Kernel hat jeden Fall angekündigt |
| Gleichbleibender Lesefehler, den C2 nicht oder nicht verlässlich meldet | 144 | Jede Lesung ist gleich falsch. Nur eine Datenbank erkennt es |
| Selten richtiger Wert, sonst immer derselbe falsche | 34 | Der falsche Wert führt klar |
| Wechselnder Fehler in kurzen Schüben, den C2 nicht meldet | 6 in 1 Plan | Die gleichen falschen Lesungen führen klar |
| Rand der CD mit Stille aufgefüllt | 120 | Das Laufwerk kann dort nicht lesen; der Sektor trägt den Vermerk |

## Was die Reihe aufgedeckt hat

Vier Schwächen im Kernel, alle behoben: D10, D11, D12 und D19 in [spec.md](spec.md), Abschnitt 8.

## Startwerte (S)

Kein **(S)**-Wert aus der Kernel-Spezifikation musste für die Abnahme geändert werden. Neu sind die beiden Werte aus D10; sie sind nach den Ergebnissen dieser Reihe gewählt, nicht unabhängig davon geprüft. Alle stehen in `RipParams`. Der Simulator belegt, dass die Regeln mit diesen Werten funktionieren. Ob sie zu echten Laufwerken passen, zeigt erst CC-044.

## Grenzen

- Der Simulator versetzt Daten nur beim Kopfsprung oder am Anfang eines Befehls. Ein echtes Laufwerk könnte auch an der Cachegrenze mitten im Befehl springen.
- Fehler im Simulator und im Kernel können sich decken, weil beide aus derselben Spezifikation entstanden sind.
