//! Atomic `0600` session persistence and `0755` executable `.sh` scratch file management.
//!
//! Hard-bounded (max 32 sessions, max 32 scratch scripts, automatic >24h stale sweep).
use crate::graph::GraphState;
use crate::protocol::{InteractiveStepSpec, NodeScope, RunResult, ScratchInfo, SessionMode};
use crate::quoting::sanitize_slug;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MAX_UNDO: usize = 64;
pub const MAX_SUBGRID_DEPTH: usize = 8;
pub const MAX_SESSIONS: usize = 32;
pub const MAX_SCRATCH_FILES: usize = 32;
const STALE_AGE: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubGridFrame {
    pub parent_graph: GraphState,
    #[serde(default)]
    pub parent_undo: Vec<GraphState>,
    #[serde(default)]
    pub parent_redo: Vec<GraphState>,
    pub parent_node_id: u32,
    pub parent_node_type: String,
    pub label: String,
    pub lane: String,
    #[serde(default)]
    pub extra_vars: Vec<(String, String)>,
    #[serde(default)]
    pub pre_edit_parent: Option<GraphState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebugStepRecord {
    pub scope: NodeScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout_file: Option<String>,
    pub exit_code: i32,
    pub duration_ms: u64,
    #[serde(default)]
    pub gated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DebugSessionState {
    pub active: bool,
    #[serde(default)]
    pub order: Vec<u32>,
    #[serde(default)]
    pub completed: HashMap<u32, DebugStepRecord>,
    #[serde(default)]
    pub paused_at_breakpoint: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_node_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_interactive: Option<InteractiveStepSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionData {
    pub session_id: String,
    pub mode: SessionMode,
    pub title: String,
    pub cwd: String,
    #[serde(default)]
    pub orig_cwd: String,
    #[serde(default)]
    pub origin_cmd: Option<String>,
    pub file: Option<String>,
    pub spool_path: Option<String>,
    pub edited_stage: bool,
    pub pinned_node_id: Option<u32>,
    pub rev: u64,
    #[serde(default)]
    pub data_rev: u64,
    pub graph: GraphState,
    #[serde(default)]
    pub undo: Vec<GraphState>,
    #[serde(default)]
    pub redo: Vec<GraphState>,
    #[serde(default)]
    pub scratch: Option<ScratchInfo>,
    #[serde(default)]
    pub last_run: Option<RunResult>,
    #[serde(default)]
    pub subgrid_stack: Vec<SubGridFrame>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug: Option<DebugSessionState>,
}

impl SessionData {
    pub fn push_undo(&mut self) {
        self.undo.push(self.graph.clone());
        if self.undo.len() > MAX_UNDO {
            let excess = self.undo.len() - MAX_UNDO;
            self.undo.drain(0..excess);
        }
        self.redo.clear();
    }

    pub fn clear_debug(&mut self) {
        if let Some(dbg) = self.debug.take() {
            cleanup_debug_files(&self.session_id, Some(&dbg));
        }
    }

    /// Collect active Sub-Grid parent context variables (outermost -> innermost)
    /// for live preview inside nested Sub-Grids.
    pub fn active_context_vars(&self) -> Vec<(String, String)> {
        let mut vars: Vec<(String, String)> = Vec::new();
        for frame in &self.subgrid_stack {
            for (k, v) in &frame.extra_vars {
                if let Some(slot) = vars.iter_mut().find(|(ek, _)| ek == k) {
                    slot.1 = v.clone();
                } else {
                    vars.push((k.clone(), v.clone()));
                }
            }
        }
        vars
    }
}

fn runtime_root() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg);
        }
    }
    PathBuf::from(format!("/tmp/matrix-uid-{}", unsafe { libc::geteuid() }))
}

pub fn sessions_dir() -> PathBuf {
    runtime_root().join("matrix-sessions")
}

pub fn scratch_dir() -> PathBuf {
    runtime_root().join("matrix-scratch")
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {} failed: {e}", dir.display()))?;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    Ok(())
}

