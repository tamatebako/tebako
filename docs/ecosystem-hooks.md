# Ecosystem hooks: `bundle exec`, `uv`/`pip`, `npm`/`npx` delegation

A user with an existing Ruby/Python/Node lockfile should not have to
learn a new command grammar to run their payload. The ecosystem hooks
let the ecosystem's own word do the delegation: one documented line per
ecosystem, from the lockfile you already commit to the shim you already
install. The normative section is **spec 16 §3.9**; the exit codes are
**spec 06 §4** (row 86, `EX_TEBAKO_HOOK`).

```text
# explicit form (the one engine)
tebako exec (--bundle|--uv|--pip|--npm|--npx) <payload> \
       [--project <dir>] [--jail <spec>] [--mount <host:mount:ro|rw>]... \
       [--no-host] [--plan] [--] [<args>...]

# ecosystem-shaped aliases (same engine, the manager word implied)
tebako bundle exec <payload> [--] [<args>...]     # ruby: bundle
tebako uv run <payload> [--] [<args>...]          # python: uv
tebako pip <payload> [--] [<args>...]             # python: pip
tebako npm <payload> [--] [<args>...]             # node: npm
tebako npx <payload> [--] [<args>...]             # node: npx
```

What a hook composes is the payload's own dispatch plan (the runtime
pair, the payload's mounts, the spawn lock, the jail and the interp env
— the same plan the shim composes), with one delegation overlay:

- **`bundle` (ruby)** runs the payload's primary entrypoint with the
  payload's OWN lockfile bound: `BUNDLE_GEMFILE=<mount>/local/Gemfile`
  and `BUNDLE_PATH=<mount>/local/vendor/bundle`, never the host's. A
  leading `exec` word is consumed, so `bundle exec <cmd> <args…>` is the
  payload's entrypoint with `<cmd> <args…>` as its args.
