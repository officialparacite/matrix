# cat — Read Files

Reads one or more files (or glob patterns like `*.log`) and streams their contents to `stdout`.

### Controls & Ports
- **`paths` (`$paths`, amber port):** File path or glob pattern. Supports live autocomplete and drag-and-drop from the Files sidebar.
- **`stdout` (cyan):** File contents line-by-line.
- **`exit` (green):** `0` when all files read cleanly, `1` if missing or unreadable.
