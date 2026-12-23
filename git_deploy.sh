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
        printf 'Error: %s is not available in PATH.\n' "$cmd" >&2
        exit 1
    fi
done
# Windows PowerShell on Windows, PowerShell 7 (pwsh) on the Mac.
if command -v powershell.exe >/dev/null 2>&1; then
    powershell=powershell.exe
elif command -v pwsh >/dev/null 2>&1; then
    powershell=pwsh
else
    printf 'Error: neither powershell.exe nor pwsh is available in PATH.\n' >&2
    exit 1
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    printf 'Error: this folder is not a Git repository yet.\n' >&2
    exit 1
fi

if ! branch=$(git symbolic-ref --quiet --short HEAD); then
    printf 'Error: no branch is checked out.\n' >&2
    exit 1
fi

if ! remote=$(git remote get-url --push origin); then
    printf 'Error: Git remote "origin" is not set up.\n' >&2
    exit 1
fi

printf '\nBranch: %s\nRemote: %s\n\n' "$branch" "$remote"
git status --short

# app/build.cmd counts up the build number only in app/builds. Before committing, the version
# of the most recently built EXE comes to Cargo.toml and Cargo.lock, so that commit, release
# tag and GitHub build have the same version.
printf '\nSetting the release version...\n'
"$powershell" -NoProfile -ExecutionPolicy Bypass -File app/set-release-version.ps1

printf '\nStaging all changes and new files that are not ignored...\n'
git add -A

if git diff --cached --quiet; then
    if ! git rev-parse --verify HEAD >/dev/null 2>&1; then
        printf 'Error: no files staged and no commit yet.\n' >&2
        exit 1
    fi
    printf '\nNo staged changes; existing commits can be pushed again.\n'
else
    printf '\nStaged changes:\n'
    git --no-pager diff --cached --stat
    git diff --cached --check
fi

printf '\nRunning the code check (app/check.ps1 -Full)...\n'
"$powershell" -NoProfile -ExecutionPolicy Bypass -File app/check.ps1 -Full

# Changes made during tests or in another program remain unstaged and are excluded from the
# push.
if [[ -n "$(git status --porcelain)" && -n "$(git status --porcelain | grep -v '^[MADRC] ')" ]]; then
    printf '\nWARNING: there are changes that are not staged and will not be committed:\n'
    git status --short | grep -v '^[MADRC] ' || true
fi

if ! git diff --cached --quiet; then
    printf '\nPlease review the staged content first.\n'
    printf 'Commit message (branch is %s; empty = cancel): ' "$branch"
    # Without Readline (-e): There is no pre-loaded text, and the input also works in
    # terminals where Readline does not cleanly handle the input.
    IFS= read -r message
    message="${message#$'\xef\xbb\xbf'}"
    if [[ -z "${message//[[:space:]]/}" ]]; then
        printf 'Cancelled: no commit message.\n' >&2
        exit 1
    fi
    git commit -m "$message"
fi

printf '\nLast commits on %s:\n' "$branch"
git --no-pager log -5 --oneline
printf '\nPushing %s to origin...\n' "$branch"
git push --set-upstream origin "$branch"
printf '\nPush finished. State afterwards:\n'
git status -sb

# Optional: the tag v<Version> starts the release workflow (Windows EXE) on GitHub.
version="$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)"
if [[ -z "$version" ]]; then
    printf '\nNote: version not found in app/Cargo.toml; no release tag possible.\n'
    exit 0
fi
tag="v$version"
printf '\nCreate and push release tag %s (GitHub then builds and publishes the release)? [y/N]: ' "$tag"
IFS= read -r answer
answer="${answer#$'\xef\xbb\xbf'}"
if [[ ! "$answer" =~ ^[jJyY]$ ]]; then
    printf 'No release tag.\n'
    exit 0
fi

if git rev-parse --verify --quiet "refs/tags/$tag" >/dev/null || [[ -n "$(git ls-remote --tags origin "refs/tags/$tag")" ]]; then
    printf 'Error: tag %s already exists. Build a new version with app\\build.cmd first.\n' "$tag" >&2
    exit 1
fi
if [[ "$branch" != "main" ]]; then
    printf 'Note: the tag goes on branch %s, not on main.\n' "$branch"
fi

git tag "$tag"
git push origin "$tag"
printf '\nRelease tag %s pushed. The release appears under Releases on GitHub after the build.\n' "$tag"
