# grep — Filter Matching Lines

Filters incoming `stdin` lines matching a pattern or regular expression.

### Controls & Ports
- **`text` (`$text`, amber port):** Text or regex to match.
- **`ignore_case` (`-i`):** Ignore uppercase/lowercase differences.
- **`invert` (`-v`):** Keep lines that do **not** match.

### Exit Codes
- `0` — one or more lines matched
- `1` — no lines matched
- `2` — invalid regex pattern
