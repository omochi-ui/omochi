import unittest
from unittest.mock import patch

from ci_scope import SCOPES, changed_paths, select


class ScopeTests(unittest.TestCase):
    def test_leaf_changes_only_skip_unrelated_checks(self):
        for app in ("site", "mobile-site", "dashboard", "mobile"):
            with self.subTest(app=app):
                expected = {
                    scope: app not in ignored for scope, ignored in SCOPES.items()
                }
                self.assertEqual(select([f"apps/{app}/src/file.ts"]), expected)
        self.assertTrue(select(["apps/mobile/lib/main.dart"])["mobile"])
        self.assertFalse(select(["apps/dashboard/src/index.ts"])["mobile"])

    def test_mixed_leaf_changes(self):
        result = select(["apps/mobile/lib/main.dart", "apps/dashboard/src/index.ts"])
        self.assertTrue(result["mobile"])
        self.assertFalse(result["local_sdk"])

    def test_shared_and_unknown_paths_run_all_checks(self):
        for path in (
            "packages/sdk/rust/local/src/windows.rs",
            "spec/fixtures/basic.json",
            "crates/hub/src/lib.rs",
            "scripts/ci_scope.py",
            ".github/workflows/mobile.yml",
            "apps/site/package.json",
            "apps/dashboard/.npmrc",
            "bun.lock",
            "new-component/file.txt",
        ):
            with self.subTest(path=path):
                self.assertTrue(all(select(["apps/site/src/a.astro", path]).values()))
        self.assertTrue(all(select([]).values()))

    @patch("ci_scope.git")
    def test_diff_includes_old_and_new_names(self, git):
        git.side_effect = [b"head\n", b"base\n", b"crates/a.rs\0apps/site/a b.astro\0"]
        self.assertTrue(all(select(changed_paths("base", "head")).values()))
        self.assertIn("--no-renames", git.call_args.args)

    @patch("ci_scope.git")
    def test_wrong_merge_parent_falls_back_to_all(self, git):
        git.side_effect = [b"head\n", b"different-base\n"]
        self.assertTrue(all(select(changed_paths("base", "head")).values()))
        self.assertEqual(git.call_count, 2)


if __name__ == "__main__":
    unittest.main()
