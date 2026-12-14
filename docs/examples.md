# Examples

[← Documentation](README.md)

`scripts/examples.sh` builds the tools and runs every recipe, failing if one behaves
differently. To run them by hand, build once and put the binaries on your `PATH`:

```bash
cargo build && export PATH="$PWD/target/debug:$PATH"
```

## 1. Where state lives

```console
$ MCLI_HOME=/srv/m mcli paths --json
{"bootstrap":"/srv/m/bootstrap.yaml","cache_db":"/srv/m/cache/mcli.db","home":"/srv/m","socket":"/srv/m/run/mcli.sock","wal_db":"/srv/m/telemetry/wal.db"}
```

## 2. Validate a pack

A pack is a directory with `mcli-pack.yaml` and the files it names. The
[golden pack](../contracts/fixtures/golden/pack/mcli-pack.yaml) holds one rule against SQL
built by concatenation.

```console
$ mcli-conformance validate-pack contracts/fixtures/golden/pack
ok
```

## 3. Read the findings

Copy the golden pack, set `class: urgent` and point `remediation` at `../escape.yaml`. Each
fault is reported with a JSON pointer to it, and the exit code is 1:

```console
$ mcli-conformance validate-pack ./broken-pack
/class: "urgent" is not one of "security", "platform" or "domain"
/rules/0/remediation: remediation must be a relative path inside the pack
```

How a document is checked:

![Document validation flow](diagrams/document-validation.svg)

## 4. Telemetry cannot carry paths

```console
$ mcli-conformance --json validate-telemetry event.json   # actor.surface set to /home/me
{"conforms":false,"findings":[{"field":"/actor/surface","message":"\"/home/me\" does not match \"^[a-z0-9][a-z0-9_.-]{0,63}$\""}]}
```

## 5. Run a mock registry

```console
$ mcli-mock registry --listen 127.0.0.1:8081
listening on 127.0.0.1:8081

$ curl -sS http://127.0.0.1:8081/v1/index     # in another terminal
{"packs":[{"class":"security","digest":"sha256:…","name":"golden/appsec","version":"1.0.0"}]}
```

## 6. Inject faults

```console
$ mcli-mock mcp-forge --listen 127.0.0.1:8082 --fault error
listening on 127.0.0.1:8082

$ curl -sS http://127.0.0.1:8082/v1/catalog
{"error":{"code":"mock_error","message":"injected failure"}}
```

Other modes: `normal`, `delay` (with `--delay-ms`), `malformed`.

## Where this is heading (not built)

The golden path also records what a hook evaluation should answer:
[request](../contracts/fixtures/golden/request.json) →
[response](../contracts/fixtures/golden/response.json).

![Planned hook flow](diagrams/hook-flow.svg)

The hooks and agent exist; the rule that would produce this answer does not (plan 06).

```diff
-  return db.query("SELECT * FROM users WHERE id = '" + id + "'");
+  return db.query("SELECT * FROM users WHERE id = $1", [id]);
```
