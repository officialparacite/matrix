# Matrix Core Philosophy — Unix Semantics, Tactile Craft

Matrix is a visual Bash & Unix pipeline workshop inside CATALYST. It borrows tactile interaction craft from modern modular editors **only where that craft serves Unix** — never at the expense of real Unix semantics.

---

## 1. The Unix Rules We Never Break

### Three Native Unix Channels + Receiving-Port Adapters
Real Unix speaks three native channels:
1. **Streams (`stdin` / `stdout` / `stderr`)** — flowing bytes and lines (`|`, `<`, `>`, `2>`).
2. **Values & Lists (Args / `$VAR` / arrays)** — flags, formatted strings, and globs (`$HOST`, `--flag "$VAL"`, `*.log`).
3. **Exit Status (`0` = ok, `!= 0` = fail)** — control flow (`&&`, `||`, `if`, `while`).

Wires carry Unix streams or exit status, and each **receiving input port** declares its `mode` in `.toml` to decide how `matrix-core` compiles incoming wires into idiomatic Bash:

| Receiving port `mode` | From command stream (`wc -l`) | From `var=` (`$VAR`) |
|---|---|---|
| `stdin` | `upstream \| cmd` | `{ VAR=...; printf '%s\n' "$VAR"; } \| cmd` |
| `arg` | `cmd "$(upstream)"` | `VAR=...` hoisted above → `cmd "$VAR"` |
| `int` | `cmd -n "$(( $(upstream) ))"` *(or `$(upstream)` inside `(( ))`)* | `VAR=...` hoisted above → `"$(( ${VAR:-0} ))"` *(or `${VAR:-0}` inside `(( ))`)* |
| `each_line` | `upstream \| while IFS= read -r item; do ...; done` | `printf '%s\n' "$VAR" \| while IFS= read -r item; do ...; done` |
| `trigger` | `upstream && cmd` *(never swallows stdout with `>/dev/null`)* | `VAR=... && cmd` |

When a single stream feeds multiple `arg` / `int` inputs (fan-out), `matrix-core` hoists `_v1=$(upstream)` once so the producer never runs twice.

### Stdout Flows Naturally
- The tail of a pipeline writes to `stdout` automatically (`ls | grep foo` stays `ls | grep foo`).
- Matrix never forces a mandatory "Terminal Out" sink or inserts silent `>/dev/null` on `&&` triggers. Silencing output is always an explicit Unix choice (`> /dev/null`).

### The `.sh` Script Is Always Portable Truth (Zero Lock-In)
- **Law 1 (Lossless Round-Trip):** Opening an existing script and closing untouched changes zero bytes.
- **Law 2 (Idiomatic Export):** Graphs compile to clean, readable, standalone Bash that runs on any Linux box without Matrix installed.
- **Zero Inspector Pollution:** `Scope`, `Solo`, and live preview are purely observational — never emit `tee`, `mktemp`, or telemetry hooks just for inspection.

### Honest Safety & Composability
- **Pure transforms** (`grep`, `sed`, `awk`, `sort`, `head`, `wc`, `math`, `compare`) preview live automatically.
- **Side-effect commands** (`mkdir`, `tee`, file writes, network mutations, dynamic `bash -c`) carry `effect = "changes"`, stand out visually with an orange border + target summary, pause live preview, and execute only on explicit **`Run [^R]`**.
- **Never auto-coerce streams into `eval` / `bash -c`.**
- **Do one thing well:** Every built-in and custom user node uses the exact same `.toml` + Bash manifest.

---

## 2. What We Borrow vs. What We Reject

- **Borrow:** Direct manipulation (flush docking, drag-to-splice on pipes, polyline wire knife, magnetic port snap, zoom-matched grid), inline editing, live `Scope` taps, `Solo` stage isolation, and collapsible Sub-Grids so huge scripts stay clean.
- **Reject:** Mandatory output sinks, fake audio-clock abstractions, hidden non-Unix runtimes, or anything that makes exported Bash ugly or opaque.

---

## 3. The 3-Question Feature Filter
Before shipping any new node, gesture, or codegen rule:
1. *Does it compile to clean, idiomatic Bash a human engineer would actually write?*
2. *Does it honor Unix streams, exit codes, variables, and explicit side effects?*
3. *Does it make building real scripts faster for both beginners and power users without hiding the real tool?*
