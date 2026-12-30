# The agent tool cookbook — `tebako install` one-liners

Ready-to-use recipes for the tool payloads an agent harness calls, each
one an install line against the official registry
(`tfs:github:tebako-packages/registry`). Every payload named here is a
row in that registry today; every command is spelled with the CLI
grammar this repository ships (`tebako --help`).

The sandbox half — running those tools under the jail and the resource
bounds, wiring them into an agent harness, and reading the audit trail —
is [docs/agent-substrate.md](agent-substrate.md); the runnable harness
recipes live under [`examples/agent-integrations/`](../examples/agent-integrations/README.md).

## 1. Once per machine

```console
$ tebako setup              # seed the official registry into ~/.tebako/config.yaml
$ tebako init-shell         # put the shims dir on PATH + shell completions
$ tebako doctor             # store / dispatch / network / trust / registries health
```

`tebako init-shell --print` shows the hook line without writing it;
`--shell <sh>` and `--position prepend|append` override the detected
shell and placement; `--uninstall` removes it.

## 2. The install grammar

```text
tebako install [alias/]name[@version]   install a payload + register its shims
tebako install <engine>[:<command>]     pre-stage a runtime + register its own shim
tebako install ./package --shims        install a locally pressed package
```

- `name` picks the registry's default version; `name@version` pins one.
- `--only-shims a,b` narrows the PATH claim to the named commands;
  `--no-shims` claims nothing (the payload stays dispatchable through
  the store).
- `tebako which <command>` explains what a command resolves to;
  `tebako uninstall <name> --yes` removes it; `tebako cache prune`
  reclaims store space.
- `TEBAKO_OFFLINE=1` makes every fetch cache-or-named-error (exit 69).
- Pin a tool per project in `.tebako-tools.yaml` (`jq: "1.8.2"`) or per
  shell with `TEBAKO_<TOOL>_VERSION` (e.g. `TEBAKO_RG_VERSION=16.0.0`).

## 3. Native CLI tools (no runtime — one image, a shim, done)

| tool | install one-liner | command | try it |
|---|---|---|---|
| jq | `tebako install jq` | `jq` | `echo '{"a":1}' \| jq .a` |
| ripgrep | `tebako install ripgrep` | `rg` | `rg --version` |
| yq | `tebako install yq` | `yq` | `yq --version` |
| Inkscape | `tebako install inkscape` | `inkscape` | `inkscape --version` |
| hello (smoke) | `tebako install hello` | `hello` | `hello` |

Pin a version when a project needs one: `tebako install jq@1.8.2`,
`tebako install ripgrep@16.0.0`.

## 4. Language runtimes and their own commands

A runtime engine is installed with the same verb; the runtime's declared
commands become shims (`tebako install <engine>` registers the
interpreter's command — `ruby`, `node`, `bun`, `java` — and
`<engine>:<command>` registers one of the runtime's declared tools;
`tebako run <engine>[:<command>] …` boots it without a shim).

| runtime | engine | install | commands |
|---|---|---|---|
| Ruby (MRI) | `ruby` | `tebako install ruby` | `ruby` |
| Node.js | `node` | `tebako install node` | `node`; also `tebako install node:npm`, `node:npx`, `node:corepack` |
| Bun | `bun` | `tebako install bun` | `bun`; also `tebako install bun:bunx` |
| Java | `java` | `tebako install java` | `java`; also `tebako install java:keytool`, `java:jfr`, `java:jrunscript`, `java:jwebserver`, `java:rmiregistry` |
| Python | `python` | `tebako install python` | the interpreter; also `tebako install python:pip`, `python:pip3` |
| PHP | `php` | `tebako install php` | the interpreter |
| Julia | `julia` | `tebako install julia` | the interpreter |
| R | `r` | `tebako install r` | the interpreter |
| .NET | `dotnet` | `tebako install dotnet` | the CLI |

```console
$ tebako install node
$ tebako install node:npm
$ node --version
$ npm --version
$ tebako run node:npm list --depth=0      # one-off, no shim required
$ tebako run python --version             # the bare engine runs its default entry
```

The runtime's own home is read-only inside the image: a mutating
package-manager spelling (`gem install`, `bundle install`, …) is refused
by name with exit 69 and the escape hatch (`GEM_HOME`, `BUNDLE_PATH`)
in the message.

## 5. Document toolchains

| toolchain | install one-liner | what you get |
|---|---|---|
| Metanorma | `tebako install metanorma` | `metanorma`, `asciidoctor`, `relaton`, `lutaml`, `plurimath`, … (the payload exposes its full tool set) |
| Metanorma (narrow claim) | `tebako install metanorma --only-shims metanorma,asciidoctor` | just the two shims on PATH |
| xml2rfc | `tebako install xml2rfc` | `xml2rfc` |
| Fontist | `tebako install fontist` | `fontist` (font discovery/installation CLI) |
| pydata | `tebako install pydata` | `pydata` |
| Inkscape | `tebako install inkscape` | `inkscape` (SVG/EPS/PDF conversion) |

```console
$ tebako install metanorma --only-shims metanorma,asciidoctor
$ metanorma --version
$ metanorma build document.adoc
```

The Metanorma payload's runtime requirement is an ABI-line constraint
(`~> 3.3.0`): its runtime is fetched once into the shared cache and
reused by every payload that declares a matching line.

## 6. Linters, formatters, and other tools

