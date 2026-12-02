#!/usr/bin/env bash
# ci/sealed-network-audit.sh — the egress classifier for the
# sealed-network proof (tebako#1166). Reads ONE strace capture
# (`strace -f -e trace=%network,execve -o <trace> <cmd>`) of a payload
# dispatch that ran in a networkless namespace and answers the only
# question the air-gap claim asks: did anything in the process tree
# even ATTEMPT to reach the network?
#
# The audit sits at the syscall layer on purpose. A packet capture
# cannot see an attempt the namespace dropped before the wire
# (ENETUNREACH at connect leaves no packets), and the product's own
# journal cannot prove its own completeness (spec 25 §1's correlation
# law: an escape is invisible from inside by definition). strace's
# ptrace view sees the attempt either way.
#
#   ci/sealed-network-audit.sh <trace.log> <execve-pattern> <label>
#
# Verdicts (loud, never vacuous):
#   exit 0  PROOF GREEN — the trace is live (the execve-pattern matched
#           at least one execve line, so the subject was really traced)
#           and carries no egress attempt.
#   exit 1  EGRESS — the trace carries at least one egress attempt;
#           every offending line is printed.
#   exit 2  VACUOUS — the trace is missing, empty, or never shows the
#           subject's execve: a run that traced nothing proves nothing.
#
# Egress attempts, defined: an OUTBOUND inet operation — connect(2),
# sendto(2), sendmsg(2), sendmmsg(2) carrying an AF_INET/AF_INET6 peer —
# plus the raw syscall(2) spellings of the socket family (the preload's
# own named caveat, spec 08 §5: a payload that bypasses libc). The
# x86_64 and aarch64 syscall numbers are both matched so the same audit
# grades captures from either arch. AF_UNIX peers (the nscd probe every
# glibc process makes) and inbound verbs (bind/listen/accept) are NOT
# egress: they are counted in the summary, never failed.

set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: $0 <trace.log> <execve-pattern> <label>" >&2
  exit 2
fi
TRACE="$1"
PATTERN="$2"
LABEL="$3"

if [ ! -s "$TRACE" ]; then
  echo "sealed-audit[$LABEL]: VACUOUS — the trace '$TRACE' is missing or empty; a run that captured nothing proves nothing" >&2
  exit 2
fi

# Liveness: the subject's own exec must be in the capture. strace
# prints the pid, two spaces, then the call; execve lines name the
# image being exec'd. A dispatch that never shows its runtime exe was
# never traced — the green would be hollow. (No pipeline into grep -q
# here: -q's early exit can SIGPIPE the producer, and pipefail would
# then read a MATCH as a failure.)
execve_lines="$(grep -E "^[0-9]+ +execve\(" "$TRACE" || true)"
if ! grep -qE "$PATTERN" <<<"$execve_lines"; then
  echo "sealed-audit[$LABEL]: VACUOUS — no execve line matches /$PATTERN/; the trace never saw its subject" >&2
  exit 2
fi

# The egress set. strace decodes a peer address into the call's args,
# so an inet attempt always carries a literal AF_INET / AF_INET6:
#   connect(3, {sa_family=AF_INET, sin_port=htons(443), ...}, 16) = -1 ENETUNREACH
#   sendto(4, ..., {sa_family=AF_INET6, sin6_port=htons(53), ...}, 28) = -1 ...
egress="$(grep -E "^[0-9]+ +(connect|sendto|sendmsg|sendmmsg)\(.*AF_INET6?" "$TRACE" || true)"

# The libc-bypass spelling: syscall(2) with a socket-family number as
# the first arg. strace renders the number in hex; match decimal too —
# a future strace that renders decimal must not slip past.
#   x86_64:  socket 41/0x29  connect 42/0x2a  sendto 44/0x2c
#            sendmsg 46/0x2e  sendmmsg 307/0x133
#   aarch64: socket 198/0xc6 connect 203/0xcb sendto 206/0xce
#            sendmsg 211/0xd3 sendmmsg 269/0x10d
raw="$(grep -E "^[0-9]+ +syscall\((0x29|0x2a|0x2c|0x2e|0x133|0xc6|0xcb|0xce|0xd3|0x10d|41|42|44|46|307|198|203|206|211|269)," "$TRACE" || true)"

if [ -n "$egress" ] || [ -n "$raw" ]; then
  echo "sealed-audit[$LABEL]: EGRESS — the sealed run attempted the network:" >&2
  [ -n "$egress" ] && printf '%s\n' "$egress" >&2
  [ -n "$raw" ] && { echo "  raw-syscall spellings:" >&2; printf '%s\n' "$raw" >&2; }
  exit 1
fi

# Green — print the full picture so the summary IS the evidence: how
# many processes the trace followed, which network syscalls occurred at
# all, and which address families any socket() touched. The expected
# green line for a warm-cache dispatch is "network syscalls: none" or
# AF_UNIX-only noise (glibc's nscd probe).
pids="$(grep -oE "^[0-9]+" "$TRACE" | sort -u | wc -l | tr -d ' ' || true)"
execs="$(grep -cE "^[0-9]+ +execve\(" "$TRACE" || true)"
calls="$(grep -oE "^[0-9]+ +[a-z_][a-z0-9_]*\(" "$TRACE" | sed -E 's/^[0-9]+ +//; s/\($//' | sort | uniq -c | sort -rn || true)"
families="$(grep -oE "AF_(UNIX|INET6?|NETLINK|PACKET)" "$TRACE" | sort | uniq -c | sort -rn || true)"
echo "sealed-audit[$LABEL]: PROOF GREEN — zero egress attempts"
echo "  trace: $TRACE"
echo "  processes traced: $pids; execve lines: $execs"
echo "  network syscalls observed:"
if [ -n "$calls" ]; then printf '%s\n' "$calls" | sed 's/^/    /'; else echo "    (none)"; fi
echo "  address families observed:"
if [ -n "$families" ]; then printf '%s\n' "$families" | sed 's/^/    /'; else echo "    (none)"; fi
