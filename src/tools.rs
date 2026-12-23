use crate::models::{FileStat, ToolStatus};
use serde_json::{json, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const MAX_READ_LINES: usize = 500;
const MAX_READ_CHARS: usize = 90_000;
const MAX_OUTPUT_CHARS: usize = 24_000;
const MAX_LIST_ENTRIES: usize = 350;
const MAX_SEARCH_MATCHES: usize = 60;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
    ".idea",
    ".vscode",
    "vendor",
    "Pods",
    ".gradle",
    ".turbo",
    "coverage",
];

#[derive(Debug)]
pub struct ToolOutcome {
    pub output: String,
    pub status: ToolStatus,
    pub changes: Vec<FileStat>,
    pub duration_ms: u64,
}

impl ToolOutcome {
    fn ok(output: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            output: output.into(),
            status: ToolStatus::Done,
            changes: Vec::new(),
            duration_ms,
        }
    }

    fn error(message: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            output: message.into(),
            status: ToolStatus::Error,
            changes: Vec::new(),
            duration_ms,
        }
    }
}

pub fn tool_specs() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "list_files",
                "description": "List files and folders inside the workspace. Use this first to understand the project layout. Heavy folders such as .git, node_modules and target are skipped.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Optional folder path relative to the workspace root. Defaults to the root." }
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_files",
                "description": "Search text files in the workspace for a case-insensitive substring. Returns file paths with line numbers.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Text to find." },
                        "path": { "type": "string", "description": "Optional folder path relative to the workspace root." }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a UTF-8 text file inside the workspace. Returns numbered source lines. Use start_line and end_line to read a range when the file is long.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path relative to the workspace root." },
                        "start_line": { "type": "integer", "description": "First line to return, starting at 1." },
                        "end_line": { "type": "integer", "description": "Last line to return, inclusive." }
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Create a new file or replace the entire contents of an existing file inside the workspace. Prefer edit_file for small changes to existing files. Missing parent folders are created.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path relative to the workspace root." },
                        "content": { "type": "string", "description": "Full new contents of the file." }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Replace an exact text snippet in an existing file. old_string must match the file exactly, including whitespace. Use replace_all to replace every occurrence.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path relative to the workspace root." },
                        "old_string": { "type": "string", "description": "Exact existing text to replace." },
                        "new_string": { "type": "string", "description": "Replacement text." },
                        "replace_all": { "type": "boolean", "description": "Replace all matches instead of requiring a single match." }
                    },
                    "required": ["path", "old_string", "new_string"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "delete_file",
                "description": "Delete a file inside the workspace.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path relative to the workspace root." }
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_command",
                "description": "Run a shell command in the workspace root and return its exit code and combined output. The user may be asked to approve the command. Commands time out after 120 seconds by default.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Shell command to run." },
                        "timeout_seconds": { "type": "integer", "description": "Optional timeout in seconds, from 1 to 600. Defaults to 120." }
                    },
                    "required": ["command"]
                }
            }
        }
    ])
}

pub fn title_for(name: &str, args: &Value) -> String {
    let path = args
        .get("path")
        .and_then(|value| value.as_str())
        .unwrap_or(".");
    match name {
        "list_files" => format!("Listed {path}"),
        "search_files" => {
            let query = args.get("query").and_then(|value| value.as_str()).unwrap_or("");
            format!("Searched for \"{query}\"")
        }
        "read_file" => format!("Read {path}"),
        "write_file" => format!("Wrote {path}"),
        "edit_file" => format!("Edited {path}"),
        "delete_file" => format!("Deleted {path}"),
        "run_command" => {
            let command = args.get("command").and_then(|value| value.as_str()).unwrap_or("");
            format!("Ran {}", one_line(command))
        }
        other => format!("Ran {other}"),
    }
}

pub fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > 120 {
        let mut short: String = text.chars().take(117).collect();
        short.push_str("...");
        short
    } else {
        text
    }
}

