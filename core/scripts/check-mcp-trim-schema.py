#!/usr/bin/env python3
"""Check the live stdio catalog and real trim results with python-jsonschema (Draft 2020-12).

`tools/list` carries the ten non-interfering tools with their `inputSchema` only (at most 13,800
bytes per version). The complete `outputSchema` of every tool is read from
`resources/read arb://schemas/{tool}` and checked too. The eleven tools removed from MCP
(recording, devices, settings, bundle deletion, save-job recovery) answer `-32602`.
"""
import argparse
import json
import re
import runpy
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry

VERSIONS = runpy.run_path(str(Path(__file__).with_name("mcp_versions.py")))["VERSIONS"]
TOOLS_LIST_BUDGET = 13_800
TOOLS = (
    "arb_status", "arb_list_bundles", "arb_save", "arb_save_and_inspect", "arb_screenshot",
    "arb_timeline_overview", "arb_query_logs", "arb_inspect_frames", "arb_export_trim",
    "arb_export_frame_png",
)
REMOVED_TOOLS = (
    "arb_capture_start", "arb_capture_stop", "arb_config_get", "arb_config_update", "arb_devices",
    "arb_jobs", "arb_save_logs", "arb_trash_bundle", "arb_restore_bundle", "arb_gc_bundles",
    "arb_forget_bundle",
)


JAPANESE = re.compile("[\u3040-\u30ff\u4e00-\u9fff]")


def generated_text(text, body):
    """`text` without the string values of `body`: echoed paths and IDs may be Japanese."""
    values = []

    def collect(node):
        if isinstance(node, str):
            values.append(node)
        elif isinstance(node, dict):
            for child in node.values():
                collect(child)
        elif isinstance(node, list):
            for child in node:
                collect(child)

    collect(body)
    values = sorted(filter(None, values), key=len, reverse=True)
    for value in values:
        text = text.replace(value, "")
    # A summary cut at its budget ends with `...`: drop the echoed value prefix before it.
    cut = text.rfind("...")
    if cut >= 0:
        head = text[:cut]
        longest = max((n for v in values for n in range(1, len(v) + 1) if head.endswith(v[:n])), default=0)
        text = head[:cut - longest] + text[cut:]
    return text


def tool_body(result, version):
    """The tool body for the negotiated revision. `2025-06-18`+ carries it once in
    `structuredContent` with a short English summary (never the JSON again) in `content[0].text`;
    older revisions carry the complete JSON text and no `structuredContent`."""
    text = result["content"][0]["text"]
    if version < VERSIONS["V2025_06_18"]:
        assert "structuredContent" not in result, result
        return json.loads(text)
    assert text.strip() and len(text.encode()) <= 480 and len(text.splitlines()) <= 2, text
    assert not JAPANESE.search(generated_text(text, result.get("structuredContent"))), text
    try:
        json.loads(text)
    except ValueError:
        return result["structuredContent"]
    raise AssertionError(f"content[0].text repeats the JSON body: {text[:120]}")


def check_refs(node, root):
    if isinstance(node, dict):
        if "$ref" in node:
            assert node["$ref"].startswith("#/"), node["$ref"]
            target = root
            for key in node["$ref"][2:].split("/"):
                target = target[key.replace("~1", "/").replace("~0", "~")]
        for child in node.values():
            check_refs(child, root)
    elif isinstance(node, list):
        for child in node:
            check_refs(child, root)


def check_silent_success(call, fixture, outputs, rows, version):
    for row in rows:
        name = row["tool"]
        args = dict(row["arguments"])
        if name != "arb_screenshot":
            args["bundle_id"] = str(fixture)
        response, _ = call("tools/call", {"name": name, "arguments": args})
        body = tool_body(response, version)
        Draft202012Validator(outputs[name], registry=Registry()).validate(body)
        assert response["isError"] == ("error" in row), (row["id"], body)
        if "error" in row:
            assert (body["error_code"], body["details"]) == (row["error"], row["details"]), body
            assert body["hint"], body
        elif "warning" in row:
            warning, = body["warnings"]
            assert warning["code"] == row["warning"] and warning["message"], body
            if warning["code"] == "contact_sheet_sampled":
                assert body["dropped_frame_count"] == 3 and body["dropped_frame_ranges"] == [[1, 3]]
                assert warning["details"] == dict(requested=5, rendered=2, max_tiles=2, dropped_count=3)
            else:
                assert body["burned_tap_count"] == warning["details"]["burned_tap_count"] == 0
                assert "physical" in warning["details"]["input_capture"]
        if "info" in row or ("format" in args and "error" not in row):
            path = Path(body["output_path"])
            assert path.exists() and row.get("info", "default_export_dir") in body["info_codes"]
            assert body["file_uri"].rstrip("/") == path.as_uri().rstrip("/"), body
            links = [b for b in response["content"] if b["type"] == "resource_link"] or body.get("resource_links", [])
            # Round 8 (E4): MP4 files and bundle directories are local paths, never links; every
            # link (a new bundle's manifest) is readable in this session.
            assert all(link["uri"].startswith("arb://") for link in links), links
            for link in links:
                read, _ = call("resources/read", {"uri": link["uri"]})
                assert read["contents"][0]["uri"] == link["uri"], read


