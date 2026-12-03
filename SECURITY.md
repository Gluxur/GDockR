# Security Policy

## Supported versions

GDockR is in early development. Only the latest release (and `main`) receive fixes.

## Reporting a vulnerability

**Please do not open a public issue for security problems.**

Report them privately through GitHub's
[private vulnerability reporting](https://github.com/Gluxur/GDockR/security/advisories/new)
(repository **Security** tab → **Report a vulnerability**).

Please include:

- the GDockR version or commit, and your Windows version;
- what an attacker can achieve and under which conditions;
- steps or a proof of concept to reproduce.

You should get a first answer within a week. Once a fix is available, a GitHub Security
Advisory will be published and you will be credited unless you prefer otherwise.

## Scope notes

GDockR manipulates windows of other processes from outside (owner, visibility, position,
tool-window style) and keeps a journal in `%LOCALAPPDATA%\GDockR\state.json`. Issues of
particular interest: anything that lets another process make GDockR act on windows it
should not touch, tamper with the journal to affect other windows, or escalate privileges.
