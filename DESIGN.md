# Matrix: design

Matrix is a node canvas for bash in Herdr, modeled on the Grid in Bitwig Studio. Nothing is built yet. This document is the plan to build from.

## 0. How to read this

- **Decided:** the owner decided it. Build it as written.
- **Recommended:** a proposal the owner has seen but not decided. It's the default plan. Confirm with the owner before building a phase that depends on it.
- **New:** detail first written in this document and not discussed yet. Treat it as a starting point, and ask before building on it.
- Section 17 lists the open decisions. Section 18 says how the owner wants the work done. The appendix lists facts that were checked, and how.
- One example runs through the whole document: `cat 'my logs'/*.log | grep -i 'error' | wc -l`, on a folder `my logs` with 3 log files and 42 lines that mention "error". Its nodes are Read, Keep lines and Count lines.

## 1. Goal

**Decided:**
- Matrix makes the terminal far easier for beginners. RAM (the owner's Herdr layout) already has Files for everyday file work. Matrix adds building complex and huge scripts without learning bash first.
- Pros use it for huge scripts too. Big bash gets hard to read, and arrays are painful.
- It should become the go-to way to write bash for beginners and pros. It should change how bash programs are written and be a gateway into programming.
- Seeing the data at every step makes the output checkable and deterministic.
- Typing must build nodes, because dragging is slow.
- **Matrix explains itself.** Someone who has never seen it figures it out without a tutorial, the way the owner learned Bitwig's Grid. This rule sits above every other part of this document.
- **Nothing is hidden.** Anyone can look into how a node is built, because underneath it's plain bash.
- The UI is beautiful and elegant, like Bitwig's Grid or better. Everything depends on how good the UI is and how it feels to use.

**Recommended:** Mac and Linux are both full targets, as for the owner's other Herdr tools. Windows isn't a target.

## 2. Parts and names

**Decided:**
- **Matrix** is the tool and its canvas.
- **The model:** everything in bash is text and every node is a command, the way everything in the Grid is a signal.
- **Both directions:** any .sh file opens as nodes, and building with nodes gives a plain .sh file. Every file starts as one Script node. Anything Matrix can't map stays a Script node, and node types get added over time.
- **matrix-core** is a Rust program that does the heavy lifting, the way rift does for RAM's review panel. The canvas is a Herdr mod in JavaScript, because Herdr mods can only be JavaScript. It calls matrix-core and draws what comes back.
- **Bash:** Matrix ships the latest bash as its own program, not built into another binary.
- **Nodes:** Matrix ships factory nodes, and people make their own nodes with bash and save them.

**Recommended:**
- `matrix-bash` is the shipped bash. Scripts Matrix creates start with `#!/usr/bin/env matrix-bash`.
- `matrix run FILE` runs a script in a terminal with Matrix's error reports. It's matrix-core under a second name.
- Matrix lives inside Herdr first. A standalone GPUI app comes only if the render probe (phase 0) or reaching people outside Herdr forces it. matrix-core would then become a library inside that app.
- A Matrix project is a folder. Its .sh files are the program, and a `.matrix/` folder inside holds what isn't code. Converting to bash means taking the .sh files; converting from bash means opening them. There's no separate project file, because a second copy of the program would drift.

**New:**
- The repository lives at `~/Desktop/Projects/matrix`:
  ```
  matrix/
    DESIGN.md   this document
    core/       matrix-core, a Rust crate (binary matrix-core; matrix is a link to it)
    nodes/      factory nodes, one TOML file per node type
    mod/        the Herdr mod: mod.json, main.js and its modules
    tests/      Python end-to-end tests, the script corpus, the mod's stub tests
  ```
- **Installed files:**
  - `~/.local/bin/matrix-core` and `~/.local/bin/matrix`, linking to the release build (as rift is installed)
  - `~/.local/bin/matrix-bash`
  - the mod, at `~/.config/herdr-app/mods/matrix`
- **The project's `.matrix/` folder:**
  ```
  .matrix/
    pins/        pinned cable data (kept in git: they work as tests)
    picks/       recorded picks from interactive nodes
    nodes/       user nodes saved for this project only
    notes.json   notes on this project's nodes (kept in git: they're its help)
    cache/       kept output from the last runs
    .gitignore   contains: cache/
  ```

## 3. One example from start to finish

**Recommended:**

A beginner wants to know how many lines in their log files mention "error". The logs are in a folder called `my logs`.

1. They open the bar and type "read", then "keep", then "count". Each word finds a node, and each node they pick goes after the selected one.
2. They fill in fields instead of flags. Read gets `my logs/*.log` and shows a badge saying 3 files. Keep lines gets `error`, with ignore case ticked.
3. The canvas shows:
   ```
   [ Read: my logs/*.log ]  ──▶  [ Keep lines: error  ☑ ignore case ]  ──▶  [ Count lines ]
     3 files                                                                  42
   ```
   and the file holds:
   ```bash
   cat 'my logs'/*.log | grep -i 'error' | wc -l
   ```
   The tool put quotes around `my logs` because of the space, and left the `*` outside them so it still matches files.
4. They pin the cable after Read. Later they untick ignore case. Count drops from 42 to 30 and turns red before anything runs again, because the 12 lines that said "Error" or "ERROR" no longer match.
5. Another day they type the folder as `my log`. The run stops at Read, which turns red with this report:
   ```
   error: Read found no files (cat exited 1)
    --> logs.sh:1:5
     |
   1 | cat 'my log'/*.log | grep -i 'error' | wc -l
     |     ^^^^^^^^^^^^^^ there's no folder called "my log"
     |
     = note: the pipe kept going, so Count lines got nothing and printed 0
     = help: did you mean "my logs"? It has 3 .log files
   ```
   Plain bash prints cat's error, then 0, and still ends with exit code 0, as if it worked.
6. They zoom into Keep lines to see what it's made of: the line `grep -i 'error'`, the same text that's in the file.

## 4. Foundation

### 4.1 One signal: text

**Decided:** everything on a cable is text, and every node is a command. This is the way everything in Bitwig's Grid is a signal, and any out port connects to any in port.

**Recommended:** what differs is when the text arrives, and that decides the bash Matrix writes:
- **As it's made (a stream):** text flows while the command runs. In bash: stdin, stdout, stderr and pipes.
- **All at once (a value):** the whole text, kept after the command ends. In bash: variables, arguments and `$(...)`.
- **Item by item (a list):** several texts in order. In bash: arrays, `"$@"` and the files a `*` matches. A map is a list whose items have names (an associative array).
- **Once, at the end (a status):** the number a command exits with, where 0 means ok. In bash: `$?`, `&&`, `||` and `if`.

A list is a stream that has finished, and a stream is a list still arriving. It's like the Grid, where the same signal is modulation when it's slow and audio when it's fast.

Any output connects to any input, except a cable that closes a circle (4.2). When text has to change how it travels, Matrix converts it on the cable, marks the spot, and writes the bash:
- **Stream to list:** `mapfile -t files < <(command)`, then `wait $!` to keep the command's exit code.
- **List to stream:** `(( ${#files[@]} )) && printf '%s\n' "${files[@]}"`. The check matters, because printf on an empty list prints one empty line.
- **Stream to value:** `x=$(command)`, which drops the newlines at the end of the text.
- **Value to stream:** `printf '%s\n' "$x"`.
- **List to a field:** `"${files[@]}"`, so each item is one argument and a file name with a space stays one file.
- **Value to a field:** `"$x"`.
- **Status to value:** `$?`, read right after the command.

Matrix adds no types that bash doesn't have. It makes bash's own conversions visible, because that's where bash's worst bugs are. Each of these was checked on bash 5.3:
- `$(...)` drops the newlines at the end of the text.
- An unquoted `$x` holding `my logs` becomes two arguments, `my` and `logs`.
- An empty list printed with `printf '%s\n'` gives one empty line.
- Math on `abc` treats it as 0, so `x=abc; echo $((x + 1))` prints 1.

A value can carry a label saying what its text means:
- **A number** gets checked before Matrix does math with it.
- **A path** gets the guard rails and the file-count badge.

Labels aren't types. Nobody needs the words stream, value, list or status. People see a cable's look and its data, and hovering a cable names it in the hint bar.

**New:** a number made from a stream has its spaces trimmed. The Mac's `wc -l` pads its output to 8 characters (`       2`), and Linux's doesn't.

### 4.2 Cables that loop back

**Recommended:** a cable that goes from a node back to an earlier node closes a circle. Bash has three kinds of circle, and each gets its own rule.

1. **At the same moment.** A's output goes into B while B's output goes back into A, and both run at once. Bash can only build this with a named pipe, and it usually goes wrong in one of two ways. Each command waits for the other to go first, so both hang forever, or text bounces between them without end. Matrix refuses this cable: it turns red, and dropping it offers to put a Repeat node there.
2. **Round by round.** One round's output becomes the next round's input, like fetching the next page until there are no more, or retrying until something works. This is the useful kind. Audio feedback works the same way: the signal comes back a moment later, never in the same instant.
   - Only a Flow node (Repeat, Retry, For each) can carry a cable backward, and it hands over the previous round's text.
   - Every loop has two limits shown on the node: the most rounds it may run, and a time limit.
   - A loop that hits a limit stops the run with an error report that names the loop and shows the last round's data.
   ```bash
   next=$first_page
   round=0
   while [[ -n $next ]]; do
     (( ++round <= 100 )) || { echo "Get pages: stopped after 100 rounds" >&2; exit 1; }
     next=$(curl -s "$next" | jq -r '.next // empty')
   done
   ```
   This loop was checked with a stand-in for curl. With 3 pages, it finished after 3 rounds. With 500 pages, it stopped after 100 rounds with the message and exit status 1.
3. **Through a file.** A node writes a file that the same pipe reads. Bash empties the file named after `>` before the command starts, so this either loses the data or never ends. Both happened on the owner's Mac:
   - `sort notes.txt > notes.txt` left notes.txt empty.
   - `cat *.log > all.log`, with all.log already in the folder, read its own output and kept growing the file. Linux's cat refuses this case, but the Mac's doesn't.

   The path label lets Matrix see this coming, even through a `*`:
   - **Write nodes from the palette** always write a temporary file first. Once the pipe has finished without errors, they move it over the original and keep the original's permissions.
   - **In a script Matrix reads,** the node turns red and offers the same fix, or offers to leave the output file out of the `*`.

**Streams that never end** aren't circles, but they're the same danger: `yes` or `tail -f` keep producing text. Every run has a time limit, and the taps that keep cable data have a size cap.

### 4.3 The block every node is made from

**Decided:** nothing in a node is hidden. What it writes is plain bash that anyone can read.

**Recommended:** every node, from Count lines to the Script node, is described by the same seven things:

1. **Ports:** inputs and outputs, each with a kind from 4.1. A node is a command, so its ports start from a command's: arguments and stdin go in, and stdout, stderr and status come out. A node can also keep a value or list for later.
2. **Fields:** its settings (arguments and switches), each with a kind.
3. **Effect:** one of four:
   - pure: it only reads its inputs
   - reads the world: network, clock, randomness, the disk
   - changes the world: writes, deletes, sends
   - needs a person: fzf, `read`, vim
4. **Writing:** the bash it produces from its fields.
5. **Reading:** the bash it recognizes, so explode can turn text back into this node.
6. **Exit codes:** what each one means. For grep, 0 means it found lines, 1 means it found none, and 2 means it failed.
7. **Help:** the node's notes (4.8): what it does in plain words and what each field, switch and port does, plus a small example.

Every later feature uses these seven:
- Previews and pins rerun only pure nodes.
- Guard rails stop at nodes that change the world.
- Determinism icons mark nodes that read the world.
- Nodes that need a person run in a terminal tab.
- Error reports use the exit codes.
- Explode uses the reading.
- F1 help uses the help.

The Script node is the same block. It has stdin, stdout, stderr and status ports, and writes its text as it is. Its effect is unknown, so it's treated as changing the world until someone marks it otherwise.

**New: node files.** Each node type is one TOML file. Factory nodes and user nodes use the same format. Here's Keep lines:

```toml
id = "keep-lines"
name = "Keep lines"
family = "filters"
effect = "pure"
summary = "Keeps only the lines that contain some text."
words = ["grep", "filter", "find text", "match", "search lines"]

[[port]]
id = "in"
side = "in"
kind = "stream"
help = "lines come in here"

[[port]]
id = "out"
side = "out"
kind = "stream"
help = "only matching lines go out"

[[field]]
id = "text"
label = "text"
kind = "text"
default = ""
help = "text to look for"

[[field]]
id = "ignore_case"
label = "ignore case"
kind = "switch"
flag = "-i"
default = false
help = "also finds Error and ERROR"

[write]
bash = "grep {ignore_case} {text}"

[read]
command = "grep"
flags = { "-i" = "ignore_case", "--ignore-case" = "ignore_case" }
positional = ["text"]
end_of_options = "--"

[exit]
0 = { means = "found lines", failed = false }
1 = { means = "found none", failed = false }
2 = { means = "failed", failed = true }

[example]
input = ["error a", "Error b", "ok"]
```

- **`write.bash`** is plain bash with `{field}` slots:
  - a text slot becomes one quoted argument
  - a switch slot becomes its flag when on, and nothing when off
  - a list slot becomes one argument per item
- **A new Keep lines works at once:** with no text it writes `grep ''`, which keeps every line, so the node shows data the moment it lands.
- **`read`** says which bash this node recognizes. A flag it doesn't list makes that command a plain Command node instead.
- **`[exit]`** feeds the error reports. grep's 1 isn't a failure.
- **`summary` and each `help` are the node's notes** (4.8). F1 help's arrows show them.
- **The example's output isn't stored.** matrix-core works it out by running the node on the example input.

### 4.4 Families and help

**Decided:** select a node and press F1, as in Bitwig's Grid. A help window opens with a live copy of the node and arrows pointing at each of its parts, saying what each one does.

For Keep lines, it looks like this:

```
Keep lines: keeps only the lines that contain some text

                          text to look for
                                  │
                                  ▼
lines come in ──▶ [ Keep lines: error   ☑ ignore case ] ──▶ only matching lines go out
                    grep -i 'error'           ▲
                          ▲                   └── also finds Error and ERROR
                          └── the bash this node writes

example   in:  error a        out:  error a
               Error b              Error b
               ok
```

**Recommended:**
- **The copy is live.** It's the real node, drawn by the same code as the canvas. Untick ignore case in the help window and the node on the canvas changes too, and the example's output drops to just `error a`.
- **The arrows cover every part:** each field and switch, each port, and the bash under the node. They're drawn the same way as cables. Each arrow's text is that part's note (4.8).
- **The example runs on real data where it's safe.** For a pure node with data on its cables, the example runs on that data. Other nodes show their example without running it.
- **There's a second way in.** A small ? on the selected node opens the same window. On a Mac keyboard, F1 dims the screen unless you hold fn, so F1 can't be the only way.
- **With nothing selected,** F1 opens Matrix's key list, the same as F1 in RAM's Files.
- **A command without a node** (inside a Script node) shows its man page. Matrix doesn't run it with `--help`, because a command that doesn't understand `--help` could run for real.
- **The Inspector (13.2)** shows what came in and what went out of the selected node.

**Recommended: families.** Like Bitwig's Grid, the palette groups nodes by what they do, and each family has a color and an icon. Families mostly line up with effects, so a node's color also tells you whether it's safe to preview.
- **I/O:** the script's own arguments, input, output, errors and exit code.
- **Sources** (make data, like oscillators; they read the world): Read file, Find files, List folder, Download, Date and time, Random.
- **Filters** (keep or drop lines; pure): Keep lines, Drop lines, First, Last, Unique, Sort.
- **Shapers** (change the text; pure): Replace, Change case, Take columns, Pick from JSON, Split, Join.
- **Math** (pure): Count, Add, Sum a column, Smallest, Largest, Compare numbers.
- **Logic** (status in and out; pure): If, And, Or, Not, Compare text, File exists, Match pattern.
- **Flow:** For each, Repeat, Retry, Run side by side, Wait, Time limit. These are the only nodes that can carry a cable backward.
- **Data** (lists and maps; pure): Make list, Add item, Length, Get item, Look up.
- **Files** (change the world): Write, Append, Copy, Move, Rename, Delete, Make folder.
- **Network** (changes the world): Send, Run on another machine.
- **Interactive** (needs a person): Pick, Ask, Confirm, Edit, Page.
- **Display** (like Bitwig's Oscilloscope): Peek at a cable, and Check, which stops the run when data doesn't match. Notes aren't nodes: they sit on nodes (4.8).
- **Structure:** Script node, Command, Sub-grid, Module, Inside folder.

Inside folder is a frame around nodes that run in another folder. In bash it's `( cd "dir" && ... )`. It makes `cd` visible: a bare `cd` changes the folder for everything after it, and no cable can show that.

### 4.5 The first nodes

**Recommended:**
- **Names and fields:** a node shows one or two plain words with the real command under them. It has fields and switches instead of flags.
- **Reading back:** `grep -i 'error'` reads back from the file as Keep lines with ignore case ticked. A flag the node doesn't know (`grep -P`) leaves it as a plain grep node showing its text.
- **What the palette makes, explode must read back.** Otherwise a beginner's For each node would come back as a Script node the next time the file opens. So the first set covers pipes, `&&` and `||`, and For each file.
- **Split button:** a Script node that Matrix can split shows one, so the key isn't the only way.

**New:** node files get written in this order. Phase 1 needs the first group.
- **Phase 1:**
  - Script
  - Command: any command without a node file, with its name and arguments as text
  - Read file (`cat`)
  - Keep lines (`grep`)
  - Count lines (`wc -l`)
  - Write file (`>`)
  - Append (`>>`)
  - For each file
  - And (`&&`)
  - Or (`||`)
- **Later:**
  - Input (the script's stdin)
  - Arguments (`"$@"`, `$1`, ...)
  - Show (`printf '%s\n'`)
  - Drop lines (`grep -v`)
  - First (`head -n`) and Last (`tail -n`)
  - Sort
  - Unique (`awk '!seen[$0]++'`, which keeps the order)
  - Find files (`find ... -type f`, piped to `sort` so the order is the same every run)
  - Download (`curl -fsSL`)
  - Pick from JSON (`jq -r`)
  - If
  - Delete (`matrix-core trash`, section 11)
  - Inside folder
- **For each file** writes `for f in PATTERN; do [ -e "$f" ] || continue; ...; done`. The check skips the round bash would otherwise run with the pattern itself when nothing matches (checked: 0 rounds).

### 4.6 Factory nodes and user nodes

**Decided:**
- Matrix ships factory nodes, and people can make their own nodes with bash and save them.
- Saving a node means saving part of a bash script, whether it comes from another script or is written fresh.
- Anyone can look into how a node is built, because underneath it's plain bash.

**Recommended (New):**
- **Factory nodes** are the node files in the repository's `nodes/` folder. They're built into matrix-core and updated with each Matrix release. They can't be changed in place, but Duplicate turns any of them into an editable user node.
- **Making a user node:**
  - From a script: select some nodes, choose Save as node, name it, and tick which fields show on the new node.
  - From scratch: add an empty Script node, write the bash in it, and choose Save as node.
  - Either way, the bash becomes a node file in the same format as a factory node (4.3). Its `write.bash` is that bash with the ticked fields as slots. The cables going in and out become its ports, and you pick its family.
  - Its help is its notes: the ones on the nodes you saved, and on the fields and ports you kept (4.8).
- **Its effect comes from its parts.** A user node is pure only if every part is pure. Bash written from scratch starts as unknown until you set it, and unknown is treated as changing the world. So Matrix never reruns a user node by itself by accident.
- **Where it's saved:** `~/.config/matrix/nodes/` to use it everywhere, or the project's `.matrix/nodes/` for one project.
- **In the palette,** user nodes sit beside the factory nodes, marked as yours.
- **Using one** copies its bash into the script with the fields filled in, so the script stays self-contained. matrix-core recognizes that bash and shows it as the node again. If someone edits it past recognition, it shows as its plain nodes instead, and nothing breaks.
- **Factory updates are safe.** A node's bash is copied into the script, so updating the factory nodes never changes a script that's already written. Updates only change what new nodes write and how bash gets recognized.
- **Looking inside:** zooming into a node or pressing Enter shows what it's made of. A user node shows its nodes. A factory node shows its line of bash, and the Inspector can show its node file.
- **Copied or linked:** nodes are copied in, like presets. A module (section 10) is linked, so a change to it reaches every script that uses it.

### 4.7 Writing and reading bash

**Recommended:**
- The .sh file is the only copy of the program, and the canvas is a view of it. There's no export step.
- A canvas edit is a small text change. Text nobody touched stays byte for byte, comments included.
- Matrix adds nothing on its own to scripts it reads: no `set -euo pipefail`, and no quotes.
- The layout comes from the script: one row per statement, one column per pipe stage. Nothing about the layout is saved.
- Explode goes one level at a time: the file into statements, then a statement into its stages.

**New: parsing.**
- matrix-core runs `shfmt -ln bash --to-json` with the script on stdin.
- Every node in shfmt's JSON carries `Pos` and `End`, each with a byte `Offset`, a line and a column. Statements also carry their comments.
- shfmt's JSON format follows its version. So Matrix pins one shfmt version, and matrix-core checks `shfmt --version` when it starts.

**New: mapping.**
- **Statements and pipes:** each top-level statement is a row. A pipeline's commands are its stages, from left to right.
- **Control flow:** `&&` and `||` become status cables. A `for` loop over files becomes For each, with its body inside. Functions become sub-grids.
- **Commands:** a simple command becomes the node whose `read` matches it, or else a Command node. Anything else becomes a Script node holding its exact text.
- **Redirections:**
  - `> f` becomes Write file, and `>> f` becomes Append.
  - `< f` becomes Read file into stdin.
  - `2> f` becomes a stderr cable to a file.
  - `2>&1` becomes a mark on the cable.
- **Variables:** an assignment `x=$(...)` gives a value output, and plain uses of `$x` become cables from it.
- **Comments and here-docs:** comments show on the node below them (4.8). Here-docs stay Script nodes in v1.

**New: quoting.**
- A field becomes exactly one argument.
- Text made only of `A-Z a-z 0-9 _ . / = : , @ % + -` stays bare. Anything else gets single quotes, with a `'` inside written as `'\''`. Empty text becomes `''`.
- In a path field, `*`, `?` and `[...]` stay bare, and the runs between them get quoted. So `my logs/*.log` becomes `'my logs'/*.log`.
- A leading `~/` stays bare so it still expands.
- Text that starts with `-` gets the node's `end_of_options` (`--`) in front of it.

**New: editing.**
- The canvas asks matrix-core for an edit (section 14). matrix-core works out the text changes, applies them to a copy, and parses the copy again.
- If the copy doesn't parse, matrix-core refuses the edit with `breaks_bash`.
- If the file's hash no longer matches what the canvas last read, matrix-core refuses with `changed`, as rift does.
- Otherwise it writes the new text atomically: a temporary file, then a rename, keeping the file's mode.

**New: undo and outside edits.**
- **Undo:** the canvas keeps the texts it wrote. One key writes back the previous text. It's refused if the file changed in between, for example from an edit in nvim.
- **Outside edits:** the canvas watches the script's folder with Herdr's `watchFolder` and reopens the file when it changes. On Linux, `watchFolder` refuses trees of over 4096 folders, so the canvas then checks the file itself every second.
- **A file that doesn't parse** keeps the last good canvas, marked red, with the parse error shown as a report.

### 4.8 Comments and notes

**Decided:**
- There are two kinds of text you can put on a node. **Comments** are written into the bash script. **Notes** live only in Matrix and never reach the .sh file.
- A comment on a node is written on top of that node when the canvas becomes bash.
- Notes are the help manual for nodes you make. Everything follows the same simple rule: a node's help is its notes, whoever made the node.

**Recommended:**
- **Comments** are `#` lines in the .sh, right above the node's bash, so anyone who reads the script in an editor sees them. Bash has no place for a comment inside a command, so a comment belongs to a whole node.
  - **In the middle of a pipe,** Matrix breaks the line only before the commented stage. A comment "keep only the errors" on Keep lines writes:
    ```bash
    cat 'my logs'/*.log |
      # keep only the errors
      grep -i 'error' |
      wc -l
    ```
    The same works after `&&` and inside a loop's body. All three were checked on bash 3.2 and 5.3.
  - **Reading a script:** the `#` lines above a statement or a stage show on the node below them. Comment lines at the top of a file that describe the whole script belong to the script, and show in the Inspector when nothing is selected. A comment at the end of a line (`wc -l  # count them`) shows on the node that ends the line. Matrix itself only writes comments above.
- **Notes** can sit on a node, or on one of its fields or ports.
- **How they look:** a node's comment and note sit on top of it as tabs. A comment shows a `#` in the code's colors, because it's part of the bash. A note shows a speech-bubble mark in its own color (sand, `#e4d3a0`, in the mockup). Notes on fields and ports don't show on the canvas. They show as F1 help's arrows, and in the hint line when the part is hovered. Hovering a tab says where its text lives: "logs.sh, line 3" or "only in Matrix".
- **They belong to their node.** A comment or note moves with its node and goes when the node is deleted. Undo brings both back.
- **Switching kinds:** a note's right-click menu can write it into the script as a comment, and a comment's can take it out of the script and keep it as a note.
- **Notes are the help manual.** Take Count matches from section 10: Keep lines and Count lines saved as one node, with one field, word. Its notes:
  - on the node: "counts the lines that mention a word"
  - on the word field: "the word to look for, in any case"
  - on its out port: "a number"

  Saving the node writes them into its node file, as the node's `summary` and the `help` of the field and the port (4.3). F1 opens the help window with them as its title and arrows (4.4), and hovering the field shows its note in the hint line. Using the node in a script copies its bash and its comments into the script, but not its notes. F1 finds the notes in the node file.
- **One kind of help everywhere.** A factory node's help is its notes too, written by Matrix's makers. A module's help (section 10) is the comment at the top of its main script.

**New:**
- **Where a script's notes live:** `.matrix/notes.json` in the project, kept in git so the notes travel with the project. Each note records its file, its node's place (row and stage), a hash of the node's text, the part it's on (`node`, `field:<id>` or `port:<id>`) and its text. After an outside edit, matrix-core finds each note's node again the way it finds pins (section 8). A note it can't place shows as lost in the Inspector instead of vanishing.
- **Adding them:**
  - the right-click menu: Add comment, Add note
  - `#` on a selected node adds a comment (after the clash check in section 18)
  - a line typed into the bar that starts with `#` becomes a comment on the selected node
  - a key for notes is still open (section 17)

## 5. The bar and the palette

**Decided:** a Raycast-style bar. You type a bash line, see a preview, and the nodes land when you're done.

**Recommended:**
- **One window for both:** the bar is the palette too. Plain words find nodes ("count" finds Count lines), and bash builds them.
- **Always visible:** it sits at the top of the canvas, with its key shown beside it.
- **Preview first:** while you type, it shows the nodes it would make and their data. Enter puts them after the selected row, exactly as typed. The canvas doesn't change until then.
- **Half-typed text,** like a trailing `|` or an open quote, keeps the last nodes that parsed and draws the rest dim.
- **Editing a node:** opened on a selected node, the bar shows that node's bash for editing.

**New:**
- **Matching words:** words are matched against each node's `name`, `words` and command, and ranked the way fzf ranks.
- **`matrix-core parse-line`** handles the text. It first tries to parse the whole line. If that fails, it cuts back to the last `|`, `&&`, `||` or `;` outside quotes and tries again. It returns the nodes plus the unfinished rest.
- **The bar waits 100 ms** after the last key before asking matrix-core, because each call starts a program.
- **The preview only runs when it's safe:** every node in it must be pure, and there must be kept data to run it on (section 6).

## 6. Running

**Recommended:**
- **One run per pipeline:** a pipeline runs once, with taps on its cables, and never as one terminal per node. A command in its own terminal behaves differently: `ls` prints columns, and `git log` opens a pager.
- **Cable data on hover:** hovering a cable shows the data that went through it.
- **Progress:** between statements, the canvas shows which one is running.

**New:**
- **Opening a script runs nothing.**
- **Runs use a copy.** A run happens on an instrumented copy in a run folder (`$TMPDIR/matrix-run-<id>/`, mode 0700), never on the user's file. The example becomes:
  ```bash
  cat 'my logs'/*.log 2> >(matrix-core tap "$T/n1.err" >&2) \
    | matrix-core tap "$T/c1" \
    | grep -i 'error' 2> >(matrix-core tap "$T/n2.err" >&2) \
    | matrix-core tap "$T/c2" \
    | wc -l 2> >(matrix-core tap "$T/n3.err" >&2) \
    | matrix-core tap "$T/c3"
  __matrix_status row1 "${PIPESTATUS[@]}"
  ```
  - `matrix-core tap FILE` passes its input through. It keeps up to a size cap in FILE (1 MiB per cable to start) and counts the rest.
  - `__matrix_status` is defined at the top of the copy. It records each stage's exit code and returns the status the original pipeline would have had, honoring `pipefail` if the script set it. So `&&`, `||`, `if` and `set -e` behave as they do in the original.
  - **Progress:** a DEBUG trap writes only each command's line number to `$T/progress`. No arguments are written, so secrets in commands never reach a file. `set -T` carries the trap into functions.
  - The runner waits until every tap has closed before it writes the report.
- **Plain and instrumented runs must match.** On the whole test corpus, they must give the same output and exit code, including scripts that use `set -e` and `pipefail` (section 15). This is the hardest part of matrix-core.
- **Limits:** runs started from the canvas have a time limit, 60 s to start with. `matrix run` has none. When the limit hits, the runner kills the run's whole process group.
- **What runs without a click:**
  - **Pure nodes** rerun on kept or pinned data after every edit.
  - **Nodes that read the world** (Download, Find files, Date) run when you click them. Their output is kept in `.matrix/cache/`.
  - **Everything else** runs only when you click Run, after the guard rails (section 11). That covers nodes that change the world, nodes that need a person, and nodes with an unknown effect (Script, Command).
  - **awk and sed** count as pure only when their arguments contain none of `system`, `>`, `|`, `getline` or `-i`, and none of sed's `w` and `e` commands. Otherwise they wait for a click.
- **How the canvas runs things:** it calls `matrix-core run --background` through Herdr's exec, which returns at once with the run folder. The canvas then reads the folder's files as they grow, the way RAM's search does, and asks `matrix-core report` at the end.

## 7. Interactive commands

**Recommended:** the keyboard is one more input. There are four kinds of interactive command:
- **Pickers** like fzf take a list in and give your pick out.
- **Questions** like `read -p` turn your answer into a value for later nodes.
- **Full-screen programs** like vim, less or top take the screen until you quit, usually with no cable.
- **Password prompts** (sudo, ssh) are never recorded.

How Matrix handles them:
- **Terminal tab:** a run that reaches an interactive node happens in a terminal tab. The taps still write each cable to a file, so the canvas shows the data as usual.
- **Recorded picks:** picks are recorded the way Bitwig records automation. Later previews replay the pick, so the nodes after fzf keep updating without asking each time. A recorded pick that's no longer in the list turns its cable red.
- **Known commands:** RAM's list of programs that wait for you (`WAITING` in mods/ram/procs.js: nvim, less, htop, ssh, fzf and more) is the starting list.

**New:**
- **Opening the tab:** the tab comes from `tab.new`, running `exec matrix-core run --in-terminal ...`, so the tab closes when the run ends.
- **Saved picks** live in `.matrix/picks/<node>.txt`. Previews use the saved pick instead of running the picker.
- **matrix-core never runs an interactive command in a background run,** because there's no keyboard there. In a test, an fzf started without a terminal of its own sat waiting until it was stopped, which is one more reason every run has a time limit.

## 8. Pins and deterministic output

**Recommended:**
- **Pins:** pin a cable and Matrix keeps the data on it. After every edit, it reruns the pure nodes after the pin on that data. Any cable whose data changed turns red until you accept the new result with a key.
- **Pin icon:** hovering a cable shows a pin icon.
- **Determinism icons** go on nodes whose output can change: network, time, file order, randomness, and options that differ between the Mac and Linux. Nodes from the palette use stable forms by default; for example, Find files sorts its list.
- **ShellCheck's warnings** show on the node they're about.

**New:**
- **How a pin is stored:** the data goes in `.matrix/pins/<pin>.txt`, plus an entry in `.matrix/pins/pins.json` that says which cable the pin belongs to. The entry records the node's place (row and stage) and a hash of the node's text. After an edit, matrix-core finds the cable again from those two. A pin it can't place shows as lost in the Inspector.
- **`matrix-core check FILE`** reruns the pure nodes after each pin and lists every cable whose data changed. Accepting writes the new data into the pin.
- **Icons come from node files:** a node's "reads the world" effect, plus flags for time, randomness, file order and Mac/Linux differences.
- **ShellCheck:** `shellcheck -f json` gives each warning's line and column, and matrix-core maps them to nodes.

## 9. Errors

**Decided:** error reports like rustc's when something fails.

**Recommended:**
- **The report:** it shows the exact place in the bash, what the node received, a note, and a help line (section 3 shows one).
- **Middle-stage failures:** it finds a stage that failed in the middle of a pipe even when the pipe as a whole "succeeds". It does this through PIPESTATUS, using each node's exit-code meanings.
- **Where it shows:** under the red node in the canvas, and from `matrix run` in a terminal. The script itself stays plain bash.
- **Unknown errors:** anything not in the list of common errors shows stderr as it is, underlined, and an agent can explain it.

**New:**
- **Report data:** matrix-core builds each report as JSON: the node, the span, the exit code, the first lines of stderr, what came in, notes and help. The canvas draws it, and `matrix run` prints it in rustc's layout.
- **The list of common errors** is a data file. Each entry matches a pattern on stderr, an exit code and a command, and gives the plain words to show. The first entries:
  - no such file or directory
  - permission denied (126 when running a file that isn't executable)
  - command not found (127)
  - is a directory
  - argument list too long
  - no space left on device
  - curl's exit codes: 6 (couldn't resolve the host), 7 (couldn't connect), 22 (the server answered with an error, with `-f`), 28 (timed out)
  - jq's parse errors

  Each entry is checked against both the Mac's and Linux's wording.
- **"Did you mean" lines** compare a missing path with what's in its folder.

## 10. Big scripts: sub-grids and modules

**Decided:** sub-grids, and a whole project as one node, like modules in programming.

**Recommended:**
- **A sub-grid is a function.** Collapse Keep lines and Count lines into a sub-grid called Count matches, with one field named word, and the file gets:
  ```bash
  count_matches() (
    grep -i -- "$1" | wc -l
  )

  cat 'my logs'/*.log | count_matches error
  ```
  - Outside, it's one node with stdin, stdout and the word field.
  - Writing the body in `( )` instead of `{ }` runs it in a subshell, so a `cd` or a variable set inside stays inside (checked on bash 3.2).
- **A module is a whole project used as one node.** It's that project's main script, called by its path:
  ```bash
  "$here/modules/count-matches/main.sh" error
  ```
  It runs as its own program, with its own stdin, stdout, arguments and exit code.
- **A library module** is a file of functions that a project loads with `source`. Its functions show up in the palette.
- **Scripts you already have:** when explode reads one, its functions become sub-grids. A function that changes things outside itself (a `cd`, a variable set without `local`, an `exit`) gets an icon saying so.
- **Readable text too:** small, well-named functions also make the bash easier to read in nvim.

**New:** a script that calls modules sets `$here` at the top:
```bash
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
```

## 11. Guard rails

**Decided:** guard rails stop at misuse. Someone who runs `bash script.sh` and bypasses the shebang is on their own.

**Recommended:**
- **Delete and Move** list the files they'll touch before anything runs.
- **Delete goes to the Trash** by default, like `d` in RAM's Files. Permanent delete is its own red node, like `D`.
- **File feedback** is handled as in 4.2.
- **No `--help` on unknown commands.**
- **Nothing that changes the world runs without a click.**

**New:**
- **No `set -e`:** scripts Matrix writes keep bash's own behavior when something fails. The writer avoids the dangerous shapes instead:
  - Inside folder writes `( cd "dir" && ... )`, never a bare `cd` followed by commands.
  - For each skips a pattern that matched nothing.
- **Delete** writes `matrix-core trash -- FILES`, which moves files to the Trash the same way on both systems: `/usr/bin/trash` on the Mac, and the freedesktop Trash folder on Linux (as RAM's Files does). Scripts with Delete need Matrix installed, just as the `matrix-bash` shebang does. Permanent delete writes `rm --`.
- **Runs that change the world:** before such a run, Matrix shows what will be touched, worked out from the fields: the files that Delete, Move and Write would affect. Then it waits for a click.

## 12. Bash version

**Decided:**
- Matrix ships the latest bash as its own program.
- It isn't built into another binary unless that makes things much faster.
- Running `bash script.sh` is the user's own business.

**Recommended:**
- **The shebang:** the shipped bash is `matrix-bash`, and scripts start with `#!/usr/bin/env matrix-bash`.
- **One pinned version:** each Matrix release pins the newest bash release, so the same Matrix version runs the same bash on every machine. Versions do differ in small ways: `x=ab; echo "${x//a/&}"` prints `&b` on bash 3.2 and `ab` on 5.3.
- **Building bash into a binary isn't faster:**
  - Starting bash took about 12 ms, and a whole run of the example pipeline about 26 ms, measured in the agent's sandboxed shell.
  - cat, grep and wc start as separate programs anyway.
  - A binary with bash built in falls under bash's GPLv3. A separate program next to Matrix doesn't.
- **Sharing:** a per-script switch to `#!/usr/bin/env bash` covers sharing with people who don't have Matrix. The canvas then flags features newer than what bash versions in common use have.

**New:**
- **The install builds matrix-bash from GNU's source** on each machine, using the release tarball and its official patches, with the signature checked. It installs into `~/.local/share/matrix/bash/` and links `~/.local/bin/matrix-bash`. That needs a C compiler: Xcode's command line tools on the Mac, base-devel on Arch. No bash binary is ever handed out.
- **Known limit:** cron and other runners with a bare PATH won't find `matrix-bash`, so `env` exits 127. `matrix run` and the canvas pass its full path.

## 13. The canvas

### 13.1 How Matrix explains itself

**Recommended:**

**The test for every feature:** give someone who has never seen Matrix a task, like counting the lines in their logs that mention "error", and tell them nothing. Each place they get stuck is a design bug, and the fix goes into Matrix itself.

Here's what makes the Grid easy to pick up, and how Matrix does the same:
- **Trying is safe.** Bitwig's Grid page invites you to try something crazy, because any out port connects to any in port. In Matrix, pure nodes rerun on kept data, nothing that changes the world runs without a click, and one key undoes any change on the canvas.
- **Every change shows its result at once.** Every cable shows its data and every node shows a count. A red mark appears the moment something breaks.
- **A new node works the moment it lands.** Its fields start with defaults that already show something. Its unconnected ports fall back to sensible inputs, like the Grid's pre-cords.
- **A new script already works.** It opens with its input on the left edge and its output on the right, joined by a dashed cable that writes nothing. The first node dropped on that cable lands between them. Until then, the file holds only the shebang.
- **What you can do is in sight.** Ports and cables are colored by what they carry, the way Bitwig's guide makes phase purple and pitch orange. Dragging a cable lights up the ports it can go to. The bar is always visible.
- **Every action has a visible control and a key.** Hovering a control shows its key in the hint line, so no feature exists only as a key someone has to be told about.
- **Mistakes explain themselves and offer the fix.** A red mark comes with a line saying what's wrong, and one click applies the fix.
- **Learning happens in place,** through F1 help, the real bash under each node, and the Inspector.
- **The words stay plain.**

### 13.2 The Inspector

**Decided:** an Inspector panel on the right of the canvas, like Bitwig's.

**Recommended:**
- **It follows the selection:**
  - **A node:** its fields (editable here too), the data that came in and went out on each port, the bash it writes, and its last run: whether it worked and how long it took.
  - **A cable:** all the data on it (scrollable), what kind of cable it is, any conversion on it, and the pin button.
  - **Nothing selected:** the script itself, with its inputs, the last run's result and the Run button.
- **Each place has one job.** The hint line says what's under the pointer, the Inspector shows everything about what's selected, and F1 explains how to use it.
- **Short labels and data go in the Inspector.** Sentences stay in the hint line and the help window.
- **It can be resized and hidden,** with a visible button and a key.

### 13.3 Zoom

**Decided:** the canvas zooms in and out as far as you want, like Bitwig's Grid.

**Recommended:**
- **Gestures:**
  - A trackpad pinch zooms. Herdr gives mods pinch events where the system reports them, and the Mac does.
  - ⌘ plus the scroll wheel (Ctrl on Linux) zooms everywhere.
  - Plain scrolling moves around the canvas. So does dragging while holding Space, or dragging with the middle button. That leaves a plain drag on empty space free for selecting several nodes.
  - Zooming keeps the point under the pointer in place.
- **A visible control and keys:**
  - A zoom control sits in a corner with −, the zoom percentage, + and Fit. Fit shows the whole script.
  - Hovering the empty canvas shows how to zoom in the hint line.
  - The keys have to avoid Herdr's text-size keys, which are ⌘= and ⌘− by default.
- **Detail follows the zoom:**
  - Far out, nodes are colored blocks with their names, and cables are thin lines.
  - In between, nodes show their name, command and badges.
  - Close up, nodes show their fields and switches, and cables show their data.
  - Text too small to read isn't drawn.
- **Zooming in goes inside.** Zoom far enough into a sub-grid, a module, a user node or a Script node and it opens to show the nodes inside, like a map going from a city to its streets. Zoom back out and it closes. So zoom does what explode does, and the split button stays for anyone who doesn't think to zoom.
- **How it's drawn:** Herdr mods can't scale a group of elements, so the canvas works out every position and size at the current zoom.
  - **The cheap cases:** zoomed out, there are few parts to draw. Zoomed in, there are few nodes on screen.
  - **The heavy case:** the middle zoom, with many nodes at full detail. That's the case the render probe must time.

### 13.4 Screen and where it opens

**New:**
- **One tab per script:** a mod tab opened with `tab.new` (`mod: "matrix"`, `props: {file}`). Herdr tabs split into panes, so nvim can sit beside the canvas.
- **Ways in:**
  - an entry in Herdr's command palette, from the `palette` list in the mod's mod.json
  - "Open in Matrix" in RAM's Files for .sh files (a later RAM change, under RAM's own rules)
  - `matrix open FILE` from a terminal, which runs `herdr-app do tab.new ...`
- **The tab's layout:**
  - the bar across the top
  - the canvas in the middle, with the zoom control in its bottom-right corner
  - the Inspector on the right
  - Matrix's own hint line at the bottom, so it works in any Herdr layout

### 13.5 Look

**Decided:** `mockup/mockup.png`, drawn by `mockup/make_mockup.py`, is the look to build ("I like what we already have"). Nodes have no colored line along their top edge.

**Recommended:**
- **Cables:** curves (Herdr's `paint_path` with cubic béziers). Each kind of data gets its own color and line style.
- **Nodes:** colored by family, with an icon.
- **Loops:** drawn as frames, with the backward cable around the frame and a round counter while they run.
- **Motion:** cables move only while data flows through them. An always-on animation cost about a quarter of a CPU core on the owner's Linux PC.
- **Theme:** RAM's phosphor-green theme.
- **Words:** they stay in the hint line, help and Inspector. Panels use icons, colors and badges.

### 13.6 Mouse and keys

**New** (every key here must pass the clash check in section 18 first):
- **Rules:** every action has a visible control and a key, and every key has a mouse way. A key means the same thing in every RAM panel.
- **First proposal,** borrowing Files' meanings where they exist:

  | Key | Action |
  |---|---|
  | `a` | add a node (opens the bar) |
  | `d` | remove the selected nodes |
  | `y` / `p` | copy and paste nodes, as bash text |
  | `u` | undo |
  | `/` | find nodes by text |
  | `#` | add a comment to the selected node |
  | Enter | open (go inside) |
  | Esc | go back out |
  | arrows, `h j k l` | move the selection |
  | F1, or `?` on the node | help |
  | Space-drag | pan |
- **Mouse:**
  - Drag from a port to make a cable.
  - Drop a node onto a cable or port to wire it in (Bitwig's gesture).
  - A plain drag on empty canvas selects.
  - Right-click opens a menu with only the actions that apply.

### 13.7 Herdr rules the canvas must follow

These are facts from the owner's saved notes, which give the details: "herdr-mod-dev-facts", "herdr-mod-runtime-rules", "herdr-mod-drag-and-real-tests", "herdr-mod-files-and-tools-facts", "no-testing-in-live-herdr-window" and "herdr-real-app-tests-on-linux-pc".
- **The render limit:** a render must finish within 50 ms or Herdr refuses it. Read Herdr's state (`terminals()`, `keys()` and the like) once per render. Draw only what's on screen. Split the canvas into nested views so a drag redraws only what moved.
- **Render and handler rules:**
  - Render must not call `cx.notify()`, take focus, call `bind_keys` or make new states.
  - A handler's `cx` is dead after an `await`, so async work goes in `cx.spawn`.
  - A task's error only reaches the log.
- **Hover:** it needs an element id, and an element keeps only one `on_hover`.
- **Drags:** a drag must also end on `on_window_mouse_up` and on a move with no button held, because a release can be lost.
- **exec:**
  - It has no stdin and no streaming. Output comes only at the end, 8 MiB at most, and the default timeout is 30 s.
  - Background work writes files that the mod reads.
  - `readTextFile` reads at most 1 MiB.
- **Keys:**
  - Keys bound in keys.json never reach the mod.
  - Tab needs the mod's own key context (`bind_keys`).
  - Escape in a dialog is Herdr's overlay close.
- **Animations** repaint the whole window on every frame.
- **Imports:** mods can't import files from outside their own folder.
- **Zoom:** `on_pinch` and `on_scroll_wheel` exist. There's no element scale or transform.
- **Testing:** never test in the owner's live Herdr window. Use `herdr-app check`, a test copy of Herdr, and the Linux PC for real-app runs.

## 14. matrix-core commands

**New.** Every command prints one JSON object. Errors look like `{"error": code, "message", "help"}`, with codes such as `bad_args`, `no_file`, `parse_failed`, `breaks_bash`, `changed`, `no_shfmt` and `run_failed`. Byte offsets are half-open `[start, end)` ranges into the file's bytes. Herdr's exec has no stdin, so input comes as arguments or as files.

- **`matrix-core open FILE`** returns the canvas for a file. It reads the folder (for badges) and runs nothing:
  ```json
  {
    "file": "logs.sh",
    "hash": "sha256:…",
    "rows": [{"id": "r1", "nodes": ["n1", "n2", "n3"]}],
    "nodes": [
      {"id": "n1", "type": "read-file", "name": "Read", "span": [0, 19],
       "fields": {"paths": "my logs/*.log"}, "effect": "reads", "badges": ["3 files"],
       "box": {"x": 0, "y": 0, "w": 230, "h": 64}},
      {"id": "n2", "type": "keep-lines", "name": "Keep lines", "span": [22, 37],
       "fields": {"text": "error", "ignore_case": true}, "effect": "pure",
       "box": {"x": 290, "y": 0, "w": 300, "h": 64}},
      {"id": "n3", "type": "count-lines", "name": "Count lines", "span": [40, 45],
       "fields": {}, "effect": "pure", "box": {"x": 650, "y": 0, "w": 150, "h": 64}}
    ],
    "cables": [
      {"id": "c1", "from": ["n1", "out"], "to": ["n2", "in"], "kind": "stream"},
      {"id": "c2", "from": ["n2", "out"], "to": ["n3", "in"], "kind": "stream"}
    ],
    "frames": [],
    "problems": []
  }
  ```
  matrix-core expands globs itself for badges. It never runs `$(...)` to do so.
  Each node also carries its `comment` and its `notes` by part, the script carries its own, and `lost_notes` lists the notes that couldn't be placed (4.8).
- **`matrix-core edit FILE --expect HASH --op JSON`** applies one operation and returns `{"hash", "changes": [{"span", "text"}], "canvas": {…}}`. The operations:

  | Operation | What it does |
  |---|---|
  | `add {type, after, fields}` | add a node |
  | `remove {nodes}` | remove nodes |
  | `set {node, field, value}` | change a field |
  | `connect {from, to}` | make a cable |
  | `disconnect {cable}` | remove a cable |
  | `insert_bash {after, text}` | add typed bash (the bar's Enter) |
  | `replace_bash {node, text}` | replace a node's bash |
  | `collapse {nodes, name}` | make a sub-grid |
  | `expand {node}` | open a sub-grid back into its nodes |
  | `save_node {nodes \| script, name, fields, family, where}` | save a user node, from selected nodes or a Script node's bash |
  | `comment {node, text}` | write, change or remove the comment above a node |
- **`matrix-core parse-line TEXT`** returns `{"nodes", "cables", "rest"}` for the bar.
- **`matrix-core nodes [--search WORDS]`** returns node types for the palette and help: names, families, fields, ports, help, and the example's output.
- **`matrix-core run FILE [--background] [--in-terminal] [--time-limit S] [--from CABLE --data FILE]`** returns `{"run": id, "dir": path}` at once with `--background`. The run folder holds:
  - `c<id>`: one file per cable
  - `n<id>.err`: each node's stderr
  - `progress` and `status`
  - `report.json`, written at the end
- **`matrix-core report DIR`** returns `{"done", "nodes": {id: {"status", "code", "ms"}}, "cables": {id: {"lines", "bytes", "head": [...]}}, "errors": [...]}`.
- **`matrix-core pin FILE --cable ID`** saves a pin. **`matrix-core check FILE`** lists the cables whose data changed.
- **`matrix-core note FILE --node ID [--part field:ID | port:ID] --text TEXT`** saves a note in `.matrix/notes.json`. Empty text removes it.
- **`matrix-core tap FILE [--cap BYTES]`** and **`matrix-core trash -- FILES`** are used inside runs and scripts.
- **`matrix run FILE [ARGS]`** and **`matrix open FILE`** are for people in a terminal.

**Speed target:** `open` and `edit` within 50 ms for a 1,000-line script on the Mac, measured with a bench script as rift's are. rift's commands run in about 27 to 39 ms.

## 15. Tests

**Recommended / New:**
- **matrix-core:** Rust unit tests, plus a Python end-to-end suite (`tests/e2e.py`). The suite drives the real binary with real bash in temp folders, on the Mac and on the Linux PC.
- **Round trip:** a corpus of real scripts covering tricky quoting, here-docs, functions, loops, comments, CRLF line endings and a missing last newline.
  - Opening and saving without edits gives the same bytes.
  - Explode and collapse give the same bytes.
  - Every edit parses again.
- **Equivalence:** every corpus script gives the same stdout, stderr and exit code plain and instrumented, with and without `set -e` and `pipefail`.
- **Quoting property test:** random field text goes through the writer into real bash, and `printf '[%s]\n'` must show exactly that text as one argument. The random text includes spaces, quotes, `*`, `$`, newlines, a leading `-` and unicode.
- **Conversions:** empty lists, items with spaces, trailing newlines, and NUL-separated lists (`mapfile -d ''`).
- **The rules:** loop limits, file feedback, recorded picks, pins, error reports in both systems' wording, and the trash helper.
- **Comments and notes:** a comment above a pipe stage, after `&&` and in a loop body runs the same as without it on both bash versions, and reads back onto the same node. Notes find their nodes again after outside edits, and a note that can't be placed shows as lost.
- **The canvas:**
  - a stub suite that refuses what Herdr refuses, like RAM's verify.mjs
  - an end-to-end suite that drives the real matrix-core
  - the render probe's numbers
  - real-app runs in a test Herdr on the Linux PC
  - mutation runs
- **Before a phase is called done:** a read-only review against this document's promises.
- **Fakes** must refuse what the real programs refuse.
- **The newcomer test (13.1)** comes before a phase ships.

## 16. Build order

**New.** Each phase starts after the owner says go, and ends with the owner's hand test before anything is pushed.

0. **Render probe.** A throwaway mod in a test copy of Herdr draws 300 nodes with curved cables. You drag one and zoom, and it times every render on the Mac and on the Linux PC. Done when the times are written into this document and the owner has chosen between Herdr and standalone.
1. **matrix-core open.** shfmt parsing; rows and stages; pipes, `&&` and `||`; For each; functions as sub-grids; Script and Command nodes; comments; the phase-1 node files; layout; `nodes`; JSON. Done when the corpus round-trips byte for byte on both systems.
2. **The canvas, read-only.** The SVG mockup gets approved first. Then a script opens in its own tab with nodes, cables, zoom, the Inspector, F1 help and the hint line.
3. **Runs.** Instrumented copies, taps, statuses, progress, limits and reports; `matrix run`; the canvas shows data and red nodes. Done when the equivalence suite passes.
4. **Editing.** The bar (words and bash); adding and removing nodes; fields; cables; undo; outside edits; comments and notes.
5. **Previews and pins.** Pure reruns, kept data, pins, determinism icons and ShellCheck.
6. **The rest of the node rules.** Sub-grids, modules, user nodes, interactive nodes, the loop and file-feedback rules, and the guard rails.
7. **Install.** matrix-bash from source, matrix-core, shfmt (pinned), the mod, and the one-prompt install; then RAM's "Open in Matrix".

## 17. Open decisions

Each comes with its recommendation:
1. **Herdr mod or standalone GPUI app:** Herdr first. Decide after the render probe.
2. **Parser:** shfmt first, because it's exact, keeps comments and gives byte offsets. Switch to a Rust parser only if the dependency or the speed hurts.
3. **Failure behavior of the scripts Matrix writes:** bash's own, with no `set -e` added, plus safe shapes and reports.
4. **Where kept data, pins, picks and user nodes live:** `.matrix/` as in section 2, and `~/.config/matrix/nodes/`.
5. **Keys:** the proposal in 13.6, after the clash check.
6. **Where Matrix opens:** its own tab per script, from the command palette, Files and `matrix open`.
7. **How matrix-bash is installed:** built from GNU's source at install, pinned per release.
8. **The key for adding a note:** pick one with the clash check. Until then, the right-click menu.
9. **Everything else** marked Recommended or New.

## 18. How the owner wants the work done

These come from the owner's saved notes, named in quotes. Read the notes before starting.
- **Phases:** ask before each phase starts. Stop after each one for the owner's hand test, with a numbered checklist ("confirm-feature-ideas-before-building", "user-deploys-and-commits-agent-verifies").
- **CLI first:** build the CLI with JSON output first, then the UI. Python tests drive the real program ("bash-for-cli-tools-python-for-tests"). rift is the model ("rift-diff-reviewer-tool").
- **No backward-compatibility code** while nothing has shipped ("no-backward-compat-while-building").
- **Keys:**
  - One meaning per key everywhere. Every mouse action has a key, and every key a mouse way.
  - No clashes with Herdr's built-in keys, the owner's keys.json, RAM's keys or OmniWM.
  - A key that turns a mode on turns it off again.
  - Notes: "ram-one-meaning-per-key-everywhere", "omniwm-avoid-keybind-conflicts", "mode-keys-toggle-off-and-open-plain".
- **Visual cues in panels, sentences in the hint line** ("visual-cues-over-words-in-panels").
- **Herdr:** follow section 13.7 and its notes. Never test in the live window.
- **Mac and Linux:** both, and tested on both ("herdr-real-app-tests-on-linux-pc").
- **Tests:** real programs; fakes that refuse what the real ones refuse; mutation runs; a read-only review before a phase is done ("ram-tests-and-mutations").
- **Repository:**
  - It lives at `~/Desktop/Projects/matrix`, with commits under the owner's personal identity.
  - Nothing confidential goes in the files or the history.
  - The owner creates the GitHub repository and pushes ("personal-repos-use-officialparacite-identity").
- **Install:** one agent prompt that installs every tool Matrix uses ("layout-install-includes-all-tools").
- **Herdr's own code:** writing code into Herdr itself is an open-source contribution and needs the owner's OK first.

## Appendix: facts checked (Dec 2026, on the owner's Mac unless noted)

- **Herdr 0.1.20's mod API:**
  - `window.paint_path(PathBuilder.stroke(w).move_to(x, y).cubic_bezier_to(...).dash_array([...]).build(), color)` draws curves, in px or "N%" coordinates. The shipped win98 mod uses it as an `.absolute().top(0).left(0).size_full()` layer.
  - `on_pinch` works "on platforms that report one". `on_scroll_wheel` reports the delta in px, plus delta_lines.
  - There's no element scale or transform.
  - A `palette` list in mod.json adds command-palette entries.
  - Retained nested views repaint on their own.
  - Mod modules include "process" (`run()` gives output once the program ends), "fs/promises" and "net" (a streaming TCP client).
  - Herdr's README says mods are JavaScript programs. Herdr is built on a GPUI fork, gpui-kit, longbridge's quickjs-jit, and Ghostty for terminals.
- **shfmt:**
  - `--to-json` nodes carry `Pos`/`End` with a byte `Offset`, a line and a column, and statements carry comments.
  - The JSON follows that shfmt version's schema.
  - `--from-json` reformats the whole file.
  - shfmt isn't installed on the Mac yet.
- **Bitwig's Grid** (bitwig.com/the-grid and its user guide):
  - 230+ modules in families.
  - Any out port connects to any in port.
  - It has pre-cords, and modules dropped onto ports wire themselves in.
  - Each module has interactive help, and the Inspector shows a selected module's signals.
  - Signals are colored.
  - How the Grid handles feedback, and how far it zooms, weren't found in its docs.
- **bash** (the Mac's /bin/bash 3.2.57 and Homebrew's 5.3.20):
  - A missing `'my log'` folder makes the example print 0, with PIPESTATUS `1 1 0`.
  - `f() ( cd /; x=1 )` leaks nothing.
  - `#!/usr/bin/env grid-bash` without that program exits 127, and `bash g.sh` ignores the shebang.
  - `${x//a/&}` differs between 3.2 and 5.3.
  - `$(...)` drops trailing newlines.
  - An unquoted `$x` holding `my logs` gives two arguments.
  - An empty array printed with printf gives one empty line.
  - `$((abc+1))` gives 1.
  - `sort f > f` empties f.
  - The Mac's `cat *.log > all.log` grows all.log without end (GNU cat refuses).
  - `mapfile -t a < <(cmd); wait $!` returns cmd's exit code.
  - The Mac's `wc -l` pads to 8 characters.
  - For each's empty-pattern check runs 0 rounds.
  - The loop-limit pattern in 4.2 works.
  - BSD sed accepts `sed -i.bak`.
  - A comment on its own line after `cmd |` and a line break, after `cmd &&` and a line break, or inside a `for` loop's body runs the same as without it.
- **bash on Linux** (repology.org): Debian 12 has 5.2.15 and Debian 13 has 5.2.37; Ubuntu 22.04 has 5.1, 24.04 has 5.2.21 and 26.04 has 5.3; RHEL 8 has 4.4.20 and RHEL 9 has 5.1.8.
- **Timing** (the agent's sandboxed shell): starting bash took about 12 ms, and the example pipeline about 26 ms. Starting rift takes about 6 ms.
- **Phase 0 Render Probe (Linux, Herdr 0.1.21, 4 retained nested views: `PaletteView`, `CanvasView`, `OverlayView`, `InspectorView`, 300 nodes + 220 directional cubic Bézier `paint_path` cords):**
  - `PaletteView` (4×3 category grid + scaled miniature cards with ports): p50 0 ms, p95 0 ms, max 0 ms.
  - `CanvasView` at 100% zoom (viewport-culled full cards + cords): p50 4 ms, p95 12 ms, max 12 ms.
  - `CanvasView` at 45% zoom LOD (all 300 nodes + 220 cords): p50 7 ms, p95 10 ms, max 10 ms.
  - `OverlayView` during 60 FPS drag (moving cord + `[○]` reticle + ghost card): p50 0 ms, p95 1 ms, max 1 ms (0 `CanvasView` repaints during 30 drag frames).
  - `InspectorView`: p50 0 ms, p95 0 ms, max 0 ms.
  - Notes: `window.paint_path` uses the global `window` object (`render(cx)` receives `cx`); wrap each retained nested `Entity` in a sized `div()` wrapper (`flex_none()` or `.absolute().size_full()`).
