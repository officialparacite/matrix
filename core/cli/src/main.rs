//! `matrix-core` CLI wrapper around `matrix-engine`.
//!
//! Subcommands:
//!   matrix-core cmd --session ID --json '{...}'              Dispatch a MatrixCommand -> GraphView JSON
//!   matrix-core open [--collapsed] [--] FILE                 Inspect any .sh file as GraphView JSON (read-only)
//!   matrix-core parse-line [--cwd DIR] [--] TEXT             Preview bash line as GraphView JSON
//!   matrix-core nodes [--cwd DIR]                            List palette categories & nodes as JSON
//!   matrix-core flags (--node-type T | --cmd BIN) [--subcmd S] [--query Q]
//!   matrix-core paths [--cwd DIR] [--query Q] [--limit N]    Suggest filesystem paths as JSON
//!   matrix-core doctor                                       Check shfmt v3, bash, runtime dirs
use matrix_engine::nodes::NodeRegistry;
use matrix_engine::ops::{build_view, dispatch_command};
use matrix_engine::preview::suggest_cli_flags;
use matrix_engine::protocol::{Diagnostic, MatrixCommand, SessionMode};
use matrix_engine::quoting::suggest_paths;
use matrix_engine::session::SessionData;
use matrix_engine::shfmt::{parse_bash_to_graph, shfmt_version};
use std::collections::HashMap;
use std::io::Read;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: matrix-core <cmd|open|parse-line|nodes|flags|paths|doctor> [...]");
        std::process::exit(2);
    }
    let res = match args[0].as_str() {
        "cmd" => run_cmd(&args[1..]),
        "open" => run_open(&args[1..]),
        "parse-line" => run_parse_line(&args[1..]),
        "nodes" => run_nodes(&args[1..]),
        "flags" => run_flags(&args[1..]),
        "paths" => run_paths(&args[1..]),
        "doctor" => run_doctor(),
        other => Err(format!("unknown subcommand '{other}'")),
    };
    match res {
        Ok(json) => println!("{json}"),
        Err(msg) => {
            let err = serde_json::json!({ "error": "failed", "message": msg });
            println!("{err}");
            std::process::exit(1);
        }
    }
}

/// Token-stepping flag parser so values matching flag names (e.g. `--query --cmd`)
/// are never misinterpreted as flags.
fn parse_flags(args: &[String], value_flags: &[&str], bool_flags: &[&str]) -> (HashMap<String, String>, Vec<String>, Vec<String>) {
    let mut vals = HashMap::new();
    let mut bools = Vec::new();
    let mut pos = Vec::new();
    let mut i = 0;
    let mut after_eoo = false;
    while i < args.len() {
        let a = args[i].as_str();
        if !after_eoo && a == "--" {
            after_eoo = true;
            i += 1;
            continue;
        }
        if !after_eoo && value_flags.contains(&a) {
            if i + 1 < args.len() {
                vals.insert(a.to_string(), args[i + 1].clone());
                i += 2;
                continue;
            }
        } else if !after_eoo && bool_flags.contains(&a) {
            bools.push(a.to_string());
            i += 1;
            continue;
        }
        pos.push(args[i].clone());
        i += 1;
    }
    (vals, bools, pos)
}

fn run_cmd(args: &[String]) -> Result<String, String> {
    let (flags, _, _) = parse_flags(args, &["--session", "--json", "--json-file"], &[]);
    let sid = flags
        .get("--session")
        .cloned()
        .unwrap_or_else(|| "default".to_string());
    let json_raw = if let Some(j) = flags.get("--json") {
        j.clone()
    } else if let Some(path) = flags.get("--json-file") {
        std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?
    } else {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("read stdin: {e}"))?;
        s
    };
    let cmd: MatrixCommand =
        serde_json::from_str(&json_raw).map_err(|e| format!("invalid command JSON: {e}"))?;
    let view = dispatch_command(&sid, cmd)?;
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

