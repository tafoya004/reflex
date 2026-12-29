use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use ropey::Rope;

use crate::buffer::LineEnding;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Snapshot of a file's on-disk metadata used to detect external modifications
/// before overwriting a file on save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMetadataSnapshot {
    pub modified: Option<SystemTime>,
    pub len: u64,
}

/// Reads the current metadata snapshot for `path`, returning `Ok(None)` if the file
/// does not exist yet.
pub fn stat_file(path: &Path) -> io::Result<Option<FileMetadataSnapshot>> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(FileMetadataSnapshot {
            modified: meta.modified().ok(),
            len: meta.len(),
        })),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Returns `true` if `path` on disk differs from the `baseline` recorded when the
/// buffer was last loaded or saved.
pub fn has_changed_externally(
    path: &Path,
    baseline: Option<&FileMetadataSnapshot>,
) -> io::Result<bool> {
    let current = stat_file(path)?;
    match (baseline, current) {
        (None, None) => Ok(false),
        (None, Some(_)) => Ok(true),
        (Some(_), None) => Ok(true),
        (Some(base), Some(cur)) => Ok(*base != cur),
    }
}

/// Formats a `Rope` with the requested line ending and trailing newline convention.
pub fn serialize_rope(rope: &Rope, line_ending: LineEnding, trailing_newline: bool) -> String {
    let text = rope.to_string();
    if text.is_empty() {
        return String::new();
    }
    let mut out = match line_ending {
        LineEnding::Lf => text,
        LineEnding::Crlf => text.replace('\n', "\r\n"),
    };
    if trailing_newline && !out.ends_with(line_ending.as_str()) {
        out.push_str(line_ending.as_str());
    }
    out
}

/// Atomically writes `rope` to `path` via a sibling temporary file + `fs::rename`
/// so a crash or disk-full error never truncates the target file.
pub fn atomic_write(
    path: &Path,
    rope: &Rope,
    line_ending: LineEnding,
    trailing_newline: bool,
) -> io::Result<FileMetadataSnapshot> {
    let content = serialize_rope(rope, line_ending, trailing_newline);
    atomic_write_str(path, &content)
}

/// Atomically writes UTF-8 `content` to `path` via a sibling temporary file + `fs::rename`.
pub fn atomic_write_str(path: &Path, content: &str) -> io::Result<FileMetadataSnapshot> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&parent)?;

    let existing_perms = fs::metadata(path).ok().map(|m| m.permissions());
    let pid = std::process::id();

    let (tmp_path, mut tmp_file) = loop {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".reflex.tmp.{pid}.{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };

    let write_res = (|| -> io::Result<()> {
        tmp_file.write_all(content.as_bytes())?;
        tmp_file.sync_all()?;
        if let Some(perms) = existing_perms {
            let _ = tmp_file.set_permissions(perms);
        }
        Ok(())
    })();

    drop(tmp_file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(stat_file(path)?.unwrap_or(FileMetadataSnapshot {
        modified: None,
        len: content.len() as u64,
    }))
}

/// Resolves a user-entered path (supporting `~` home expansion and relative paths)
/// against `base_dir` and normalizes `.` and `..` components lexically.
pub fn resolve_path(input: &str, base_dir: &Path) -> PathBuf {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return normalize_lexical(base_dir);
    }

    let expanded = expand_tilde(trimmed);
    let combined = if expanded.is_absolute() {
        expanded
    } else {
        base_dir.join(expanded)
    };
    normalize_lexical(&combined)
}

fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = input.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(input)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !path.is_absolute() {
                    out.push(Component::ParentDir);
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Result of tab-completing a path string in the Save As modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathCompletion {
    pub completed: String,
    pub candidates: Vec<String>,
}

/// Performs shell-style path tab completion relative to `base_dir`.
pub fn complete_path(input: &str, base_dir: &Path) -> PathCompletion {
    let raw = input.trim_start();
    let (dir_prefix, file_prefix) = match raw.rfind('/') {
        Some(idx) => (&raw[..=idx], &raw[idx + 1..]),
        None => ("", raw),
    };

    let search_dir = if dir_prefix.is_empty() {
        base_dir.to_path_buf()
    } else {
        resolve_path(dir_prefix, base_dir)
    };

    let Ok(read_dir) = fs::read_dir(&search_dir) else {
        return PathCompletion {
            completed: raw.to_string(),
            candidates: Vec::new(),
        };
    };

    let show_hidden = file_prefix.starts_with('.');
    let mut matches: Vec<(String, bool)> = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if name.starts_with(file_prefix) {
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            matches.push((name, is_dir));
        }
    }

    matches.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });

    if matches.is_empty() {
        return PathCompletion {
            completed: raw.to_string(),
            candidates: Vec::new(),
        };
    }

    let candidates: Vec<String> = matches
        .iter()
        .map(|(name, is_dir)| {
            if *is_dir {
                format!("{name}/")
            } else {
                name.clone()
            }
        })
        .collect();

    let completed = if matches.len() == 1 {
        format!("{dir_prefix}{}", candidates[0])
    } else {
        let common = longest_common_prefix(&matches.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>());
        format!("{dir_prefix}{common}")
    };

    PathCompletion {
        completed,
        candidates,
    }
}

