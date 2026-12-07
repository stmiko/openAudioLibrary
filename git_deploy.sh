#!/usr/bin/env bash
# Manually run via Git Bash or git_deploy.cmd.
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

for cmd in git cargo powershell.exe; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        printf 'Fehler: %s ist nicht im PATH verfuegbar.\n' "$cmd" >&2
        exit 1
    fi
done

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

# app/build.cmd zaehlt die Build-Nummer nur in app/builds hoch. Vor dem Commit
# kommt die Version der zuletzt gebauten EXE nach Cargo.toml und Cargo.lock,
# damit Commit, Release-Tag und GitHub-Build dieselbe Version haben.
printf '\nSetze die Release-Version...\n'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File app/set-release-version.ps1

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
powershell.exe -NoProfile -ExecutionPolicy Bypass -File app/check.ps1 -Full

# Aenderungen, die erst waehrend der Tests entstanden sind (oder in einem anderen Programm, z. B. dem
# Editor, geaendert wurden), sind nicht vorgemerkt und werden nicht mit hochgeladen.
if [[ -n "$(git status --porcelain)" && -n "$(git status --porcelain | grep -v '^[MADRC] ')" ]]; then
    printf '\nWARNUNG: Es gibt Aenderungen, die nicht vorgemerkt sind und nicht committet werden:\n'
    git status --short | grep -v '^[MADRC] ' || true
fi

if ! git diff --cached --quiet; then
    printf '\nVorgemerkte Inhalte bitte vorab pruefen.\n'
    printf 'Commit-Nachricht (Branch ist %s; leer = Abbruch): ' "$branch"
    # Ohne Readline (-e): Es gibt keinen vorbelegten Text, und die Eingabe funktioniert auch in Terminals,
    # in denen Readline die Eingabe nicht sauber uebernimmt.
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

# Optional: der Tag v<Version> startet auf GitHub den Release-Workflow (Windows-EXE).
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
