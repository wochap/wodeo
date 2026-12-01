//! Staging trimmed clips in the user cache and handing them to a Wayland clipboard tool.

use directories::BaseDirs;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_TOOL: &str = "wl-copy";
pub const DEFAULT_COMMAND: [&str; 3] = [DEFAULT_TOOL, "--type", "text/uri-list"];

static CLIP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ClipError {
    #[error("Copy failed: wl-copy not found")]
    NoTool,
    #[error("Copy failed: {0} not found")]
    CommandMissing(String),
    #[error("Copy failed: copy command is empty")]
    Empty,
    #[error("Copy failed: {0}")]
    Io(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdinMode {
    None,
    File,
    UriList,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPlan {
    pub argv: Vec<String>,
    pub stdin: StdinMode,
}

fn cache_dir_from(xdg: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg.filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".cache")))
        .map(|base| base.join("wodeo"))
}

pub fn cache_dir() -> Result<PathBuf, ClipError> {
    cache_dir_from(
        std::env::var_os("XDG_CACHE_HOME"),
        BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
    )
    .ok_or_else(|| ClipError::Io("cannot determine cache directory".into()))
}

pub fn remove_clips(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("clip-"))
        {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn next_stage_path(dir: &Path, ext: &str) -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(
        "clip-{millis}-{}-{seq}.{ext}",
        std::process::id()
    ))
}

/// Format an absolute path as a `text/uri-list` line (`file://<encoded>\n`).
pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out.push('\n');
    out
}

/// Executable lookup on `PATH` (or a direct path when it contains a slash).
pub fn which(exe: &str) -> bool {
    if exe.contains('/') {
        return Path::new(exe).is_file();
    }
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
        .unwrap_or(false)
}

fn substitute(argv: &[String], path: &Path) -> CopyPlan {
    let p = path.to_string_lossy();
    let has_path = argv.iter().any(|a| a.contains("{path}"));
    CopyPlan {
        argv: argv.iter().map(|a| a.replace("{path}", &p)).collect(),
        stdin: if has_path {
            StdinMode::None
        } else {
            StdinMode::File
        },
    }
}

/// Resolve `[copy] command` (no fallback when set) or default to `wl-copy --type text/uri-list`.
pub fn plan(
    custom: Option<&[String]>,
    path: &Path,
    found: impl Fn(&str) -> bool,
) -> Result<CopyPlan, ClipError> {
    match custom {
        Some(cmd) => {
            let exe = cmd.first().ok_or(ClipError::Empty)?;
            if !found(exe) {
                return Err(ClipError::CommandMissing(exe.clone()));
            }
            Ok(substitute(cmd, path))
        }
        None if found(DEFAULT_TOOL) => Ok(CopyPlan {
            argv: DEFAULT_COMMAND.iter().map(|s| (*s).to_owned()).collect(),
            stdin: StdinMode::UriList,
        }),
        None => Err(ClipError::NoTool),
    }
}

