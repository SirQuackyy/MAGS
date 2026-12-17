"""Negative checks for the offline sweep exporter. No executable or project needed."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import tool_access as access


def sample():
    names, grants, targets, panels = access.registry()
    session = access.strings("ai_playtest.rs", "SESSION_TOOLS")
    rows = []
    for tool, panel in sorted(targets.items()):
        for role in sorted(names):
            granted = role in grants[tool]
            common = len(grants[tool]) == len(names)
            check = tool == "studio_job"
            rows.append(dict(
                tool=tool, panel=panel, role=role, granted=granted,
                scope="project" if role in {"orchestrator", "ideation-generalist"} else "role-worktree",
                source="common" if common else "role" if granted else "none",
                requires="Studio queue and workflow policy" if check else "Project context and role file rules",
                offline="No project" if granted else "No role grant",
                offlineReason=access.NO_PROJECT if granted else access.DENIED,
                fixture="No role grant" if not granted else "Needs a check" if check else "Role permitted",
                fixtureReason=access.DENIED if not granted else
                "Choose a job type to check this role’s queue permissions." if check else access.CONDITIONAL,
                qaSession=granted and (role != "qa-telemetry" or tool in session),
            ))
    return dict(access.CONTEXT, rows=rows, panels=panels)


class ToolAccessTests(unittest.TestCase):
    def test_record_requires_one_marker_and_the_rust_success_footer(self):
        block = "test access::tests::built_in_tool_access_sweep ... MAGS_TOOL_ACCESS {}\nok\n"
        result = "test result: ok. 1 passed; 0 failed; 0 ignored\n"
        self.assertEqual(access.parse(block + result), {})
        for bad in (block, block + block + result, result + block,
                    block + result.replace("0 failed", "1 failed"),
                    block + result + "test result: FAILED", block.replace("{}", '{"x":1,"x":1}') + result):
            with self.assertRaises(ValueError):
                access.parse(bad)

    def test_full_synthetic_shape_and_no_log_leak_or_overwrite(self):
        data = sample()
        with tempfile.TemporaryDirectory() as directory:
            log, report = Path(directory) / "test.log", Path(directory) / "matrix.json"
            log.write_text("private test output\nbuilt_in_tool_access_sweep ... MAGS_TOOL_ACCESS " +
                           json.dumps(data) + "\ntest result: ok. 1 passed; 0 failed;\n")
            self.assertEqual(access.export(log, report)["pairs"], 1528)
            self.assertNotIn("private test output", report.read_text())
            self.assertEqual(json.loads(report.read_text())["summary"]["withTools"], 56)
            with self.assertRaises(FileExistsError):
                access.export(log, report)

    def test_refuse_partial_or_duplicated_evidence_and_unrecognized_fields(self):
        data = sample()
        rows = data["rows"]
        for replacement in (rows[:-1], rows[1:] + [rows[1]], [dict(rows[0], args="private")] + rows[1:]):
            with self.assertRaises(ValueError):
                access.verify(dict(data, rows=replacement))
        with self.assertRaises(ValueError):
            access.verify(dict(data, panels={}))
        with self.assertRaises(ValueError):
            access.verify(dict(data, scope="Live service"))

    def test_tampering_cannot_promote_a_grant_or_erase_setup_checks(self):
        data = sample()
        for index, row in enumerate(data["rows"]):
            if row["tool"] == "studio_job" and row["granted"]:
                break
        for key, value in [("source", "common"), ("granted", 1), ("granted", False),
                           ("qaSession", not row["qaSession"]), ("offlineReason", ""),
                           ("fixture", "Role permitted"), ("fixtureReason", "Verified"),
                           ("requires", ""), ("scope", "unknown"), ("panel", "home")]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                data["rows"][index] = dict(row, **{key: value})
                access.verify(data)

    def test_input_drift_cannot_match_the_inventory(self):
        original = access.table
        def changed(name):
            records = original(name)
            if name == "tool-inputs.tsv":
                records[0]["optional"] = "-"
            return records
        with patch.object(access, "table", changed), self.assertRaisesRegex(ValueError, "schema disagreement"):
            access.registry()
