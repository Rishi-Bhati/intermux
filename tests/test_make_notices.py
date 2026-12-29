import gzip
import importlib.metadata
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "scripts", "make-notices.py")


def load_module():
    spec = importlib.util.spec_from_file_location("make_notices", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    sys.modules["make_notices"] = mod
    spec.loader.exec_module(mod)
    return mod

MIT_TEXT = """MIT License

Copyright (c) 2025 Example Author

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.
"""

APACHE_HEADER = """Apache License
Version 2.0, January 2004
http://www.apache.org/licenses/
"""


def write_file(path: str, content: str) -> str:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(content)
    return path


def make_meta(root_dir: str, packages: list, deps: list) -> str:
    meta = {
        "packages": packages,
        "workspace_members": [packages[0]["id"]],
        "resolve": {"root": packages[0]["id"], "nodes": deps},
    }
    path = os.path.join(root_dir, "meta.json")
    write_file(path, json.dumps(meta))
    return path


class MakeNoticesTest(unittest.TestCase):
    def run_script(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, SCRIPT, *args],
            capture_output=True,
            text=True,
        )

    def test_deduplicates_identical_texts_and_skips_dev_build_and_proc_macro(self):
        with tempfile.TemporaryDirectory() as tmp:
            a_dir = os.path.join(tmp, "a")
            b_dir = os.path.join(tmp, "b")
            dev_dir = os.path.join(tmp, "dev")
            pm_dir = os.path.join(tmp, "pm")
            write_file(os.path.join(a_dir, "LICENSE"), MIT_TEXT)
            write_file(os.path.join(b_dir, "LICENSE"), MIT_TEXT)
            pkgs = [
                {"id": "app", "name": "intermux-ui", "version": "1.0.0", "license": "MIT", "manifest_path": os.path.join(tmp, "Cargo.toml"), "targets": [{"kind": ["bin"]}]},
                {"id": "a", "name": "alpha", "version": "1.0.0", "license": "MIT", "manifest_path": os.path.join(a_dir, "Cargo.toml"), "targets": [{"kind": ["lib"]}]},
                {"id": "b", "name": "beta", "version": "2.0.0", "license": "MIT", "manifest_path": os.path.join(b_dir, "Cargo.toml"), "targets": [{"kind": ["lib"]}]},
                {"id": "dev", "name": "devonly", "version": "0.1.0", "license": "UNKNOWN", "manifest_path": os.path.join(dev_dir, "Cargo.toml"), "targets": [{"kind": ["lib"]}]},
                {"id": "pm", "name": "macroonly", "version": "0.1.0", "license": "UNKNOWN", "manifest_path": os.path.join(pm_dir, "Cargo.toml"), "targets": [{"kind": ["proc-macro"]}]},
            ]
            nodes = [
                {"id": "app", "deps": [
                    {"pkg": "a", "dep_kinds": [{"kind": None}]},
                    {"pkg": "b", "dep_kinds": [{"kind": None}]},
                    {"pkg": "dev", "dep_kinds": [{"kind": "dev"}]},
                    {"pkg": "pm", "dep_kinds": [{"kind": None}]},
                ]},
                {"id": "a", "deps": []},
                {"id": "b", "deps": []},
                {"id": "dev", "deps": []},
                {"id": "pm", "deps": []},
            ]
            meta = make_meta(tmp, pkgs, nodes)
            out = os.path.join(tmp, "THIRD_PARTY_NOTICES.md")
            gz = out + ".gz"
            font = write_file(os.path.join(tmp, "OFL.txt"), "SIL OPEN FONT LICENSE Version 1.1\nCopyright 2025 Font Authors\n")

            res = self.run_script(
                "--platform", "linux",
                "--cargo-meta", f"linux:rust-ui:{meta}",
                "--go-dir", os.path.join(tmp, "no-go"),
                "--font-license", f"TestFont={font}",
                "--out", out,
                "--gzip-out", gz,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            text = open(out, encoding="utf-8").read()
            self.assertIn("alpha 1.0.0", text)
            self.assertIn("beta 2.0.0", text)
            self.assertNotIn("devonly", text)
            self.assertNotIn("macroonly", text)
            self.assertEqual(text.count("Permission is hereby granted, free of charge"), 1)
            self.assertEqual(gzip.decompress(open(gz, "rb").read()).decode("utf-8"), text)

    def test_fails_on_missing_or_unknown_licence(self):
        with tempfile.TemporaryDirectory() as tmp:
            bad_dir = os.path.join(tmp, "bad")
            os.makedirs(bad_dir)
            pkgs = [
                {"id": "app", "name": "intermux-ui", "version": "1.0.0", "license": "MIT", "manifest_path": os.path.join(tmp, "Cargo.toml"), "targets": [{"kind": ["bin"]}]},
                {"id": "bad", "name": "nolicense", "version": "0.1.0", "license": None, "manifest_path": os.path.join(bad_dir, "Cargo.toml"), "targets": [{"kind": ["lib"]}]},
            ]
            nodes = [
                {"id": "app", "deps": [{"pkg": "bad", "dep_kinds": [{"kind": None}]}]},
                {"id": "bad", "deps": []},
            ]
            meta = make_meta(tmp, pkgs, nodes)
            out = os.path.join(tmp, "out.md")
            font = write_file(os.path.join(tmp, "OFL.txt"), "SIL OPEN FONT LICENSE Version 1.1\n")
            res = self.run_script(
                "--platform", "linux",
                "--cargo-meta", f"linux:rust-ui:{meta}",
                "--go-dir", os.path.join(tmp, "no-go"),
                "--font-license", f"TestFont={font}",
                "--out", out,
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("nolicense", res.stderr)
            self.assertFalse(os.path.exists(out))

    def test_uses_standard_fallback_marked_explicitly(self):
        with tempfile.TemporaryDirectory() as tmp:
            donor = os.path.join(tmp, "donor")
            omit = os.path.join(tmp, "omit")
            os.makedirs(omit)
            write_file(os.path.join(donor, "LICENSE"), APACHE_HEADER)
            pkgs = [
                {"id": "app", "name": "intermux-ui", "version": "1.0.0", "license": "MIT", "manifest_path": os.path.join(tmp, "Cargo.toml"), "targets": [{"kind": ["bin"]}]},
                {"id": "donor", "name": "apachedonor", "version": "1.0.0", "license": "Apache-2.0", "manifest_path": os.path.join(donor, "Cargo.toml"), "targets": [{"kind": ["lib"]}]},
                {"id": "omit", "name": "nofile", "version": "0.2.0", "license": "MIT OR Apache-2.0", "authors": ["Someone"], "manifest_path": os.path.join(omit, "Cargo.toml"), "targets": [{"kind": ["lib"]}]},
            ]
            nodes = [
                {"id": "app", "deps": [
                    {"pkg": "donor", "dep_kinds": [{"kind": None}]},
                    {"pkg": "omit", "dep_kinds": [{"kind": None}]},
                ]},
                {"id": "donor", "deps": []},
                {"id": "omit", "deps": []},
            ]
            meta = make_meta(tmp, pkgs, nodes)
            out = os.path.join(tmp, "out.md")
            font = write_file(os.path.join(tmp, "OFL.txt"), "SIL OPEN FONT LICENSE Version 1.1\n")
            res = self.run_script(
                "--platform", "linux",
                "--cargo-meta", f"linux:rust-ui:{meta}",
                "--go-dir", os.path.join(tmp, "no-go"),
                "--font-license", f"TestFont={font}",
                "--out", out,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            text = open(out, encoding="utf-8").read()
            self.assertIn("standard Apache-2.0 text copied from apachedonor", text)

    def test_android_deps_json_and_fallback(self):
        with tempfile.TemporaryDirectory() as tmp:
            lic = write_file(os.path.join(tmp, "APACHE.txt"), APACHE_HEADER)
            deps_json = write_file(os.path.join(tmp, "deps.json"), json.dumps([
                {"name": "androidx.core:core", "version": "1.16.0", "licence": "Apache-2.0", "copyright": "AOSP", "licence_source": lic},
                {"name": "androidx.activity:activity", "version": "1.8.0", "licence": "Apache-2.0", "copyright": "AOSP", "licence_source": ""},
            ]))
            bydel = write_file(os.path.join(tmp, "bydel-LICENSE"), MIT_TEXT)
            font = write_file(os.path.join(tmp, "OFL.txt"), "SIL OPEN FONT LICENSE Version 1.1\n")
            out = os.path.join(tmp, "out.md")
            res = self.run_script(
                "--platform", "android",
                "--go-dir", os.path.join(tmp, "no-go"),
                "--android-deps-json", deps_json,
                "--android-bydel-license", bydel,
                "--font-license", f"TestFont={font}",
                "--out", out,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            text = open(out, encoding="utf-8").read()
            self.assertIn("androidx.core:core 1.16.0", text)
            self.assertIn("androidx.activity:activity 1.8.0", text)
            self.assertIn("bydel-client (kotlin)", text)

    def test_linux_bundle_includes_python_licence_and_fails_when_missing(self):
        mod = load_module()
        with tempfile.TemporaryDirectory() as tmp:
            bundle = os.path.join(tmp, "bundle")
            os.makedirs(bundle)
            write_file(os.path.join(bundle, "libpython3.11.so.1.0"), "")
            py_lic = write_file(os.path.join(tmp, "py-LICENSE.txt"), "PSF LICENSE AGREEMENT\nCopyright (c) 2001 Python Software Foundation\n")
            pyi_lic = write_file(os.path.join(tmp, "COPYING.txt"), "GPL-2.0-or-later WITH Bootloader-exception\n")

            fake_dist = mock.Mock(files=["COPYING.txt"])
            fake_dist.locate_file.return_value = pyi_lic

            # (a) Found Python + PyInstaller licence; libpython skipped from dpkg-query.
            with mock.patch.object(mod, "_find_python_licence", return_value=py_lic), \
                 mock.patch.object(importlib.metadata, "distribution", return_value=fake_dist), \
                 mock.patch.object(mod.shutil, "which", return_value="/usr/bin/dpkg-query"):
                comps, errs = mod.collect_linux_bundle_licences(bundle)
            self.assertEqual(errs, [])
            names = [c.name for c in comps]
            self.assertIn("Python", names)
            self.assertIn("PyInstaller bootloader", names)

            # (a) Missing Python licence -> error.
            with mock.patch.object(mod, "_find_python_licence", return_value=None), \
                 mock.patch.object(importlib.metadata, "distribution", return_value=fake_dist), \
                 mock.patch.object(mod.shutil, "which", return_value=None):
                _, errs = mod.collect_linux_bundle_licences(bundle)
            self.assertTrue(any("Python licence" in e for e in errs), errs)

            # (b) Missing PyInstaller licence -> error.
            with mock.patch.object(mod, "_find_python_licence", return_value=py_lic), \
                 mock.patch.object(importlib.metadata, "distribution", side_effect=importlib.metadata.PackageNotFoundError("pyinstaller")), \
                 mock.patch.object(mod.shutil, "which", return_value=None):
                _, errs = mod.collect_linux_bundle_licences(bundle)
            self.assertTrue(any("PyInstaller licence" in e for e in errs), errs)

    def test_linux_bundle_unowned_so_errors_with_dpkg_and_warns_without(self):
        mod = load_module()
        with tempfile.TemporaryDirectory() as tmp:
            bundle = os.path.join(tmp, "bundle")
            write_file(os.path.join(bundle, "_internal", "libpython3.11.so.1.0"), "")
            write_file(os.path.join(bundle, "_internal", "libmystery.so.1"), "")
            py_lic = write_file(os.path.join(tmp, "py-LICENSE.txt"), "PSF LICENSE AGREEMENT\n")
            pyi_lic = write_file(os.path.join(tmp, "COPYING.txt"), "Bootloader-exception\n")
            fake_dist = mock.Mock(files=["COPYING.txt"])
            fake_dist.locate_file.return_value = pyi_lic

            # With dpkg-query present: unowned non-Python .so is an error.
            fake_proc = subprocess.CompletedProcess(args=[], returncode=1, stdout="", stderr="no path found")
            with mock.patch.object(mod, "_find_python_licence", return_value=py_lic), \
                 mock.patch.object(importlib.metadata, "distribution", return_value=fake_dist), \
                 mock.patch.object(mod.shutil, "which", return_value="/usr/bin/dpkg-query"), \
                 mock.patch.object(mod.subprocess, "run", return_value=fake_proc):
                _, errs = mod.collect_linux_bundle_licences(bundle)
            self.assertEqual(len(errs), 1, errs)
            self.assertIn("libmystery.so.1", errs[0])

            # Without dpkg-query: warning naming the file and "private tests only", no error.
            err_buf = io.StringIO()
            with mock.patch.object(mod, "_find_python_licence", return_value=py_lic), \
                 mock.patch.object(importlib.metadata, "distribution", return_value=fake_dist), \
                 mock.patch.object(mod.shutil, "which", return_value=None), \
                 redirect_stderr(err_buf):
                _, errs = mod.collect_linux_bundle_licences(bundle)
            self.assertEqual(errs, [])
            warn = err_buf.getvalue()
            self.assertIn("WARNING", warn)
            self.assertIn("libmystery.so.1", warn)
            self.assertIn("private tests only", warn)


if __name__ == "__main__":
    unittest.main()