fn longest_common_prefix(items: &[&str]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in &items[1..] {
        let mut common_len = 0usize;
        for (a, b) in prefix.iter().zip(item.chars()) {
            if *a == b {
                common_len += 1;
            } else {
                break;
            }
        }
        prefix.truncate(common_len);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

/// Single entry displayed in the floating File Picker directory list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntryItem {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub is_hidden: bool,
}

/// Lists entries in `dir`, sorting directories first then files case-insensitively.
pub fn list_directory(dir: &Path, show_hidden: bool) -> io::Result<Vec<DirEntryItem>> {
    let mut items = Vec::new();
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_hidden = name.starts_with('.');
        if !show_hidden && is_hidden {
            continue;
        }
        let path = entry.path();
        let meta = fs::metadata(&path).ok();
        let is_dir = meta
            .as_ref()
            .map(|m| m.is_dir())
            .unwrap_or_else(|| entry.file_type().map(|t| t.is_dir()).unwrap_or(false));
        let size = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        items.push(DirEntryItem {
            name,
            path,
            is_dir,
            size,
            is_hidden,
        });
    }

    items.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(items)
}

/// Subsequence fuzzy matcher returning a higher score for stronger matches.
/// Returns `Some(0)` for an empty query and `None` when not all query characters match in order.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim();
    if q.is_empty() {
        return Some(0);
    }

    let q_chars: Vec<char> = q.to_lowercase().chars().collect();
    let c_chars: Vec<char> = candidate.to_lowercase().chars().collect();

    let mut q_idx = 0usize;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (c_idx, &ch) in c_chars.iter().enumerate() {
        if ch == q_chars[q_idx] {
            score += 10;
            if c_idx == 0 {
                score += 16;
            } else if matches!(c_chars[c_idx - 1], '/' | '_' | '-' | '.' | ' ') {
                score += 12;
            }
            if prev_match == Some(c_idx.saturating_sub(1)) {
                score += 8;
            }
            if prev_match.is_none() {
                // Favor earlier first match.
                score -= (c_idx as i32).min(20);
            }
            prev_match = Some(c_idx);
            q_idx += 1;
            if q_idx == q_chars.len() {
                // Mild preference for shorter exact-ish names.
                score -= (c_chars.len().saturating_sub(q_chars.len()) as i32).min(30);
                return Some(score);
            }
        }
    }

    None
}

/// Content shown in the File Picker's live preview pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewContent {
    Text { lines: Vec<String>, truncated: bool },
    Directory { entries: Vec<String>, truncated: bool },
    Binary { size: u64 },
    Empty,
    Error(String),
}

/// Reads a bounded preview of `path` (file or directory) without blocking on huge files.
pub fn read_preview(path: &Path, max_lines: usize, max_bytes: usize) -> PreviewContent {
    let Ok(meta) = fs::metadata(path) else {
        return PreviewContent::Error("Unable to read metadata".to_string());
    };

    if meta.is_dir() {
        return match list_directory(path, false) {
            Ok(items) => {
                if items.is_empty() {
                    PreviewContent::Empty
                } else {
                    let truncated = items.len() > max_lines;
                    let entries = items
                        .into_iter()
                        .take(max_lines)
                        .map(|it| {
                            if it.is_dir {
                                format!("{}/", it.name)
                            } else {
                                it.name
                            }
                        })
                        .collect();
                    PreviewContent::Directory { entries, truncated }
                }
            }
            Err(err) => PreviewContent::Error(err.to_string()),
        };
    }

    let file_size = meta.len();
    if file_size == 0 {
        return PreviewContent::Empty;
    }

    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(err) => return PreviewContent::Error(err.to_string()),
    };

    let cap = (file_size as usize).min(max_bytes);
    let mut buf = vec![0u8; cap];
    let n = match file.read(&mut buf) {
        Ok(n) => n,
        Err(err) => return PreviewContent::Error(err.to_string()),
    };
    buf.truncate(n);

    // Check first chunk for NUL bytes to identify binary files.
    let check_len = buf.len().min(1024);
    if buf[..check_len].contains(&0) {
        return PreviewContent::Binary { size: file_size };
    }

    let text = String::from_utf8_lossy(&buf);
    let mut lines = Vec::new();
    let mut truncated = (file_size as usize) > n;
    for (idx, line) in text.lines().enumerate() {
        if idx >= max_lines {
            truncated = true;
            break;
        }
        lines.push(line.replace('\t', "    "));
    }

    if lines.is_empty() {
        PreviewContent::Empty
    } else {
        PreviewContent::Text { lines, truncated }
    }
}