fn run_open(args: &[String]) -> Result<String, String> {
    let (_, bools, pos) = parse_flags(args, &[], &["--collapsed"]);
    let file = pos
        .into_iter()
        .next()
        .ok_or("usage: matrix-core open [--collapsed] [--] FILE")?;
    let collapsed = bools.iter().any(|b| b == "--collapsed");
    let raw_bash = std::fs::read_to_string(&file).map_err(|e| format!("failed to read {file}: {e}"))?;
    let cwd = std::path::Path::new(&file)
        .parent()
        .and_then(|p| p.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(".")
        .to_string();
    let title = std::path::Path::new(&file)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("script.sh")
        .to_string();
    let reg = NodeRegistry::load(Some(&cwd));
    let mut problems = Vec::new();
    let graph = match parse_bash_to_graph(&raw_bash, &reg, collapsed) {
        Ok(g) => g,
        Err(e) => {
            problems.push(Diagnostic {
                severity: "error".into(),
                message: e,
                node_id: None,
                help: Some("Opened verbatim inside a Script node".into()),
            });
            let mut g = matrix_engine::graph::GraphState::new();
            g.original_source = Some(raw_bash.clone());
            let mut fields = reg.default_fields("script");
            fields.insert("code".into(), serde_json::Value::String(raw_bash.clone()));
            let nid = g.alloc_node_id();
            g.nodes.push(matrix_engine::graph::GraphNode {
                id: nid,
                node_type: "script".into(),
                gx: 2,
                gy: 2,
                fields,
                span: Some((0, raw_bash.len())),
                ..Default::default()
            });
            g
        }
    };
    let sess = SessionData {
        session_id: format!("open-{}", std::process::id()),
        mode: SessionMode::File,
        title,
        orig_cwd: cwd.clone(),
        cwd,
        origin_cmd: None,
        file: Some(file),
        spool_path: None,
        edited_stage: false,
        pinned_node_id: None,
        rev: 1,
        data_rev: 1,
        graph,
        undo: Vec::new(),
        redo: Vec::new(),
        undo_pins: Vec::new(),
        redo_pins: Vec::new(),
        scratch: None,
        last_run: None,
        subgrid_stack: Vec::new(),
        debug: None,
        view_cache: None,
    };
    let view = build_view(&sess, &reg, problems);
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

fn run_parse_line(args: &[String]) -> Result<String, String> {
    let (flags, _, pos) = parse_flags(args, &["--cwd"], &[]);
    let cwd = flags.get("--cwd").cloned().unwrap_or_else(|| ".".to_string());
    let text = pos.join(" ");
    let reg = NodeRegistry::load(Some(&cwd));
    let graph = parse_bash_to_graph(&text, &reg, false)?;
    let sess = SessionData {
        session_id: "parse".into(),
        mode: SessionMode::Scratch,
        title: "preview".into(),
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
        undo_pins: Vec::new(),
        redo_pins: Vec::new(),
        scratch: None,
        last_run: None,
        subgrid_stack: Vec::new(),
        debug: None,
        view_cache: None,
    };
    let view = build_view(&sess, &reg, Vec::new());
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

fn run_nodes(args: &[String]) -> Result<String, String> {
    let (flags, _, _) = parse_flags(args, &["--cwd"], &[]);
    let cwd = flags.get("--cwd").map(|s| s.as_str());
    let reg = NodeRegistry::load(cwd);
    serde_json::to_string(&reg.to_palette_views()).map_err(|e| e.to_string())
}

fn run_flags(args: &[String]) -> Result<String, String> {
    let (flags, _, _) = parse_flags(args, &["--query", "--subcmd", "--cmd", "--node-type"], &[]);
    let query = flags.get("--query").cloned().unwrap_or_default();
    let subcmd = flags.get("--subcmd").map(|s| s.as_str());
    let bin = if let Some(b) = flags.get("--cmd") {
        b.clone()
    } else if let Some(nt) = flags.get("--node-type") {
        let reg = NodeRegistry::load(None);
        reg.primary_binary(nt).unwrap_or_default()
    } else {
        return Err("usage: matrix-core flags (--node-type TYPE | --cmd BIN) [--subcmd S] [--query Q]".into());
    };
    let hints = suggest_cli_flags(&bin, subcmd, &query);
    serde_json::to_string(&hints).map_err(|e| e.to_string())
}

fn run_paths(args: &[String]) -> Result<String, String> {
    let (flags, _, _) = parse_flags(args, &["--cwd", "--query", "--limit"], &[]);
    let cwd = flags.get("--cwd").cloned().unwrap_or_else(|| ".".to_string());
    let query = flags.get("--query").cloned().unwrap_or_default();
    let limit = flags
        .get("--limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(12);
    let hints = suggest_paths(&cwd, &query, limit);
    serde_json::to_string(&hints).map_err(|e| e.to_string())
}

fn run_doctor() -> Result<String, String> {
    let shfmt = shfmt_version()?;
    let reg = NodeRegistry::load(None);
    let count = reg.all().count();
    Ok(serde_json::json!({
        "ok": true,
        "shfmt": shfmt,
        "nodes_loaded": count,
        "sessions_dir": matrix_engine::session::sessions_dir(),
        "scratch_dir": matrix_engine::session::scratch_dir(),
    })
    .to_string())
}
