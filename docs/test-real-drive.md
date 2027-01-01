# Test am echten Laufwerk

Für den PC mit CD-Laufwerk. Deckt die Abnahme von CC-040 und den Anfang von CC-044 ab.

## Voraussetzungen

- Rust ab 1.88 und die Visual Studio Build Tools mit „Desktopentwicklung mit C++“. Vor dem Installieren fragen.
- Ein normales Terminal, **nicht** als Administrator.
- Direkt am PC anmelden. Per Remotedesktop sperrt Windows das Laufwerk, siehe [unten](#per-remotedesktop).
- Eine Audio-CD mit mindestens zehn Minuten Ton. Andere Programme, die das Laufwerk nutzen, schließen.

CopyCraft fragt dabei keine Datenbank ab und schickt nichts ins Netz. Schreibende Befehle ans Laufwerk sind gesperrt.

## Ablauf

Alle Befehle im Ordner des Repositorys, einer nach dem anderen.

| Schritt | Befehl | Erwartet |
|---|---|---|
| 1 | `cargo test --workspace` | alle Tests bestehen |
| 2 | `cargo test -p copycraft-scsi-win -- --ignored --nocapture` | Kennung, größte Blocklänge und eine Fehlerbegründung, die nicht leer ist |
| 3 | `cargo run --release -p copycraft-cli -- drives` | Kennung des Laufwerks, Zahl der Tracks und Spielzeit der CD |
| 4 | `cargo run --release -p copycraft-cli -- probe --save drive.json` | Messwerte; dauert einige Minuten |
| 5 | `cargo run --release -p copycraft-cli -- rip --profile drive.json --out rip1` | FLAC-Dateien, `Rip.log`, `Rip.json`, `Rip.cue` |
| 6 | wie 5 mit `--out rip2` | gleiche Prüfsummen wie in Schritt 5 |

Bei mehreren Laufwerken hinter den Befehl `--drive D:` setzen. Strg+C bricht ab und gibt das Laufwerk frei.

Der Rückgabewert 1 beim Rippen ist richtig: gelesen, aber von keiner Datenbank bestätigt.

## Zurückmelden

- Ausgabe der Schritte 2 bis 4 und `drive.json`
- `Rip.log` und `Rip.json` beider Läufe, Dauer in Minuten
- Alles, was hängt, ungewohnt klingt oder ruckelt

`drive.json`, `rip1` und `rip2` nicht committen.

## Wenn es nicht klappt

| Meldung | Bedeutung |
|---|---|
| „no CD drive found“ | Windows gibt dem Laufwerk keinen Buchstaben |
| „cannot open drive …: Zugriff verweigert“ | Ein anderes Programm hält das Laufwerk, oder eine Fernsitzung darf nicht darauf zugreifen. Dann direkt am PC anmelden oder [so vorgehen](#per-remotedesktop) |
| „no disc to read“ | Keine CD, oder sie läuft noch an; nach einigen Sekunden wiederholen |

## Per Remotedesktop

Nur wenn eine Anmeldung direkt am PC nicht möglich ist. Eine Windows-Richtlinie erlaubt den Zugriff. Sie gilt für alle Wechselmedien, auch USB-Sticks, und für alle Benutzer in Remotesitzungen. Deshalb nach dem Test wieder ausschalten.

Beide Befehle fragen nach Administratorrechten. CopyCraft selbst läuft weiter ohne.

Einschalten:

```powershell
Start-Process reg.exe -Verb RunAs -ArgumentList 'add HKLM\SOFTWARE\Policies\Microsoft\Windows\RemovableStorageDevices /v AllowRemoteDASD /t REG_DWORD /d 1 /f'
```

Ausschalten:

```powershell
Start-Process reg.exe -Verb RunAs -ArgumentList 'delete HKLM\SOFTWARE\Policies\Microsoft\Windows\RemovableStorageDevices /v AllowRemoteDASD /f'
```

Beim Test am 29.12.2026 (Windows 10) wirkte das Einschalten sofort, ohne neue Anmeldung.

In `gpedit.msc` steht die Einstellung unter Computerkonfiguration → Administrative Vorlagen → System → Wechselmedienzugriff. Der deutsche Titel „Alle Wechselmedien: Jeglichen direkten Zugriff in Remotesitzungen verweigern“ ist falsch übersetzt: „Aktiviert“ **erlaubt** den Zugriff.
