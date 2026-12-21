# 0009 Main window split into one file per page or task

Status: Accepted

Decided: 13-12-2026

## Context

`app/src/main.rs` had grown to 16,575 lines, most of them one
`impl AudioLibraryApp` block of about 9,000 lines and the window tests of about
5,400 lines. `coding_guideline.md` §2 asks for clearly separated areas.

## Decision

The methods of `AudioLibraryApp` live in `app/src/app/`, one file per page or
task, each with its own `impl AudioLibraryApp` block: `music`, `tasks`,
`history`, `file_pages`, `settings`, `log_window`, `dialogs`,
`recording_view`, `automatic_run`, `capture`, `task_details`, `audio_output`
and `webview_host`. `main.rs` keeps the window state, sidebar, top bar, shared
drawing helpers and the start of the app. The window tests moved to
`app/src/ui_tests.rs`.

The move changed no logic. Methods called from another file are `pub(crate)`
and documented; the others stay private to their file.

## Consequences

- The struct fields stay private to the crate root and are visible to the
  modules below it, so the methods did not need to change.
- Shared helpers and constants are imported by name; wildcard imports are
  avoided because of `clippy::wildcard_imports`.
- New methods go into the file of their page or task.
