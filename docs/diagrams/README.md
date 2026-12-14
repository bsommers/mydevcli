# Diagrams

[← Documentation](../README.md)

Each `.mmd` is the source; SVG and PNG are rendered from it.

| Diagram | Shows | State |
|---|---|---|
| [architecture](architecture.svg) ([drawio](architecture.drawio), [ASCII](ascii_architecture.txt)) | crates and services | built and planned |
| [document-validation](document-validation.svg) | how a document is checked | built |
| [hook-flow](hook-flow.svg) | one hook evaluation | planned |
| [rule-lifecycle](rule-lifecycle.svg) | capability lifecycle | planned |
| [roadmap](roadmap.svg) | plan dependencies (main ones) | current |

Re-render after editing:

```bash
cd docs/diagrams
for f in *.mmd; do n=${f%.mmd}; mmdc -i "$f" -o "$n.svg" -b white; mmdc -i "$f" -o "$n.png" -b white -s 2; done
```
