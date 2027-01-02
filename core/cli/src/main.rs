//! `matrix-core` CLI wrapper around `matrix-engine`.
//!
//! Subcommands:
//!   matrix-core cmd --session ID --json '{...}'   Dispatch a MatrixCommand -> GraphView JSON
//!   matrix-core open FILE [--collapsed]           Inspect any .sh file as GraphView JSON
//!   matrix-core parse-line TEXT                   Preview bash line as GraphView JSON
//!   matrix-core nodes [--cwd DIR]                 List palette categories & nodes as JSON
//!   matrix-core flags --node-type T [--query Q]   Suggest CLI flags from `<cmd> --help`
//!   matrix-core doctor                            Check shfmt v3, bash, runtime dirs
use matrix_engine::nodes::NodeRegistry;
use matrix_engine::ops::{build_view, dispatch_command};
use matrix_engine::preview::suggest_cli_flags;
use matrix_engine::protocol::{MatrixCommand, SessionMode};
use matrix_engine::quoting::suggest_paths;
use matrix_engine::session::SessionData;
use matrix_engine::shfmt::{parse_bash_to_graph, shfmt_version};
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

fn flag_val(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
}

fn run_cmd(args: &[String]) -> Result<String, String> {
    let sid = flag_val(args, "--session").unwrap_or_else(|| "default".to_string());
    let json_raw = if let Some(j) = flag_val(args, "--json") {
        j
    } else if let Some(path) = flag_val(args, "--json-file") {
        std::fs::read_to_string(&path).map_err(|e| format!("read {path}: {e}"))?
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
    let file = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .cloned()
        .ok_or("usage: matrix-core open FILE [--collapsed]")?;
    let collapsed = args.iter().any(|a| a == "--collapsed");
    let cwd = std::path::Path::new(&file)
        .parent()
        .and_then(|p| p.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(".")
        .to_string();
    let sid = format!("open-{}", std::process::id());
    let view = dispatch_command(
        &sid,
        MatrixCommand::OpenSession {
            session_id: sid.clone(),
            mode: SessionMode::File,
            cwd,
            cmd: None,
            file: Some(file),
            spool_path: None,
            edited_stage: false,
            start_collapsed: collapsed,
            resume: false,
            block_id: None,
            stage: 0,
            exit_code: None,
            total_lines: None,
        },
    )?;
    matrix_engine::session::delete_session(&sid);
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

fn run_parse_line(args: &[String]) -> Result<String, String> {
    let text = args.join(" ");
    let reg = NodeRegistry::load(None);
    let graph = parse_bash_to_graph(&text, &reg, false)?;
    let sess = SessionData {
        session_id: "parse".into(),
        mode: SessionMode::Scratch,
        title: "preview".into(),
        cwd: ".".into(),
        orig_cwd: ".".into(),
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
        debug: None,
    };
    let view = build_view(&sess, &reg, Vec::new());
    serde_json::to_string(&view).map_err(|e| e.to_string())
}

fn run_nodes(args: &[String]) -> Result<String, String> {
    let cwd = flag_val(args, "--cwd");
    let reg = NodeRegistry::load(cwd.as_deref());
    serde_json::to_string(&reg.to_palette_views()).map_err(|e| e.to_string())
}

fn run_flags(args: &[String]) -> Result<String, String> {
    let query = flag_val(args, "--query").unwrap_or_default();
    let subcmd = flag_val(args, "--subcmd");
    let bin = if let Some(b) = flag_val(args, "--cmd") {
        b
    } else if let Some(nt) = flag_val(args, "--node-type") {
        let reg = NodeRegistry::load(None);
        reg.primary_binary(&nt).unwrap_or_default()
    } else {
        return Err("usage: matrix-core flags (--node-type TYPE | --cmd BIN) [--subcmd S] [--query Q]".into());
    };
    let hints = suggest_cli_flags(&bin, subcmd.as_deref(), &query);
    serde_json::to_string(&hints).map_err(|e| e.to_string())
}

fn run_paths(args: &[String]) -> Result<String, String> {
    let cwd = flag_val(args, "--cwd").unwrap_or_else(|| ".".to_string());
    let query = flag_val(args, "--query").unwrap_or_default();
    let limit = flag_val(args, "--limit")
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
