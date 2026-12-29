use std::io::{self, Write};
use std::sync::{Mutex, OnceLock};

/// Indicates which clipboard transport fulfilled a copy operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyBackend {
    System,
    Osc52,
}

static SHARED_CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();

fn with_system_clipboard<T, F>(mut f: F) -> Result<T, String>
where
    F: FnMut(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
{
    let mutex = SHARED_CLIPBOARD.get_or_init(|| Mutex::new(None));
    let mut guard = mutex
        .lock()
        .map_err(|_| "Clipboard lock poisoned".to_string())?;
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    let cb = guard
        .as_mut()
        .ok_or_else(|| "System clipboard unavailable".to_string())?;
    match f(cb) {
        Ok(val) => Ok(val),
        Err(first_err) => {
            // Re-initialize once in case the display server connection was reset.
            *guard = arboard::Clipboard::new().ok();
            if let Some(cb2) = guard.as_mut() {
                f(cb2).map_err(|e| e.to_string())
            } else {
                Err(first_err.to_string())
            }
        }
    }
}

/// Cross-platform clipboard abstraction backed by `arboard` with transparent
/// OSC 52 terminal escape fallback (supporting `tmux` passthrough and SSH sessions).
pub struct Clipboard;

impl Clipboard {
    /// Copies `text` to the OS clipboard, falling back to OSC 52 if needed.
    #[allow(dead_code)]
    pub fn copy(text: &str) -> Result<CopyBackend, String> {
        Self::copy_with_fallback(text, true)
    }

    /// Copies `text` using `arboard` first, then OSC 52 if `osc52_fallback` is enabled.
    pub fn copy_with_fallback(text: &str, osc52_fallback: bool) -> Result<CopyBackend, String> {
        match with_system_clipboard(|cb| cb.set_text(text.to_string())) {
            Ok(()) => Ok(CopyBackend::System),
            Err(sys_err) if osc52_fallback => {
                write_osc52(text).map_err(|io_err| {
                    format!("Clipboard failed ({sys_err}); OSC 52 fallback failed ({io_err})")
                })?;
                Ok(CopyBackend::Osc52)
            }
            Err(sys_err) => Err(sys_err),
        }
    }

    /// Reads plain text from the OS clipboard via `arboard`.
    pub fn paste() -> Result<String, String> {
        with_system_clipboard(|cb| cb.get_text())
    }
}

/// Emits an OSC 52 clipboard sequence directly to stdout (with `tmux` DCS passthrough
/// when running inside tmux).
pub fn write_osc52(text: &str) -> io::Result<()> {
    let in_tmux = std::env::var_os("TMUX").is_some();
    let seq = format_osc52_sequence(text, in_tmux);
    let mut stdout = io::stdout().lock();
    stdout.write_all(seq.as_bytes())?;
    stdout.flush()
}

/// Formats an OSC 52 escape sequence for copying `text` to the terminal's clipboard (`c`).
/// When `in_tmux` is `true`, wraps the payload in a `tmux` DCS passthrough sequence.
pub fn format_osc52_sequence(text: &str, in_tmux: bool) -> String {
    let encoded = encode_base64(text.as_bytes());
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]52;c;{encoded}\x07\x1b\\")
    } else {
        format!("\x1b]52;c;{encoded}\x07")
    }
}

/// Standard RFC 4648 base64 encoder (used for OSC 52 payloads).
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64("hello 🌍".as_bytes()), "aGVsbG8g8J+MjQ==");
    }

    #[test]
    fn osc52_formats_plain_and_tmux_passthrough_sequences() {
        assert_eq!(
            format_osc52_sequence("hello", false),
            "\x1b]52;c;aGVsbG8=\x07"
        );
        assert_eq!(
            format_osc52_sequence("hello", true),
            "\x1bPtmux;\x1b\x1b]52;c;aGVsbG8=\x07\x1b\\"
        );
    }
}