pub fn requires_approval(name: &str) -> bool {
    matches!(name, "run_command" | "delete_file")
}

pub async fn execute(
    name: &str,
    args: &Value,
    workspace: &Path,
    cancel: &CancellationToken,
) -> ToolOutcome {
    let started = Instant::now();
    let result: Result<ToolOutcome, String> = match name {
        "list_files" => list_files(args, workspace).map(|output| ToolOutcome::ok(output, 0)),
        "search_files" => search_files(args, workspace).map(|output| ToolOutcome::ok(output, 0)),
        "read_file" => read_file(args, workspace).map(|output| ToolOutcome::ok(output, 0)),
        "write_file" => write_file(args, workspace),
        "edit_file" => edit_file(args, workspace),
        "delete_file" => delete_file(args, workspace),
        "run_command" => run_command(args, workspace, cancel).await,
        other => Err(format!("Unknown tool: {other}")),
    };
    let duration_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(mut outcome) => {
            outcome.duration_ms = duration_ms;
            outcome
        }
        Err(message) => ToolOutcome::error(message, duration_ms),
    }
}

fn is_git_name(part: &std::ffi::OsStr) -> bool {
    part.to_string_lossy().eq_ignore_ascii_case(".git")
}

fn resolve_in_workspace(workspace: &Path, input: &str) -> Result<PathBuf, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("A path is required.".into());
    }
    let relative = Path::new(input);
    if relative.is_absolute() {
        return Err("Use a path relative to the workspace, not an absolute path.".into());
    }
    let workspace_canonical =
        fs::canonicalize(workspace).map_err(|error| format!("Workspace is not available: {error}"))?;
    let mut current = workspace_canonical.clone();
    for component in relative.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                if is_git_name(part) {
                    return Err("Direct changes to .git are not allowed.".into());
                }
                current.push(part);
                match fs::symlink_metadata(&current) {
                    Ok(meta) => {
                        // Refuse symlinks outright, including dangling links that
                        // `exists()` would miss and that could point outside.
                        if meta.file_type().is_symlink() {
                            return Err("Symlinks are not allowed inside the workspace.".into());
                        }
                        let canonical = fs::canonicalize(&current)
                            .map_err(|error| format!("Could not resolve path: {error}"))?;
                        if !canonical.starts_with(&workspace_canonical) {
                            return Err("That path is outside the workspace.".into());
                        }
                        let relative_canonical = canonical
                            .strip_prefix(&workspace_canonical)
                            .unwrap_or(&canonical);
                        if relative_canonical.components().any(|part| {
                            matches!(part, Component::Normal(name) if is_git_name(name))
                        }) {
                            return Err("Direct changes to .git are not allowed.".into());
                        }
                    }
                    Err(_) => {
                        // The path does not exist yet. A missing component cannot be
                        // a symlink, and write_file creates only plain folders and files.
                    }
                }
            }
            _ => return Err("That path is outside the workspace.".into()),
        }
    }
    if !current.starts_with(&workspace_canonical) {
        return Err("That path is outside the workspace.".into());
    }
    if current == workspace_canonical {
        return Err("That path points to the workspace root itself.".into());
    }
    Ok(current)
}

