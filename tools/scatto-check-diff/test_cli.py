import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parent
SCATTO = os.environ.get("SCATTO_BIN", "scatto")


class CheckDiffTests(unittest.TestCase):
    def setUp(self):
        reports = ROOT / ".scatto" / "reports"
        reports.mkdir(parents=True, exist_ok=True)
        directory = tempfile.TemporaryDirectory(dir=reports)
        self.addCleanup(directory.cleanup)
        self.reports = Path(directory.name)

    def check_project(self, source, status, filename):
        project = self.reports / "fixture"
        (project / "src").mkdir(parents=True, exist_ok=True)
        (project / "scatto.toml").write_text(
            '[package]\nname = "fixture"\nversion = "0.1.0"\nedition = "2026"\nkind = "bin"\n'
        )
        (project / "src" / "main.sctt").write_text(source)
        result = subprocess.run(
            [SCATTO, "check", "--json"], cwd=project, capture_output=True, text=True
        )
        self.assertEqual(result.returncode, status, result.stderr)
        (self.reports / filename).write_text(result.stdout)
        return json.loads(result.stdout)

    def run_diff(self, *files):
        return subprocess.run(
            [ROOT / "run", *(str((self.reports / name).relative_to(ROOT)) for name in files)],
            capture_output=True,
            text=True,
        )

    def test_compiler_reports(self):
        self.check_project("fn main() -> Unit {}\n", 0, "clean.json")
        for path, literal in (("before.json", "false"), ("after.json", "true")):
            invalid_source = f"fn main() -> Unit {{ let x: Int = {literal}; let _ = x }}\n"
            report = self.check_project(invalid_source, 1, path)
            self.assertEqual(report["diagnostics"][0]["code"], "E2001")
            self.assertEqual(
                report["diagnostics"][0]["primary"],
                {"path": "src/main.sctt", "start_byte": 33, "end_byte": 33 + len(literal)},
            )

        regressed = self.run_diff("clean.json", "before.json")
        self.assertEqual(regressed.returncode, 1, regressed.stderr)
        diff = json.loads(regressed.stdout)
        self.assertEqual((diff["before_success"], diff["after_success"]), (True, False))
        self.assertEqual(diff["added"][0]["diagnostic"]["code"], "E2001")
        self.assertEqual(diff["removed"], [])

        moved = self.run_diff("before.json", "after.json")
        self.assertEqual(moved.returncode, 1, moved.stderr)
        diff = json.loads(moved.stdout)
        self.assertEqual(diff["added"][0]["diagnostic"]["primary"]["end_byte"], 37)
        self.assertEqual(diff["removed"][0]["diagnostic"]["primary"]["end_byte"], 38)

    def test_order_revision_and_duplicates(self):
        first = {"code": "W0001", "severity": "warning", "message": "first", "primary": None}
        second = {**first, "message": "second"}
        baseline = {"schema_version": 1, "revision": "a", "success": True, "diagnostics": [first, second]}
        candidate = {**baseline, "revision": "b", "diagnostics": [second, first]}
        (self.reports / "before.json").write_text(json.dumps(baseline))
        (self.reports / "after.json").write_text(json.dumps(candidate))
        same = self.run_diff("before.json", "after.json")
        self.assertEqual(same.returncode, 0, same.stderr)
        self.assertEqual(json.loads(same.stdout)["added"], [])
        self.assertEqual(json.loads(same.stdout)["removed"], [])

        candidate["diagnostics"].append({**first, "related": []})
        (self.reports / "after.json").write_text(json.dumps(candidate))
        changed = self.run_diff("before.json", "after.json")
        self.assertEqual(changed.returncode, 1, changed.stderr)
        self.assertEqual(json.loads(changed.stdout)["added"], [{"diagnostic": first, "count": 1}])

    def test_invalid_input(self):
        (self.reports / "good.json").write_text(
            '{"schema_version":1,"revision":"a","success":true,"diagnostics":[]}'
        )
        for contents in ("{", '{"schema_version":2}', '{"schema_version":1,"diagnostics":[]}'):
            with self.subTest(contents=contents):
                (self.reports / "bad.json").write_text(contents)
                invalid = self.run_diff("good.json", "bad.json")
                self.assertEqual(invalid.returncode, 2, invalid.stderr)
                self.assertEqual(invalid.stdout, "")
                self.assertIn("bad.json\nexpected valid scatto check JSON", invalid.stderr)
        missing = self.run_diff("good.json", "missing.json")
        self.assertEqual(missing.returncode, 2, missing.stderr)
        self.assertIn("missing.json\ncannot read the report", missing.stderr)
        (self.reports / "bad.json").write_bytes(b"\xff")
        invalid_utf8 = self.run_diff("good.json", "bad.json")
        self.assertEqual(invalid_utf8.returncode, 2, invalid_utf8.stderr)
        self.assertIn("bad.json\nreport is not UTF-8", invalid_utf8.stderr)
        self.assertEqual(self.run_diff("good.json").returncode, 2)


if __name__ == "__main__":
    unittest.main()
