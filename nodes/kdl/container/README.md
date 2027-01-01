# Container

Locked source node representing an executed Modern Term container block.

- Streams the container's captured output directly without re-running the original command.
- Wire downstream filters (`grep`, `jq`, `awk`, custom nodes) between this container and `OUT` to push an `H`/`L` pipe stage back onto the same terminal container.
- The container node itself is locked, while its output wire can be freely re-routed, spliced, or branched.
