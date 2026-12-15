# Security policy

codewalker-rs opens files that come from other people: game archives, resources, mods and project files. A file
that makes the app crash, hang, use unbounded memory, or write outside the folder it was told to is a bug we want
to fix.

## Supported versions

Only the latest code on the `main` branch receives fixes.

## Reporting a vulnerability

Please **do not** open a public issue for a security problem.

Report it privately through GitHub's
[private vulnerability reporting](https://github.com/PEEVEEz/codewalker-rs/security/advisories/new) instead.
Include:

- what the problem is and what an attacker could do with it,
- the steps or a file that reproduces it (a small crafted file, never a game file),
- the version or commit you tested.

You should get a first answer within a week. Once the problem is fixed, the advisory is published and you are
credited, unless you prefer not to be.

## Not security issues

- A malformed file that is rejected with an error message. That is the intended behaviour.
- Bugs in GTA V itself, or in mods made with this tool.