def check_version(cli, flags, fixture, version, rows):
    with subprocess.Popen(
        [cli, *flags, "mcp"], text=True, encoding="utf-8", stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as proc:
        seq = 0

        def request(method, params):
            nonlocal seq
            seq += 1
            message = {"jsonrpc": "2.0", "id": seq, "method": method, "params": params}
            proc.stdin.write(json.dumps(message) + "\n")
            proc.stdin.flush()
            for line in proc.stdout:
                response = json.loads(line)
                if response.get("id") == seq:
                    return response, len(line.encode("utf-8"))
            raise RuntimeError(f"stdio ended during {method}")

        def call(method, params):
            response, size = request(method, params)
            assert "error" not in response, response
            return response["result"], size

        try:
            hello, _ = call("initialize", {"protocolVersion": version, "capabilities": {},
                                           "clientInfo": {"name": "schema-check", "version": "1"}})
            assert hello["protocolVersion"] == version
            result, size = call("tools/list", {})
            assert size <= TOOLS_LIST_BUDGET, size
            tools = result["tools"]
            assert sorted(t["name"] for t in tools) == sorted(TOOLS) and "nextCursor" not in result, \
                sorted(t["name"] for t in tools)
            # Shared-daemon non-interference: nothing destructive, no recording or config control.
            assert all(t["annotations"]["destructiveHint"] is False for t in tools)
            for name in REMOVED_TOOLS:
                response, _ = request("tools/call", {"name": name, "arguments": {}})
                assert response["error"]["code"] == -32602 and name in response["error"]["message"], response
                response, _ = request("resources/read", {"uri": f"arb://schemas/{name}"})
                assert response["error"]["code"] == -32602, response
            if version == "2025-11-25":
                long = sorted(t["name"] for t in tools if t.get("execution", {}).get("taskSupport") == "optional")
                assert long == ["arb_export_trim", "arb_save", "arb_save_and_inspect"], long
            # The MCP surface is English; the IDE keeps its own Japanese UX.
            assert not JAPANESE.search(json.dumps(hello, ensure_ascii=False)), hello
            assert not JAPANESE.search(json.dumps(result, ensure_ascii=False))
            outputs_by_tool = {}
            for tool in tools:
                assert "outputSchema" not in tool, tool["name"]
                uri = f"arb://schemas/{tool['name']}"
                read, _ = call("resources/read", {"uri": uri})
                content = read["contents"][0]
                assert content["uri"] == uri and content["mimeType"] == "application/schema+json"
                output = json.loads(content["text"])
                assert not JAPANESE.search(content["text"]), uri
                assert output["$schema"] == "https://json-schema.org/draft/2020-12/schema"
                outputs_by_tool[tool["name"]] = output
                for schema in (tool["inputSchema"], output):
                    check_refs(schema, schema)
                    Draft202012Validator.check_schema(schema)
            for uri in ("arb://schemas/arb_unknown", "arb://schemas/../arb_status",
                        "arb://schemas/%2e%2e", "arb://schemas/"):
                response, _ = request("resources/read", {"uri": uri})
                assert response["error"]["code"] == -32602, response
            status_bytes = []
            for args in ({}, {"verbose": True}):
                status, _ = call("tools/call", {"name":"arb_status", "arguments":args})
                assert not status["isError"], status
                body = tool_body(status, version)
                Draft202012Validator(outputs_by_tool["arb_status"], registry=Registry()).validate(body)
                attention_entry = {"kind": "ring_pin_pressure", "ring_pinned_secs": 1,
                                   "ring_unpinned_secs": 0, "hint": "Retry or discard the failed save."}
                validator = Draft202012Validator(outputs_by_tool["arb_status"], registry=Registry())
                validator.validate({**body, "attention": [attention_entry]})
                for field in ("ring_pinned_secs", "ring_unpinned_secs", "hint"):
                    incomplete = {k: v for k, v in attention_entry.items() if k != field}
                    assert not validator.is_valid({**body, "attention": [incomplete]}), (version, field)
                status_bytes.append(len(json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode()))
                if args:
                    assert set(body) == slim_keys | {"daemon_hello", "raw_status"}, sorted(body)
                else:
                    slim_keys = set(body)
                    assert body["capture"]["buffer"]["state"] == "empty" and body["attention"] == []
                    assert body["capture"]["buffer"]["can_save"] is False
                    assert body["recording_control"] == "human_managed"
                    assert "daemon_hello" not in body and "raw_status" not in body
            assert status_bytes[0] < status_bytes[1]
            print(f"{version} tools/list={size} B, status={status_bytes[0]} B, verbose={status_bytes[1]} B")
            check_silent_success(call, fixture, outputs_by_tool, rows, version)
            blocked_dir = fixture.parent / f"not-a-directory-{version}"
            blocked_dir.touch()
            for tool, arguments in (
                    ("arb_screenshot", {"output_path": str(blocked_dir / "shot.png")}),
                    ("arb_export_frame_png", {"bundle_id": str(fixture), "frame_index": 0,
                                              "output_dir": str(blocked_dir)}),
                    ("arb_export_trim", {"bundle_id": str(fixture), "full_range": True,
                                         "output_path": str(blocked_dir / "clip.mp4")})):
                response, _ = call("tools/call", {"name": tool, "arguments": arguments})
                body = tool_body(response, version)
                assert body["error_code"] == "OUTPUT_DIR_UNUSABLE", body
                assert body["details"]["stage"] == "preflight" and body["details"]["os_error_kind"], body
                assert body["hint"] == "Pass a writable directory path whose parents are directories, not files."
            for guessed in ("arb_start_recording", "arb_tap", "arb_delete_bundle", "arb_set_config"):
                response, _ = request("tools/call", {"name": guessed, "arguments": {}})
                assert response["error"]["code"] == -32602
                assert "device control is external" in response["error"]["message"]

            trim = next(t for t in tools if t["name"] == "arb_export_trim")
            inputs = Draft202012Validator(trim["inputSchema"], registry=Registry())
            outputs = Draft202012Validator(outputs_by_tool[trim["name"]], registry=Registry())
            for format_name in ("bundle", "share_mp4"):
                args = {"bundle_id": str(fixture), "format": format_name,
                        "in_time_ns": 5_000_001, "out_time_ns": 20_000_007}
                inputs.validate(args)
                exported, _ = call("tools/call", {"name": trim["name"], "arguments": args})
                assert exported["isError"] is False, exported
                body = tool_body(exported, version)
                outputs.validate(body)
                assert body["duration_verified"] is True
                assert body["requested_duration_ns"] == args["out_time_ns"] - args["in_time_ns"]
                assert abs(body["actual_video_stream_duration_ns"] - body["requested_duration_ns"]) <= 11_112
                for key in ("in_time_ns", "out_time_ns"):
                    assert body[key] == args[key]
            copied_share = fixture.parent / f"copy-{version}.mp4"
            result, _ = call("tools/call", {"name": trim["name"], "arguments": {
                "bundle_id": str(fixture), "format": "bundle", "output_path": str(copied_share),
                "in_frame_index": 0, "out_frame_index": 0}})
            body = tool_body(result, version)
            outputs.validate(body)
            assert copied_share.is_file() and Path(body["output_path"]).is_dir()
            assert "default_export_dir" in body["info_codes"]
            assert not inputs.is_valid({"bundle_id": str(fixture), "in_time_ns": 1})
            check_payloads(call, request, fixture, outputs_by_tool, version)
            print(f"{version}: 10 tools, 10 inputSchema + 10 outputSchema (arb://schemas), "
                  f"silent-success rows and real exports, tools/list {size} bytes")
        finally:
            proc.stdin.close()


def check_payloads(call, request, fixture, outputs, version):
    """#586-D/E/G on the real stdio: the logs resource and its query template, list paging, and
    inline JPEG tiles versus the lossless PNG. Prints the measured body sizes."""
    compact = lambda value: len(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode())
    listed, _ = call("tools/call", {"name": "arb_list_bundles", "arguments": {"limit": 1}})
    body = tool_body(listed, version)
    Draft202012Validator(outputs["arb_list_bundles"], registry=Registry()).validate(body)
    assert {"bundles", "total_count", "has_more", "next_cursor"} <= set(body), body
    assert all("created_utc" not in row for row in body["bundles"])
    images = {}
    for image_format in ("jpeg", "png"):
        args = {"bundle_id": str(fixture), "mode": "single", "frame_index": 0,
                "include_images": True, "image_format": image_format}
        result, _ = call("tools/call", {"name": "arb_inspect_frames", "arguments": args})
        assert result["isError"] is False, result
        body = tool_body(result, version)
        Draft202012Validator(outputs["arb_inspect_frames"], registry=Registry()).validate(body)
        block = next(b for b in result["content"] if b["type"] == "image")
        assert block["mimeType"] == f"image/{image_format}" and body["image_format"] == image_format
        assert max(body["image_width"], body["image_height"]) <= 1024
        images[image_format] = len(block["data"])
    resource = next(iter(json.loads(call("resources/read", {"uri": "arb://bundles"})[0]["contents"][0]["text"])["bundles"]), None)
    logs_bytes = None
    if resource is not None:
        uri = f"arb://bundles/{resource['bundle_id']}/logs"
        text = call("resources/read", {"uri": uri})[0]["contents"][0]["text"]
        page = json.loads(text)
        assert page["fields"] == "compact" and len(text.encode()) <= 49_152
        logs_bytes = len(text.encode())
        limited = json.loads(call("resources/read", {"uri": f"{uri}?limit=1"})[0]["contents"][0]["text"])
        assert len(limited["logs"]) <= 1
        for query in ("limit=0", "limit=501", "min_level=x", "foo=1"):
            response, _ = request("resources/read", {"uri": f"{uri}?{query}"})
            assert response["error"]["code"] == -32602, response
    print(f"{version} inspect single image base64: jpeg={images['jpeg']} B, png={images['png']} B; "
          f"logs resource={logs_bytes} B; list_bundles(limit=1)={compact(body)} B")


def main():
    root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, default=root / "core/target/debug")
    args = parser.parse_args()
    cli = args.bin_dir.resolve() / "arb-cli"
    source = next((root / "fixtures/legacy-schema4/replay-trim-parity").glob("replay-*"))
    table = json.loads((root / "docs/specs/mcp-tools-table.json").read_text(encoding="utf-8"))
    warning = Draft202012Validator(table["$defs"]["WarningDetail"])
    sample = {"code": "test", "message": "例"}
    warning.validate(sample)
    warning.validate({**sample, "details": {"count": 0}})
    assert not warning.is_valid({**sample, "details": []})
    rows = json.loads((root / "docs/specs/ui-feedback-contract-table.json").read_text(encoding="utf-8"))["silent_success_rows"]
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        # The read-only parity fixture deliberately lacks an epoch origin. Give the
        # synthetic test copy a device clock so all four streams can be selected.
        fixture = tmp / "synthetic"
        shutil.copytree(source, fixture)
        manifest = fixture / "replay.json"
        replay = json.loads(manifest.read_text(encoding="utf-8"))
        replay["timebase"]["window_start_elapsed_ns"] = "1000000000"
        manifest.write_text(json.dumps(replay), encoding="utf-8")
        flags = ["--data-dir", tmp / "data", "--cache-dir", tmp / "cache", "--runtime-dir", tmp / "run"]
        with subprocess.Popen([cli.with_name("arbd"), *flags, "--exit-on-stdin-eof"],
                              stdin=subprocess.PIPE) as daemon:
            try:
                deadline = time.monotonic() + 60
                while subprocess.run([cli, *flags, "status"], capture_output=True).returncode:
                    if daemon.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("arbd did not become ready")
                    time.sleep(0.05)
                assert len(VERSIONS) == 4
                for version in sorted(VERSIONS.values()):
                    check_version(cli, flags, fixture, version, rows)
            finally:
                daemon.stdin.close()


if __name__ == "__main__":
    main()