/// Sweep expired/excess files in `dir`, NEVER touching `.lock` or `.tmp.` files directly
/// so advisory `flock` mutual exclusion is never broken by unlinking an active lock inode!
fn sweep_dir(dir: &Path, max_keep: usize, ext: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut items: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut orphan_locks: Vec<PathBuf> = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if fname.ends_with(".lock") {
            // Only consider sweeping a `.lock` file if its companion `.json` no longer exists and it's stale!
            let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            if ext == "json" && now.duration_since(mtime).unwrap_or_default() > STALE_AGE {
                let stem = fname.trim_start_matches('.').trim_end_matches(".lock");
                if !dir.join(format!("{stem}.json")).exists() {
                    orphan_locks.push(p);
                }
            }
            continue;
        }
        if fname.starts_with('.') || !fname.ends_with(&format!(".{ext}")) {
            continue;
        }
        let mtime = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if now.duration_since(mtime).unwrap_or_default() > STALE_AGE {
            let _ = std::fs::remove_file(&p);
            if ext == "json" {
                let stem = fname.trim_end_matches(".json");
                let _ = std::fs::remove_file(dir.join(format!(".{stem}.lock")));
            }
        } else {
            items.push((mtime, p));
        }
    }
    for lock_p in orphan_locks {
        let _ = std::fs::remove_file(lock_p);
    }
    if items.len() > max_keep {
        items.sort_by_key(|(t, _)| *t);
        let excess = items.len() - max_keep;
        for (_, old) in items.into_iter().take(excess) {
            if ext == "json" {
                if let Some(stem) = old.file_stem().and_then(|s| s.to_str()) {
                    let _ = std::fs::remove_file(dir.join(format!(".{stem}.lock")));
                }
            }
            let _ = std::fs::remove_file(old);
        }
    }
}

fn session_path(session_id: &str) -> PathBuf {
    let safe = sanitize_slug(session_id, "default");
    sessions_dir().join(format!("{safe}.json"))
}

fn session_lock_path(session_id: &str) -> PathBuf {
    let safe = sanitize_slug(session_id, "default");
    sessions_dir().join(format!(".{safe}.lock"))
}

/// Exclusive advisory OS file lock per session so concurrent `matrix-core`
/// invocations never read stale JSON and erase newly added nodes.
pub struct SessionLock {
    _file: std::fs::File,
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        unsafe {
            libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

pub fn lock_session(session_id: &str) -> Result<SessionLock, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let dir = sessions_dir();
    ensure_private_dir(&dir)?;
    let lock_path = session_lock_path(session_id);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| format!("open session lock: {e}"))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err("failed to lock matrix session".to_string());
    }
    Ok(SessionLock { _file: file })
}

pub fn load_session(session_id: &str) -> Result<SessionData, String> {
    let p = session_path(session_id);
    let raw = std::fs::read_to_string(&p)
        .map_err(|_| format!("session '{}' not found", session_id))?;
    let mut sess: SessionData =
        serde_json::from_str(&raw).map_err(|e| format!("corrupt session JSON: {e}"))?;
    // Migrate legacy built-in node IDs cleanly on load so saved sessions stay compatible.
    migrate_graph_node_types(&mut sess.graph);
    for g in &mut sess.undo {
        migrate_graph_node_types(g);
    }
    for g in &mut sess.redo {
        migrate_graph_node_types(g);
    }
    for fr in &mut sess.subgrid_stack {
        migrate_graph_node_types(&mut fr.parent_graph);
        fr.parent_node_type = crate::nodes::canonical_node_type(&fr.parent_node_type).to_string();
    }
    Ok(sess)
}

fn migrate_graph_node_types(g: &mut GraphState) {
    for n in &mut g.nodes {
        let canon = crate::nodes::canonical_node_type(&n.node_type);
        if canon != n.node_type {
            n.node_type = canon.to_string();
        }
    }
}

