# Publishing the LocalEgress archive to GitHub

GitHub Desktop's **File -> New Repository** creates a brand-new subfolder
(for example `Documents\GitHub\<repo-name>`) instead of adopting an existing
project folder, so the repository it creates will never match the existing
working copy.

**Do not move or rename the LocalEgress folder.** The Windows service is
registered against its installed path (the service and proxy executables under
`<project>\bin\app`), and the scheduled tasks point at the same place. Moving it
breaks the service, the TUN and the tray, and forces a reinstall.

## Option A (recommended, no URL needed)

1. GitHub Desktop -> **File -> Add Local Repository...**
2. Select the existing LocalEgress project folder (it is already a git repository).
3. If it reports "not a Git repository", the wrong directory was picked; select the
   project root, not `bin` or `src`.
4. Click **Publish repository** in the top right:
   - clear "Keep this code private" if the code is meant to be public;
   - click Publish.
   GitHub Desktop creates the remote against this existing directory and sets
   `origin`; it does **not** create a second subfolder under `Documents\GitHub`.

## Option B (an empty repository already exists on GitHub)

Give the repository URL to the script, or run it yourself:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\set-remote.ps1 -Url https://github.com/<account>/<repo>.git
```

The script sets or updates `origin`, fetches, and pushes when the remote is empty;
when the remote already has commits (a README, for example) it merges first and then pushes.
Push authentication uses the credentials you are signed in with in GitHub Desktop;
if the command line asks you to sign in, sign in once in GitHub Desktop first.

## Option C (a stray `Documents\GitHub\LocalEgress` folder already exists)

If that folder contains nothing but the auto-generated `.git` and README, delete the
whole folder and use Option A. Do not merge it into the real project folder - the two
histories are unrelated and merging only creates noise.

## What is never committed

`.gitignore` already excludes `bin/`, `data/`, `logs/`, `dist/`, `demo.exe`,
`config/localegress.json` (the local machine configuration) and `config/*.bak_*`.

What stays in the repository is `config/localegress.default.json`
(`direct_processes = []`). Copy it to `config/localegress.json` as described in
`docs/quickstart.md`, then add your own proxy process names.

## Anonymous publishing

Check the commit identity before publishing:

```powershell
git config user.name
git config user.email
```

Commits must use the project identity (`xiongweilai` and a GitHub noreply address),
never a personal address. If `git config --global` still points at a personal
identity, override it in this repository first, or publish from a dedicated account;
otherwise every commit will carry that personal information into the public history.
