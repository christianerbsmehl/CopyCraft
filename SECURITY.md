# Security policy

## Supported versions

Only the latest release gets security fixes.

## Report a vulnerability

Please do **not** open a public issue. Use [private vulnerability reporting](https://github.com/christianerbsmehl/CopyCraft/security/advisories/new) instead and describe the version, what happens and how to reproduce it.

This is a spare-time project. You can expect a first answer within about a week. Please give us time to publish a fix before you write about the problem; you will be credited if you like.

## Of special interest

- Answers of online services that crash the program or make it write to wrong places
- Drives or discs that cause memory errors in `crates/scsi-win`
- Ways around the list of allowed drive commands, for example to write to a disc
- Pages in the desktop app that reach more than its own commands
