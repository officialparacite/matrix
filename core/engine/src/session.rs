//! Atomic `0600` session persistence and `0755` executable `.sh` scratch file management.
//!
//! Hard-bounded (max 32 sessions, max 32 scratch scripts, automatic >24h stale sweep).
use crate::graph::GraphState;
use crate::protocol::{InteractiveStepSpec, NodeScope, RunResult, ScratchInfo, SessionMode};
use crate::quoting::sanitize_session_stem;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

pub const MAX_UNDO: usize = 48;
pub const MAX_PARENT_UNDO: usize = 16;
pub const MAX_SUBGRID_DEPTH: usize = 8;
pub const MAX_SESSIONS: usize = 32;
pub const MAX_SCRATCH_FILES: usize = 32;
const STALE_AGE: Duration = Duration::from_secs(24 * 3600);
const STALE_TMP_AGE: Duration = Duration::from_secs(3600);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
std::thread_local! {
    static TEST_RUNTIME_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn swap_test_runtime_dir(next: Option<PathBuf>) -> Option<PathBuf> {
    TEST_RUNTIME_DIR.with(|c| {
        let mut r = c.borrow_mut();
        std::mem::replace(&mut *r, next)
    })
}

/// Atomic undo/redo snapshot tying graph state, pinned node, and container spool path together
/// so sub-grid transitions and `SplitScript` never desynchronize undo stacks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoSnapshot {
    pub graph: GraphState,
    #[serde(default)]
    pub pinned_node_id: Option<u32>,
    #[serde(default)]
    pub spool_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanSplitCache {
    pub data_rev: u64,
    #[serde(default)]
    pub can_split: HashMap<u32, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubGridFrame {
    pub parent_graph: GraphState,
    #[serde(default)]
    pub parent_undo: Vec<UndoSnapshot>,
    #[serde(default)]
    pub parent_redo: Vec<UndoSnapshot>,
    pub parent_node_id: u32,
    pub parent_node_type: String,
    pub label: String,
    #[serde(default)]
    pub lane: String,
}

/// Content-addressed cached execution output for one node in the DAW Transport Engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedNodeRun {
    pub scope: NodeScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_file: Option<String>,
    pub exit_code: i32,
    pub duration_ms: u64,
    #[serde(default)]
    pub gated: bool,
    #[serde(default)]
    pub input_sig: u64,
    #[serde(default)]
    pub output_sig: u64,
    #[serde(default)]
    pub total_out_bytes: usize,
    #[serde(default)]
    pub total_out_lines: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DebugSessionState {
    pub active: bool,
    #[serde(default)]
    pub order: Vec<u32>,
    /// Nodes already stepped/processed during this transport pass (outputs live in `SessionData.node_cache`).
    #[serde(default)]
    pub stepped: Vec<u32>,
    #[serde(default)]
    pub paused_at_breakpoint: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_node_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_interactive: Option<InteractiveStepSpec>,
    /// True when this pass was started with all nodes already fresh (full re-cook pass).
    #[serde(default)]
    pub force_recook: bool,
    /// True for explicit `DebugStep`/`DebugContinue` sessions (keeps done summary visible after last step).
    #[serde(default)]
    pub keep_open_on_done: bool,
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
    pub undo: Vec<UndoSnapshot>,
    #[serde(default)]
    pub redo: Vec<UndoSnapshot>,
    #[serde(default)]
    pub scratch: Option<ScratchInfo>,
    #[serde(default)]
    pub last_run: Option<RunResult>,
    #[serde(default)]
    pub subgrid_stack: Vec<SubGridFrame>,
    /// Persistent per-node execution cache keyed by `node_id` (survives edits so unchanged upstream
    /// nodes stay `"fresh"` while edited/downstream nodes transition to `"stale"` with old output visible!).
    #[serde(default)]
    pub node_cache: HashMap<u32, CachedNodeRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug: Option<DebugSessionState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_split_cache: Option<CanSplitCache>,
}

impl SessionData {
    pub fn new(
        session_id: String,
        mode: SessionMode,
        title: String,
        cwd: String,
        graph: GraphState,
    ) -> Self {
        Self {
            session_id,
            mode,
            title,
            orig_cwd: cwd.clone(),
            cwd,
            origin_cmd: None,
            file: None,
            spool_path: None,
            edited_stage: false,
            pinned_node_id: None,
            rev: 1,
            data_rev: 1,
            graph,
            undo: Vec::new(),
            redo: Vec::new(),
            scratch: None,
            last_run: None,
            subgrid_stack: Vec::new(),
            node_cache: HashMap::new(),
            debug: None,
            can_split_cache: None,
        }
    }

    pub fn snapshot(&self) -> UndoSnapshot {
        UndoSnapshot {
            graph: self.graph.clone(),
            pinned_node_id: self.pinned_node_id,
            spool_path: self.spool_path.clone(),
        }
    }

    pub fn push_undo(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > MAX_UNDO {
            let excess = self.undo.len() - MAX_UNDO;
            self.undo.drain(0..excess);
        }
        self.redo.clear();
    }

    /// Reset active step/breakpoint playhead and any pending interactive stdin spool WITHOUT
    /// wiping `self.node_cache` (so edits keep cached upstream outputs fresh and downstream stale).
    pub fn clear_debug_playhead(&mut self) {
        if let Some(dbg) = self.debug.take() {
            if let Some(ref pi) = dbg.pending_interactive {
                if let Some(ref f) = pi.stdin_file {
                    let p = PathBuf::from(f);
                    if p.starts_with(sessions_dir()) {
                        let _ = std::fs::remove_file(p);
                    }
                }
            }
        }
    }

    /// Remove cached spool files for node IDs no longer present in `self.graph.nodes`.
    pub fn prune_node_cache(&mut self) {
        if self.node_cache.is_empty() {
            return;
        }
        let live: HashSet<u32> = self.graph.nodes.iter().map(|n| n.id).collect();
        let dir = sessions_dir();
        self.node_cache.retain(|nid, rec| {
            if live.contains(nid) {
                true
            } else {
                for f in [&rec.stdout_file, &rec.stderr_file].into_iter().flatten() {
                    let p = PathBuf::from(f);
                    if p.starts_with(&dir) {
                        let _ = std::fs::remove_file(p);
                    }
                }
                false
            }
        });
    }

    /// Full DAW Rewind: clear playhead AND delete all cached node outputs + spool files.
    pub fn clear_debug(&mut self) {
        let dbg = self.debug.take();
        let cache = std::mem::take(&mut self.node_cache);
        cleanup_debug_files(&self.session_id, dbg.as_ref(), Some(&cache));
    }
}

/// Atomic file write with exact permissions at creation (zero TOCTOU window) and cleanup on error.
pub fn write_atomic_private(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let dir = path.parent().ok_or("invalid atomic target path")?;
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {} failed: {e}", path.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("rename {} failed: {e}", path.display()));
    }
    Ok(())
}

fn runtime_root() -> PathBuf {
    #[cfg(test)]
    if let Some(td) = TEST_RUNTIME_DIR.with(|c| c.borrow().clone()) {
        return td;
    }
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

fn verify_private_dir_node(dir: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("stat runtime dir {} failed: {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("refusing unsafe runtime dir {}", dir.display()));
    }
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(format!("runtime dir {} not owned by current user", dir.display()));
    }
    Ok(())
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    // Also validate parent `/tmp/matrix-uid-<uid>` when XDG_RUNTIME_DIR is unset so a
    // pre-planted symlink in `/tmp` can never redirect `create_dir_all`.
    if let Some(parent) = dir.parent() {
        let expected_tmp_parent = PathBuf::from(format!("/tmp/matrix-uid-{}", unsafe { libc::geteuid() }));
        if parent == expected_tmp_parent {
            let mut db = std::fs::DirBuilder::new();
            db.mode(0o700);
            match db.create(parent) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("mkdir {} failed: {e}", parent.display())),
            }
            verify_private_dir_node(parent)?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    if std::fs::symlink_metadata(dir).is_ok() {
        verify_private_dir_node(dir)?;
    } else {
        let mut db = std::fs::DirBuilder::new();
        db.recursive(true).mode(0o700);
        db.create(dir).map_err(|e| format!("mkdir {} failed: {e}", dir.display()))?;
        verify_private_dir_node(dir)?;
    }
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    Ok(())
}

/// Safely unlink a stale `.lock` file ONLY if no process holds `flock` on it AND its companion
/// `.json` is gone (preserving inode-based `flock` mutual exclusion).
fn try_unlink_orphan_lock(lock_path: &Path, companion_json: &Path) {
    use std::os::unix::io::AsRawFd;
    if companion_json.exists() {
        return;
    }
    let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(lock_path) else {
        return;
    };
    let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 && !companion_json.exists() {
        let same_inode = f
            .metadata()
            .ok()
            .zip(std::fs::metadata(lock_path).ok())
            .is_some_and(|(a, b)| a.ino() == b.ino() && a.dev() == b.dev());
        if same_inode {
            let _ = std::fs::remove_file(lock_path);
        }
        unsafe {
            libc::flock(f.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// Sweep expired/excess files in `dir`, NEVER blindly unlinking active `.lock` inodes,
/// and cleaning orphan `dbg-*` spool files for evicted/expired sessions.
fn sweep_dir(dir: &Path, max_keep: usize, ext: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut items: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut orphan_locks: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut debug_spools: Vec<PathBuf> = Vec::new();
    for e in entries.flatten() {
        let is_reg = e
            .file_type()
            .map(|ft| ft.is_file())
            .unwrap_or(false);
        if !is_reg {
            continue;
        }
        let p = e.path();
        let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if fname.ends_with(".lock") {
            let mtime = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            if ext == "json" && now.duration_since(mtime).unwrap_or_default() > STALE_AGE {
                let stem = fname.trim_start_matches('.').trim_end_matches(".lock");
                if !stem.is_empty() {
                    let comp = dir.join(format!("{stem}.json"));
                    if !comp.exists() {
                        orphan_locks.push((p, comp));
                    }
                }
            }
            continue;
        }
        if ext == "json" && fname.starts_with("dbg-") {
            debug_spools.push(p);
            continue;
        }
        if fname.starts_with('.') && fname.contains(".tmp.") {
            let mtime = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if now.duration_since(mtime).unwrap_or_default() > STALE_TMP_AGE {
                let _ = std::fs::remove_file(&p);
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
        } else {
            items.push((mtime, p));
        }
    }
    if items.len() > max_keep {
        items.sort_by_key(|(t, _)| *t);
        let excess = items.len() - max_keep;
        for (_, old) in items.into_iter().take(excess) {
            let _ = std::fs::remove_file(old);
        }
    }
    for (lock_p, comp) in orphan_locks {
        try_unlink_orphan_lock(&lock_p, &comp);
    }
    // Remove stale orphan `dbg-{stem}-{node}.{in,out,err}` files whose session `.json` is gone
    // (only once older than 60s so in-flight or in-memory steps are never raced).
    let orphan_dbg_age = Duration::from_secs(60);
    for sp in debug_spools {
        let mtime = sp
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if now.duration_since(mtime).unwrap_or_default() <= orphan_dbg_age {
            continue;
        }
        let fname = sp.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if let Some(rest) = fname.strip_prefix("dbg-") {
            if let Some((stem, _)) = rest.rsplit_once('-') {
                if !dir.join(format!("{stem}.json")).exists() {
                    let _ = std::fs::remove_file(&sp);
                }
            }
        }
    }
}

fn session_path(session_id: &str) -> PathBuf {
    let safe = sanitize_session_stem(session_id);
    sessions_dir().join(format!("{safe}.json"))
}

fn session_lock_path(session_id: &str) -> PathBuf {
    let safe = sanitize_session_stem(session_id);
    sessions_dir().join(format!(".{safe}.lock"))
}

/// Exclusive advisory OS file lock per session so concurrent `matrix-core`
/// invocations never read stale JSON and erase newly added nodes.
pub struct SessionLock {
    _file: std::fs::File,
    lock_path: PathBuf,
}

impl SessionLock {
    /// Unlink this lock file while STILL holding `LOCK_EX` if the companion session JSON
    /// is gone and the inode matches — preventing `.lock` leaks on `CloseSession` without
    /// breaking `flock` mutual exclusion.
    pub fn unlink_if_orphan_and_unlock(self, session_id: &str) {
        let comp = session_path(session_id);
        if !comp.exists() {
            let same_inode = self
                ._file
                .metadata()
                .ok()
                .zip(std::fs::metadata(&self.lock_path).ok())
                .is_some_and(|(a, b)| a.ino() == b.ino() && a.dev() == b.dev());
            if same_inode {
                let _ = std::fs::remove_file(&self.lock_path);
            }
        }
        // Dropping `self` releases `flock(LOCK_UN)`.
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        unsafe {
            libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

pub(crate) fn acquire_flock_path(lock_path: &Path) -> Result<SessionLock, String> {
    use std::os::unix::io::AsRawFd;
    for _attempt in 0..8 {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)
            .map_err(|e| format!("open lock {}: {e}", lock_path.display()))?;
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
            if rc == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("failed to lock {}: {err}", lock_path.display()));
        }
        // Verify the locked fd still corresponds to the current path inode (guards against unlink race)
        let fd_meta = file.metadata().map_err(|e| format!("fstat lock: {e}"))?;
        if let Ok(path_meta) = std::fs::metadata(lock_path) {
            if fd_meta.ino() == path_meta.ino() && fd_meta.dev() == path_meta.dev() {
                return Ok(SessionLock {
                    _file: file,
                    lock_path: lock_path.to_path_buf(),
                });
            }
        }
        // Inode was replaced while waiting — drop lock and retry cleanly.
        unsafe {
            libc::flock(file.as_raw_fd(), libc::LOCK_UN);
        }
    }
    Err("failed to acquire stable file lock after retries".to_string())
}

pub fn lock_session(session_id: &str) -> Result<SessionLock, String> {
    let dir = sessions_dir();
    ensure_private_dir(&dir)?;
    let lock_path = session_lock_path(session_id);
    acquire_flock_path(&lock_path)
}

pub fn load_session(session_id: &str) -> Result<SessionData, String> {
    let p = session_path(session_id);
    let raw = std::fs::read_to_string(&p)
        .map_err(|_| format!("session '{}' not found", session_id))?;
    let mut sess: SessionData =
        serde_json::from_str(&raw).map_err(|e| format!("corrupt session JSON: {e}"))?;
    // Migrate legacy built-in node IDs cleanly on load so saved sessions stay compatible.
    migrate_graph_node_types(&mut sess.graph);
    for snap in &mut sess.undo {
        migrate_graph_node_types(&mut snap.graph);
    }
    for snap in &mut sess.redo {
        migrate_graph_node_types(&mut snap.graph);
    }
    for fr in &mut sess.subgrid_stack {
        migrate_graph_node_types(&mut fr.parent_graph);
        for snap in &mut fr.parent_undo {
            migrate_graph_node_types(&mut snap.graph);
        }
        for snap in &mut fr.parent_redo {
            migrate_graph_node_types(&mut snap.graph);
        }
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
    let p = session_path(&sess.session_id);
    let body = serde_json::to_vec(sess).map_err(|e| format!("serialize session: {e}"))?;
    write_atomic_private(&p, &body, 0o600)?;
    if sess.rev <= 1 || sess.rev.is_multiple_of(16) {
        sweep_dir(&dir, MAX_SESSIONS, "json");
    }
    Ok(())
}

pub fn debug_spool_path(session_id: &str, node_id: u32, ext: &str) -> Result<PathBuf, String> {
    let dir = sessions_dir();
    ensure_private_dir(&dir)?;
    let safe = sanitize_session_stem(session_id);
    Ok(dir.join(format!("dbg-{safe}-{node_id}.{ext}")))
}

pub fn write_debug_spool(session_id: &str, node_id: u32, ext: &str, bytes: &[u8]) -> Result<String, String> {
    let p = debug_spool_path(session_id, node_id, ext)?;
    write_atomic_private(&p, bytes, 0o600)?;
    Ok(p.to_string_lossy().to_string())
}

pub fn cleanup_debug_files(
    session_id: &str,
    dbg: Option<&DebugSessionState>,
    node_cache: Option<&HashMap<u32, CachedNodeRun>>,
) {
    let dir = sessions_dir();
    if let Some(cache) = node_cache {
        for rec in cache.values() {
            for f in [&rec.stdout_file, &rec.stderr_file].into_iter().flatten() {
                let p = PathBuf::from(f);
                if p.starts_with(&dir) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    if let Some(d) = dbg {
        if let Some(ref pi) = d.pending_interactive {
            if let Some(ref f) = pi.stdin_file {
                let p = PathBuf::from(f);
                if p.starts_with(&dir) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
    let prefix = format!("dbg-{}-", sanitize_session_stem(session_id));
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if let Some(tail) = name.strip_prefix(&prefix) {
                let is_this_session = tail
                    .split_once('.')
                    .map(|(nid, _)| !nid.is_empty() && nid.bytes().all(|b| b.is_ascii_digit()))
                    .unwrap_or(false);
                if is_this_session {
                    let _ = std::fs::remove_file(p);
                }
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
        cleanup_debug_files(session_id, sess.debug.as_ref(), Some(&sess.node_cache));
    } else {
        cleanup_debug_files(session_id, None, None);
    }
    let comp = session_path(session_id);
    let _ = std::fs::remove_file(&comp);
    // Only unlink `.lock` if nobody holds `flock` on it; otherwise `sweep_dir` cleans it later.
    try_unlink_orphan_lock(&session_lock_path(session_id), &comp);
}

/// Write an executable (`0755`) `.sh` file backed by the current Matrix canvas.
pub fn write_scratch_script(name_hint: &str, bash: &str) -> Result<ScratchInfo, String> {
    let dir = scratch_dir();
    ensure_private_dir(&dir)?;
    let _scratch_lock = acquire_flock_path(&dir.join(".scratch.lock"))?;
    let trimmed_hint = name_hint.trim_end_matches(".sh");
    let stem = if trimmed_hint.is_empty() {
        "matrix-script".to_string()
    } else {
        sanitize_session_stem(trimmed_hint)
    };
    let filename = format!("{stem}.sh");
    let target = dir.join(&filename);

    let mut content = String::new();
    if !bash.trim_start().starts_with("#!") {
        content.push_str("#!/usr/bin/env bash\n");
    }
    content.push_str(bash);
    if !content.ends_with('\n') {
        content.push('\n');
    }

    write_atomic_private(&target, content.as_bytes(), 0o755)?;
    sweep_dir(&dir, MAX_SCRATCH_FILES, "sh");

    Ok(ScratchInfo {
        path: target.to_string_lossy().to_string(),
        name: filename,
        mode: "0755".to_string(),
    })
}