/// Spawn the clipboard command detached (both `wl-copy` and `shotclip` daemonize);
/// a background thread reaps the child and logs any stderr failure.
pub fn spawn(plan: &CopyPlan, file: &Path) -> Result<(), ClipError> {
    let io = |e: std::io::Error| ClipError::Io(e.to_string());
    let mut cmd = Command::new(&plan.argv[0]);
    cmd.args(&plan.argv[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    match plan.stdin {
        StdinMode::None => {
            cmd.stdin(Stdio::null());
        }
        StdinMode::File => {
            cmd.stdin(Stdio::from(File::open(file).map_err(io)?));
        }
        StdinMode::UriList => {
            cmd.stdin(Stdio::piped());
        }
    }
    let mut child = cmd.spawn().map_err(io)?;
    if plan.stdin == StdinMode::UriList {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(file_uri(file).as_bytes()).map_err(io)?;
        }
    }
    let argv = plan.argv.clone();
    tracing::debug!(?argv, stdin = ?plan.stdin, "clipboard command spawned");
    std::thread::spawn(move || match child.wait_with_output() {
        Ok(out) if !out.status.success() => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            tracing::warn!(?argv, status = %out.status, stderr = %stderr.trim(), "clipboard command exited with error");
        }
        Ok(_) => tracing::debug!(?argv, "clipboard command exited"),
        Err(e) => tracing::warn!(?argv, reason = %e, "failed waiting for clipboard command"),
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn cache_dir_prefers_xdg_then_home_cache() {
        assert_eq!(
            cache_dir_from(Some("/x".into()), Some("/home/u".into())).unwrap(),
            PathBuf::from("/x/wodeo")
        );
        assert_eq!(
            cache_dir_from(None, Some("/home/u".into())).unwrap(),
            PathBuf::from("/home/u/.cache/wodeo")
        );
        assert_eq!(
            cache_dir_from(Some("".into()), Some("/home/u".into())).unwrap(),
            PathBuf::from("/home/u/.cache/wodeo")
        );
    }

    #[test]
    fn remove_clips_deletes_only_clip_prefixed_files() {
        let dir = tempfile::tempdir().unwrap();
        let old1 = dir.path().join("clip-1.mp4");
        let old2 = dir.path().join("clip-2.gif");
        let keep = dir.path().join("other.mp4");
        fs::write(&old1, b"a").unwrap();
        fs::write(&old2, b"b").unwrap();
        fs::write(&keep, b"c").unwrap();
        remove_clips(dir.path());
        assert!(!old1.exists());
        assert!(!old2.exists());
        assert!(keep.exists());
    }

    #[test]
    fn file_uri_percent_encodes_spaces_and_special_chars() {
        assert_eq!(
            file_uri(Path::new("/tmp/my clips/clip#1%.mp4")),
            "file:///tmp/my%20clips/clip%231%25.mp4\n"
        );
    }

    #[test]
    fn plan_resolves_custom_and_default_commands() {
        let p = Path::new("/cache/wodeo/clip-1.mp4");
        let custom = vec![
            "shotclip".to_owned(),
            "--paste-once".to_owned(),
            "{path}".to_owned(),
        ];
        assert_eq!(
            plan(Some(&custom), p, |e| e == "shotclip").unwrap(),
            CopyPlan {
                argv: vec![
                    "shotclip".into(),
                    "--paste-once".into(),
                    "/cache/wodeo/clip-1.mp4".into()
                ],
                stdin: StdinMode::None,
            }
        );

        let stdin_custom = vec!["wl-copy".into(), "--type".into(), "video/mp4".into()];
        assert_eq!(
            plan(Some(&stdin_custom), p, |e| e == "wl-copy").unwrap(),
            CopyPlan {
                argv: stdin_custom.clone(),
                stdin: StdinMode::File,
            }
        );

        assert_eq!(
            plan(Some(&[]), p, |_| true).unwrap_err(),
            ClipError::Empty
        );
        // Custom missing does not fall back to wl-copy.
        assert_eq!(
            plan(Some(&custom), p, |e| e == "wl-copy").unwrap_err(),
            ClipError::CommandMissing("shotclip".into())
        );

        assert_eq!(
            plan(None, p, |e| e == "wl-copy").unwrap(),
            CopyPlan {
                argv: vec!["wl-copy".into(), "--type".into(), "text/uri-list".into()],
                stdin: StdinMode::UriList,
            }
        );
        assert_eq!(
            plan(None, p, |_| false).unwrap_err(),
            ClipError::NoTool
        );
    }

    fn wait_for_file(path: &Path) -> String {
        for _ in 0..100 {
            if let Ok(text) = fs::read_to_string(path) {
                if !text.is_empty() {
                    return text;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {}", path.display());
    }

    #[test]
    fn spawn_executes_path_file_stdin_and_uri_list_modes() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip-1.mp4");
        fs::write(&clip, b"video-bytes").unwrap();

        // 1. {path} substitution mode
        let out_path = dir.path().join("out-path.txt");
        let cmd_path = vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("printf '%s' \"$1\" > {}", out_path.display()),
            "sh".into(),
            "{path}".into(),
        ];
        let p1 = plan(Some(&cmd_path), &clip, which).unwrap();
        assert_eq!(p1.stdin, StdinMode::None);
        spawn(&p1, &clip).unwrap();
        assert_eq!(wait_for_file(&out_path), clip.display().to_string());

        // 2. File stdin mode (no {path})
        let out_file = dir.path().join("out-file.txt");
        let cmd_file = vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("cat > {}", out_file.display()),
        ];
        let p2 = plan(Some(&cmd_file), &clip, which).unwrap();
        assert_eq!(p2.stdin, StdinMode::File);
        spawn(&p2, &clip).unwrap();
        assert_eq!(wait_for_file(&out_file), "video-bytes");

        // 3. URI-list stdin mode
        let out_uri = dir.path().join("out-uri.txt");
        let p3 = CopyPlan {
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                format!("cat > {}", out_uri.display()),
            ],
            stdin: StdinMode::UriList,
        };
        spawn(&p3, &clip).unwrap();
        assert_eq!(wait_for_file(&out_uri), file_uri(&clip));
    }
}