fn relative_display(workspace: &Path, path: &Path) -> String {
    let canonical = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    path.strip_prefix(&canonical)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn list_files(args: &Value, workspace: &Path) -> Result<String, String> {
    let requested = args.get("path").and_then(|value| value.as_str()).unwrap_or("");
    let root = if requested.trim().is_empty() || requested.trim() == "." {
        fs::canonicalize(workspace).map_err(|error| format!("Workspace is not available: {error}"))?
    } else {
        let path = resolve_in_workspace(workspace, requested)?;
        if path.is_file() {
            return Ok(relative_display(workspace, &path));
        }
        fs::canonicalize(&path).map_err(|error| format!("Could not open folder: {error}"))?
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    walk_list(&root, &root, 0, &mut entries, &mut truncated);
    entries.sort();
    if entries.is_empty() {
        return Ok("(empty folder)".into());
    }
    let mut output = entries.join("\n");
    if truncated {
        output.push_str("\n... list truncated; open a subfolder with list_files(path=...) to see more.");
    }
    Ok(output)
}

fn skip_entry(name: &str, is_dir: bool) -> bool {
    if is_dir && SKIP_DIRS.contains(&name) {
        return true;
    }
    if name.starts_with('.') {
        return !matches!(name, ".github" | ".gitignore" | ".agents" | ".editorconfig");
    }
    false
}

fn walk_list(
    dir: &Path,
    base: &Path,
    depth: usize,
    entries: &mut Vec<String>,
    truncated: &mut bool,
) {
    if depth > 6 || entries.len() >= MAX_LIST_ENTRIES {
        if entries.len() >= MAX_LIST_ENTRIES {
            *truncated = true;
        }
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = read_dir.flatten().map(|entry| entry.path()).collect();
    children.sort();
    for child in children {
        let Some(name) = child.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let is_dir = meta.is_dir();
        if skip_entry(name, is_dir) {
            continue;
        }
        if entries.len() >= MAX_LIST_ENTRIES {
            *truncated = true;
            return;
        }
        let display = child
            .strip_prefix(base)
            .unwrap_or(&child)
            .to_string_lossy()
            .replace('\\', "/");
        if is_dir {
            entries.push(format!("{display}/"));
            walk_list(&child, base, depth + 1, entries, truncated);
        } else {
            entries.push(display);
        }
    }
}

fn search_files(args: &Value, workspace: &Path) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim();
    if query.is_empty() {
        return Err("A non-empty query is required.".into());
    }
    let requested = args.get("path").and_then(|value| value.as_str()).unwrap_or("");
    let root = if requested.trim().is_empty() || requested.trim() == "." {
        fs::canonicalize(workspace).map_err(|error| format!("Workspace is not available: {error}"))?
    } else {
        let path = resolve_in_workspace(workspace, requested)?;
        if path.is_file() {
            path
        } else {
            fs::canonicalize(&path).map_err(|error| format!("Could not open folder: {error}"))?
        }
    };
    let workspace_root = fs::canonicalize(workspace).map_err(|error| format!("Workspace is not available: {error}"))?;
    let needle = query.to_lowercase();
    let mut matches = Vec::new();
    let mut scanned = 0usize;
    search_walk(&root, &workspace_root, &needle, &mut matches, &mut scanned);
    if matches.is_empty() {
        return Ok(format!("No matches for \"{query}\"."));
    }
    let mut output = matches.join("\n");
    if matches.len() >= MAX_SEARCH_MATCHES {
        output.push_str("\n... more matches may exist; narrow the search.");
    }
    Ok(output)
}

fn search_walk(dir: &Path, workspace: &Path, needle: &str, matches: &mut Vec<String>, scanned: &mut usize) {
    if matches.len() >= MAX_SEARCH_MATCHES || *scanned > 2500 {
        return;
    }
    if dir.is_file() {
        search_file(dir, workspace, needle, matches, scanned);
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = read_dir.flatten().map(|entry| entry.path()).collect();
    children.sort();
    for child in children {
        if matches.len() >= MAX_SEARCH_MATCHES || *scanned > 2500 {
            return;
        }
        let Some(name) = child.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let is_dir = meta.is_dir();
        if skip_entry(name, is_dir) {
            continue;
        }
        if is_dir {
            search_walk(&child, workspace, needle, matches, scanned);
        } else {
            search_file(&child, workspace, needle, matches, scanned);
        }
    }
}

fn search_file(path: &Path, workspace: &Path, needle: &str, matches: &mut Vec<String>, scanned: &mut usize) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if metadata.len() > 400_000 {
        return;
    }
    *scanned += 1;
    let Ok(bytes) = fs::read(path) else {
        return;
    };
    if bytes.iter().take(2048).any(|byte| *byte == 0) {
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let display = relative_display(workspace, path);
    for (index, line) in text.lines().enumerate() {
        if line.to_lowercase().contains(needle) {
            let trimmed: String = line.trim().chars().take(220).collect();
            matches.push(format!("{display}:{}: {trimmed}", index + 1));
            if matches.len() >= MAX_SEARCH_MATCHES {
                return;
            }
        }
    }
}

fn read_file(args: &Value, workspace: &Path) -> Result<String, String> {
    let path_arg = args
        .get("path")
        .and_then(|value| value.as_str())
        .ok_or("path is required")?;
    let path = resolve_in_workspace(workspace, path_arg)?;
    let metadata = fs::metadata(&path).map_err(|_| format!("File not found: {path_arg}"))?;
    if metadata.is_dir() {
        return Err(format!("{path_arg} is a folder, not a file."));
    }
    if metadata.len() > 2_000_000 {
        return Err("That file is larger than 2 MB. Use search_files or read a narrower file.".into());
    }
    let bytes = fs::read(&path).map_err(|error| format!("Could not read {path_arg}: {error}"))?;
    if bytes.iter().take(4096).any(|byte| *byte == 0) {
        return Err(format!("{path_arg} looks like a binary file."));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len().max(1);
    let start = args
        .get("start_line")
        .and_then(|value| value.as_u64())
        .map(|value| value.max(1) as usize)
        .unwrap_or(1);
    if start > total {
        return Err(format!("start_line {start} is past the end of the file ({total} lines)."));
    }
    let requested_end = args
        .get("end_line")
        .and_then(|value| value.as_u64())
        .map(|value| value as usize)
        .unwrap_or(total)
        .min(total);
    let end = requested_end.max(start).min(start + MAX_READ_LINES - 1);
    let mut output = String::new();
    let mut chars = 0usize;
    let mut last = start;
    for (index, line) in lines.iter().enumerate().skip(start - 1).take(end - start + 1) {
        let rendered = format!("{:>5}  {}\n", index + 1, line);
        if chars + rendered.len() > MAX_READ_CHARS {
            break;
        }
        chars += rendered.len();
        output.push_str(&rendered);
        last = index + 1;
    }
    if last < total {
        output.push_str(&format!(
            "\n[Showing lines {start}-{last} of {total}. Call read_file with start_line to read more.]\n"
        ));
    }
    Ok(output)
}

fn write_file(args: &Value, workspace: &Path) -> Result<ToolOutcome, String> {
    let path_arg = args
        .get("path")
        .and_then(|value| value.as_str())
        .ok_or("path is required")?;
    let content = args
        .get("content")
        .and_then(|value| value.as_str())
        .ok_or("content is required")?;
    let path = resolve_in_workspace(workspace, path_arg)?;
    if path.is_dir() {
        return Err(format!("{path_arg} is a folder, not a file."));
    }
    let relative = relative_display(workspace, &path);
    let existed = path.exists();
    let before = if existed { fs::read(&path).ok() } else { None };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("Could not create parent folder: {error}"))?;
    }
    fs::write(&path, content.as_bytes()).map_err(|error| format!("Could not write {relative}: {error}"))?;
    let (additions, deletions) = diff_line_stats(before.as_deref(), content.as_bytes());
    let verb = if existed { "Updated" } else { "Created" };
    Ok(ToolOutcome {
        output: format!("{verb} {relative} (+{additions} -{deletions})."),
        status: ToolStatus::Done,
        changes: vec![FileStat {
            path: relative,
            additions,
            deletions,
        }],
        duration_ms: 0,
    })
}

fn edit_file(args: &Value, workspace: &Path) -> Result<ToolOutcome, String> {
    let path_arg = args
        .get("path")
        .and_then(|value| value.as_str())
        .ok_or("path is required")?;
    let old_string = args
        .get("old_string")
        .and_then(|value| value.as_str())
        .ok_or("old_string is required")?;
    let new_string = args
        .get("new_string")
        .and_then(|value| value.as_str())
        .ok_or("new_string is required")?;
    if old_string.is_empty() {
        return Err("old_string must not be empty. Use write_file to create or replace a whole file.".into());
    }
    let replace_all = args
        .get("replace_all")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let path = resolve_in_workspace(workspace, path_arg)?;
    let bytes = fs::read(&path).map_err(|_| format!("File not found: {path_arg}"))?;
    if bytes.iter().take(4096).any(|byte| *byte == 0) {
        return Err(format!("{path_arg} looks like a binary file."));
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    let occurrences = text.matches(old_string).count();
    if occurrences == 0 {
        return Err(format!(
            "old_string was not found in {path_arg}. Read the file again and copy the exact text, including whitespace."
        ));
    }
    if occurrences > 1 && !replace_all {
        return Err(format!(
            "old_string appears {occurrences} times in {path_arg}. Add surrounding lines to make it unique, or set replace_all to true."
        ));
    }
    let updated = if replace_all {
        text.replace(old_string, new_string)
    } else {
        text.replacen(old_string, new_string, 1)
    };
    fs::write(&path, updated.as_bytes()).map_err(|error| format!("Could not write {path_arg}: {error}"))?;
    let relative = relative_display(workspace, &path);
    let (additions, deletions) = diff_line_stats(Some(bytes.as_slice()), updated.as_bytes());
    Ok(ToolOutcome {
        output: format!("Updated {relative} (+{additions} -{deletions})."),
        status: ToolStatus::Done,
        changes: vec![FileStat {
            path: relative,
            additions,
            deletions,
        }],
        duration_ms: 0,
    })
}

fn delete_file(args: &Value, workspace: &Path) -> Result<ToolOutcome, String> {
    let path_arg = args
        .get("path")
        .and_then(|value| value.as_str())
        .ok_or("path is required")?;
    let path = resolve_in_workspace(workspace, path_arg)?;
    let metadata = fs::metadata(&path).map_err(|_| format!("File not found: {path_arg}"))?;
    if metadata.is_dir() {
        return Err("delete_file removes files only, not folders.".into());
    }
    let relative = relative_display(workspace, &path);
    let before = fs::read(&path).ok();
    fs::remove_file(&path).map_err(|error| format!("Could not delete {relative}: {error}"))?;
    let (_, deletions) = diff_line_stats(before.as_deref(), b"");
    Ok(ToolOutcome {
        output: format!("Deleted {relative} (-{deletions})."),
        status: ToolStatus::Done,
        changes: vec![FileStat {
            path: relative,
            additions: 0,
            deletions,
        }],
        duration_ms: 0,
    })
}

const MAX_CAPTURE_BYTES: usize = 128 * 1024;

async fn read_capped<R>(mut reader: R, limit: usize) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut kept: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if kept.len() < limit {
                    let take = (limit - kept.len()).min(n);
                    kept.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
        }
    }
    if truncated {
        kept.extend_from_slice(b"\n... [output truncated] ...\n");
    }
    kept
}

fn kill_process_group(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    #[cfg(unix)]
    {
        // The child leads its own process group (pgid == pid), so a negative pid
        // reaches every process it started, including backgrounded grandchildren.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

async fn run_command(args: &Value, workspace: &Path, cancel: &CancellationToken) -> Result<ToolOutcome, String> {
    let command = args
        .get("command")
        .and_then(|value| value.as_str())
        .ok_or("command is required")?
        .trim();
    if command.is_empty() {
        return Err("command must not be empty.".into());
    }
    let timeout_secs = args
        .get("timeout_seconds")
        .and_then(|value| value.as_u64())
        .unwrap_or(120)
        .clamp(1, 600);
    let shell = if cfg!(windows) { "cmd" } else { "sh" };
    let flag = if cfg!(windows) { "/C" } else { "-c" };
    let mut process = Command::new(shell);
    process
        .arg(flag)
        .arg(command)
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    process.process_group(0);
    let mut child = process
        .spawn()
        .map_err(|error| format!("Could not start command: {error}"))?;
    let pid = child.id();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        match stdout_pipe {
            Some(pipe) => read_capped(pipe, MAX_CAPTURE_BYTES).await,
            None => Vec::new(),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr_pipe {
            Some(pipe) => read_capped(pipe, MAX_CAPTURE_BYTES).await,
            None => Vec::new(),
        }
    });

    enum Finish {
        Exited(std::io::Result<std::process::ExitStatus>),
        TimedOut,
        Cancelled,
    }
    let deadline = tokio::time::sleep(Duration::from_secs(timeout_secs));
    tokio::pin!(deadline);
    let finish = tokio::select! {
        _ = cancel.cancelled() => Finish::Cancelled,
        _ = &mut deadline => Finish::TimedOut,
        status = child.wait() => Finish::Exited(status),
    };
    if !matches!(finish, Finish::Exited(_)) {
        kill_process_group(pid);
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    let collect = |mut task: tokio::task::JoinHandle<Vec<u8>>| async move {
        match tokio::time::timeout(Duration::from_secs(2), &mut task).await {
            Ok(Ok(bytes)) => bytes,
            _ => {
                task.abort();
                Vec::new()
            }
        }
    };
    let stdout_bytes = collect(stdout_task).await;
    let stderr_bytes = collect(stderr_task).await;

    match finish {
        Finish::Cancelled => Err("The command was stopped.".into()),
        Finish::TimedOut => Err(format!(
            "Command timed out after {timeout_secs} seconds. Start long-running servers in the background or use a shorter command."
        )),
        Finish::Exited(Err(error)) => Err(format!("Could not run command: {error}")),
        Finish::Exited(Ok(status)) => {
            let code = status.code().unwrap_or(-1);
            let stdout = String::from_utf8_lossy(&stdout_bytes);
            let stderr = String::from_utf8_lossy(&stderr_bytes);
            let mut body = String::new();
            if !stdout.trim().is_empty() {
                body.push_str(&stdout);
            }
            if !stderr.trim().is_empty() {
                if !body.is_empty() && !body.ends_with('\n') {
                    body.push('\n');
                }
                body.push_str(&stderr);
            }
            let body = truncate_middle(body.trim_end(), MAX_OUTPUT_CHARS);
            let status = if code == 0 { ToolStatus::Done } else { ToolStatus::Error };
            Ok(ToolOutcome {
                output: format!("exit code: {code}\n{body}"),
                status,
                changes: Vec::new(),
                duration_ms: 0,
            })
        }
    }
}

pub fn truncate_middle(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    let head_count = max_chars * 3 / 4;
    let tail_count = max_chars.saturating_sub(head_count);
    let head: String = text.chars().take(head_count).collect();
    let tail: String = text.chars().skip(char_count - tail_count).collect();
    format!("{head}\n... [output truncated] ...\n{tail}")
}

/// A small LCS-based line diff, used only for +additions/-deletions stats.
pub fn diff_line_stats(before: Option<&[u8]>, after: &[u8]) -> (u32, u32) {
    let old = before
        .map(|bytes| String::from_utf8_lossy(bytes).to_string())
        .unwrap_or_default();
    let new = String::from_utf8_lossy(after).to_string();
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    if old_lines.len() * new_lines.len() > 4_000_000 {
        let additions = new_lines.len().saturating_sub(old_lines.len()) as u32;
        let deletions = old_lines.len().saturating_sub(new_lines.len()) as u32;
        return (additions, deletions);
    }
    // Trim common prefix and suffix to keep the table small.
    let mut prefix = 0usize;
    while prefix < old_lines.len() && prefix < new_lines.len() && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let a = &old_lines[prefix..old_lines.len() - suffix];
    let b = &new_lines[prefix..new_lines.len() - suffix];
    if a.is_empty() {
        return (b.len() as u32, 0);
    }
    if b.is_empty() {
        return (0, a.len() as u32);
    }
    let mut previous = vec![0u32; b.len() + 1];
    let mut current = vec![0u32; b.len() + 1];
    for line_a in a {
        for (index, line_b) in b.iter().enumerate() {
            current[index + 1] = if line_a == line_b {
                previous[index] + 1
            } else {
                previous[index + 1].max(current[index])
            };
        }
        std::mem::swap(&mut previous, &mut current);
        current.fill(0);
    }
    let common = previous[b.len()] as usize;
    ((b.len() - common) as u32, (a.len() - common) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("opencodex-test-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_rejects_escapes() {
        let workspace = temp_workspace("resolve");
        assert!(resolve_in_workspace(&workspace, "../outside.txt").is_err());
        assert!(resolve_in_workspace(&workspace, "/etc/passwd").is_err());
        assert!(resolve_in_workspace(&workspace, "src/main.rs").is_ok());
        assert!(resolve_in_workspace(&workspace, ".git/config").is_err());
        let _ = fs::remove_dir_all(workspace);
    }

    #[test]
    fn resolve_rejects_git_name_in_any_case() {
        let workspace = temp_workspace("git-case");
        assert!(resolve_in_workspace(&workspace, ".git/config").is_err());
        assert!(resolve_in_workspace(&workspace, ".GIT/config").is_err());
        assert!(resolve_in_workspace(&workspace, "sub/.Git/HEAD").is_err());
        let _ = fs::remove_dir_all(workspace);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rejects_symlink_escape() {
        let workspace = temp_workspace("symlink");
        let outside = temp_workspace("symlink-outside");
        fs::write(outside.join("secret.txt"), "TOP SECRET OUTSIDE DATA\n").unwrap();
        std::os::unix::fs::symlink(&outside, workspace.join("link")).unwrap();
        assert!(resolve_in_workspace(&workspace, "link/secret.txt").is_err());
        let dangling = workspace.join("dangle");
        std::os::unix::fs::symlink(outside.join("pwned.txt"), &dangling).unwrap();
        assert!(resolve_in_workspace(&workspace, "dangle").is_err());
        let write_args = json!({"path":"dangle","content":"escaped"});
        assert!(write_file(&write_args, &workspace).is_err());
        assert!(!outside.join("pwned.txt").exists());
        let listed = list_files(&json!({}), &workspace).unwrap();
        assert!(!listed.contains("link"));
        let searched = search_files(&json!({"query":"TOP SECRET"}), &workspace).unwrap();
        assert!(searched.starts_with("No matches"), "unexpected search result: {searched}");
        let _ = fs::remove_dir_all(workspace);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn edit_file_replaces_unique_snippet() {
        let workspace = temp_workspace("edit");
        fs::write(workspace.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        let args = json!({"path":"a.txt","old_string":"two","new_string":"TWO"});
        let outcome = edit_file(&args, &workspace).unwrap();
        assert_eq!(outcome.status, ToolStatus::Done);
        assert_eq!(fs::read_to_string(workspace.join("a.txt")).unwrap(), "one\nTWO\nthree\n");
        let duplicate = json!({"path":"a.txt","old_string":"e","new_string":"E"});
        assert!(edit_file(&duplicate, &workspace).is_err());
        let _ = fs::remove_dir_all(workspace);
    }

    #[test]
    fn line_diff_stats_counts_changes() {
        assert_eq!(diff_line_stats(Some(b"a\nb\n"), b"a\nc\nb\n"), (1, 0));
        assert_eq!(diff_line_stats(Some(b"a\nb\nc\n"), b"a\nc\n"), (0, 1));
        assert_eq!(diff_line_stats(None, b"x\ny\n"), (2, 0));
    }
}
