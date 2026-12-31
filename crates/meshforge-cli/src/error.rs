//! CLI errors: an exit code class, a machine code, a message and a fix hint.

use serde_json::{json, Map, Value};
use std::fmt;

/// Exit status classes (documented in docs/cli.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// 1: a command / operation failed (bad ids, invalid mesh, ...).
    Command = 1,
    /// 2: the command line itself is wrong.
    Usage = 2,
    /// A file could not be read, decoded or written: also 1 (code `io`), as
    /// Lindii's contract has only 0/1/2.
    Io = 101,
}

impl Exit {
    /// The process exit status.
    pub fn code(self) -> u8 {
        match self {
            Exit::Usage => 2,
            Exit::Command | Exit::Io => 1,
        }
    }
}

#[derive(Debug)]
pub struct CliError {
    pub exit: Exit,
    /// Machine-readable code (`usage`, `io`, `parse`, `face_not_found`, ...).
    pub code: String,
    pub message: String,
    /// How to fix it.
    pub hint: Option<String>,
    /// Extra fields merged into the JSON `error` object.
    pub fields: Box<Map<String, Value>>,
    /// Extra top-level fields of the JSON reply (e.g. `results`, `failed_index`).
    pub body: Box<Map<String, Value>>,
}

impl CliError {
    pub fn new(exit: Exit, code: &str, message: impl Into<String>) -> Self {
        CliError {
            exit,
            code: code.into(),
            message: message.into(),
            hint: None,
            fields: Box::default(),
            body: Box::default(),
        }
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Exit::Usage, "usage", message)
    }
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(Exit::Io, "io", message)
    }
    pub fn command(code: &str, message: impl Into<String>) -> Self {
        Self::new(Exit::Command, code, message)
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The JSON reply printed on stdout with `--json`.
    pub fn to_json(&self) -> Value {
        let mut err = Map::new();
        err.insert("code".into(), json!(self.code));
        err.insert("message".into(), json!(self.message));
        if let Some(h) = &self.hint {
            err.insert("hint".into(), json!(h));
        }
        for (k, v) in self.fields.iter() {
            err.entry(k.clone()).or_insert_with(|| v.clone());
        }
        err.insert("exit_code".into(), json!(self.exit.code()));
        let mut top = Map::new();
        top.insert("ok".into(), json!(false));
        for (k, v) in self.body.iter() {
            top.insert(k.clone(), v.clone());
        }
        top.insert("error".into(), Value::Object(err));
        Value::Object(top)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error: {}", self.message)?;
        if let Some(h) = &self.hint {
            for (i, line) in h.lines().enumerate() {
                if i == 0 {
                    write!(f, "\n  fix: {line}")?;
                } else {
                    write!(f, "\n       {line}")?;
                }
            }
        }
        Ok(())
    }
}

pub type CliResult<T> = Result<T, CliError>;

/// Reads a file, mapping failures to an `io` error (exit 1) with a hint.
pub fn read_file(path: &str) -> CliResult<Vec<u8>> {
    std::fs::read(path).map_err(|e| cannot_read(path, &e))
}

fn cannot_read(path: &str, e: &std::io::Error) -> CliError {
    let hint = match e.kind() {
        // (Reading asks for its memory so that it can be refused.)
        std::io::ErrorKind::OutOfMemory => {
            let what = "it takes more memory than this process may use";
            return CliError::command("too_much_work", format!("cannot read '{path}': {what}"))
                .hint("allow meshforge more memory, or use a smaller file");
        }
        std::io::ErrorKind::NotFound => {
            "check the path (relative paths are resolved from the current directory)"
        }
        std::io::ErrorKind::PermissionDenied => "check the file permissions",
        _ => "check that the path is a readable file",
    };
    CliError::io(format!("cannot read '{path}': {e}")).hint(hint)
}

/// Reads a file of at most `max` bytes (fonts, images). The size is checked
/// before reading, and the read itself stops after `max + 1` bytes, so a
/// device or pipe that reports size 0 (`/dev/zero`) cannot be read without
/// bound.
pub fn read_file_max(path: &str, max: u64) -> CliResult<Vec<u8>> {
    use std::io::Read;
    let too_big = |n: u64| {
        CliError::io(format!(
            "'{path}' is {}{} MB; at most {} MB is accepted",
            if n > max { "over " } else { "" },
            n >> 20,
            max >> 20
        ))
        .hint("use a smaller file")
    };
    if let Ok(m) = std::fs::metadata(path) {
        if m.len() > max {
            return Err(too_big(m.len()));
        }
    }
    let io_err = |e: std::io::Error| cannot_read(path, &e);
    let f = std::fs::File::open(path).map_err(io_err)?;
    let mut out = Vec::new();
    f.take(max + 1).read_to_end(&mut out).map_err(io_err)?;
    if out.len() as u64 > max {
        return Err(too_big(out.len() as u64));
    }
    Ok(out)
}

/// Writes a file, creating missing parent directories (reported on stderr).
pub fn write_file(path: &str, bytes: &[u8]) -> CliResult<()> {
    write_file_with(path, |f| std::io::Write::write_all(f, bytes))
}

/// Creates `path` (and missing parent directories, reported on stderr) and
/// lets `fill` write it, so large outputs can be streamed.
pub fn write_file_with<T>(
    path: &str,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<T>,
) -> CliResult<T> {
    make_parents(path)?;
    std::fs::File::create(path)
        .and_then(|mut f| fill(&mut f))
        .map_err(|e| {
            CliError::io(format!("cannot write '{path}': {e}"))
                .hint("check that the path is not a directory and is writable")
        })
}

/// Creates the missing parent directories of `path` (reported on stderr).
pub fn make_parents(path: &str) -> CliResult<()> {
    if let Some(dir) = std::path::Path::new(path)
        .parent()
        .filter(|d| !d.as_os_str().is_empty() && !d.exists())
    {
        std::fs::create_dir_all(dir).map_err(|e| {
            CliError::io(format!(
                "cannot create directory '{}' for '{path}': {e}",
                dir.display()
            ))
            .hint("check the path and that the parent directory is writable")
        })?;
        eprintln!("created directory {}", dir.display());
    }
    Ok(())
}

/// A command API error of a call that is not a JSON command.
pub fn api_error(e: meshforge::command::CommandError) -> CliError {
    let v = serde_json::to_value(&e).unwrap_or(Value::Null);
    let out = CliError::command(v["code"].as_str().unwrap_or("internal"), e.to_string());
    match v["hint"].as_str() {
        Some(h) if !h.is_empty() => out.hint(h),
        _ => out,
    }
}

#[cfg(test)]
mod read_max_tests {
    use super::{cannot_read, read_file_max};

    #[test]
    fn refused_memory_is_not_a_bad_file() {
        let e = cannot_read("a.mfs", &std::io::ErrorKind::OutOfMemory.into());
        assert_eq!(e.code, "too_much_work");
        let e = cannot_read("a.mfs", &std::io::ErrorKind::NotFound.into());
        assert_eq!(e.code, "io");
    }

    #[test]
    fn size_limit_holds_for_devices_and_files() {
        // /dev/zero reports size 0: the bounded read must stop it.
        if std::path::Path::new("/dev/zero").exists() {
            assert!(read_file_max("/dev/zero", 1024).is_err());
        }
        let dir = std::env::temp_dir().join(format!("mf-readmax-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("f.bin");
        std::fs::write(&p, vec![7u8; 100]).unwrap();
        let ps = p.to_str().unwrap();
        assert_eq!(read_file_max(ps, 100).unwrap().len(), 100);
        assert!(read_file_max(ps, 99).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
