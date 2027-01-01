# CopyCraft

An audio CD ripper that says honestly how sure it is about every sector. This glossary names the concepts the code and its tests are built around. The German terms of `docs/kernel-spec.md` are in brackets.

**Sector** (Sektor):
2352 bytes, 588 samples of 4 bytes (left and right, 16 bit, little endian). 75 per second.

**Position** (Position):
A sample or sector address on the disc *after* offset correction. The engine calculates with positions only.
_Avoid_: address without saying raw or corrected

**Raw** (roh):
As the drive numbers it, before offset correction. Corrected sample `n` is raw sample `n + offset`.

**Reading** (Lesung):
One result for one sector: data, C2 bits and the circumstances (speed, duration, independence).
_Avoid_: attempt, try (those may fail and leave no reading)

**Independent** (unabhängig):
A reading that must have come from the disc, because at least `cache_flush` other sectors were read since the last reading of the same place. Only independent readings vote.

**Variant** (Variante):
One distinct content seen for a sector. Equal readings share a variant.

**Margin** (Abstand):
Weight for the leading value of a bit minus the weight against it. It decides when rereading ends, never how much the result is trusted.

**Window** (Fenster):
A contiguous range that is reread as a whole, long enough to flush the drive cache.

**Suspect** (verdächtig):
A sector that needs rereading: readings differ, C2 was reported, the read failed or the seam does not fit.

**Seam** (Naht, Anschluss):
The joint between two blocks of a drive without accurate stream.

**Confidence** (Vertrauensstufe):
`confirmed`, `repeated`, `uncertain` or `missing`, one per sector. `repeated` means equal readings and is never shown as "OK".
_Avoid_: ok, correct, good

**Padding** (aufgefüllt):
Samples beyond the readable edge of the disc, filled with silence and counted.

**Fault plan** (Fehlerplan):
The list of faults of a simulated disc or drive. With its seed it determines every result.