- **`uv` / `pip` / `npm` / `npx`** run the runtime env image's own tool
  by its bare runtime-own entry name (`pip`, `npm`, `npx`, `uv`; spec 17
  §1's bare-name rule) with the payload mounted — the payload's own
  tool inside its own runtime, never the host's. Args ride verbatim. A
  payload that declares an entrypoint of the same name wins (spec 07
  §10).

The project directory (`--project`, default the current directory) is
the gate: it must be the manager's own ecosystem and carry the manager's
own lockfile. A missing lockfile, or a lockfile of a manager this
release does not consume, is a **named refusal** (`tebako exec --<m>: …`,
exit `86`). The payload's runtime resolution keeps the loader's named
codes — a missing runtime is `69` (`EX_TEBAKO_UNAVAILABLE`). `--plan`
prints the composed plan (`hook=`, `entry=`, `program=`, `arg=` per argv
element, `env=KEY=VALUE`) without executing, cache-only — the `tebako
which` rules.

| manager | ecosystem | project lockfile it requires | delegated entry | overlay env |
|---|---|---|---|---|
| `bundle` | ruby | `Gemfile.lock` | payload's primary entrypoint | `BUNDLE_GEMFILE`, `BUNDLE_PATH` |
| `pip` | python | `requirements.txt` | runtime's own `pip` | — |
| `uv` | python | `uv.lock` (refused today: not press-consumable — see below) | runtime's own `uv` | — |
| `npm` | node | `package-lock.json` | runtime's own `npm` | — |
| `npx` | node | `package-lock.json` | runtime's own `npx` | — |

## Ruby — press from `Gemfile.lock`, run via `bundle exec`, ship

```bash
# developer side: press the lockfile-locked project (Gemfile + Gemfile.lock)
tebako press --accept                     # writes Tebakofile, presses ./myapp
tebako install ./myapp                    # payload + runtime resolved; `myapp` on PATH

# user side: the ecosystem's own word, inside the payload
tebako bundle exec myapp -- rake test     # -> payload entrypoint, args: rake test
                                          #    BUNDLE_GEMFILE=/local/Gemfile
                                          #    BUNDLE_PATH=/local/vendor/bundle
```

Missing `Gemfile.lock` is refused by name before anything is resolved:

```text
$ tebako bundle exec myapp            # in a Gemfile project with no lockfile
Tebako script failed: tebako exec --bundle: /path/proj holds no Gemfile.lock —
the --bundle hook binds the payload's lockfile-locked closure; commit
Gemfile.lock and press again [86]
```

## Python — press from `requirements.txt` / `pyproject.toml`, run via `pip`, ship

The press consumes the PEP 621 `pyproject.toml` (the
`[project.scripts]` command is the entry) plus a pinned
`requirements.txt` (the closure). The hook delegates to the runtime env
image's own `pip` with the payload mounted:

```bash
# developer side
tebako init                                # Tebakofile from pyproject.toml + requirements.txt
tebako press --recipe Tebakofile           # presses ./myapp (pip-vendored closure)
tebako install ./myapp

# user side
tebako pip myapp -- list                   # runtime env image's own pip, payload mounted
tebako exec --pip myapp -- show demo       # the same delegation, explicit spelling
```

`uv` is recognized and named, not silently guessed: `uv.lock` is not a
press-consumable lockfile in this release, so `tebako uv run` refuses by
name with the export remedy, and a `requirements.txt` project asked for
`--uv` is refused naming the lockfile the uv hook requires:

```bash
tebako uv run myapp                        # in a uv.lock project:
# Tebako script failed: tebako exec --uv: this directory is a python project
# but is locked with uv.lock (uv): the press vendors the python closure with
# the requirements.txt spelling and consumes only requirements.txt — export
# the pinned closure with `uv export --no-hashes --no-emit-project
# -o requirements.txt` and press again [86]
```

## Node — press from `package-lock.json`, run via `npm` / `npx`, ship

```bash
# developer side
tebako press --accept                      # package.json + package-lock.json
tebako install ./myapp                     # registers the payload's declared commands

# user side
tebako npm myapp -- run build              # runtime env image's own npm, payload mounted
tebako npx myapp -- tsc --noEmit           # runtime env image's own npx, payload mounted
```

The payload's own declared commands (the `bin` entries the press
recorded as entrypoints) are registered on PATH by `tebako install` —
bare primary name and namespaced `<primary>.<secondary>` secondaries,
with `tebako shim enable <secondary> --from <payload>` for a bare
secondary and `tebako shim alias <name> <target>` for a user-tier alias
(spec 16 §3.6, spec 07 §1a). `npm`/`npx` therefore both land on the
payload's own node runtime: the registered shim runs the payload's
command through it, and the hook above runs the runtime's npm/npx with
that same payload mounted. A `pnpm-lock.yaml`/`yarn.lock`/`bun.lock`
project is refused by name (naming the manager and the
`npm install --package-lock-only` remedy), and a project with no
`package-lock.json` is refused naming the lockfile:

```text
$ tebako npx myapp                         # in a package.json-only project
Tebako script failed: tebako exec --npx: /path/proj holds no package-lock.json
— the --npx hook binds the payload's lockfile-locked closure; commit
package-lock.json and press again [86]
```

## Shipping

The press is unchanged by the hook: each ecosystem keeps its own
workflow template under `templates/github-actions/` (`ruby-payload.yml`,
`python-payload.yml`, `node-payload.yml`) — press per platform, sign,
record provenance, upload the payload and its trust anchors — and the
publication/verification walk is `docs/distribution-channels.md`. The
hook only changes how the pressed payload is reached on a machine: with
the ecosystem's own command.

## Relationship to the other specs

- **spec 16 §3.6** — the author-tier press/shim grammar the hooks sit
  beside: `tebako init`/`press --accept` derive the payload from the
  same lockfile the hook's project gate requires.
- **spec 07 §2/§10** — the dispatch plan the hook composes, and the
  runtime-own bare-name rule the `uv`/`pip`/`npm`/`npx` delegation
  rides.
- **spec 17 §1** — the driver's bare-name entry resolution (the runtime
  env image's own tool).
- **spec 06 §4** — the named exit codes: `64` usage, `69` runtime
  unavailable, `86` `EX_TEBAKO_HOOK` (the hook's own named refusal).