/// Human-readable file size formatter for the File Picker list.
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} K", bytes as f64 / KB)
    } else if (bytes as f64) < GB {
        format!("{:.1} M", bytes as f64 / MB)
    } else {
        format!("{:.1} G", bytes as f64 / GB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_io_fs_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn atomic_write_creates_overwrites_and_leaves_no_temp_files() {
        let dir = temp_dir("atomic");
        let target = dir.join("nested").join("config.toml");

        let rope = Rope::from_str("host = \"127.0.0.1\"\nport = 8080");
        let snap1 = atomic_write(&target, &rope, LineEnding::Lf, true).expect("first write");
        assert_eq!(
            fs::read_to_string(&target).expect("read back"),
            "host = \"127.0.0.1\"\nport = 8080\n"
        );
        assert_eq!(snap1.len, 31);
        assert!(!has_changed_externally(&target, Some(&snap1)).expect("stat check"));

        // Overwrite with CRLF content and verify temp files are cleaned up.
        let rope2 = Rope::from_str("a\nb\nc");
        let snap2 = atomic_write(&target, &rope2, LineEnding::Crlf, true).expect("second write");
        assert_eq!(fs::read_to_string(&target).expect("read crlf"), "a\r\nb\r\nc\r\n");
        assert_eq!(snap2.len, 9);

        // External write changes snapshot.
        fs::write(&target, "externally modified content\n").expect("external write");
        assert!(has_changed_externally(&target, Some(&snap2)).expect("detect external change"));

        // Ensure no `.reflex.tmp.*` files linger in the directory.
        let nested = dir.join("nested");
        let entries: Vec<String> = fs::read_dir(&nested)
            .expect("read nested")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["config.toml".to_string()]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_path_and_tab_completion_work_with_directories_and_prefixes() {
        let dir = temp_dir("complete");
        fs::create_dir_all(dir.join("alpha_dir")).expect("mkdir");
        fs::write(dir.join("alpha_one.txt"), "1").expect("write 1");
        fs::write(dir.join("alpha_two.txt"), "2").expect("write 2");
        fs::write(dir.join("beta.rs"), "fn main() {}").expect("write beta");

        // Relative resolution & lexical normalization.
        let resolved = resolve_path("./alpha_dir/../beta.rs", &dir);
        assert_eq!(resolved, dir.join("beta.rs"));

        // Shared prefix completion across multiple matches.
        let comp = complete_path("al", &dir);
        assert_eq!(comp.completed, "alpha_");
        assert_eq!(
            comp.candidates,
            vec!["alpha_dir/", "alpha_one.txt", "alpha_two.txt"]
        );

        // Unique file completion.
        let unique = complete_path("be", &dir);
        assert_eq!(unique.completed, "beta.rs");
        assert_eq!(unique.candidates, vec!["beta.rs"]);

        // Unique directory completion appends trailing slash.
        let unique_dir = complete_path("alpha_d", &dir);
        assert_eq!(unique_dir.completed, "alpha_dir/");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_listing_fuzzy_match_and_preview_handle_text_dirs_and_binary() {
        let dir = temp_dir("picker");
        fs::create_dir_all(dir.join("src")).expect("mkdir src");
        fs::write(dir.join(".hidden"), "secret").expect("hidden");
        fs::write(dir.join("notes.txt"), "line 1\nline 2\nline 3\n").expect("notes");
        fs::write(dir.join("data.bin"), [0u8, 1, 2, 0, 255]).expect("bin");

        let visible = list_directory(&dir, false).expect("list visible");
        assert_eq!(visible[0].name, "src");
        assert!(visible[0].is_dir);
        assert!(!visible.iter().any(|e| e.name == ".hidden"));

        let all = list_directory(&dir, true).expect("list all");
        assert!(all.iter().any(|e| e.name == ".hidden"));

        // Fuzzy matching ranks exact prefix higher than scattered subsequence.
        let s_exact = fuzzy_match("notes", "notes.txt").expect("match exact");
        let s_loose = fuzzy_match("nt", "notes.txt").expect("match loose");
        assert!(s_exact > s_loose);
        assert!(fuzzy_match("zzz", "notes.txt").is_none());

        // Preview text, directory, and binary.
        assert_eq!(
            read_preview(&dir.join("notes.txt"), 2, 1024),
            PreviewContent::Text {
                lines: vec!["line 1".to_string(), "line 2".to_string()],
                truncated: true,
            }
        );
        assert_eq!(
            read_preview(&dir.join("data.bin"), 10, 1024),
            PreviewContent::Binary { size: 5 }
        );
        assert!(matches!(
            read_preview(&dir, 10, 1024),
            PreviewContent::Directory { .. }
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
