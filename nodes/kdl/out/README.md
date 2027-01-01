# OUT — Terminal Output Sink

Anything wired into **`OUT`** is emitted to your terminal container (`stdout`, `stderr`, or `exit`).

- **Bitwig Audio-Out rule:** Pure nodes not wired to `OUT` stay live for preview and `Tap`, dim as `unrouted`, and are omitted from Generated Bash.
- **Multiple `OUT` nodes:** Add extra `OUT` nodes to emit multiple sequential statements (compiled top-to-bottom).
