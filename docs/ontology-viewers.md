# Ontology sources and viewers

`mcli` exchanges ontologies with viewers as documents. It links no viewer code and needs no
viewer to run (plan 26).

## Commands

| Command | Does |
|---|---|
| `mcli ontology export [--format F] [--source S] [--all-tiers] [--out FILE]` | writes a source in a format (default `stack-1.0.0`) |
| `mcli ontology diff <source> <source> [--all-tiers]` | added, removed, renamed, re-tiered, re-parented, relabelled concepts; other relations |
| `mcli ontology view [--source S] [--all-tiers] [--out FILE]` | exports in the viewer's format, then runs the viewer command |

All take `--json`. Exports and diffs show tiers 3 and 4 only unless `--all-tiers` is given.

| Format | Read | Written | What it is |
|---|---|---|---|
| `stack-1.0.0` | yes | yes | ontology-graph-visualizer stack bundle |
| `scene-1.0.0` | yes | yes | its scene IR, schema version `1.0.0` |
| `graph-1.0.0` | yes | yes | the neutral graph: `groups`, `concepts`, `relations` |
| `registry` | yes | no | a concept registry file, checked like the built-in one |

The source `builtin` (the compiled-in registry) is always there.

## Configuration

`<mcli home>/ontology.json` (usually `~/.mcli/ontology.json`). It is never read from a
repository, and must be writable by you alone. With no file, the source is `builtin` and no
viewer is configured.

```json
{
  "sources": [
    {"name": "ogv", "format": "stack-1.0.0", "path": "/home/me/ontologies/stack.json"}
  ],
  "active": "ogv",
  "viewer": {
    "format": "stack-1.0.0",
    "command": ["xdg-open", "{url}"],
    "url": "http://localhost:5173/"
  }
}
```

- **Another ontology:** add it to `sources` and name it in `active`, or pass `--source`.
  Changing the source changes what is exported and compared, never which rules apply.
- **Another viewer:** change `viewer`. `command` runs without a shell, in the mcli home;
  `{file}` is the export and `{url}` the URL; with neither, the export path is appended. Give an absolute path or a
  program on `PATH`.
- **A viewer with its own format:** read `graph-1.0.0`, or add an adapter in
  `src/mcli-ontology` (one module and one entry in `ADAPTERS`; no caller changes).

## The visualizer

To load an export in
[ontology-graph-visualizer](https://github.com/bsommers/ontology-graph-visualizer), run
`mcli ontology view --out ontology.json` and import the file in its stack editor. To take its
ontologies in, write one with its `export-ir` script and add it as a source.

## Tracking changes

Each read of an external source records its version and `sha256` in
`<mcli home>/ontology-seen.json`; a changed source is reported. `mcli ontology diff builtin ogv`
lists what differs. Nothing is adopted: you choose the source.

## Not carried

Node positions (`manualOffsets`), and module ids and names that differ from their graph's, are
not kept when a stack is rewritten. Turtle is not read.
