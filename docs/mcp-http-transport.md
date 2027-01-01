# The MCP gateway over HTTP/SSE

`tebako mcp` is a stdio MCP server by default: the harness spawns it and
writes one JSON-RPC message per line on its stdin. `tebako mcp --http
<loopback-addr>` serves the **same** session over a loopback TCP socket —
the streamable-HTTP MCP transport — for a client that cannot (or does not
want to) spawn the gateway as a child: a remote tool runner on the same
host, a web-based agent workspace, a language whose MCP client speaks HTTP.

The normative behaviour is spec 46 §2.3 (`docs/spec/46-mcp-gateway.md`);
this guide is the operator's view of it.

## One gateway, one identity

The identity model is process-scoped: the gateway runs as the identity in
its own environment (`TEBAKO_AGENT_ID` + `TEBAKO_AGENT_CREDENTIAL`, spec
51). The HTTP face does not add a per-connection identity, so:

- it binds a **loopback** address only (`127.0.0.1` or `::1`); a
  non-loopback address is refused by name and the gateway does not start;
- with `TEBAKO_MCP_HTTP_TOKEN` set, every request must carry
  `Authorization: Bearer <token>` (constant-time compare); a missing or
  wrong token is `401` and is not a call — no journal record is written.

For several identities, run one gateway per identity (each on its own
port, each with its own environment) behind whatever supervisor you use.

```sh
# one gateway as the `build-agent` identity, on an ephemeral port
TEBAKO_AGENT_ID=build-agent \
TEBAKO_AGENT_CREDENTIAL="$BUILD_AGENT_TOKEN" \
TEBAKO_MCP_HTTP_TOKEN="$HTTP_TOKEN" \
tebako mcp --http 127.0.0.1:18765
# stderr: tebako mcp: http listening on http://127.0.0.1:18765/mcp
```

`127.0.0.1:0` binds a port the kernel chooses and reports it on stderr;
use it when the port is not fixed in advance.

## The surface

| request | reply |
|---|---|
| `POST /mcp` with one JSON-RPC message | `200` + `application/json` (the response) |
| `POST /mcp` with `Accept: text/event-stream` | `200` + `text/event-stream`, the response as one `event: message` frame |
| `POST /mcp` with a notification (no `id`) | `202` + empty body |
| `GET /mcp` with `Accept: text/event-stream` | the server→client SSE stream: `event: endpoint` (`data: /mcp`), then `: keepalive` comments every 15 s |
| `POST /mcp` carrying `shutdown` / `exit` | the reply, then the server exits 0 |
| any other path / method | `404` / `405` |

The methods are the stdio server's own: `initialize`,
`notifications/initialized`, `ping`, `tools/list`, `tools/call`,
`shutdown`, `exit`. Every message is dispatched through the same JSON-RPC
dispatcher and the same per-call admission as stdio, so a call makes the
same decision, returns the same structured result and appends the same
`event=mcp-call` journal record either way; only the framing differs.

### A quick manual session

```sh
curl -s -X POST http://127.0.0.1:18765/mcp \
  -H 'content-type: application/json' \
  -H "authorization: Bearer $HTTP_TOKEN" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}'

curl -s -X POST http://127.0.0.1:18765/mcp \
  -H 'content-type: application/json' \
  -H "authorization: Bearer $HTTP_TOKEN" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'

curl -s -X POST http://127.0.0.1:18765/mcp \
  -H 'content-type: application/json' \
  -H "authorization: Bearer $HTTP_TOKEN" \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"probe","arguments":{"pattern":"abc"}}}'

# the same call, with the response as an SSE frame
curl -sN -X POST http://127.0.0.1:18765/mcp \
  -H 'content-type: application/json' -H 'accept: text/event-stream' \
  -H "authorization: Bearer $HTTP_TOKEN" \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"probe","arguments":{"pattern":"abc"}}}'

# the server→client stream (Ctrl-C to stop; the gateway keeps running)
curl -sN http://127.0.0.1:18765/mcp -H 'accept: text/event-stream' \
  -H "authorization: Bearer $HTTP_TOKEN"
```

A refusal (a tool outside the identity's allowlist, a looser `limits`
value, an exhausted quota, an undeclared parameter …) is still a `200`
carrying the ordinary structured result — `isError: true` with the named
`tebako_error` — never an HTTP error status. HTTP statuses are transport
concerns only (auth, routing, framing).

To stop the server cleanly, send `shutdown` or `exit`; the reply is
written and the process exits 0, as the stdio server does on stdin EOF.

## Parallel calls

Each connection is served on its own thread. Independent `tools/call`
requests therefore run concurrently, and each call is its own process (a
warm worker, spec 46 §10, or the cold path) with its own working
directory, environment, journal record and result. Two concurrent calls
of one identity share the identity's quota window (spec 51 §4.3) — the
per-identity budget is the point — and can overshoot it by the calls
already in flight; the check and the charge are separate steps.

The warm worker pool (`TEBAKO_MCP_WARM`, on by default, `=0` to disable)
is shared across the connections of one server, keyed by (tool, runtime
line, agent identity) as it is for stdio.

## What the transport does not change

Every guarantee of the stdio gateway holds unchanged:

- **The policy point is one.** Identity, kill switch, allowlist, bounds,
  the manifest-declared parameters, egress, quotas and secret grants are
  decided by the same code for both transports. Compare a stdio session
  and an HTTP session on the same store with the same environment: the
  results and the journal records are identical field for field (the
  test `http_sse_transport_and_stdio_make_the_same_policy_decisions`).
- **The tool schema is the manifest's.** A tool's `inputSchema` is the
  gateway's base schema plus the payload manifest entrypoint's declared
  `params:` (spec 46 §3.5); an argument the manifest does not declare is
  refused by name.
- **Egress, secrets and quotas are the identity's.** The identity's
  `network.allow`, `secrets` and `quotas` blocks apply to HTTP calls
  exactly as to stdio calls (spec 51 §4.1–§4.3).
- **The journal is the ledger.** Every well-formed call — executed,
  refused or failed — appends one `event=mcp-call` record; protocol
  errors and `401`/`404`/`405`/`400` replies are not calls and write
  nothing.

## Troubleshooting

- **`--http binds a loopback address only …`** — the address is not
  `127.0.0.1` / `::1`; bind loopback and put a supervisor in front if the
  surface must be reachable from elsewhere.
- **`401 unauthorized`** — `TEBAKO_MCP_HTTP_TOKEN` is set on the gateway
  and the request's `Authorization: Bearer …` header is missing or does
  not match. It is not a tool call: nothing is journaled for it.
- **`501 Not Implemented` with a chunked body** — send the message with a
  `Content-Length` header (all normal HTTP clients do).
- **`404` on another path** — the gateway serves `/mcp` only.
- **The process exited right after a request** — the message was
  `shutdown` or `exit`; that is the clean shutdown, and the gateway's exit
  code is 0.
