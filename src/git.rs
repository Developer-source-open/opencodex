use crate::models::GitSummary;
use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct DiffLine {
    pub kind: String,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffHunk {
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    pub untracked: bool,
    pub truncated: bool,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffResult {
    pub scope: String,
    pub is_repo: bool,
    pub files: Vec<DiffFile>,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitResult {
    pub hash: String,
    pub output: String,
}

fn git(dir: &Path, args: &[&str]) -> Result<(bool, String), String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .arg("-c")
        .arg("core.quotepath=false")
        .args(args)
        .output()
        .map_err(|error| format!("Could not run git: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let mut combined = stdout;
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr);
    }
    Ok((output.status.success(), combined))
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<String, String> {
    let (success, text) = git(dir, args)?;
    if success {
        Ok(text)
    } else {
        Err(text.trim().to_string())
    }
}

pub fn repo_root(project_path: &Path) -> Option<PathBuf> {
    let (success, text) = git(project_path, &["rev-parse", "--show-toplevel"]).ok()?;
    if !success {
        return None;
    }
    let root = text.trim();
    if root.is_empty() {
        None
    } else {
        Some(PathBuf::from(root))
    }
}

pub fn branch_name(root: &Path) -> Option<String> {
    if let Ok(text) = git_ok(root, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        let branch = text.trim();
        if !branch.is_empty() && branch != "HEAD" {
            return Some(branch.to_string());
        }
    }
    git_ok(root, &["rev-parse", "--short", "HEAD"])
        .ok()
        .map(|hash| hash.trim().to_string())
        .filter(|hash| !hash.is_empty())
}

pub fn summary(project_path: &Path) -> GitSummary {
    let Some(root) = repo_root(project_path) else {
        return GitSummary {
            is_repo: false,
            branch: None,
            additions: 0,
            deletions: 0,
            files_changed: 0,
        };
    };
    let branch = branch_name(&root);
    match diff(project_path, "unstaged") {
        Ok(result) => GitSummary {
            is_repo: true,
            branch,
            additions: result.additions,
            deletions: result.deletions,
            files_changed: result.files.len() as u32,
        },
        Err(_) => GitSummary {
            is_repo: true,
            branch,
            additions: 0,
            deletions: 0,
            files_changed: 0,
        },
    }
}

pub fn diff(project_path: &Path, scope: &str) -> Result<DiffResult, String> {
    if repo_root(project_path).is_none() {
        return Ok(DiffResult {
            scope: scope.to_string(),
            is_repo: false,
            files: Vec::new(),
            additions: 0,
            deletions: 0,
        });
    };
    // Run every Git command from inside the project folder and limit it with
    // `-- .` / `--relative`, so a project nested in a larger repository only
    // sees and touches its own files.
    let project = fs::canonicalize(project_path)
        .map_err(|error| format!("Project folder is not available: {error}"))?;
    let staged = match scope {
        "unstaged" => false,
        "staged" => true,
        other => return Err(format!("Unknown diff scope: {other}")),
    };
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--relative", "--unified=3"];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", "."]);
    let (success, raw) = git(&project, &args)?;
    if !success {
        return Err(raw.trim().to_string());
    }
    let mut files = parse_unified_diff(&raw);
    if !staged {
        let untracked = git_ok(&project, &["ls-files", "--others", "--exclude-standard", "-z", "--", "."])?;
        let mut paths: Vec<String> = untracked
            .split('\0')
            .filter(|path| !path.trim().is_empty())
            .map(|path| path.to_string())
            .collect();
        paths.sort();
        for path in paths {
            if let Some(file) = synthetic_untracked_file(&project, &path) {
                files.push(file);
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    let additions: u32 = files.iter().map(|file| file.additions).sum();
    let deletions: u32 = files.iter().map(|file| file.deletions).sum();
    Ok(DiffResult {
        scope: scope.to_string(),
        is_repo: true,
        files,
        additions,
        deletions,
    })
}

fn synthetic_untracked_file(root: &Path, relative: &str) -> Option<DiffFile> {
    let path = safe_join(root, relative)?;
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let binary = bytes.iter().take(2048).any(|byte| *byte == 0);
    if binary {
        return Some(DiffFile {
            path: relative.to_string(),
            old_path: None,
            status: "added".into(),
            additions: 0,
            deletions: 0,
            binary: true,
            untracked: true,
            truncated: false,
            hunks: Vec::new(),
        });
    }
    let text = String::from_utf8_lossy(&bytes);
    let all_lines: Vec<&str> = text.lines().collect();
    let limit = 2000usize;
    let truncated = all_lines.len() > limit;
    let lines: Vec<DiffLine> = all_lines
        .iter()
        .take(limit)
        .enumerate()
        .map(|(index, text)| DiffLine {
            kind: "add".into(),
            old_no: None,
            new_no: Some((index + 1) as u32),
            text: text.to_string(),
        })
        .collect();
    let total = all_lines.len() as u32;
    let hunks = if lines.is_empty() {
        Vec::new()
    } else {
        vec![DiffHunk {
            header: format!("@@ -0,0 +1,{total} @@"),
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: total,
            lines,
        }]
    };
    Some(DiffFile {
        path: relative.to_string(),
        old_path: None,
        status: "added".into(),
        additions: total,
        deletions: 0,
        binary: false,
        untracked: true,
        truncated,
        hunks,
    })
}

fn clean_path(raw: &str) -> String {
    let raw = raw.trim();
    let raw = raw.trim_matches('"');
    raw.strip_prefix("a/")
        .or_else(|| raw.strip_prefix("b/"))
        .unwrap_or(raw)
        .to_string()
}

pub fn parse_unified_diff(text: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut current: Option<DiffFile> = None;
    let mut in_hunk = false;
    let mut old_no = 0u32;
    let mut new_no = 0u32;
    let mut rename_from: Option<String> = None;
    let mut rename_to: Option<String> = None;
    let mut saw_old = false;
    let mut saw_new = false;
    let mut old_is_null = false;
    let mut new_is_null = false;
    let mut pending_old: Option<String> = None;
    let mut pending_new: Option<String> = None;

    let mut raw_lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        raw_lines.pop();
    }
    for raw_line in raw_lines {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(mut file) = current.take() {
                finalize_file(&mut file, &rename_from, &rename_to, old_is_null, new_is_null, &pending_old, &pending_new);
                files.push(file);
            }
            current = Some(DiffFile {
                path: String::new(),
                old_path: None,
                status: "modified".into(),
                additions: 0,
                deletions: 0,
                binary: false,
                untracked: false,
                truncated: false,
                hunks: Vec::new(),
            });
            in_hunk = false;
            rename_from = None;
            rename_to = None;
            saw_old = false;
            saw_new = false;
            old_is_null = false;
            new_is_null = false;
            pending_old = None;
            pending_new = None;
            // Best-effort fallback for paths when ---/+++ lines are absent.
            if let Some((left, right)) = split_diff_git_paths(rest) {
                pending_old = Some(left);
                pending_new = Some(right);
            }
            continue;
        }
        let Some(file) = current.as_mut() else {
            continue;
        };
        if line.starts_with("@@ ") {
            in_hunk = true;
            if let Some((old_start, old_lines, new_start, new_lines)) = parse_hunk_header(line) {
                old_no = old_start;
                new_no = new_start;
                file.hunks.push(DiffHunk {
                    header: line.to_string(),
                    old_start,
                    old_lines,
                    new_start,
                    new_lines,
                    lines: Vec::new(),
                });
            }
            continue;
        }
        if in_hunk {
            if line.starts_with('\\') {
                continue;
            }
            let hunk = match file.hunks.last_mut() {
                Some(hunk) => hunk,
                None => continue,
            };
            let first = line.chars().next();
            match first {
                Some('+') => {
                    hunk.lines.push(DiffLine {
                        kind: "add".into(),
                        old_no: None,
                        new_no: Some(new_no),
                        text: line[1..].to_string(),
                    });
                    new_no += 1;
                    file.additions += 1;
                }
                Some('-') => {
                    hunk.lines.push(DiffLine {
                        kind: "del".into(),
                        old_no: Some(old_no),
                        new_no: None,
                        text: line[1..].to_string(),
                    });
                    old_no += 1;
                    file.deletions += 1;
                }
                Some(' ') => {
                    hunk.lines.push(DiffLine {
                        kind: "context".into(),
                        old_no: Some(old_no),
                        new_no: Some(new_no),
                        text: line[1..].to_string(),
                    });
                    old_no += 1;
                    new_no += 1;
                }
                None => {
                    hunk.lines.push(DiffLine {
                        kind: "context".into(),
                        old_no: Some(old_no),
                        new_no: Some(new_no),
                        text: String::new(),
                    });
                    old_no += 1;
                    new_no += 1;
                }
                _ => {}
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("--- ") {
            saw_old = true;
            if path.trim() == "/dev/null" {
                old_is_null = true;
            } else {
                pending_old = Some(clean_path(path));
            }
        } else if let Some(path) = line.strip_prefix("+++ ") {
            saw_new = true;
            if path.trim() == "/dev/null" {
                new_is_null = true;
            } else {
                pending_new = Some(clean_path(path));
            }
        } else if let Some(path) = line.strip_prefix("rename from ") {
            rename_from = Some(path.trim().to_string());
        } else if let Some(path) = line.strip_prefix("rename to ") {
            rename_to = Some(path.trim().to_string());
        } else if line.starts_with("new file mode") {
            file.status = "added".into();
        } else if line.starts_with("deleted file mode") {
            file.status = "deleted".into();
        } else if line.starts_with("Binary files ") && line.ends_with(" differ") {
            file.binary = true;
        }
        let _ = (saw_old, saw_new);
    }
    if let Some(mut file) = current.take() {
        finalize_file(&mut file, &rename_from, &rename_to, old_is_null, new_is_null, &pending_old, &pending_new);
        files.push(file);
    }
    files
}

fn finalize_file(
    file: &mut DiffFile,
    rename_from: &Option<String>,
    rename_to: &Option<String>,
    old_is_null: bool,
    new_is_null: bool,
    pending_old: &Option<String>,
    pending_new: &Option<String>,
) {
    let old = pending_old.clone();
    let new = pending_new.clone();
    if old_is_null && !new_is_null {
        file.status = "added".into();
    } else if new_is_null && !old_is_null {
        file.status = "deleted".into();
    }
    if rename_from.is_some() || rename_to.is_some() {
        file.status = "renamed".into();
    }
    let path = if new_is_null {
        old.clone().or_else(|| new.clone()).unwrap_or_default()
    } else {
        new.clone().or_else(|| old.clone()).unwrap_or_default()
    };
    file.path = path;
    if file.status == "renamed" || (old.is_some() && new.is_some() && old != new) {
        if let Some(old) = old {
            if Some(&old) != rename_to.as_ref() && old != file.path {
                file.old_path = Some(old);
            }
        }
    }
    if let Some(from) = rename_from {
        if from != &file.path {
            file.old_path = Some(from.clone());
        }
    }
    if file.old_path.as_deref() == Some(file.path.as_str()) {
        file.old_path = None;
    }
}

fn split_diff_git_paths(rest: &str) -> Option<(String, String)> {
    // Standard: a/<old> b/<new>. Find " b/" separated by a space.
    let marker = " b/";
    if let Some(index) = rest.rfind(marker) {
        let left = &rest[..index];
        let right = &rest[index + 1..];
        let left = left.strip_prefix("a/").unwrap_or(left);
        let right = right.strip_prefix("b/").unwrap_or(right);
        return Some((left.to_string(), right.to_string()));
    }
    None
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let end = rest.find(" @@")?;
    let numbers = &rest[..end];
    let mut parts = numbers.split(' ');
    let old_part = parts.next()?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let (old_start, old_lines) = parse_range(old_part)?;
    let (new_start, new_lines) = parse_range(new_part)?;
    Some((old_start, old_lines, new_start, new_lines))
}

fn parse_range(part: &str) -> Option<(u32, u32)> {
    if let Some((start, count)) = part.split_once(',') {
        Some((start.parse().ok()?, count.parse().ok()?))
    } else {
        Some((part.parse().ok()?, 1))
    }
}

fn safe_join(root: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    if path.is_absolute() {
        return None;
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            return None;
        }
    }
    let root_canonical = fs::canonicalize(root).ok()?;
    let joined = root_canonical.join(path);
    let canonical = fs::canonicalize(&joined).ok()?;
    if canonical.starts_with(&root_canonical) {
        Some(canonical)
    } else {
        None
    }
}

/// Returns the canonical project folder after confirming it is inside a Git repo.
fn require_repo(project_path: &Path) -> Result<PathBuf, String> {
    if repo_root(project_path).is_none() {
        return Err("This project is not a Git repository.".to_string());
    }
    fs::canonicalize(project_path)
        .map_err(|error| format!("Project folder is not available: {error}"))
}

pub fn stage(project_path: &Path, files: Option<Vec<String>>) -> Result<String, String> {
    let project = require_repo(project_path)?;
    match files {
        None => {
            let (success, text) = git(&project, &["add", "-A", "--", "."])?;
            if success {
                Ok("Staged all changes.".into())
            } else {
                Err(text.trim().to_string())
            }
        }
        Some(files) => {
            if files.is_empty() {
                return Ok(String::new());
            }
            for file in &files {
                ensure_relative_spec(file)?;
            }
            let mut args: Vec<&str> = vec!["add", "-A", "--"];
            for file in &files {
                args.push(file);
            }
            let (success, text) = git(&project, &args)?;
            if success {
                Ok(format!("Staged {} file(s).", files.len()))
            } else {
                Err(text.trim().to_string())
            }
        }
    }
}

pub fn unstage(project_path: &Path, files: Option<Vec<String>>) -> Result<String, String> {
    let project = require_repo(project_path)?;
    let has_head = git(&project, &["rev-parse", "--verify", "HEAD"]).map(|(ok, _)| ok).unwrap_or(false);
    match files {
        None => {
            let (success, text) = if has_head {
                git(&project, &["restore", "--staged", "--", "."])?
            } else {
                git(&project, &["rm", "--cached", "-r", "-q", "--ignore-unmatch", "--", "."])?
            };
            if success {
                Ok("Unstaged all changes.".into())
            } else {
                Err(text.trim().to_string())
            }
        }
        Some(files) => {
            if files.is_empty() {
                return Ok(String::new());
            }
            for file in &files {
                ensure_relative_spec(file)?;
            }
            let mut args: Vec<&str> = if has_head {
                vec!["restore", "--staged", "--"]
            } else {
                vec!["rm", "--cached", "-q", "--ignore-unmatch", "--"]
            };
            for file in &files {
                args.push(file);
            }
            let (success, text) = git(&project, &args)?;
            if success {
                Ok(format!("Unstaged {} file(s).", files.len()))
            } else {
                Err(text.trim().to_string())
            }
        }
    }
}

pub fn revert_file(project_path: &Path, file: &str) -> Result<String, String> {
    let project = require_repo(project_path)?;
    ensure_relative_spec(file)?;
    let untracked = git_ok(&project, &["ls-files", "--others", "--exclude-standard", "-z", "--", "."])?
        .split('\0')
        .any(|path| path == file);
    if untracked {
        let target = safe_join(&project, file).ok_or_else(|| "Invalid path.".to_string())?;
        fs::remove_file(&target).map_err(|error| format!("Could not delete {file}: {error}"))?;
        return Ok(format!("Deleted untracked file {file}."));
    }
    let (success, text) = git(&project, &["restore", "--worktree", "--", file])?;
    if success {
        return Ok(format!("Reverted changes in {file}."));
    }
    let (success, fallback) = git(&project, &["checkout", "--", file])?;
    if success {
        Ok(format!("Reverted changes in {file}."))
    } else {
        Err(if fallback.trim().is_empty() { text.trim().to_string() } else { fallback.trim().to_string() })
    }
}

pub fn commit(project_path: &Path, message: &str, stage_all: bool) -> Result<CommitResult, String> {
    let project = require_repo(project_path)?;
    let message = message.trim();
    if message.is_empty() {
        return Err("Write a commit message first.".into());
    }
    if stage_all {
        let (success, text) = git(&project, &["add", "-A", "--", "."])?;
        if !success {
            return Err(text.trim().to_string());
        }
    }
    let (no_changes, _) = git(&project, &["diff", "--cached", "--quiet", "--", "."])?;
    if no_changes {
        return Err("Nothing is staged. Stage changes or choose to stage all before committing.".into());
    }
    let (success, text) = git(&project, &["commit", "-m", message, "--", "."])?;
    if !success {
        return Err(text.trim().to_string());
    }
    let hash = git_ok(&project, &["rev-parse", "--short", "HEAD"])
        .map(|hash| hash.trim().to_string())
        .unwrap_or_default();
    Ok(CommitResult {
        hash,
        output: text.trim().to_string(),
    })
}

pub fn init(project_path: &Path) -> Result<String, String> {
    let (success, text) = git(project_path, &["init"])?;
    if success {
        Ok(text.trim().to_string())
    } else {
        Err(text.trim().to_string())
    }
}

fn ensure_relative_spec(file: &str) -> Result<(), String> {
    let path = Path::new(file);
    if file.trim().is_empty() || path.is_absolute() || file.contains('\0') {
        return Err("Invalid file path.".into());
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
            return Err("Invalid file path.".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,4 @@ fn main()\n line one\n-old line\n+new line\n+extra line\n line three\n";

    #[test]
    fn parses_modified_file() {
        let files = parse_unified_diff(SAMPLE);
        assert_eq!(files.len(), 1);
        let file = &files[0];
        assert_eq!(file.path, "src/a.rs");
        assert_eq!(file.status, "modified");
        assert_eq!((file.additions, file.deletions), (2, 1));
        assert_eq!(file.hunks.len(), 1);
        let hunk = &file.hunks[0];
        assert_eq!((hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines), (1, 3, 1, 4));
        let kinds: Vec<&str> = hunk.lines.iter().map(|line| line.kind.as_str()).collect();
        assert_eq!(kinds, vec!["context", "del", "add", "add", "context"]);
        assert_eq!(hunk.lines[1].old_no, Some(2));
        assert_eq!(hunk.lines[1].new_no, None);
        assert_eq!(hunk.lines[2].new_no, Some(2));
        assert_eq!(hunk.lines[4].old_no, Some(3));
        assert_eq!(hunk.lines[4].new_no, Some(4));
    }

    #[test]
    fn parses_added_deleted_and_rename() {
        let added = "diff --git a/new.txt b/new.txt\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n";
        let files = parse_unified_diff(added);
        assert_eq!(files[0].path, "new.txt");
        assert_eq!(files[0].status, "added");
        assert_eq!(files[0].additions, 2);

        let deleted = "diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n";
        let files = parse_unified_diff(deleted);
        assert_eq!(files[0].path, "gone.txt");
        assert_eq!(files[0].status, "deleted");
        assert_eq!(files[0].deletions, 1);

        let renamed = "diff --git a/old name.txt b/new name.txt\nsimilarity index 100%\nrename from old name.txt\nrename to new name.txt\n";
        let files = parse_unified_diff(renamed);
        assert_eq!(files[0].path, "new name.txt");
        assert_eq!(files[0].status, "renamed");
        assert_eq!(files[0].old_path.as_deref(), Some("old name.txt"));
    }

    #[test]
    fn parses_binary_marker() {
        let binary = "diff --git a/img.png b/img.png\nindex 111..222 100644\nBinary files a/img.png and b/img.png differ\n";
        let files = parse_unified_diff(binary);
        assert!(files[0].binary);
        assert_eq!(files[0].path, "img.png");
    }

    #[test]
    fn scopes_changes_to_nested_project_folder() {
        let base = std::env::temp_dir().join(format!("opencodex-git-scope-{}", uuid::Uuid::new_v4()));
        let repo = base.join("repo");
        let project = repo.join("pkg");
        fs::create_dir_all(&project).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&repo, &["init", "-q"]);
        run(&repo, &["config", "user.email", "test@example.com"]);
        run(&repo, &["config", "user.name", "Test"]);
        fs::write(repo.join("root.txt"), "root\n").unwrap();
        fs::write(project.join("app.txt"), "one\n").unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "init"]);

        fs::write(repo.join("root.txt"), "root changed\n").unwrap();
        fs::write(project.join("app.txt"), "two\n").unwrap();
        let result = diff(&project, "unstaged").unwrap();
        let paths: Vec<&str> = result.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, vec!["app.txt"]);

        stage(&project, None).unwrap();
        let staged = git_ok(&repo, &["diff", "--cached", "--name-only"]).unwrap();
        assert_eq!(staged.trim(), "pkg/app.txt");

        commit(&project, "Update app", false).unwrap();
        let committed = git_ok(&repo, &["show", "--name-only", "--pretty=format:", "HEAD"]).unwrap();
        assert_eq!(committed.trim(), "pkg/app.txt");
        let remaining = git_ok(&repo, &["diff", "--name-only"]).unwrap();
        assert_eq!(remaining.trim(), "root.txt");
        let _ = fs::remove_dir_all(&base);
    }
}
