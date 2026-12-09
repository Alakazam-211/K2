# Security

This crate reads files that may come from anyone, so a file that makes it panic, hang,
overflow, or allocate past its `Limits` is a security issue.

## Reporting

Report it privately, never in a public issue, pull request or discussion: use the repository's
private vulnerability reporting ("Report a vulnerability" on its Security tab). Say what
happens, on which version, and how to make it happen; do not attach a file you were given by
someone else, or anyone's real drawing: describe its shape, or send a small file you made.

We acknowledge a report, fix it with a regression test written by hand, and publish the fix
with an advisory.

## Supported versions

The latest published version.
