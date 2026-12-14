# Diagrams

[← Documentation](../README.md)

Each `.mmd` is the source and SVG and PNG are rendered from it, except where noted below.

| Diagram | Shows | State |
|---|---|---|
| [architecture](architecture.svg) ([drawio](architecture.drawio), [ASCII](ascii_architecture.txt)) | crates and services | built and planned |
| [developer-experience](developer-experience.svg) | what a developer sees | design, mostly not built |
| [document-validation](document-validation.svg) | how a document is checked | built |
| [hook-flow](hook-flow.svg) | one hook evaluation | shims and agent built; rules planned |
| [rule-lifecycle](rule-lifecycle.svg) | capability lifecycle | planned |
| [roadmap](roadmap.svg) | plan dependencies (main ones) | current |

`architecture` is hand laid out by [`scripts/render-graphics.py`](../../scripts/render-graphics.py),
which follows `architecture.mmd`; change both together. `developer-experience` is defined only in
that script.

Re-render after editing (from the repository root):

```bash
python3 scripts/render-graphics.py   # architecture, developer-experience
cd docs/diagrams
for f in *.mmd; do n=${f%.mmd}; [ "$n" = architecture ] && continue; mmdc -i "$f" -o "$n.svg" -b white; mmdc -i "$f" -o "$n.png" -b white -s 2; done
```
