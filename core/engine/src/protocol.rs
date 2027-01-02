//! UI-agnostic command & view-model protocol for `matrix-engine`.
//!
//! Any frontend (Herdr GPUI mod, standalone Rust GPUI/Iced/egui, Qt, or web)
//! dispatches discrete `MatrixCommand`s and paints the returned `GraphView`.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    Block,
    Container,
    Scratch,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortSide {
    In,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortKind {
    Stream,
    Value,
    List,
    Status,
    Stderr,
    Trigger,
    Any,
}

/// How a receiving input port consumes an incoming wire when compiling to Bash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortMode {
    Stdin,
    Arg,
    Int,
    EachLine,
    Trigger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeEffect {
    Pure,
    Reads,
    Changes,
    Interactive,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireRole {
    Pipe,
    Capture,
    List,
    TriggerOk,
    TriggerFail,
    Stderr,
}

/// Discrete semantic commands sent on user actions (never on 60 Hz PointerMove).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MatrixCommand {
    OpenSession {
        session_id: String,
        mode: SessionMode,
        cwd: String,
        #[serde(default)]
        cmd: Option<String>,
        #[serde(default)]
        file: Option<String>,
        #[serde(default)]
        spool_path: Option<String>,
        #[serde(default)]
        edited_stage: bool,
        /// When true (e.g. opening a file or complex multi-statement block),
        /// start wrapped in a single Script node that the user can Split/Zoom into.
        #[serde(default)]
        start_collapsed: bool,
        /// When true, resume an existing saved session for this `(session_id, mode, cwd, cmd)`
        /// instead of overwriting the user's graph layout from raw bash.
        #[serde(default)]
        resume: bool,
        /// Optional Modern Term block metadata for `SessionMode::Container`.
        #[serde(default)]
        block_id: Option<u64>,
        #[serde(default)]
        stage: usize,
        #[serde(default)]
        exit_code: Option<i32>,
        #[serde(default)]
        total_lines: Option<usize>,
    },
    GetView,
    DropNodeOnCanvas {
        node_type: String,
        gx: i32,
        gy: i32,
    },
    DropTerminalBlock {
        block_id: u64,
        cmd: String,
        cwd: String,
        #[serde(default)]
        spool_path: Option<String>,
        gx: i32,
        gy: i32,
    },
    DropNodeOnPort {
        node_type: String,
        target_node: u32,
        target_port: String,
        target_side: PortSide,
        #[serde(default)]
        gx: Option<i32>,
        #[serde(default)]
        gy: Option<i32>,
    },
    MoveNode {
        node_id: u32,
        gx: i32,
        gy: i32,
    },
    MoveNodes {
        moves: Vec<(u32, i32, i32)>,
    },
    ResizeNode {
        node_id: u32,
        gw: i32,
        gh: i32,
    },
    MoveNodeOntoPort {
        node_id: u32,
        target_node: u32,
        target_port: String,
        target_side: PortSide,
        #[serde(default)]
        gx: Option<i32>,
        #[serde(default)]
        gy: Option<i32>,
    },
    InsertNodeOnWire {
        node_type: String,
        wire_id: u32,
        #[serde(default)]
        gx: Option<i32>,
        #[serde(default)]
        gy: Option<i32>,
    },
    MoveNodeOntoWire {
        node_id: u32,
        wire_id: u32,
        #[serde(default)]
        gx: Option<i32>,
        #[serde(default)]
        gy: Option<i32>,
    },
    /// Bitwig module-on-module Auto-Push + Flush Abutment Docking + Smart Auto-Wire (atomic undo!).
    DockModule {
        #[serde(default)]
        node_id: Option<u32>,
        #[serde(default)]
        node_type: Option<String>,
        target_node: u32,
        /// `"left"` or `"right"` half of `target_node`.
        side: String,
        #[serde(default = "default_true_flag")]
        auto_wire: bool,
    },
    /// Bitwig Module-Body Swap/Replace: replaces `target_node` in-place while transferring compatible wires.
    ReplaceNode {
        #[serde(default)]
        node_id: Option<u32>,
        #[serde(default)]
        node_type: Option<String>,
        target_node: u32,
    },
    DuplicateSelection {
        node_ids: Vec<u32>,
    },
    Connect {
        from_node: u32,
        from_port: String,
        to_node: u32,
        to_port: String,
    },
    MoveWire {
        wire_id: u32,
        to_node: u32,
        to_port: String,
    },
    DisconnectWire {
        wire_id: u32,
    },
    DeleteSelection {
        #[serde(default)]
        node_ids: Vec<u32>,
        #[serde(default)]
        wire_ids: Vec<u32>,
    },
    SetField {
        node_id: u32,
        field: String,
        value: Value,
    },
    SetFields {
        node_id: u32,
        fields: HashMap<String, Value>,
    },
    ToggleBypass {
        node_id: u32,
    },
    SetBypass {
        node_ids: Vec<u32>,
        bypassed: bool,
    },
    SetGate {
        #[serde(default)]
        node_id: Option<u32>,
    },
    RunInMatrix {
        #[serde(default)]
        force: bool,
    },
    /// DAW per-node audition: cooks stale/uncooked upstream ancestors (reusing fresh caches)
    /// and executes `node_id` itself (even if unrouted or already fresh).
    RunNode {
        node_id: u32,
        #[serde(default)]
        force: bool,
    },
    SplitScript {
        node_id: u32,
    },
    CollapseToScript {
        node_ids: Vec<u32>,
    },
    /// Dive into a container node (`block`, `script`) as a visual Sub-Grid (bounded stack depth <= 8).
    #[serde(rename = "dive_subgrid")]
    DiveSubGrid {
        node_id: u32,
        #[serde(default)]
        lane: Option<String>,
    },
    /// Exit back up to `to_depth` (0 = Root) or 1 level up when `None`, folding changes into the parent node.
    #[serde(rename = "exit_subgrid")]
    ExitSubGrid {
        #[serde(default)]
        to_depth: Option<usize>,
    },
    ParseBashLine {
        text: String,
        #[serde(default)]
        commit: bool,
    },
    SaveAsNode {
        #[serde(default)]
        node_ids: Vec<u32>,
        #[serde(default)]
        script_node_id: Option<u32>,
        name: String,
        #[serde(default)]
        family: Option<String>,
        #[serde(default)]
        project_only: bool,
    },
    /// Save a directory-per-node bundle (`node.kdl` + `run.sh` + optional `README.md` + auto `.matrix_env.sh`).
    SaveNodeBundle {
        node_type: String,
        kdl_source: String,
        run_sh: String,
        #[serde(default)]
        readme_md: Option<String>,
        #[serde(default)]
        project_only: bool,
    },
    /// Copy-on-write materialize a node bundle on disk so Neovim can edit real files with LSP.
    MaterializeNodeBundle {
        node_type: String,
        #[serde(default)]
        kdl_source: Option<String>,
        #[serde(default)]
        run_sh: Option<String>,
        #[serde(default)]
        readme_md: Option<String>,
    },
    /// Reload disk node bundles (`node.kdl` / `run.sh` / `README.md`) after explicit `:w` saves.
    ReloadNodeBundles,
    /// Import an external directory containing `node.kdl` + `run.sh` (dragged from Files sidebar) and spawn it!
    ImportNodeFolder {
        folder_path: String,
        gx: i32,
        gy: i32,
    },
    /// Move a node bundle from its current category into another unlocked category.
    MoveNodeToCategory {
        node_type: String,
        target_category: String,
    },
    /// Copy a configured grid node instance into an unlocked category as a new reusable node bundle.
    CopyNodeToCategory {
        node_id: u32,
        target_category: String,
    },
    ResetFactoryNode {
        node_type: String,
    },
    DeleteUserNode {
        node_type: String,
    },
    /// Permanently delete a broken/unloaded user bundle directory from `~/.config/matrix/nodes/<folder>`.
    DeleteBrokenBundle {
        folder: String,
    },
    CreateCategory {
        name: String,
    },
    RenameCategory {
        id: String,
        name: String,
    },
    DeleteCategory {
        id: String,
        #[serde(default)]
        delete_nodes: bool,
    },
    ToggleCategoryLock {
        id: String,
        locked: bool,
    },
    /// Swap a matched Bash node between competing `read` candidates or raw `script` (preserving args & wires).
    SwapMatchedNode {
        node_id: u32,
        target_type: String,
    },
    /// Change the `IN` boundary node's working directory (`cwd`) for live preview & scoped Bash output.
    SetSessionCwd {
        cwd: String,
    },
    /// Toggle a step-debugger breakpoint on a node.
    ToggleBreakpoint {
        node_id: u32,
    },
    /// Execute only the next routed node in topological order (regardless of `effect`).
    DebugStep,
    /// Run routed nodes sequentially until hitting an active breakpoint or interactive node (or end).
    DebugContinue {
        #[serde(default)]
        force: bool,
    },
    /// Cancel a pending interactive step (e.g. user clicked Stop on floating PTY) and clean up `.in` spool.
    DebugCancelInteractive,
    /// Clear active step-debugger state and clean up temporary step spool files.
    DebugReset,
    /// Record captured output from a floating-PTY interactive step node back into the step debugger.
    RecordDebugStepResult {
        node_id: u32,
        stdout_file: String,
        #[serde(default)]
        stderr_file: String,
        exit_code: i32,
        #[serde(default)]
        duration_ms: u64,
    },
    /// Record captured output from a full interactive floating-PTY `Run` back into `last_run`.
    RecordRunResult {
        cmd: String,
        stdout_file: String,
        #[serde(default)]
        stderr_file: String,
        exit_code: i32,
        #[serde(default)]
        duration_ms: u64,
    },
    Undo,
    Redo,
    WriteScratch {
        #[serde(default)]
        name: Option<String>,
    },
    CloseSession,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortView {
    pub id: String,
    pub side: PortSide,
    pub kind: PortKind,
    pub label: String,
    pub help: String,
    pub connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlView {
    pub field: String,
    pub label: String,
    pub widget: String, // text | glob | switch | stepper | select | file | code | list
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_labels: Vec<String>,
    #[serde(default)]
    pub has_port: bool,
    #[serde(default)]
    pub wired: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<String>,
    pub help: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayoutItemView {
    Row {
        children: Vec<LayoutItemView>,
    },
    Column {
        children: Vec<LayoutItemView>,
    },
    Section {
        title: String,
        #[serde(default)]
        collapsed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible_when: Option<String>,
        children: Vec<LayoutItemView>,
    },
    Control {
        field: String,
        widget: String,
        label: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        placeholder: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flex: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lines: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible_when: Option<String>,
        #[serde(default)]
        required: bool,
        #[serde(default)]
        secret: bool,
    },
    Preview {
        #[serde(default = "default_one_usize")]
        lines: usize,
    },
    Tap,
    Label {
        text: String,
    },
    Divider,
}

fn default_one_usize() -> usize {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeView {
    pub id: u32,
    pub node_type: String,
    pub name: String,
    pub summary: String,
    pub family: String,
    pub effect: NodeEffect,
    pub gx: i32,
    pub gy: i32,
    pub gw: i32,
    pub gh: i32,
    pub bash: String,
    pub ports_in: Vec<PortView>,
    pub ports_out: Vec<PortView>,
    pub controls: Vec<ControlView>,
    #[serde(default)]
    pub layout: Vec<LayoutItemView>,
    #[serde(default)]
    pub resizable: bool,
    #[serde(default)]
    pub needs_trigger: bool,
    #[serde(default)]
    pub unrouted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin_label: Option<String>,
    pub can_split: bool,
    #[serde(default)]
    pub can_dive: bool,
    #[serde(default)]
    pub bypassed: bool,
    #[serde(default)]
    pub gated: bool,
    #[serde(default)]
    pub breakpoint: bool,
    #[serde(default)]
    pub cache_state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_state: Option<String>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub has_error: bool,
    #[serde(default)]
    pub has_warning: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope_mode: Option<String>,
    #[serde(default)]
    pub wrap_cwd: bool,
    #[serde(default)]
    pub has_spool: bool,
    #[serde(default)]
    pub supports_extra_flags: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_flags: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_bins: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alt_matches: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_cmd: Option<String>,
    pub is_user_node: bool,
    pub can_delete: bool,
    #[serde(default)]
    pub has_factory_default: bool,
    #[serde(default)]
    pub is_factory_override: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireView {
    pub id: u32,
    pub from_node: u32,
    pub from_port: String,
    pub to_node: u32,
    pub to_port: String,
    pub kind: PortKind,
    pub role: WireRole,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub gated: bool,
    #[serde(default)]
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peek_header: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peek_lines: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adapter_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaletteNodeView {
    pub node_type: String,
    pub name: String,
    pub family: String,
    pub effect: NodeEffect,
    pub summary: String,
    #[serde(default)]
    pub words: Vec<String>,
    pub cmd_hint: String,
    pub ports_in: Vec<PortKind>,
    pub ports_out: Vec<PortKind>,
    #[serde(default)]
    pub ports_in_view: Vec<PortView>,
    #[serde(default)]
    pub ports_out_view: Vec<PortView>,
    #[serde(default)]
    pub controls: Vec<ControlView>,
    #[serde(default)]
    pub layout: Vec<LayoutItemView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_bins: Vec<String>,
    #[serde(default)]
    pub resizable: bool,
    #[serde(default)]
    pub default_gw: i32,
    #[serde(default)]
    pub default_gh: i32,
    pub is_user_node: bool,
    pub can_delete: bool,
    #[serde(default)]
    pub has_factory_default: bool,
    #[serde(default)]
    pub is_factory_override: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kdl_source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run_sh: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub readme_md: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaletteCategory {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub is_custom: bool,
    #[serde(default)]
    pub locked: bool,
    pub nodes: Vec<PaletteNodeView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapRules {
    /// Forbidden `(from_node, to_node)` pairs that would close an instant cycle.
    pub forbidden_pairs: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeScope {
    pub in_lines: usize,
    pub out_lines: usize,
    #[serde(default)]
    pub out_bytes: usize,
    pub in_head: Vec<String>,
    pub out_head: Vec<String>,
    #[serde(default)]
    pub stderr_head: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub exit_failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub status_text: String,
    pub pinned: bool,
    #[serde(default)]
    pub lifecycle: String,
    #[serde(default)]
    pub scope_mode: String,
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrokenBundleView {
    pub folder: String,
    pub dir: String,
    pub kdl_path: String,
    pub run_sh_path: String,
    pub readme_path: String,
    pub error: String,
    #[serde(default)]
    pub deletable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: String, // "error" | "warn"
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlagHint {
    pub flag: String,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathHint {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectReceipt {
    pub node_id: u32,
    pub node_name: String,
    /// `"WRITE"` | `"CREATE"` | `"DELETE"` | `"NET"` | `"EXEC"`
    pub action: String,
    pub target: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail_lines: Vec<String>,
    #[serde(default)]
    pub diff_added: usize,
    #[serde(default)]
    pub diff_removed: usize,
    #[serde(default)]
    pub executed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardRailSummary {
    pub mutating_nodes: Vec<String>,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScratchInfo {
    pub path: String,
    pub name: String,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub rev: u64,
    #[serde(default)]
    pub data_rev: u64,
    pub cmd: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub stdout_lines: Vec<String>,
    pub stderr_lines: Vec<String>,
    pub total_stdout_lines: usize,
    pub total_bytes: usize,
    #[serde(default)]
    pub diff_added: usize,
    #[serde(default)]
    pub diff_removed: usize,
    #[serde(default)]
    pub diff_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubGridCrumb {
    pub depth: usize,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubGridView {
    pub depth: usize,
    pub node_id: u32,
    pub node_type: String,
    pub label: String,
    pub lane: String,
    #[serde(default)]
    pub breadcrumbs: Vec<SubGridCrumb>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePathsView {
    pub node_type: String,
    pub dir: String,
    pub run_sh: String,
    pub node_kdl: String,
    pub readme_md: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InteractiveStepSpec {
    pub node_id: u32,
    pub node_name: String,
    pub cmd: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebugView {
    pub active: bool,
    pub done_count: usize,
    pub total_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_node_id: Option<u32>,
    #[serde(default)]
    pub paused_at_breakpoint: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_interactive: Option<InteractiveStepSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphView {
    pub rev: u64,
    #[serde(default)]
    pub data_rev: u64,
    pub session_id: String,
    pub mode: SessionMode,
    pub title: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub orig_cwd: String,
    pub bash: String,
    pub palette: Vec<PaletteCategory>,
    pub nodes: Vec<NodeView>,
    pub wires: Vec<WireView>,
    pub snap_rules: SnapRules,
    pub scopes: HashMap<u32, NodeScope>,
    pub problems: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken_bundles: Vec<BrokenBundleView>,
    #[serde(default)]
    pub effects: Vec<EffectReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard_rail: Option<GuardRailSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scratch: Option<ScratchInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<RunResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_node_id: Option<u32>,
    #[serde(default)]
    pub has_interactive: bool,
    #[serde(default)]
    pub has_breakpoints: bool,
    #[serde(default)]
    pub stale_count: usize,
    #[serde(default)]
    pub cached_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug: Option<DebugView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subgrid: Option<SubGridView>,
    #[serde(default)]
    pub starter_kdl: String,
    #[serde(default)]
    pub starter_run_sh: String,
    #[serde(default)]
    pub starter_readme_md: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materialized_bundle: Option<BundlePathsView>,
    pub can_undo: bool,
    pub can_redo: bool,
}
