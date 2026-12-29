pub mod history;
pub mod rope_editor;
pub mod search;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ropey::Rope;

use crate::buffer::rope_editor::RopeEditor;
use crate::io::fs::{self as io_fs, FileMetadataSnapshot};

/// Provenance of a split pane's buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufferSource {
    Scratch,
    File(PathBuf),
    Stream,
}

/// Detected or preferred line ending style for disk serialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }

    pub fn detect(raw: &str) -> Self {
        if raw.contains("\r\n") {
            Self::Crlf
        } else {
            Self::Lf
        }
    }
}

/// Owns a pane's editable `RopeEditor`, source binding, encoding, and persistence helpers.
#[derive(Debug, Clone)]
pub struct PaneBuffer {
    pub source: BufferSource,
    pub editor: RopeEditor,
    pub encoding: &'static str,
    pub line_ending: LineEnding,
    pub trailing_newline: bool,
    pub disk_snapshot: Option<FileMetadataSnapshot>,
}

impl Default for PaneBuffer {
    fn default() -> Self {
        Self::new_scratch()
    }
}

impl PaneBuffer {
    pub fn new_scratch() -> Self {
        Self {
            source: BufferSource::Scratch,
            editor: RopeEditor::new(),
            encoding: "UTF-8",
            line_ending: LineEnding::Lf,
            trailing_newline: true,
            disk_snapshot: None,
        }
    }

    pub fn from_stream(raw: &str) -> Self {
        let (content, line_ending, trailing_newline) = parse_raw_text(raw);
        Self {
            source: BufferSource::Stream,
            editor: RopeEditor::from_str(&content),
            encoding: "UTF-8",
            line_ending,
            trailing_newline,
            disk_snapshot: None,
        }
    }

    /// Load a file from disk. If the file does not exist yet, opens an empty buffer bound
    /// to `File(path)` so `:w` / `Ctrl+S` creates it cleanly (matching Vim semantics).
    pub fn from_file(path: PathBuf) -> io::Result<Self> {
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let snapshot = io_fs::stat_file(&path).ok().flatten();
                let (content, line_ending, trailing_newline) = parse_raw_text(&raw);
                Ok(Self {
                    source: BufferSource::File(path),
                    editor: RopeEditor::from_str(&content),
                    encoding: "UTF-8",
                    line_ending,
                    trailing_newline,
                    disk_snapshot: snapshot,
                })
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self {
                source: BufferSource::File(path),
                editor: RopeEditor::new(),
                encoding: "UTF-8",
                line_ending: LineEnding::Lf,
                trailing_newline: true,
                disk_snapshot: None,
            }),
            Err(err) => Err(err),
        }
    }

    /// Cheap read access to the underlying `Rope` (`Rope::clone()` is `O(1)` for the Step 3 diff worker).
    #[allow(dead_code)]
    pub fn rope(&self) -> &Rope {
        self.editor.rope()
    }

    pub fn is_dirty(&self) -> bool {
        self.editor.is_dirty()
    }

    pub fn line_count(&self) -> usize {
        self.editor.line_count()
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.source {
            BufferSource::File(p) => Some(p.as_path()),
            BufferSource::Scratch | BufferSource::Stream => None,
        }
    }

    pub fn title(&self) -> String {
        match &self.source {
            BufferSource::Scratch => "[Scratch]".to_string(),
            BufferSource::Stream => "[Stdin]".to_string(),
            BufferSource::File(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.to_string_lossy().into_owned()),
        }
    }

    /// Format the current buffer content with its configured `line_ending` and `trailing_newline`.
    #[allow(dead_code)]
    pub fn serialize_for_disk(&self) -> String {
        io_fs::serialize_rope(self.editor.rope(), self.line_ending, self.trailing_newline)
    }

    /// Returns `true` if the backing file on disk changed since it was loaded or last saved.
    pub fn has_external_disk_change(&self) -> io::Result<bool> {
        let Some(path) = self.path() else {
            return Ok(false);
        };
        io_fs::has_changed_externally(path, self.disk_snapshot.as_ref())
    }

    /// Reloads the backing file from disk, discarding local edits and refreshing `disk_snapshot`.
    pub fn reload_from_disk(&mut self) -> io::Result<PathBuf> {
        let Some(path) = self.path().map(Path::to_path_buf) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Buffer is not backed by a file",
            ));
        };
        *self = Self::from_file(path.clone())?;
        Ok(path)
    }

    /// Save in place if this buffer is bound to a `File(path)` using an atomic temp-file rename.
    pub fn save(&mut self) -> io::Result<Option<PathBuf>> {
        let Some(path) = self.path().map(Path::to_path_buf) else {
            return Ok(None);
        };
        self.save_to(path).map(Some)
    }

    /// Atomically save to `path`, promoting `Scratch` / `Stream` buffers to `File(path)`
    /// and updating `disk_snapshot`.
    pub fn save_to(&mut self, path: PathBuf) -> io::Result<PathBuf> {
        let snapshot = io_fs::atomic_write(
            &path,
            self.editor.rope(),
            self.line_ending,
            self.trailing_newline,
        )?;
        self.source = BufferSource::File(path.clone());
        self.disk_snapshot = Some(snapshot);
        self.editor.mark_saved();
        Ok(path)
    }

    /// Replace this pane's buffer contents by loading `path` from disk (used by `:e <path>`).
    pub fn load_file(&mut self, path: PathBuf) -> io::Result<()> {
        *self = Self::from_file(path)?;
        Ok(())
    }
}