pub fn save_session(sess: &SessionData) -> Result<(), String> {
    let dir = sessions_dir();
    ensure_private_dir(&dir)?;
    sweep_dir(&dir, MAX_SESSIONS, "json");
    let p = session_path(&sess.session_id);
    let tmp = dir.join(format!(".{}.tmp.{}", sanitize_slug(&sess.session_id, "s"), std::process::id()));
    let body = serde_json::to_vec(sess).map_err(|e| format!("serialize session: {e}"))?;
    std::fs::write(&tmp, &body).map_err(|e| format!("write session: {e}"))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    std::fs::rename(&tmp, &p).map_err(|e| format!("rename session: {e}"))?;
    Ok(())
}

pub fn debug_spool_path(session_id: &str, node_id: u32, ext: &str) -> Result<PathBuf, String> {
    let dir = sessions_dir();
    ensure_private_dir(&dir)?;
    let safe = sanitize_slug(session_id, "default");
    Ok(dir.join(format!("dbg-{safe}-{node_id}.{ext}")))
}

pub fn write_debug_spool(session_id: &str, node_id: u32, ext: &str, bytes: &[u8]) -> Result<String, String> {
    let p = debug_spool_path(session_id, node_id, ext)?;
    std::fs::write(&p, bytes).map_err(|e| format!("write debug spool: {e}"))?;
    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    Ok(p.to_string_lossy().to_string())
}

pub fn cleanup_debug_files(session_id: &str, dbg: Option<&DebugSessionState>) {
    let dir = sessions_dir();
    if let Some(d) = dbg {
        for rec in d.completed.values() {
            if let Some(ref f) = rec.stdout_file {
                let p = PathBuf::from(f);
                if p.starts_with(&dir) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        if let Some(ref pi) = d.pending_interactive {
            if let Some(ref f) = pi.stdin_file {
                let p = PathBuf::from(f);
                if p.starts_with(&dir) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    let prefix = format!("dbg-{}-", sanitize_slug(session_id, "default"));
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.starts_with(&prefix) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

pub fn delete_session(session_id: &str) {
    if let Ok(sess) = load_session(session_id) {
        if let Some(sc) = sess.scratch {
            let sp = PathBuf::from(&sc.path);
            if sp.starts_with(scratch_dir()) {
                let _ = std::fs::remove_file(sp);
            }
        }
        cleanup_debug_files(session_id, sess.debug.as_ref());
    } else {
        cleanup_debug_files(session_id, None);
    }
    let _ = std::fs::remove_file(session_path(session_id));
    let _ = std::fs::remove_file(session_lock_path(session_id));
}

/// Write an executable (`0755`) `.sh` file backed by the current Matrix canvas.
pub fn write_scratch_script(name_hint: &str, bash: &str) -> Result<ScratchInfo, String> {
    let dir = scratch_dir();
    ensure_private_dir(&dir)?;
    sweep_dir(&dir, MAX_SCRATCH_FILES, "sh");
    let stem = sanitize_slug(name_hint.trim_end_matches(".sh"), "matrix-script");
    let filename = format!("{stem}.sh");
    let target = dir.join(&filename);
    let tmp = dir.join(format!(".{stem}.tmp.{}", std::process::id()));

    let mut content = String::new();
    if !bash.trim_start().starts_with("#!") {
        content.push_str("#!/usr/bin/env bash\n");
    }
    content.push_str(bash);
    if !content.ends_with('\n') {
        content.push('\n');
    }

    std::fs::write(&tmp, content.as_bytes()).map_err(|e| format!("write scratch .sh: {e}"))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod 0755 scratch .sh: {e}"))?;
    std::fs::rename(&tmp, &target).map_err(|e| format!("rename scratch .sh: {e}"))?;

    Ok(ScratchInfo {
        path: target.to_string_lossy().to_string(),
        name: filename,
        mode: "0755".to_string(),
    })
}
