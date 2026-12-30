#!/usr/bin/env python3
"""mcp_client.py — a minimal, generic MCP stdio client.

Drives any newline-delimited JSON-RPC 2.0 MCP server — the transport
`tebako mcp` speaks (one JSON message per line, no Content-Length framing,
spec 46 §2.1) — from a session file, one request at a time, and echoes each
response line to stdout.

    mcp_client.py --session requests.jsonl -- tebako mcp

Session-file rules (one JSON object per line, blank lines ignored):

- a request carrying an `id` member is written and its single response line
  is read back before the next line is written; the response is printed to
  stdout as the server sent it;
- a line with no `id` is a notification (`notifications/initialized`): it is
  written and never awaited;
- after the session file is exhausted — or immediately after a `shutdown`
  response — stdin is closed and the server's exit status is returned.

Nothing but the server's response lines reaches stdout, so a recipe can
capture it and parse the structured results. The server's stderr (tebako's
version banner, diagnostics) passes through untouched.
"""

import argparse
import json
import subprocess
import sys


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--session", required=True, help="JSON-RPC request lines, one per line")
    parser.add_argument("server", nargs=argparse.REMAINDER, help="server command after `--`")
    args = parser.parse_args()

    server = args.server
    if server and server[0] == "--":
        server = server[1:]
    if not server:
        parser.error("a server command is required after `--` (e.g. -- tebako mcp)")

    requests = []
    with open(args.session, "r", encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if line:
                requests.append(json.loads(line))

    proc = subprocess.Popen(
        server,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    try:
        for request in requests:
            proc.stdin.write(json.dumps(request) + "\n")
            proc.stdin.flush()
            if "id" not in request:
                continue
            response_line = proc.stdout.readline()
            if not response_line:
                print(
                    f"mcp_client: the server closed stdout before answering id {request['id']!r}",
                    file=sys.stderr,
                )
                return 1
            sys.stdout.write(response_line if response_line.endswith("\n") else response_line + "\n")
            sys.stdout.flush()
            if request.get("method") == "shutdown":
                break
    finally:
        try:
            proc.stdin.close()
        except BrokenPipeError:
            pass
        status = proc.wait()
    return status


if __name__ == "__main__":
    sys.exit(main())