/// Detect line ending and strip a single POSIX EOF newline so a 2-line file `"a\nb\n"`
/// displays as 2 lines rather than 3 with a phantom blank trailing line.
fn parse_raw_text(raw: &str) -> (String, LineEnding, bool) {
    let line_ending = LineEnding::detect(raw);
    let normalized = rope_editor::normalize_line_endings(raw);
    if let Some(stripped) = normalized.strip_suffix('\n') {
        (stripped.to_string(), line_ending, true)
    } else {
        (normalized, line_ending, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_line_endings_and_roundtrips_trailing_newline() {
        let buf = PaneBuffer::from_stream("alpha\r\nbeta\r\n");
        assert_eq!(buf.line_ending, LineEnding::Crlf);
        assert!(buf.trailing_newline);
        assert_eq!(buf.line_count(), 2);
        assert_eq!(buf.editor.text(), "alpha\nbeta");
        assert_eq!(buf.serialize_for_disk(), "alpha\r\nbeta\r\n");

        let no_nl = PaneBuffer::from_stream("single line");
        assert_eq!(no_nl.line_ending, LineEnding::Lf);
        assert!(!no_nl.trailing_newline);
        assert_eq!(no_nl.serialize_for_disk(), "single line");
    }

    #[test]
    fn loads_and_saves_files_and_promotes_scratch() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_step2_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let file_path = dir.join("sample.txt");
        let mut scratch = PaneBuffer::new_scratch();
        assert_eq!(scratch.title(), "[Scratch]");
        assert_eq!(scratch.save().expect("save scratch"), None);

        scratch.editor.insert_paste("first\nsecond");
        assert!(scratch.is_dirty());

        let saved_path = scratch.save_to(file_path.clone()).expect("save_to");
        assert_eq!(saved_path, file_path);
        assert!(!scratch.is_dirty());
        assert_eq!(scratch.title(), "sample.txt");

        let reloaded = PaneBuffer::from_file(file_path.clone()).expect("reload");
        assert_eq!(reloaded.line_count(), 2);
        assert_eq!(reloaded.editor.text(), "first\nsecond");
        assert!(!reloaded.is_dirty());

        let _ = fs::remove_dir_all(&dir);
    }
}
