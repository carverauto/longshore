# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

"""The tests of `scripts/changed.py`: `python3 scripts/changed_test.py`.

`scripts/test-changed.sh` runs them when either file changes."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import changed  # noqa: E402

ROOT = "/repo"


def package(name, deps):
    """A workspace package of `cargo metadata`, with `deps` its
    `(name, kind)`."""
    return {
        "id": name,
        "name": name,
        "manifest_path": f"{ROOT}/crates/{name}/Cargo.toml",
        "dependencies": [{"name": d, "kind": k, "rename": None} for d, k in deps],
    }


# common <- file <- wal <- bench; tcp dev-depends on file; facade on common;
# each tests with itself.
META = {
    "workspace_root": ROOT,
    "workspace_members": ["common", "file", "wal", "tcp", "longshore", "longshore-bench"],
    "packages": [
        package("common", [("common", "dev")]),
        package("file", [("common", None), ("file", "dev"), ("rustls", None)]),
        package("wal", [("file", None), ("common", "dev")]),
        package("tcp", [("common", None), ("file", "dev"), ("loom", "dev")]),
        package("longshore", [("common", None)]),
        package("longshore-bench", [("wal", None), ("longshore", None)]),
    ],
}
CRATES = changed.members(META)


def plan(paths, sources=None, model=frozenset(), **kw):
    return changed.plan(paths, CRATES, sources or {}, set(model), **kw)


class Plan(unittest.TestCase):
    def test_a_library_change_tests_what_builds_or_tests_with_it(self):
        self.assertEqual(
            plan(["crates/file/src/lib.rs"]),
            ["test file", "test longshore-bench", "test tcp", "test wal", "linux"],
        )

    def test_a_change_of_tests_alone_tests_that_crate_alone(self):
        self.assertEqual(plan(["crates/file/tests/a.rs"]), ["test file"])

    def test_a_dev_dependency_is_not_followed_further(self):
        # tcp tests with file, but nothing builds on tcp's tests.
        self.assertNotIn("test longshore-bench", plan(["crates/tcp/src/lib.rs"]))
        self.assertEqual(plan(["crates/tcp/src/lib.rs"]), ["test tcp"])

    def test_a_new_file_counts(self):
        self.assertEqual(plan(["crates/wal/src/new.rs"]), ["test longshore-bench", "test wal", "linux"])

    def test_a_file_compiled_in_by_path_tests_the_crate_that_does(self):
        sources = {"crates/tcp/tests/model.rs": '#[path = "../../common/tests/explore/mod.rs"]\nmod e;\n'}
        self.assertEqual(
            plan(["crates/common/tests/explore/more.rs"], sources), ["test common", "test tcp"]
        )

    def test_a_file_named_in_a_string_tests_the_crate_that_names_it(self):
        sources = {"crates/longshore/tests/e2e.rs": 'let s = root.join("scripts/test-model.sh");\n'}
        self.assertEqual(plan(["scripts/test-model.sh"], sources), ["test longshore", "model", "linux"])

    def test_a_path_named_in_a_comment_alone_does_not_count(self):
        sources = {"crates/wal/src/lib.rs": '// see "scripts/fuzz.sh"\n'}
        self.assertEqual(plan(["scripts/fuzz.sh"], sources), [])

    def test_the_real_kernel_checks_follow_every_crate_the_programs_build(self):
        self.assertIn("linux", plan(["crates/common/src/io.rs"]))
        self.assertIn("linux", plan(["crates/longshore-bench/src/die.rs"]))
        self.assertIn("linux", plan(["scripts/test-hosts"]))
        self.assertNotIn("linux", plan(["crates/tcp/src/lib.rs"]))

    def test_the_model_checks_follow_the_crates_they_check(self):
        self.assertIn("model", plan(["crates/common/src/lib.rs"], model={"tcp"}))
        self.assertNotIn("model", plan(["crates/wal/src/lib.rs"], model={"tcp"}))

    def test_a_change_of_the_root_manifest_elsewhere_tests_everything(self):
        self.assertEqual(plan(["Cargo.toml"], manifest=None)[0], "workspace")
        self.assertEqual(plan([".cargo/config.toml"])[0], "workspace")

    def test_a_workspace_dependency_tests_the_crates_naming_it(self):
        old = '[workspace]\nmembers = []\n[workspace.dependencies]\nrustls = "0.23"\nloom = "0.7"\n'
        new = '[workspace]\nmembers = []\n[workspace.dependencies]\nrustls = "0.23.48"\nloom = "0.7"\n'
        found = changed.manifest_affected(old, new, CRATES)
        self.assertEqual(found, {("file", False)})
        self.assertIsNone(changed.manifest_affected(old, new.replace("[]", '["x"]'), CRATES))
        self.assertEqual(
            plan(["Cargo.toml"], manifest=found),
            ["test file", "test longshore-bench", "test tcp", "test wal", "linux"],
        )
        loom = changed.manifest_affected(old, old.replace('"0.7"', '"0.8"'), CRATES)
        self.assertEqual(loom, {("tcp", True)})

    def test_a_lock_change_tests_the_crates_that_build_the_package(self):
        old = '[[package]]\nname = "rustls"\nversion = "0.23.46"\n'
        new = '[[package]]\nname = "rustls"\nversion = "0.23.48"\n'
        lock = changed.lock_changes(old, new)
        self.assertEqual(lock, {("rustls", "0.23.46"), ("rustls", "0.23.48")})

        def node(name, deps):
            return {"id": name, "deps": [{"pkg": d, "dep_kinds": [{"kind": k}]} for d, k in deps]}

        resolved = {
            "packages": [{"id": n, "name": n.split("@")[0], "version": n.split("@")[1] if "@" in n else "0"}
                         for n in ["common", "file", "wal", "tcp", "longshore", "longshore-bench",
                                   "rustls@0.23.48", "loom@0.7.0"]],
            "resolve": {"nodes": [
                node("common", []),
                node("file", [("common", None), ("rustls@0.23.48", None)]),
                node("wal", [("file", None), ("common", "dev")]),
                node("tcp", [("common", None), ("file", "dev"), ("loom@0.7.0", "dev")]),
                node("longshore", [("common", None)]),
                node("longshore-bench", [("wal", None), ("longshore", None)]),
                node("rustls@0.23.48", []),
                node("loom@0.7.0", []),
            ]},
        }
        found = changed.lock_affected(resolved, lock, CRATES)
        self.assertEqual(found, {("file", False), ("wal", False), ("longshore-bench", False),
                                 ("tcp", True)})
        self.assertIn("linux", plan(["Cargo.lock"], lock=found))
        self.assertEqual(changed.lock_affected(resolved, {("loom", "0.7.0")}, CRATES), {("tcp", True)})

    def test_its_own_change_runs_its_own_tests(self):
        self.assertEqual(plan(["scripts/changed.py"]), ["selftest"])

    def test_nothing_affected_plans_nothing(self):
        self.assertEqual(plan(["docs/wal.md", "openspec/project.md"]), [])


if __name__ == "__main__":
    unittest.main()
