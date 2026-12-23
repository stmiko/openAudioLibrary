#!/usr/bin/env bash
# Manually run via Git Bash or git_deploy.cmd on Windows, or with ./git_deploy.sh on the Mac.
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

# Tools installed per user without admin rights (PowerShell on the Mac) live in ~/.local/bin; a
# terminal opened before they were installed may lack it.
if [[ -d "$HOME/.local/bin" ]]; then
    PATH="$HOME/.local/bin:$PATH"
fi

for cmd in git cargo; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        printf 'Fehler: %s ist nicht im PATH verfuegbar.\n' "$cmd" >&2
        exit 1
    fi
done
# Windows PowerShell on Windows, PowerShell 7 (pwsh) on the Mac.
if command -v powershell.exe >/dev/null 2>&1; then
    powershell=powershell.exe
elif command -v pwsh >/dev/null 2>&1; then
    powershell=pwsh
else
    printf 'Fehler: Weder powershell.exe noch pwsh ist im PATH verfuegbar.\n' >&2
    exit 1
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    printf 'Fehler: Dieses Verzeichnis ist noch kein Git-Repository.\n' >&2
    exit 1
fi

if ! branch=$(git symbolic-ref --quiet --short HEAD); then
    printf 'Fehler: Es ist kein Branch ausgecheckt.\n' >&2
    exit 1
fi

if ! remote=$(git remote get-url --push origin); then
    printf 'Fehler: Git-Remote "origin" ist nicht eingerichtet.\n' >&2
    exit 1
fi

printf '\nBranch: %s\nRemote: %s\n\n' "$branch" "$remote"
git status --short

# app/build.cmd counts up the build number only in app/builds. Before committing, the version
# of the most recently built EXE comes to Cargo.toml and Cargo.lock, so that commit, release
# tag and GitHub build have the same version.
printf '\nSetze die Release-Version...\n'
"$powershell" -NoProfile -ExecutionPolicy Bypass -File app/set-release-version.ps1

printf '\nMerke alle nicht ignorierten Aenderungen und neuen Dateien vor...\n'
git add -A

if git diff --cached --quiet; then
    if ! git rev-parse --verify HEAD >/dev/null 2>&1; then
        printf 'Fehler: Keine Dateien vorgemerkt und noch kein Commit vorhanden.\n' >&2
        exit 1
    fi
    printf '\nKeine vorgemerkten Aenderungen; vorhandene Commits koennen erneut hochgeladen werden.\n'
else
    printf '\nVorgemerkte Aenderungen:\n'
    git --no-pager diff --cached --stat
    git diff --cached --check
fi

printf '\nFuehre die Codepruefung aus (app/check.ps1 -Full)...\n'
"$powershell" -NoProfile -ExecutionPolicy Bypass -File app/check.ps1 -Full

# Changes made during tests or in another program remain unstaged and are excluded from the
# push.
if [[ -n "$(git status --porcelain)" && -n "$(git status --porcelain | grep -v '^[MADRC] ')" ]]; then
    printf '\nWARNUNG: Es gibt Aenderungen, die nicht vorgemerkt sind und nicht committet werden:\n'
    git status --short | grep -v '^[MADRC] ' || true
fi

if ! git diff --cached --quiet; then
    printf '\nVorgemerkte Inhalte bitte vorab pruefen.\n'
    printf 'Commit-Nachricht (Branch ist %s; leer = Abbruch): ' "$branch"
    # Without Readline (-e): There is no pre-loaded text, and the input also works in
    # terminals where Readline does not cleanly handle the input.
    IFS= read -r message
    message="${message#$'\xef\xbb\xbf'}"
    if [[ -z "${message//[[:space:]]/}" ]]; then
        printf 'Abgebrochen: keine Commit-Nachricht.\n' >&2
        exit 1
    fi
    git commit -m "$message"
fi

printf '\nLetzte Commits auf %s:\n' "$branch"
git --no-pager log -5 --oneline
printf '\nLade %s nach origin hoch...\n' "$branch"
git push --set-upstream origin "$branch"
printf '\nUpload abgeschlossen. Stand danach:\n'
git status -sb

# Optional: the tag v<Version> starts the release workflow (Windows-EXE) on GitHub.
version="$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)"
if [[ -z "$version" ]]; then
    printf '\nHinweis: Version in app/Cargo.toml nicht gefunden; kein Release-Tag moeglich.\n'
    exit 0
fi
tag="v$version"
printf '\nRelease-Tag %s anlegen und hochladen (GitHub baut und veroeffentlicht dann das Release)? [j/N]: ' "$tag"
IFS= read -r answer
answer="${answer#$'\xef\xbb\xbf'}"
if [[ ! "$answer" =~ ^[jJyY]$ ]]; then
    printf 'Kein Release-Tag.\n'
    exit 0
fi

if git rev-parse --verify --quiet "refs/tags/$tag" >/dev/null || [[ -n "$(git ls-remote --tags origin "refs/tags/$tag")" ]]; then
    printf 'Fehler: Der Tag %s existiert schon. Erst mit app\\build.cmd eine neue Version bauen.\n' "$tag" >&2
    exit 1
fi
if [[ "$branch" != "main" ]]; then
    printf 'Hinweis: Der Tag kommt auf Branch %s, nicht auf main.\n' "$branch"
fi

git tag "$tag"
git push origin "$tag"
printf '\nRelease-Tag %s hochgeladen. Das Release erscheint nach dem Build unter Releases auf GitHub.\n' "$tag"
