# CopyCraft

[![CI](https://github.com/christianerbsmehl/CopyCraft/actions/workflows/ci.yml/badge.svg)](https://github.com/christianerbsmehl/CopyCraft/actions/workflows/ci.yml)
[![Security](https://github.com/christianerbsmehl/CopyCraft/actions/workflows/security.yml/badge.svg)](https://github.com/christianerbsmehl/CopyCraft/actions/workflows/security.yml)
[![License: GPL v3 or later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

CopyCraft reads audio CDs into FLAC or WAV files and tells you, for every single sector, how sure it is about the result. It runs natively on Windows x64 and ARM64, as a desktop app and on the command line.

> **Early version.** CopyCraft rips real discs, but has been tried with only one real drive so far. Keep your discs, and please [report](https://github.com/christianerbsmehl/CopyCraft/issues) what goes wrong.

![CopyCraft reading a scratched disc](docs/images/app.png)

## What it does

- **Honest results.** Reading the same data twice does not prove that it is right. CopyCraft says *confirmed* only if a database knows the same result, and otherwise *repeated*, *uncertain* or *missing*.
- **Check first, then reread.** Undamaged discs that the [CUETools database](https://cue.tools/wiki/CTDB) (CTDB) knows are done after one pass. Otherwise everything is read twice, and only damaged places more often.
- **All readings vote together**, bit by bit, weighted by the C2 error reports of the drive.
- **Repair.** Damage that the drive cannot read can often be restored with the parity data of CTDB.
- **Measures your drive** instead of trusting what it claims: cache, accurate stream, C2, overread.
- **Resumes** an interrupted rip, even after a crash or power cut.
- **Verified files.** Every FLAC file is read back by an independent decoder before it gets its final name. A log (text and JSON) and a CUE sheet are written next to it.
- **Names and tags.** Folders, file names and FLAC tags come from MusicBrainz or from what you enter, by a scheme you can change. The cover comes from the Cover Art Archive or from a file of yours.
- **Shows the disc** and where it is damaged, while it reads.

Not there yet: an installer, and checks against AccurateRip. See the [backlog](docs/backlog.md) (German).

## Install

1. Download the ZIP file for your PC from the [latest release](https://github.com/christianerbsmehl/CopyCraft/releases/latest): `windows-x64` for Intel and AMD, `windows-arm64` for ARM processors such as Snapdragon.
2. Unpack it and start `copycraft-app.exe`, or use `copycraft.exe` in a terminal.

You need Windows 10 or 11. The app uses the [WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/), which Windows 11 includes. Administrator rights are not needed.

The programs are not signed yet, so Windows SmartScreen may warn you. `SHA256SUMS.txt` lists the checksums, and the [GitHub CLI](https://cli.github.com/) shows that a file was really built here:

```
gh attestation verify CopyCraft-0.1.0-windows-x64.zip --repo christianerbsmehl/CopyCraft
```

## Command line

```
copycraft drives                 # list the drives and what is in them
copycraft probe                  # measure the drive with the inserted disc
copycraft rip --out D:\Music\Rip # read all tracks into FLAC files
copycraft --help                 # everything else
```

No drive at hand? `--simulate scratched.toml` uses a simulated, scratched disc. The file is in the ZIP file and in [apps/desktop/demo](apps/desktop/demo).

## Privacy

CopyCraft has no telemetry. For a real disc it asks these services without a click. Each request also carries the name and version of the program and the address of this repository.

| Service | What it gets | Turn it off |
|---|---|---|
| CTDB | Table of contents of the disc | In the app or with `--no-ctdb` |
| MusicBrainz (app only, after 0.1.0) | Table of contents of the disc | "Look up names and cover online" in the app |
| Cover Art Archive (app only, after 0.1.0) | Number of the chosen edition | The same switch |

Requests to CTDB are not encrypted, because the server has no valid certificate for its address.

## Build it yourself

You need [Rust](https://rustup.rs/) 1.88 or later, the Visual Studio Build Tools with the C++ workload, and [Node.js](https://nodejs.org/) 24.

```
cargo build --release -p copycraft-cli
cd apps/desktop
npm ci
npm run tauri build -- --no-bundle
```

Everything except the Windows drive access and the app also builds and tests on Linux. [CONTRIBUTING.md](CONTRIBUTING.md) explains the checks.

## How it is built

| Part | Task |
|---|---|
| `crates/rip` | The engine: passes, rereading, voting, grades. Knows neither Windows nor SCSI |
| `crates/drive`, `crates/scsi-win`, `crates/drive-sim` | Drive commands, access on Windows, simulated drive with planned faults |
| `crates/verify`, `crates/net`, `crates/metadata` | CTDB and AccurateRip checksums, polite HTTP, album data |
| `crates/encode`, `crates/report`, `crates/library` | FLAC and WAV, log and CUE sheet, memory of drives and rips |
| `crates/session`, `crates/cli`, `apps/desktop` | The whole rip, command line, desktop app (Tauri and React) |

`unsafe` code is allowed in `scsi-win` only. The engine is tested against hundreds of fault plans, see the [acceptance report](docs/kernel-acceptance.md). [CONTEXT.md](CONTEXT.md) explains the terms. The [specification](docs/spec.md), the [engine specification](docs/kernel-spec.md) and the reports are in German.

## Contributing and security

Contributions are welcome, see [CONTRIBUTING.md](CONTRIBUTING.md). Please report vulnerabilities [privately](SECURITY.md), not as an issue.

## Legal

CopyCraft is free software under the [GNU General Public License](LICENSE), version 3 or later. It comes without any warranty.

Copy only discs that you are allowed to copy. The law on private copies differs between countries.

CopyCraft is an independent project, not affiliated with or endorsed by the services and makers named here. All names and trademarks belong to their owners.
