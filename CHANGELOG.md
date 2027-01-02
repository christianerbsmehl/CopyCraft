# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/), the versions follow [Semantic Versioning](https://semver.org/).

## [0.1.2]

Names and covers now come by themselves. There are no programs of 0.1.1: MusicBrainz refused its requests, which was noticed before they were published.

- Looks up names at MusicBrainz and covers at the Cover Art Archive for real discs, without a click. One switch in the app turns both off
- Requests to all services now also carry the address of this repository as contact
- Waits longer for its library when another program uses it or the disk is slow

Known limits:

- The lookups have been tried with few real discs so far. Please [report](https://github.com/christianerbsmehl/CopyCraft/issues) discs that are not found or come with wrong names
- No checks against AccurateRip yet
- WAV files get no tags
- The programs are not signed, and there is no installer

## [0.1.0]

First public release, for Windows x64 and ARM64.

- Reads audio CDs into FLAC or WAV files and grades every sector: confirmed, repeated, uncertain or missing
- Confirms rips with the CUETools database and repairs damage with its parity data
- Measures cache, accurate stream, C2 and overread of the drive
- Resumes interrupted rips
- Names folders and files by a scheme and writes FLAC tags, with a cover of your own if you like
- Writes a log as text and JSON and a CUE sheet
- Desktop app in English and German with a live picture of the disc, and a command line
- Simulated discs and drives to try it without hardware

Known limits:

- Tested with only one real drive
- No lookups at MusicBrainz, the Cover Art Archive and AccurateRip yet, so you enter the album data yourself
- WAV files get no tags
- The programs are not signed, and there is no installer
