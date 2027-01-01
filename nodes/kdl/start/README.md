# IN — Environment & Input Bookend

`IN` represents the inherited shell environment your command or script runs inside:

- **Working directory (`cwd`)** — inherited automatically by every node on the canvas (no start wires required).
- **`stdin` (cyan)** — wire this only when you want to read piped input coming into the script (`FD 0`).
- **`args` (amber)** — wire this to pass script arguments (`"$@"`) into a node parameter.
