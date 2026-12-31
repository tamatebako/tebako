#!/usr/bin/env python3
"""verdict-emit.py — stage a schema-1 verification verdict directory (spec 47 §2/§4).

Usage:
  verdict-emit.py --plan <plan.json> --out-dir <dir>
  verdict-emit.py --self-test

The plan JSON carries the run's claims; the emitter validates every rule in
spec 47 §2 fail-closed (named errors on stderr, non-zero exit), copies each
evidence file into <dir> under its bare name, writes
<id>.verdict.json plus its <id>.verdict.json.sha256 sidecar (<64hex>  <name>)
and prints the verdict path on stdout.

Plan shape (unknown keys outside `inputs` are refused):
{
  "kind": "reproducibility|package-path|jail-conformance|compliance-scan|benchmark",
  "id": "[A-Za-z0-9._-]+",
  "created_at": "YYYY-MM-DDTHH:MM:SSZ",            # optional; default now UTC
  "subject": [
    {"kind": "release", "ref": "tfs:github:owner/repo:tag", "commit": "<40|64 hex>"},
    {"kind": "tag", "ref": "<tag>", "commit": "<40|64 hex>"},
    {"kind": "artifact", "ref": "<bare file name>", "sha256": "<64 hex>", "path": "<file>"}
  ],
  "inputs": {"runner": ..., "toolchain": ..., "os": ..., "triplet": ...,
             "tebako_version": ..., "source_commit": "<40|64 hex>", ...extras},
  "result": {"status": "pass|fail|inconclusive",
             "checks": [{"name": ..., "status": "pass|fail|skip", "detail": ..., "digest": "<64hex>"}]},
  "evidence": [{"path": "<file>", "name": "<bare file name>", "sha256": "<64hex>"}],
  "signed": true|false, "pqc": true|false
}

An artifact subject row may carry `path` instead of `sha256` (the emitter
hashes the file; both given must agree). Evidence rows always carry `path`
(hashing the file); `name` defaults to the path's basename. Signature arms
default to <verdict-file>.asc and <verdict-file>.pqc.asc; an explicit
"signature" block may override the asc names and declare keyids.

Exit codes mirror spec 47 §6 where they apply: 65 manifest, 74 IO,
83 evidence digest conflict (2 for CLI usage).
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import re
import shutil
import sys
import tempfile
import unicodedata

EX_USAGE = 2
EX_MANIFEST = 65
EX_IO = 74
EX_EVIDENCE = 83

VERDICT_KINDS = (
    "reproducibility",
    "package-path",
    "jail-conformance",
    "compliance-scan",
    "benchmark",
)
SUBJECT_KINDS = ("release", "tag", "artifact")
RESULT_STATUSES = ("pass", "fail", "inconclusive")
CHECK_STATUSES = ("pass", "fail", "skip")
SIX_INPUTS = ("runner", "toolchain", "os", "triplet", "tebako_version", "source_commit")

PLAN_KEYS = ("kind", "id", "created_at", "subject", "inputs", "result", "evidence", "signed", "pqc", "signature", "reproducibility")
SUBJECT_KEYS = ("kind", "ref", "commit", "sha256", "path")
CHECK_KEYS = ("name", "status", "detail", "digest")
EVIDENCE_KEYS = ("name", "path", "sha256")
SIGNATURE_KEYS = ("signed", "classical", "pqc")
ARM_KEYS = ("asc", "keyid")

# Spec 51 §2 — the reproducibility block (the rebuild pins + per-artifact
# digests a third party reproduces against). The grammar's SSOT is
# crates/tebako-reproduce/src/lib.rs; this emitter mirrors it to refuse a
# malformed block at write time, never to emit one.
REPRO_BLOCK_KEYS = ("source_date_epoch", "sources", "toolchain", "rebuild", "artifacts")
REPRO_SOURCE_KEYS = ("name", "sha256")
REPRO_TOOLCHAIN_KEYS = ("name", "version", "sha256")
REPRO_REBUILD_KEYS = ("kind", "tree", "artifact")
REPRO_ARTIFACT_KEYS = ("name", "sha256", "size")
REBUILD_KINDS = ("limnifs-image",)

VERDICT_ID_RE = re.compile(r"[A-Za-z0-9._-]+")
RFC3339_UTC_RE = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z")
HEX_RE = re.compile(r"[0-9a-fA-F]+")


class EmitError(Exception):
    def __init__(self, finding: str, detail: str, code: int = EX_MANIFEST):
        super().__init__(f"{finding}: {detail}")
        self.finding = finding
        self.detail = detail
        self.code = code


def fail(finding: str, detail: str, code: int = EX_MANIFEST):
    raise EmitError(finding, detail, code)


# --------------------------------------------------------------- grammars


def is_sha256_hex(value: str) -> bool:
    return len(value) == 64 and HEX_RE.fullmatch(value) is not None


def is_commit_hex(value: str) -> bool:
    return len(value) in (40, 64) and HEX_RE.fullmatch(value) is not None


def is_keyid_hex(value: str) -> bool:
    return len(value) == 16 and HEX_RE.fullmatch(value) is not None


def is_safe_bare_name(value: str) -> bool:
    if not value or value in (".", ".."):
        return False
    if any(ch in value for ch in ("/", "\\", "\0")):
        return False
    return all(unicodedata.category(ch) != "Cc" for ch in value)


def is_verdict_id(value: str) -> bool:
    return bool(value) and VERDICT_ID_RE.fullmatch(value) is not None


def is_rfc3339_utc(value: str) -> bool:
    if RFC3339_UTC_RE.fullmatch(value) is None:
        return False
    try:
        datetime.datetime.strptime(value, "%Y-%m-%dT%H:%M:%SZ")
    except ValueError:
        return False
    return True


def sha256_file(path: str) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


# --------------------------------------------------------------- validators


def _reject_unknown(obj: dict, allowed, display: str):
    for key in obj:
        if key not in allowed:
            fail(
                "field-unknown",
                f"`{display}.{key}` is not a plan field ({', '.join(sorted(allowed))})",
            )


def _require(obj: dict, key: str, display: str):
    if key not in obj:
        fail("field-missing", f"required field `{display}.{key}` is missing")
    return obj[key]


def _nonempty_str(value, display: str) -> str:
    if not isinstance(value, str):
        fail("field-type", f"`{display}` must be a string")
    if value == "":
        fail("field-invalid", f"`{display}` must be a non-empty string")
    return value


def _optional_str(obj: dict, key: str, display: str):
    if key not in obj or obj[key] is None:
        return None
    return _nonempty_str(obj[key], display)


def _bool(value, display: str) -> bool:
    if not isinstance(value, bool):
        fail("field-type", f"`{display}` must be a boolean")
    return value


def _load_plan(plan_path: str) -> dict:
    try:
        text = pathlib.Path(plan_path).read_text(encoding="utf-8")
    except OSError as exc:
        fail("plan-io", f"cannot read plan '{plan_path}': {exc}", EX_IO)
    try:
        plan = json.loads(text)
    except json.JSONDecodeError as exc:
        fail("malformed-json", f"plan '{plan_path}' is not a JSON document: {exc}")
    if not isinstance(plan, dict):
        fail("field-type", "the plan must be a JSON object")
    return plan


def _parse_subject(plan: dict) -> list:
    rows = _require(plan, "subject", "plan")
    if not isinstance(rows, list):
        fail("field-type", "`subject` must be a list")
    if not rows:
        fail("subject-empty", "`subject` must name at least one release, tag or artifact")
    out = []
    for i, raw in enumerate(rows):
        display = f"subject[{i}]"
        if not isinstance(raw, dict):
            fail("field-type", f"`subject[{i}]` must be an object")
        _reject_unknown(raw, SUBJECT_KEYS, display)
        kind = _nonempty_str(_require(raw, "kind", display), f"{display}.kind")
        if kind not in SUBJECT_KINDS:
            fail("field-invalid", f"`{display}.kind` '{kind}' must be release, tag or artifact")
        ref = _nonempty_str(_require(raw, "ref", display), f"{display}.ref")
        if kind == "artifact" and not is_safe_bare_name(ref):
            fail("field-invalid", f"`{display}.ref` '{ref}' must be a bare artifact file name")
        commit = _optional_str(raw, "commit", f"{display}.commit")
        if commit is not None:
            if not is_commit_hex(commit):
                fail("field-invalid", f"`{display}.commit` '{commit}' must be 40 or 64 hex chars")
            commit = commit.lower()
        if kind == "tag" and commit is None:
            fail("field-missing", f"`{display}.commit` is required for a tag subject")
        sha = _optional_str(raw, "sha256", f"{display}.sha256")
        if sha is not None:
            if not is_sha256_hex(sha):
                fail("field-invalid", f"`{display}.sha256` '{sha}' must be 64 hex chars")
            sha = sha.lower()
        path = _optional_str(raw, "path", f"{display}.path")
        if path is not None:
            if kind != "artifact":
                fail("field-invalid", f"`{display}.path` is only valid on an artifact subject row")
            if not os.path.isfile(path):
                fail("subject-io", f"`{display}.path` '{path}' is missing or not a regular file", EX_IO)
            actual = sha256_file(path)
            if sha is not None and sha != actual:
                fail(
                    "subject-digest-mismatch",
                    f"`{display}` declares {sha} but '{path}' hashes to {actual}",
                    EX_EVIDENCE,
                )
            sha = actual
        if kind == "artifact" and sha is None:
            fail("field-missing", f"`{display}` artifact subject requires `sha256` or `path`")
        row = {"kind": kind, "ref": ref}
        if commit is not None:
            row["commit"] = commit
        if sha is not None:
            row["sha256"] = sha
        out.append(row)
    return out


def _parse_inputs(plan: dict) -> dict:
    inputs = _require(plan, "inputs", "plan")
    if not isinstance(inputs, dict):
        fail("field-type", "`inputs` must be an object")
    out = {}
    for key in SIX_INPUTS:
        value = _nonempty_str(_require(inputs, key, "inputs"), f"inputs.{key}")
        if key == "source_commit":
            if not is_commit_hex(value):
                fail("field-invalid", f"`inputs.source_commit` '{value}' must be 40 or 64 hex chars")
            value = value.lower()
        out[key] = value
    for key, value in inputs.items():
        if key not in out:
            out[key] = value
    return out


def _parse_result(plan: dict) -> dict:
    result = _require(plan, "result", "plan")
    if not isinstance(result, dict):
        fail("field-type", "`result` must be an object")
    _reject_unknown(result, ("status", "checks"), "result")
    status = _nonempty_str(_require(result, "status", "result"), "result.status")
    if status not in RESULT_STATUSES:
        fail("field-invalid", f"`result.status` '{status}' must be pass, fail or inconclusive")
    raw_checks = _require(result, "checks", "result")
    if not isinstance(raw_checks, list):
        fail("field-type", "`result.checks` must be a list")
    checks = []
    for i, raw in enumerate(raw_checks):
        display = f"result.checks[{i}]"
        if not isinstance(raw, dict):
            fail("field-type", f"`{display}` must be an object")
        _reject_unknown(raw, CHECK_KEYS, display)
        name = _nonempty_str(_require(raw, "name", display), f"{display}.name")
        c_status = _nonempty_str(_require(raw, "status", display), f"{display}.status")
        if c_status not in CHECK_STATUSES:
            fail("field-invalid", f"`{display}.status` '{c_status}' must be pass, fail or skip")
        detail = _nonempty_str(_require(raw, "detail", display), f"{display}.detail")
        digest = _optional_str(raw, "digest", f"{display}.digest")
        if digest is not None:
            if not is_sha256_hex(digest):
                fail("field-invalid", f"`{display}.digest` '{digest}' must be 64 hex chars")
            digest = digest.lower()
        row = {"name": name, "status": c_status, "detail": detail}
        if digest is not None:
            row["digest"] = digest
        checks.append(row)
    if status == "pass" and any(row["status"] == "fail" for row in checks):
        fail("result-inconsistent", "`result.status` is `pass` but a check row is `fail`")
    return {"status": status, "checks": checks}


def _parse_arm(raw, display: str, default_asc: str):
    if raw is None:
        return None
    if not isinstance(raw, dict):
        fail("field-type", f"`{display}` must be an object")
    _reject_unknown(raw, ARM_KEYS, display)
    if "asc" in raw and raw["asc"] is not None:
        asc = _nonempty_str(raw["asc"], f"{display}.asc")
    else:
        asc = default_asc
    if not is_safe_bare_name(asc):
        fail(
            "evidence-path-unsafe",
            f"`{display}.asc` '{asc}' must be a bare file name (no path separators, not `.`/`..`)",
        )
    keyid = _optional_str(raw, "keyid", f"{display}.keyid")
    if keyid is not None:
        if not is_keyid_hex(keyid):
            fail("field-invalid", f"`{display}.keyid` '{keyid}' must be 16 hex chars")
        keyid = keyid.lower()
    arm = {"asc": asc}
    if keyid is not None:
        arm["keyid"] = keyid
    return arm


def _parse_signature(plan: dict, verdict_name: str) -> dict:
    has_flags = "signed" in plan or "pqc" in plan
    has_block = "signature" in plan
    if has_flags and has_block:
        fail("field-invalid", "give either `signed`/`pqc` flags or an explicit `signature` block, not both")
    if has_block:
        block = plan["signature"]
        if not isinstance(block, dict):
            fail("field-type", "`signature` must be an object")
        _reject_unknown(block, SIGNATURE_KEYS, "signature")
        signed = _bool(_require(block, "signed", "signature"), "signature.signed")
        classical = _parse_arm(block.get("classical"), "signature.classical", f"{verdict_name}.asc")
        pqc = _parse_arm(block.get("pqc"), "signature.pqc", f"{verdict_name}.pqc.asc")
    else:
        signed = _bool(plan.get("signed", False), "signed")
        pqc_flag = _bool(plan.get("pqc", False), "pqc")
        if pqc_flag and not signed:
            fail("signature-inconsistent", "`pqc: true` requires `signed: true`")
        classical = {"asc": f"{verdict_name}.asc"} if signed else None
        pqc = {"asc": f"{verdict_name}.pqc.asc"} if pqc_flag else None
    if not signed and (classical is not None or pqc is not None):
        fail("signature-inconsistent", "signature arms are declared while `signature.signed` is false")
    if signed and classical is None and pqc is None:
        fail("signature-inconsistent", "`signature.signed: true` requires a declared classical or pqc arm")
    if classical is not None and pqc is not None and classical["asc"] == pqc["asc"]:
        fail("field-invalid", "signature.classical.asc and signature.pqc.asc must name different files")
    for display, arm in (("classical", classical), ("pqc", pqc)):
        if arm is None:
            continue
        if arm["asc"] in (verdict_name, f"{verdict_name}.sha256"):
            fail("field-invalid", f"signature.{display}.asc '{arm['asc']}' collides with the verdict outputs")
    out = {"signed": signed}
    if classical is not None:
        out["classical"] = classical
    if pqc is not None:
        out["pqc"] = pqc
    return out


def _parse_evidence(plan: dict, verdict_name: str, signature: dict):
    raw_rows = _require(plan, "evidence", "plan")
    if not isinstance(raw_rows, list):
        fail("field-type", "`evidence` must be a list")
    reserved = {verdict_name, f"{verdict_name}.sha256"}
    for arm in ("classical", "pqc"):
        if arm in signature:
            reserved.add(signature[arm]["asc"])
    rows = []
    copies = []
    seen = set()
    for i, raw in enumerate(raw_rows):
        display = f"evidence[{i}]"
        if not isinstance(raw, dict):
            fail("field-type", f"`{display}` must be an object")
        _reject_unknown(raw, EVIDENCE_KEYS, display)
        path = _nonempty_str(_require(raw, "path", display), f"{display}.path")
        name = _optional_str(raw, "name", f"{display}.name")
        if name is None:
            name = os.path.basename(path)
        if not is_safe_bare_name(name):
            fail(
                "evidence-path-unsafe",
                f"`{display}.name` '{name}' must be a bare file name (no path separators, not `.`/`..`)",
            )
        if name in seen:
            fail("evidence-duplicate", f"evidence file `{name}` is listed more than once")
        seen.add(name)
        if name in reserved:
            fail("field-invalid", f"evidence name `{name}` collides with the verdict's own outputs")
        declared = _optional_str(raw, "sha256", f"{display}.sha256")
        if declared is not None:
            if not is_sha256_hex(declared):
                fail("field-invalid", f"`{display}.sha256` '{declared}' must be 64 hex chars")
            declared = declared.lower()
        if not os.path.isfile(path):
            fail("evidence-io", f"evidence file '{path}' is missing or not a regular file", EX_IO)
        actual = sha256_file(path)
        if declared is not None and declared != actual:
            fail(
                "evidence-digest-mismatch",
                f"evidence `{name}` declares {declared} but '{path}' hashes to {actual}",
                EX_EVIDENCE,
            )
        rows.append({"name": name, "sha256": actual})
        copies.append((path, name))
    return rows, copies


def _is_relative_tree(value: str) -> bool:
    if not value or value.startswith("/") or "\\" in value:
        return False
    return all(part not in ("", ".", "..") for part in value.split("/"))


def _parse_reproducibility(plan: dict):
    """Validate the plan's `reproducibility` block (spec 51 §2) — the
    rebuild pins and per-artifact digests the verdict publishes."""
    if "reproducibility" not in plan or plan["reproducibility"] is None:
        return None
    raw = plan["reproducibility"]
    if not isinstance(raw, dict):
        fail("field-type", "`reproducibility` must be an object")
    _reject_unknown(raw, REPRO_BLOCK_KEYS, "reproducibility")
    epoch = _require(raw, "source_date_epoch", "reproducibility")
    if isinstance(epoch, bool) or not isinstance(epoch, (str, int)):
        fail("field-type", "`reproducibility.source_date_epoch` must be a decimal integer string or number")
    epoch_text = str(epoch)
    if epoch_text == "" or not epoch_text.isdigit():
        fail(
            "field-invalid",
            f"`reproducibility.source_date_epoch` '{epoch_text}' is not a non-negative integer number of seconds",
        )

    sources = []
    for i, row in enumerate(raw.get("sources") or []):
        display = f"reproducibility.sources[{i}]"
        if not isinstance(row, dict):
            fail("field-type", f"`{display}` must be an object")
        _reject_unknown(row, REPRO_SOURCE_KEYS, display)
        name = _nonempty_str(_require(row, "name", display), f"{display}.name")
        if not is_safe_bare_name(name):
            fail("field-invalid", f"`{display}.name` '{name}' must be a bare file name")
        sha = _nonempty_str(_require(row, "sha256", display), f"{display}.sha256")
        if not is_sha256_hex(sha):
            fail("field-invalid", f"`{display}.sha256` '{sha}' must be 64 hex chars")
        if any(s["name"] == name for s in sources):
            fail("source-duplicate", f"source pin `{name}` is listed more than once")
        sources.append({"name": name, "sha256": sha.lower()})

    toolchain_rows = _require(raw, "toolchain", "reproducibility")
    if not isinstance(toolchain_rows, list) or not toolchain_rows:
        fail("field-invalid", "`reproducibility.toolchain` must be a non-empty list")
    toolchain = []
    for i, row in enumerate(toolchain_rows):
        display = f"reproducibility.toolchain[{i}]"
        if not isinstance(row, dict):
            fail("field-type", f"`{display}` must be an object")
        _reject_unknown(row, REPRO_TOOLCHAIN_KEYS, display)
        entry = {
            "name": _nonempty_str(_require(row, "name", display), f"{display}.name"),
            "version": _nonempty_str(_require(row, "version", display), f"{display}.version"),
        }
        sha = _optional_str(row, "sha256", f"{display}.sha256")
        if sha is not None:
            if not is_sha256_hex(sha):
                fail("field-invalid", f"`{display}.sha256` '{sha}' must be 64 hex chars")
            entry["sha256"] = sha.lower()
        if any(t["name"] == entry["name"] for t in toolchain):
            fail("toolchain-duplicate", f"toolchain pin `{entry['name']}` is listed more than once")
        toolchain.append(entry)

    artifacts_rows = _require(raw, "artifacts", "reproducibility")
    if not isinstance(artifacts_rows, list) or not artifacts_rows:
        fail("field-invalid", "`reproducibility.artifacts` must be a non-empty list")
    artifacts = []
    for i, row in enumerate(artifacts_rows):
        display = f"reproducibility.artifacts[{i}]"
        if not isinstance(row, dict):
            fail("field-type", f"`{display}` must be an object")
        _reject_unknown(row, REPRO_ARTIFACT_KEYS, display)
        name = _nonempty_str(_require(row, "name", display), f"{display}.name")
        if not is_safe_bare_name(name):
            fail("field-invalid", f"`{display}.name` '{name}' must be a bare file name")
        sha = _nonempty_str(_require(row, "sha256", display), f"{display}.sha256")
        if not is_sha256_hex(sha):
            fail("field-invalid", f"`{display}.sha256` '{sha}' must be 64 hex chars")
        if any(a["name"] == name for a in artifacts):
            fail("artifact-duplicate", f"artifact pin `{name}` is listed more than once")
        entry = {"name": name, "sha256": sha.lower()}
        size = row.get("size")
        if size is not None:
            if isinstance(size, bool) or not isinstance(size, int) or size < 0:
                fail("field-type", f"`{display}.size` must be a non-negative integer")
            entry["size"] = size
        artifacts.append(entry)

    rebuild = raw.get("rebuild")
    if rebuild is not None:
        if not isinstance(rebuild, dict):
            fail("field-type", "`reproducibility.rebuild` must be an object")
        _reject_unknown(rebuild, REPRO_REBUILD_KEYS, "reproducibility.rebuild")
        kind = _nonempty_str(_require(rebuild, "kind", "reproducibility.rebuild"), "reproducibility.rebuild.kind")
        if kind not in REBUILD_KINDS:
            fail(
                "rebuild-kind-unknown",
                f"rebuild kind `{kind}` is not one of {', '.join(REBUILD_KINDS)}",
            )
        tree = _nonempty_str(_require(rebuild, "tree", "reproducibility.rebuild"), "reproducibility.rebuild.tree")
        if not _is_relative_tree(tree):
            fail("field-invalid", f"`reproducibility.rebuild.tree` '{tree}' must be a source-relative directory path")
        artifact = _optional_str(rebuild, "artifact", "reproducibility.rebuild.artifact")
        if artifact is not None:
            if not any(a["name"] == artifact for a in artifacts):
                fail(
                    "field-invalid",
                    f"`reproducibility.rebuild.artifact` '{artifact}' does not name an artifact pin",
                )
        elif len(artifacts) > 1:
            fail(
                "field-missing",
                "`reproducibility.rebuild.artifact` is required when the verdict pins more than one artifact",
            )
        rebuild = {"kind": kind, "tree": tree}
        if artifact is not None:
            rebuild["artifact"] = artifact

    block = {"source_date_epoch": epoch}
    if sources:
        block["sources"] = sources
    block["toolchain"] = toolchain
    if rebuild is not None:
        block["rebuild"] = rebuild
    block["artifacts"] = artifacts
    return block


def _build_verdict(plan: dict):
    _reject_unknown(plan, PLAN_KEYS, "plan")
    kind = _nonempty_str(_require(plan, "kind", "plan"), "kind")
    if kind not in VERDICT_KINDS:
        fail("kind-unknown", f"verdict kind `{kind}` is not one of {', '.join(VERDICT_KINDS)}")
    verdict_id = _nonempty_str(_require(plan, "id", "plan"), "id")
    if not is_verdict_id(verdict_id):
        fail("field-invalid", f"verdict `id` '{verdict_id}' must match [A-Za-z0-9._-]+")
    if verdict_id.endswith(".verdict.json") or verdict_id == "verdict.json":
        fail("field-invalid", f"verdict `id` '{verdict_id}' must not carry the .verdict.json suffix")
    created_at = _optional_str(plan, "created_at", "created_at")
    if created_at is None:
        created_at = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    elif not is_rfc3339_utc(created_at):
        fail("field-invalid", f"`created_at` '{created_at}' is not RFC 3339 UTC (YYYY-MM-DDTHH:MM:SSZ)")
    verdict_name = f"{verdict_id}.verdict.json"
    subject = _parse_subject(plan)
    inputs = _parse_inputs(plan)
    result = _parse_result(plan)
    signature = _parse_signature(plan, verdict_name)
    evidence, copies = _parse_evidence(plan, verdict_name, signature)
    reproducibility = _parse_reproducibility(plan)
    if reproducibility is not None and kind != "reproducibility":
        fail(
            "field-invalid",
            f"a `reproducibility` block applies to kind `reproducibility`, not `{kind}`",
        )
    doc = {
        "schema_version": 1,
        "kind": kind,
        "id": verdict_id,
        "created_at": created_at,
        "subject": subject,
        "inputs": inputs,
        "result": result,
        "evidence": evidence,
        "signature": signature,
    }
    if reproducibility is not None:
        doc["reproducibility"] = reproducibility
    return verdict_name, doc, copies


def _atomic_write(path: pathlib.Path, data: bytes):
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=str(path.parent))
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
        os.replace(tmp_name, path)
    except BaseException:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


def emit(plan_path: str, out_dir: str) -> str:
    plan = _load_plan(plan_path)
    verdict_name, doc, copies = _build_verdict(plan)
    payload = (json.dumps(doc, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    digest = hashlib.sha256(payload).hexdigest()
    out = pathlib.Path(out_dir)
    try:
        out.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        fail("out-io", f"cannot create out dir '{out_dir}': {exc}", EX_IO)
    if not out.is_dir():
        fail("out-io", f"out path '{out_dir}' is not a directory", EX_IO)
    for src, name in copies:
        dest = out / name
        try:
            shutil.copyfile(src, dest)
        except OSError as exc:
            fail("evidence-io", f"cannot stage evidence '{src}' as '{dest}': {exc}", EX_IO)
    try:
        _atomic_write(out / verdict_name, payload)
        _atomic_write(out / f"{verdict_name}.sha256", f"{digest}  {verdict_name}\n".encode("utf-8"))
    except OSError as exc:
        fail("out-io", f"cannot write the verdict into '{out_dir}': {exc}", EX_IO)
    return str(out / verdict_name)


# --------------------------------------------------------------- self-test


def self_test() -> int:
    failures = []
    passed = [0]

    def check(label, condition, message=""):
        if condition:
            passed[0] += 1
        else:
            failures.append(f"{label}: {message}")

    with tempfile.TemporaryDirectory(prefix="verdict-emit-selftest-") as td:
        root = pathlib.Path(td)
        ev = root / "repro-log.txt"
        ev.write_text("reproduction log\n", encoding="utf-8")
        art = root / "tebako-2.8.111-x86_64-linux.tfs"
        art.write_bytes(b"\x00image-bytes\n")
        ev_sha = hashlib.sha256(ev.read_bytes()).hexdigest()
        art_sha = hashlib.sha256(art.read_bytes()).hexdigest()
        commit = "0123456789abcdef0123456789abcdef01234567"

        def base_plan(**overrides):
            plan = {
                "kind": "reproducibility",
                "id": "repro-2026-12-28-v2.0.0",
                "created_at": "2026-12-28T00:00:00Z",
                "subject": [
                    {"kind": "release", "ref": "tfs:github:tamatebako/tebako:v2.0.0", "commit": commit},
                    {"kind": "tag", "ref": "v2.0.0", "commit": commit},
                    {"kind": "artifact", "ref": art.name, "path": str(art)},
                ],
                "inputs": {
                    "runner": "github-actions ubuntu-24.04",
                    "toolchain": "rust 1.88 + ruby 3.4.2",
                    "os": "linux",
                    "triplet": "x86_64-linux",
                    "tebako_version": "2.8.111",
                    "source_commit": commit,
                },
                "result": {
                    "status": "pass",
                    "checks": [
                        {
                            "name": "reproducible-press",
                            "status": "pass",
                            "detail": "image bytes match the reference build",
                            "digest": art_sha,
                        }
                    ],
                },
                "evidence": [{"path": str(ev)}],
                "signed": False,
            }
            plan.update(overrides)
            return plan

        counter = [0]

        def try_emit(doc):
            counter[0] += 1
            plan_file = root / f"plan-{counter[0]}.json"
            plan_file.write_text(json.dumps(doc), encoding="utf-8")
            out = root / f"out-{counter[0]}"
            try:
                path = emit(str(plan_file), str(out))
                return 0, None, path, out
            except EmitError as exc:
                return exc.code, exc.finding, None, out

        def expect_ok(label, doc, verify=None):
            code, finding, path, out = try_emit(doc)
            if code != 0:
                failures.append(f"{label}: expected success, failed with {finding}")
                return None
            if verify is not None:
                try:
                    verify(pathlib.Path(path), out)
                except AssertionError as exc:
                    failures.append(f"{label}: {exc}")
                    return None
            passed[0] += 1
            return pathlib.Path(path), out

        def expect_fail(label, doc, want_finding, want_code=EX_MANIFEST):
            code, finding, _, _ = try_emit(doc)
            if code == 0:
                failures.append(f"{label}: expected {want_finding}, but a verdict was emitted")
            elif finding != want_finding or code != want_code:
                failures.append(
                    f"{label}: expected {want_finding}/{want_code}, got {finding}/{code}"
                )
            else:
                passed[0] += 1

        def verify_pass(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            assert doc["schema_version"] == 1, "schema_version"
            assert doc["kind"] == "reproducibility", "kind"
            assert doc["id"] == "repro-2026-12-28-v2.0.0", "id"
            assert doc["created_at"] == "2026-12-28T00:00:00Z", "created_at"
            assert path.name == "repro-2026-12-28-v2.0.0.verdict.json", "file name"
            assert doc["subject"][2]["sha256"] == art_sha, "subject artifact hash"
            assert doc["inputs"]["source_commit"] == commit, "source_commit"
            assert doc["result"]["status"] == "pass", "result status"
            assert doc["evidence"] == [{"name": "repro-log.txt", "sha256": ev_sha}], "evidence row"
            assert doc["signature"] == {"signed": False}, "unsigned signature block"
            assert (out / "repro-log.txt").read_bytes() == ev.read_bytes(), "evidence copy bytes"
            sidecar = (out / (path.name + ".sha256")).read_text(encoding="utf-8")
            actual = hashlib.sha256(path.read_bytes()).hexdigest()
            assert sidecar == f"{actual}  {path.name}\n", f"sidecar {sidecar!r}"

        expect_ok("pass unsigned verdict", base_plan(), verify_pass)

        repro_block = {
            "source_date_epoch": "1700000000",
            "sources": [{"name": "tfs-ruby-4.0.9-src.tar.gz", "sha256": "c" * 64}],
            "toolchain": [{"name": "tfs", "version": "2.8.113"}],
            "rebuild": {"kind": "limnifs-image", "tree": "ci/fixtures/repro-payload"},
            "artifacts": [{"name": art.name, "sha256": art_sha, "size": art.stat().st_size}],
        }

        def verify_repro(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            block = doc["reproducibility"]
            assert block["source_date_epoch"] == "1700000000", "reproducibility epoch"
            assert block["sources"][0]["name"] == "tfs-ruby-4.0.9-src.tar.gz", "source pin"
            assert block["toolchain"][0] == {"name": "tfs", "version": "2.8.113"}, "toolchain pin"
            assert block["rebuild"] == {"kind": "limnifs-image", "tree": "ci/fixtures/repro-payload"}, "rebuild recipe"
            assert block["artifacts"][0]["name"] == art.name, "artifact pin"
            assert block["artifacts"][0]["size"] == art.stat().st_size, "artifact size"

        expect_ok(
            "reproducibility block verdict",
            base_plan(id="repro-block-verdict", reproducibility=repro_block),
            verify_repro,
        )
        expect_fail(
            "unknown rebuild kind",
            base_plan(id="repro-bad-kind", reproducibility={**repro_block, "rebuild": {"kind": "magic", "tree": "x"}}),
            "rebuild-kind-unknown",
        )
        expect_fail(
            "traversing rebuild tree",
            base_plan(
                id="repro-bad-tree",
                reproducibility={**repro_block, "rebuild": {"kind": "limnifs-image", "tree": "../x"}},
            ),
            "field-invalid",
        )
        expect_fail(
            "reproducibility block on another kind",
            base_plan(id="repro-other-kind", kind="benchmark", reproducibility=repro_block),
            "field-invalid",
        )
        expect_fail(
            "unknown reproducibility block key",
            base_plan(id="repro-unknown-key", reproducibility={**repro_block, "future": 1}),
            "field-unknown",
        )
        expect_fail(
            "malformed epoch",
            base_plan(id="repro-bad-epoch", reproducibility={**repro_block, "source_date_epoch": "soon"}),
            "field-invalid",
        )
        expect_fail(
            "duplicate artifact pin",
            base_plan(
                id="repro-dup-artifact",
                reproducibility={**repro_block, "artifacts": [repro_block["artifacts"][0], repro_block["artifacts"][0]]},
            ),
            "artifact-duplicate",
        )

        def verify_signed(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            assert doc["signature"] == {
                "signed": True,
                "classical": {"asc": f"{path.name}.asc"},
                "pqc": {"asc": f"{path.name}.pqc.asc"},
            }, f"signature block {doc['signature']!r}"

        expect_ok(
            "signed + pqc verdict",
            base_plan(id="signed-verdict", signed=True, pqc=True),
            verify_signed,
        )

        def verify_fail(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            assert doc["result"]["status"] == "fail", "fail status"
            assert doc["evidence"] == [], "empty evidence list"
            assert not (out / "repro-log.txt").exists(), "no stale evidence copy"

        expect_ok(
            "fail verdict",
            base_plan(
                id="fail-case",
                result={
                    "status": "fail",
                    "checks": [{"name": "suite", "status": "fail", "detail": "the check failed"}],
                },
                evidence=[],
            ),
            verify_fail,
        )

        def verify_renamed(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            assert doc["evidence"] == [{"name": "renamed.log", "sha256": ev_sha}], "renamed evidence"
            assert (out / "renamed.log").read_bytes() == ev.read_bytes(), "renamed copy"
            assert not (out / "repro-log.txt").exists(), "original name not staged"

        expect_ok(
            "evidence renamed to a bare name",
            base_plan(evidence=[{"name": "renamed.log", "path": str(ev)}]),
            verify_renamed,
        )

        def verify_custom_signature(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            assert doc["signature"] == {
                "signed": True,
                "classical": {"asc": "custom.asc", "keyid": "0123456789abcdef"},
                "pqc": {"asc": f"{path.name}.pqc.asc"},
            }, f"custom signature block {doc['signature']!r}"

        explicit = base_plan(id="custom-sig")
        del explicit["signed"]
        explicit["signature"] = {
            "signed": True,
            "classical": {"asc": "custom.asc", "keyid": "0123456789ABCDEF"},
            "pqc": {},
        }
        expect_ok("explicit signature block", explicit, verify_custom_signature)

        def verify_defaults(path, out):
            doc = json.loads(path.read_text(encoding="utf-8"))
            assert doc["signature"] == {
                "signed": True,
                "classical": {"asc": f"{path.name}.asc"},
                "pqc": {"asc": f"{path.name}.pqc.asc"},
            }, f"default arm names {doc['signature']!r}"

        explicit_defaults = base_plan(id="default-sig")
        del explicit_defaults["signed"]
        explicit_defaults["signature"] = {"signed": True, "classical": {}, "pqc": {}}
        expect_ok("explicit signature defaults", explicit_defaults, verify_defaults)

        expect_fail("unknown kind", base_plan(kind="bogus"), "kind-unknown")
        expect_fail(
            "pass result with a fail check",
            base_plan(
                result={
                    "status": "pass",
                    "checks": [{"name": "suite", "status": "fail", "detail": "nope"}],
                }
            ),
            "result-inconsistent",
        )
        expect_fail(
            "unsafe evidence name",
            base_plan(evidence=[{"name": "../evil.log", "path": str(ev)}]),
            "evidence-path-unsafe",
        )
        expect_fail(
            "duplicate evidence names",
            base_plan(evidence=[{"name": "dup.log", "path": str(ev)}, {"name": "dup.log", "path": str(ev)}]),
            "evidence-duplicate",
        )
        expect_fail(
            "evidence name collides with the verdict",
            base_plan(id="clash", evidence=[{"name": "clash.verdict.json", "path": str(ev)}]),
            "field-invalid",
        )
        missing_input = base_plan()
        del missing_input["inputs"]["triplet"]
        expect_fail("missing required input", missing_input, "field-missing")
        bad_commit = base_plan()
        bad_commit["inputs"]["source_commit"] = "abc123"
        expect_fail("invalid source_commit", bad_commit, "field-invalid")
        missing_tag_commit = base_plan()
        del missing_tag_commit["subject"][1]["commit"]
        expect_fail("tag subject without commit", missing_tag_commit, "field-missing")
        no_artifact_digest = base_plan()
        no_artifact_digest["subject"][2] = {"kind": "artifact", "ref": art.name}
        expect_fail("artifact subject without sha256/path", no_artifact_digest, "field-missing")
        expect_fail("invalid id", base_plan(id="bad/id"), "field-invalid")
        expect_fail("id carries the suffix", base_plan(id="x.verdict.json"), "field-invalid")
        expect_fail("pqc without signed", base_plan(pqc=True), "signature-inconsistent")
        no_arms = base_plan(id="no-arms")
        del no_arms["signed"]
        no_arms["signature"] = {"signed": True}
        expect_fail("signed with no arms", no_arms, "signature-inconsistent")
        expect_fail(
            "evidence digest mismatch",
            base_plan(evidence=[{"path": str(ev), "sha256": "0" * 64}]),
            "evidence-digest-mismatch",
            EX_EVIDENCE,
        )
        expect_fail(
            "missing evidence file",
            base_plan(evidence=[{"path": str(root / "nope.txt")}]),
            "evidence-io",
            EX_IO,
        )
        expect_fail(
            "missing subject artifact file",
            base_plan(subject=[{"kind": "artifact", "ref": "gone.tfs", "path": str(root / "gone.tfs")}]),
            "subject-io",
            EX_IO,
        )
        expect_fail("bad created_at", base_plan(created_at="2026-12-28"), "field-invalid")
        expect_fail("unknown plan key", base_plan(signedd=True), "field-unknown")

        # malformed plan JSON
        bad_json = root / "bad.json"
        bad_json.write_text("{not json", encoding="utf-8")
        try:
            emit(str(bad_json), str(root / "bad-out"))
            failures.append("malformed plan JSON: expected a named failure")
        except EmitError as exc:
            check("malformed plan JSON", exc.finding == "malformed-json", f"got {exc.finding}")

        # CLI path prints the verdict path
        cli_plan = root / "cli-plan.json"
        cli_plan.write_text(json.dumps(base_plan(id="cli-case")), encoding="utf-8")
        import contextlib
        import io

        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = main(["--plan", str(cli_plan), "--out-dir", str(root / "cli-out")])
        printed = buf.getvalue().strip()
        check("CLI exit status", rc == 0, f"got {rc}")
        check("CLI prints the verdict path", printed.endswith("cli-case.verdict.json"), printed)

    if failures:
        for failure in failures:
            print(f"verdict-emit self-test: FAIL: {failure}", file=sys.stderr)
        return 1
    print(f"verdict-emit self-test: {passed[0]} cases passed")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(
        prog="verdict-emit.py",
        description="Stage a schema-1 verification verdict directory (spec 47 §2/§4).",
    )
    parser.add_argument("--plan", help="the plan JSON file")
    parser.add_argument("--out-dir", help="the directory to stage the verdict in")
    parser.add_argument("--self-test", action="store_true", help="run the emitter self-test")
    args = parser.parse_args(argv)
    if args.self_test:
        return self_test()
    if not args.plan or not args.out_dir:
        parser.error("--plan and --out-dir are required (or use --self-test)")
    try:
        path = emit(args.plan, args.out_dir)
    except EmitError as exc:
        print(f"verdict-emit: NAMED FAILURE: {exc.finding}: {exc.detail}", file=sys.stderr)
        return exc.code
    print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
