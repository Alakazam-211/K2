---
title: Where your data lives
tags: [data]
---

# Where your data lives

## {{product}}'s home folder

- Everything {{product}} keeps on a computer is in one folder in the user's home: `~/{{home}}` on a Mac or Linux, `%USERPROFILE%\{{home}}` on Windows. It holds the settings, the databases and the vault.
- On a computer that moved from {{moved_from}}, `~/.k2` is a link to that folder.
- A Linux server that moved from {{moved_from}} keeps `~/.k2` as its home, in place.
- Don't read or change files in that folder yourself: ask the CLI for what you need.

## The agents

- Each agent has its own folder, with its role, wiki and context in the folder's `.k2/`. New agents are made under `~/{{cli}}-agents` unless someone picks another folder.
- On a computer that moved from {{moved_from}}, they may be under `~/k2-agents`.

See also: [[Backups]].

Commands: `{{cli}} study vault`, `{{cli}} study what`.