The official registry does not publish a standalone linter or formatter
payload today — the honest answer is the two routes that exist:

1. **A payload that already bundles the tool.** `metanorma` exposes its
   bundled command set (`asciidoctor`, `relaton`, `plurimath`, …); a
   document toolchain you already install carries its own linters.
2. **Press your own payload.** A Ruby, Node.js, or Python project in the
   current directory is detected by `tebako press`:

   ```console
   $ tebako press --accept                      # detect the project, write Tebakofile, press
   $ tebako install ./<pressed-package> --shims # install the local package + claim its commands
   ```

   The pressed package is then a first-class payload — `tebako run
   <package> --jail … -- <args>` works immediately, and a feedstock
   release makes it a registry one-liner for everyone (see
   [docs/spec/13-factories-and-releases.md](spec/13-factories-and-releases.md)).

## 7. Running the installed tool under the agent sandbox

The install lines above put the tool on PATH; the sandbox is one
argument or one env var away. The bounded invocation profile is
[spec 08](spec/08-jails.md) §1–§2 and
[agent-substrate.md](agent-substrate.md) §5:

```sh
WORK=/tmp/agent-work
PROFILE="deny;$WORK:$WORK:rw;resources:cpu_seconds=60,processes=64,wall_seconds=300"
```

- **Shim call (CLI/shim agents):** the dispatcher's jail flags tighten
  the payload's declared policy, never loosen it:

  ```console
  $ jq --jail "$PROFILE" -r '.name' "$WORK/input.json"
  $ rg --jail "$PROFILE" pattern "$WORK"
  ```

- **MCP agents:** every installed payload is a tool of `tebako mcp`; the
  call's `limits` object may only tighten the payload's declared bounds
  (a looser bound is refused `EX_TEBAKO_JAIL` 73):

  ```json
  {"tool": "jq", "argv": ["-r", ".name", "input.json"], "cwd": "/tmp/agent-work",
   "limits": {"wall_seconds": 30, "cpu_seconds": 15, "processes": 16}}
  ```

  `tebako mcp --calls` reads one such object per line;
  `tebako mcp --list --json` lists the callable tools with their
  signature state and declared policy.

- **MCP harness wiring (Claude Desktop / Cursor style):**

  ```json
  {
    "mcpServers": {
      "tebako": { "command": "tebako", "args": ["mcp"],
                  "env": { "TEBAKO_OFFLINE": "1" } }
    }
  }
  ```

  Put it in Claude Desktop's `claude_desktop_config.json` or Cursor's
  `~/.cursor/mcp.json`; the harness speaks newline-delimited JSON-RPC to
  `tebako mcp` on stdio (`initialize`, `tools/list`, `tools/call`). The
  runnable recipe, a generic client and the recorded transcript are
  [`examples/agent-integrations/mcp-stdio/`](../examples/agent-integrations/mcp-stdio/README.md).

- **Aider-style hooks:** point `lint-cmd` / `test-cmd` at an adapter that
  invokes the shim with the profile —
  [`examples/agent-integrations/cli-shim/`](../examples/agent-integrations/cli-shim/README.md)
  is the runnable recipe (the existing untrusted-profile reference is
  [docs/agent-sandbox-reference.md](agent-sandbox-reference.md)).

## 8. Auditing what the agent ran

Every install, fetch, MCP call, jail denial and resource kill lands in
one journal (`~/.tebako/journal.log`); `tebako audit` reads it:

```console
$ tebako audit --event payload-installed,payload-signature-trusted --tail 5
$ tebako audit --event mcp-call --tail 5
$ tebako audit --event jail-deny,jail-resource --tail 10
$ tebako audit --event jail-deny --json | jq -r '.detail.path'
$ tebako audit --seal && tebako audit --verify     # hash-chain + anchor
```

The named exits an agent loop reads (spec 06 §4, spec 08 §2.2): `0`
in bounds; `13` `EACCES` / `30` `EROFS` a policy refusal inside the
payload; `137` wall watchdog; `152` CPU cap; `69` offline cache miss or
a refused yanked row; `70` digest mismatch; `71` signature failure;
`72` untrusted signer; `73` the policy could not bind (or a looser MCP
limit); `65` unknown/unresolvable tool at the MCP gateway.

## 9. Every published payload at a glance

| payload | kind | install | entrypoints |
|---|---|---|---|
| `hello` | toolkit | `tebako install hello` | `hello` |
| `hello-ruby`, `hello-node`, `hello-python`, `hello-java`, `hello-jruby`, `hello-truffleruby` | app | `tebako install hello-ruby` … | the matching `hello-*` command |
| `jq` | toolkit | `tebako install jq` | `jq` |
| `ripgrep` | toolkit | `tebako install ripgrep` | `rg` |
| `yq` | toolkit | `tebako install yq` | `yq` |
| `inkscape` | toolkit | `tebako install inkscape` | `inkscape` |
| `metanorma` | app | `tebako install metanorma` | `metanorma` + its bundled command set |
| `xml2rfc` | app | `tebako install xml2rfc` | `xml2rfc` |
| `fontist` | app | `tebako install fontist` | `fontist` |
| `pydata` | app | `tebako install pydata` | `pydata` |
| `ruby`, `node`, `bun`, `python`, `php`, `java`, `julia`, `r`, `dotnet` | runtime | `tebako install <engine>` | the runtime's own commands (§4) |

`tebako install <payload>` resolves the default version; append
`@<version>` to pin.
