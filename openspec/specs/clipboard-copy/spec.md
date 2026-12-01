# clipboard-copy Specification

## Purpose

Export the selected video range to a cache-staged clip file and hand it to a configurable Wayland clipboard command so users can paste trimmed clips into other applications without saving to disk.

## Requirements

### Requirement: Cache staging and cleanup
When the user triggers `Trim & copy`, the system SHALL export the selection using the active `format` and `quality` into `$XDG_CACHE_HOME/wodeo/clip-<id>.<ext>` (falling back to `~/.cache/wodeo/clip-<id>.<ext>`), removing older `clip-*` files first. It SHALL NOT write to `Save to` or require a non-empty `File name`.

#### Scenario: Copy stages clip without touching Save to
- **WHEN** the user activates `Trim & copy` with format `mp4` and quality `small`
- **THEN** the trimmed clip is written to `$XDG_CACHE_HOME/wodeo/clip-<id>.mp4`, no file is created in `Save to`, and any previous `clip-*` file in the cache directory is removed

#### Scenario: Copy with Remux preserves input extension
- **WHEN** the user activates `Trim & copy` with format `copy` (`Remux`) on `recording.mkv`
- **THEN** the staged file is written as `clip-<id>.mkv` in the cache directory

### Requirement: Custom clipboard command resolution
When `[copy] command` is configured, the system SHALL verify `argv[0]` exists on `PATH` (or as a regular file if it contains `/`) before running FFmpeg, with no fallback. If any argument contains `{path}`, the system SHALL substitute the staged clip path and pass null stdin; otherwise it SHALL pipe the staged clip bytes to stdin.

#### Scenario: Custom command with path placeholder
- **WHEN** `[copy] command = ["shotclip", "--paste-once", "{path}"]` is configured and `shotclip` is on `PATH`
- **THEN** the system spawns `shotclip --paste-once <staged-path>` with null stdin

#### Scenario: Custom command without path placeholder
- **WHEN** `[copy] command = ["wl-copy", "--type", "video/mp4"]` is configured and `wl-copy` is on `PATH`
- **THEN** the system spawns `wl-copy --type video/mp4` with the staged file opened as stdin

#### Scenario: Custom command missing on PATH
- **WHEN** `[copy] command = ["missing-tool", "{path}"]` is configured and `missing-tool` is not on `PATH`
- **THEN** the system fails before running FFmpeg with an error naming `missing-tool` and does not fall back to `wl-copy`

### Requirement: Default clipboard command resolution
When `[copy] command` is unset, the system SHALL verify `wl-copy` is on `PATH` before running FFmpeg. If found, it SHALL spawn `wl-copy --type text/uri-list` with `file://<percent-encoded-staged-path>\n` on stdin; if missing, it SHALL fail with `Copy failed: wl-copy not found`.

#### Scenario: Default wl-copy command
- **WHEN** no `[copy]` command is configured and `wl-copy` is on `PATH`
- **THEN** the system spawns `wl-copy --type text/uri-list` with `file://<percent-encoded-staged-path>\n` on stdin

#### Scenario: Default wl-copy missing
- **WHEN** no `[copy]` command is configured and `wl-copy` is not on `PATH`
- **THEN** the system fails before running FFmpeg with `Copy failed: wl-copy not found`

### Requirement: Detached clipboard execution and lifecycle
The system SHALL spawn the clipboard command detached so clipboard daemons remain alive after `wodeo` exits. A successful `Trim & copy` SHALL mark the session succeeded, SHALL leave `stdout` empty, and SHALL follow `on_done`: `exit` closes with status `0`, and `stay` returns to the ready state with the same selection.

#### Scenario: Copy succeeds with on-done exit
- **WHEN** `Trim & copy` succeeds and `on_done` is `exit`
- **THEN** the clipboard command is spawned detached, `stdout` remains empty, and the application exits with status `0`

#### Scenario: Copy succeeds with on-done stay
- **WHEN** `Trim & copy` succeeds and `on_done` is `stay`
- **THEN** the clipboard command is spawned detached, the editor returns to the ready state with the same selection, and closing the window later exits with status `0`

### Requirement: Keyboard and button activation
The editor SHALL trigger `Trim & copy` when the user clicks `Trim & copy` or presses `Ctrl+C` in the `ready` phase with a previewable video, unless focus is in a text input or dialog or text is selected.

#### Scenario: Ctrl+C in ready state
- **WHEN** a video is loaded and previewable, focus is not in a text input, and the user presses `Ctrl+C`
- **THEN** `Trim & copy` starts exporting to the cache and copying to the clipboard

#### Scenario: Ctrl+C inside a text input
- **WHEN** the `File name` input has focus and the user presses `Ctrl+C`
- **THEN** normal text copy occurs and `Trim & copy` is not triggered
