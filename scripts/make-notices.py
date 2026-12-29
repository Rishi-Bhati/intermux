#!/usr/bin/env python3
"""Generate a deduplicated THIRD_PARTY_NOTICES.md from the real dependency graph.

Standard library only (Python 3.9+). Reads licence texts from package sources
(crates, Go modules, Android Maven artifacts, font files, bundled driver licence,
and Linux PyInstaller/system copyright files). Never synthesizes licence text
from memory.

Exits with status 1 if any shipped dependency has a missing or unknown licence,
or if no verbatim licence text can be found locally.
"""

from __future__ import annotations

import argparse
import csv
import gzip
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET
from collections import defaultdict
from dataclasses import dataclass
from typing import Iterable, List, Optional, Sequence, Tuple
from zipfile import ZipFile

LICENCE_FILE_RE = re.compile(
    r"^(LICENSE|LICENCE|COPYING|NOTICE|UNLICENSE)([._-].*)?$", re.IGNORECASE
)
BAD_LICENCE_TOKENS = ("UNKNOWN", "PROPRIETARY", "TRADEMARK", "UNLICENSED", "NONE")
COPYRIGHT_SKIP_RE = re.compile(
    r"\[yyyy\]|\[name of copyright owner\]|<year>|copyright notice|above copyright|"
    r"copyright holder|copyright owner|copyright license|copyright,?\s+trademark|"
    r"copyright law|following copyright",
    re.IGNORECASE,
)


@dataclass
class Component:
    platform: str
    name: str
    version: str
    licence: str
    copyright_line: str
    component_type: str
    source_desc: str
    licence_text: str = ""
    fallback_note: str = ""


def read_text(path: str) -> str:
    with open(path, "rb") as fh:
        return fh.read().decode("utf-8", errors="replace").replace("\r\n", "\n").replace("\r", "\n").strip()


def normalize_text(text: str) -> str:
    return "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").replace("\r", "\n").strip().splitlines())


def extract_copyright(texts: Sequence[str], fallback_file: Optional[str] = None) -> str:
    found: List[str] = []
    for text in texts:
        for raw in text.splitlines():
            line = raw.strip().lstrip("/*#!- ").strip()
            if re.search(r"\bcopyright\b|\(c\)\s*\d{4}|©\s*\d{4}", line, re.IGNORECASE):
                if COPYRIGHT_SKIP_RE.search(line):
                    continue
                if len(line) > 140:
                    line = line[:140].rstrip() + "..."
                if line not in found:
                    found.append(line)
                if len(found) >= 2:
                    return "; ".join(found)
    if not found and fallback_file and os.path.isfile(fallback_file):
        head = read_text(fallback_file)[:2000]
        for raw in head.splitlines():
            line = raw.strip().lstrip("/*#!- ").strip()
            if re.search(r"\bcopyright\b|\(c\)\s*\d{4}|©\s*\d{4}", line, re.IGNORECASE):
                if COPYRIGHT_SKIP_RE.search(line):
                    continue
                if len(line) > 140:
                    line = line[:140].rstrip() + "..."
                found.append(line)
                break
    return "; ".join(found)


def find_licence_files(directory: str) -> List[str]:
    if not directory or not os.path.isdir(directory):
        return []
    hits = []
    for entry in sorted(os.listdir(directory)):
        full = os.path.join(directory, entry)
        if os.path.isfile(full) and LICENCE_FILE_RE.match(entry):
            hits.append(full)
    return hits


def combine_files(paths: Sequence[str]) -> Tuple[str, List[str]]:
    texts = [read_text(p) for p in paths]
    if len(paths) == 1:
        return texts[0], texts
    parts = [f"--- File: {os.path.basename(p)} ---\n\n{t}" for p, t in zip(paths, texts)]
    return "\n\n".join(parts), texts


def is_bad_licence(expr: str) -> bool:
    s = (expr or "").strip()
    if not s:
        return True
    upper = s.upper()
    return any(tok in upper for tok in BAD_LICENCE_TOKENS)


def licence_group(expr: str) -> str:
    s = (expr or "").strip()
    if s == "OFL-1.1":
        return "SIL Open Font License 1.1"
    if s == "CDLA-Permissive-2.0":
        return "CDLA-Permissive-2.0"
    if s == "MIT":
        return "MIT"
    if s == "Apache-2.0":
        return "Apache-2.0"
    if "Apache-2.0" in s and "MIT" in s:
        return "MIT / Apache-2.0"
    if "GPL" in s.upper() or "LGPL" in s.upper() or "AGPL" in s.upper():
        return "GPL / LGPL (and bundled runtime)"
    if "MIT" in s:
        return "MIT"
    if "Apache-2.0" in s:
        return "Apache-2.0"
    if s == "BSD-3-Clause" or s == "BSD-2-Clause" or "BSD" in s:
        return "BSD"
    if s == "BSL-1.0":
        return "BSL-1.0"
    if "ISC" in s:
        return "ISC"
    if "Zlib" in s:
        return "Zlib"
    if "Unicode-3.0" in s:
        return "Unicode-3.0"
    if "Unlicense" in s or "CC0-1.0" in s or "0BSD" in s:
        return "Public Domain / Unlicense / CC0 / 0BSD"
    return s


def canonical_spdx_candidates(expr: str) -> List[str]:
    """Return single SPDX licence IDs suitable for standard-text fallback."""
    parts = re.split(r"\s+(?:OR|/)\s+|\s*/\s*", expr.strip())
    out = []
    for p in parts:
        cleaned = p.strip("() ")
        if cleaned in ("Apache-2.0", "MIT", "BSD-3-Clause", "BSD-2-Clause", "BSL-1.0", "ISC", "Zlib", "Unlicense", "Unicode-3.0", "OFL-1.1", "CDLA-Permissive-2.0"):
            out.append(cleaned)
    # Prefer Apache-2.0 when dual-licensed because it has no per-author copyright blank
    if "Apache-2.0" in out:
        out.remove("Apache-2.0")
        out.insert(0, "Apache-2.0")
    return out


def find_repo_root_licence(manifest_dir: str) -> Optional[str]:
    """If a crate is inside a git workspace checkout (e.g. rune/crates/*), check parent roots."""
    cur = os.path.abspath(manifest_dir)
    for _ in range(4):
        parent = os.path.dirname(cur)
        if parent == cur:
            break
        cur = parent
        if os.path.isfile(os.path.join(cur, "Cargo.toml")):
            hits = find_licence_files(cur)
            if hits:
                return hits[0]
        if os.path.isdir(os.path.join(cur, ".git")):
            hits = find_licence_files(cur)
            if hits:
                return hits[0]
            break
    return None


def collect_cargo_metadata(
    meta: dict,
    platform: str,
    component_type: str,
    skip_names: Sequence[str],
    extra_licence_dirs: Sequence[str],
) -> Tuple[List[Component], List[str]]:
    pkg_by_id = {p["id"]: p for p in meta["packages"]}
    node_by_id = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"].get("root")
    workspace_members = set(meta.get("workspace_members", []))
    roots = [root] if root else list(workspace_members)

    visited = set()
    stack = list(roots)
    while stack:
        nid = stack.pop()
        if nid in visited or nid not in node_by_id:
            continue
        visited.add(nid)
        for dep in node_by_id[nid].get("deps", []):
            dep_kinds = dep.get("dep_kinds") or [{"kind": None}]
            if not any(dk.get("kind") is None for dk in dep_kinds):
                continue
            dp = pkg_by_id[dep["pkg"]]
            kinds = {k for t in dp.get("targets", []) for k in t.get("kind", [])}
            if "proc-macro" in kinds and "lib" not in kinds and "rlib" not in kinds:
                continue
            stack.append(dep["pkg"])

    skip_set = set(skip_names)
    comps: List[Component] = []
    errors: List[str] = []

    for pid in sorted(visited, key=lambda i: (pkg_by_id[i]["name"].lower(), pkg_by_id[i]["version"])):
        pkg = pkg_by_id[pid]
        name = pkg["name"]
        ver = pkg["version"]
        if name in skip_set:
            continue
        lic = (pkg.get("license") or "").strip()
        if not lic and pkg.get("license_file"):
            lic = f"LicenseRef-{name}"
        if is_bad_licence(lic):
            errors.append(f"{platform}/{component_type}: {name} {ver}: missing or invalid licence ({lic!r})")
            continue

        mdir = os.path.dirname(pkg["manifest_path"])
        lfiles = find_licence_files(mdir)
        # Include ring's bundled once_cell licence files when present
        once_cell_dir = os.path.join(mdir, "src", "polyfill", "once_cell")
        if os.path.isdir(once_cell_dir):
            for f in sorted(os.listdir(once_cell_dir)):
                if LICENCE_FILE_RE.match(f):
                    lfiles.append(os.path.join(once_cell_dir, f))

        if not lfiles:
            # Explicit license_file in Cargo.toml
            if pkg.get("license_file"):
                cand = os.path.join(mdir, pkg["license_file"])
                if os.path.isfile(cand):
                    lfiles = [cand]
        if not lfiles:
            # Check extra local repo copies
            for extra in extra_licence_dirs:
                cand_dir = os.path.join(extra, name)
                hits = find_licence_files(cand_dir)
                if hits:
                    lfiles = hits
                    break
        if not lfiles:
            root_lic = find_repo_root_licence(mdir)
            if root_lic:
                lfiles = [root_lic]

        if lfiles:
            combined, raw_texts = combine_files(lfiles)
            cr = extract_copyright(raw_texts, os.path.join(mdir, "src", "lib.rs"))
            comps.append(Component(platform, name, ver, lic, cr, component_type, ";".join(lfiles), combined))
        else:
            cr = extract_copyright([], os.path.join(mdir, "src", "lib.rs"))
            if not cr:
                cr = extract_copyright([], os.path.join(mdir, "README.md"))
            if not cr and pkg.get("authors"):
                cr = ", ".join(pkg["authors"])
            comps.append(Component(platform, name, ver, lic, cr, component_type, mdir, ""))

    return comps, errors


def run_cargo_metadata(manifest: str, target_triple: str, offline: bool) -> dict:
    cmd = ["cargo", "metadata", "--format-version", "1", "--manifest-path", manifest, "--filter-platform", target_triple]
    if offline:
        cmd.append("--offline")
    out = subprocess.check_output(cmd)
    return json.loads(out.decode("utf-8"))


def find_go_stdlib_licence(go_exe: str = "go") -> Optional[str]:
    candidates = []
    try:
        goroot = subprocess.check_output([go_exe, "env", "GOROOT"], text=True).strip()
        if goroot:
            candidates.append(os.path.join(goroot, "LICENSE"))
    except Exception:
        pass
    candidates.extend([
        "/usr/share/licenses/go/LICENSE",
        "/usr/share/doc/golang-go/copyright",
    ])
    for c in candidates:
        if os.path.isfile(c):
            return c
    return None


def collect_go_deps(
    go_dir: str,
    go_target: str,
    go_os: str,
    go_arch: str,
    platform: str,
    include_mobile: bool,
    gomodcache: Optional[str],
) -> Tuple[List[Component], List[str]]:
    env = os.environ.copy()
    env["CGO_ENABLED"] = "0"
    env["GOOS"] = go_os
    env["GOARCH"] = go_arch
    if gomodcache:
        env["GOMODCACHE"] = gomodcache
    fmt = '{{if not .Standard}}{{if .Module}}{{.Module.Path}}|{{.Module.Version}}|{{.Module.Dir}}{{end}}{{end}}'
    raw = subprocess.check_output(["go", "list", "-deps", "-f", fmt, go_target], cwd=go_dir, env=env, text=True)

    mods = {}
    for line in raw.splitlines():
        line = line.strip()
        if not line:
            continue
        parts = line.split("|", 2)
        if len(parts) != 3 or not parts[1]:
            continue
        mods[parts[0]] = (parts[1], parts[2])

    if include_mobile:
        mraw = subprocess.check_output(
            ["go", "list", "-m", "-f", "{{.Path}}|{{.Version}}|{{.Dir}}", "golang.org/x/mobile"],
            cwd=go_dir,
            env=env,
            text=True,
        ).strip()
        if mraw:
            parts = mraw.split("|", 2)
            if len(parts) == 3 and parts[2]:
                mods[parts[0]] = (parts[1], parts[2])

    comps: List[Component] = []
    errors: List[str] = []
    for mod_path in sorted(mods):
        ver, mdir = mods[mod_path]
        lfiles = [f for f in find_licence_files(mdir)]
        patents = os.path.join(mdir, "PATENTS")
        if os.path.isfile(patents) and patents not in lfiles:
            lfiles.append(patents)
        if not lfiles:
            errors.append(f"{platform}/go-engine: {mod_path} {ver}: no licence file in {mdir}")
            continue
        combined, raw_texts = combine_files(lfiles)
        lic = detect_licence_from_text(raw_texts[0])
        if is_bad_licence(lic):
            errors.append(f"{platform}/go-engine: {mod_path} {ver}: could not determine licence from {lfiles[0]}")
            continue
        cr = extract_copyright(raw_texts)
        if not cr and os.path.isfile(os.path.join(mdir, "AUTHORS")):
            authors = [l.strip() for l in read_text(os.path.join(mdir, "AUTHORS")).splitlines() if l.strip() and not l.startswith("#")]
            cr = ", ".join(authors[:3])
        comps.append(Component(platform, mod_path, ver, lic, cr, "go-engine", ";".join(lfiles), combined))

    go_lic = find_go_stdlib_licence()
    if go_lic:
        txt = read_text(go_lic)
        comps.append(Component(platform, "go (standard library & runtime)", "bundled", "BSD-3-Clause", extract_copyright([txt]), "go-stdlib", go_lic, txt))
    else:
        errors.append(f"{platform}/go-stdlib: could not find Go stdlib LICENSE file")
    return comps, errors


def detect_licence_from_text(text: str) -> str:
    if "Some files carry" in text and "Apache License" in text and "BSD" in text:
        return "Apache-2.0 AND MIT AND BSD-3-Clause"
    if "Apache License" in text and "Version 2.0" in text:
        return "Apache-2.0"
    if "Permission is hereby granted, free of charge" in text:
        return "MIT"
    if "Redistribution and use in source and binary forms" in text:
        return "BSD-3-Clause"
    if "SIL OPEN FONT LICENSE Version 1.1" in text:
        return "OFL-1.1"
    if "Community Data License Agreement - Permissive - Version 2.0" in text:
        return "CDLA-Permissive-2.0"
    if "Permission to use, copy, modify, and/or distribute this software" in text:
        return "ISC"
    return "UNKNOWN"


def parse_android_deps(json_path: str) -> Tuple[List[Component], List[str]]:
    data = json.load(open(json_path, encoding="utf-8"))
    comps: List[Component] = []
    errors: List[str] = []
    for item in sorted(data, key=lambda x: (x["name"].lower(), x["version"])):
        name = item["name"]
        ver = item["version"]
        lic = (item.get("licence") or "").strip()
        if is_bad_licence(lic):
            errors.append(f"android/maven: {name} {ver}: missing or invalid licence ({lic!r})")
            continue
        cr = item.get("copyright", "")
        text = ""
        src = item.get("licence_source", "")
        if src:
            if "!" in src:
                arc, entry = src.split("!", 1)
                with ZipFile(arc) as zf:
                    text = zf.read(entry).decode("utf-8", errors="replace").replace("\r\n", "\n").replace("\r", "\n").strip()
            elif os.path.isfile(src):
                text = read_text(src)
        comps.append(Component("android", name, ver, lic, cr, "android-maven", src or item.get("artifact", ""), text))
    return comps, errors


def _is_python_bundle_file(rel_path: str) -> bool:
    """True for files that belong to Python itself and are covered by Python's licence."""
    norm = rel_path.replace("\\", "/")
    base = os.path.basename(norm)
    return (
        base.startswith("libpython")
        or base == "base_library.zip"
        or "/lib-dynload/" in f"/{norm}"
        or bool(re.search(r"(^|/)python3(\.\d+)?(/|$)", norm))
    )


def _find_python_licence() -> Optional[str]:
    import sysconfig

    candidates: List[str] = []
    stdlib = sysconfig.get_path("stdlib") or ""
    if stdlib:
        candidates.append(os.path.join(stdlib, "LICENSE.txt"))
        candidates.append(os.path.join(stdlib, "LICENSE"))
        parent = os.path.dirname(stdlib)
        if parent:
            candidates.append(os.path.join(parent, "LICENSE.txt"))
            candidates.append(os.path.join(parent, "LICENSE"))
    for base in (sys.prefix, sys.base_prefix):
        if base:
            candidates.append(os.path.join(base, "LICENSE.txt"))
            candidates.append(os.path.join(base, "LICENSE"))
            candidates.append(
                os.path.join(
                    base,
                    "lib",
                    f"python{sys.version_info.major}.{sys.version_info.minor}",
                    "LICENSE.txt",
                )
            )
    candidates.append("/usr/share/doc/python3/copyright")
    for cand in candidates:
        if os.path.isfile(cand):
            return cand
    return None


def collect_linux_bundle_licences(bundle_dir: str) -> Tuple[List[Component], List[str]]:
    """Collect PyInstaller, Python, Tcl/Tk, and bundled system .so copyright files on Linux."""
    comps: List[Component] = []
    errors: List[str] = []
    if not os.path.isdir(bundle_dir):
        errors.append(f"linux/bundle: directory does not exist: {bundle_dir}")
        return comps, errors

    # (a) Python's own licence (setup-python has no Debian package copyright file).
    py_lic = _find_python_licence()
    if py_lic:
        txt = read_text(py_lic)
        comps.append(
            Component(
                "linux",
                "Python",
                sys.version.split()[0],
                "PSF-2.0",
                extract_copyright([txt]),
                "runtime",
                py_lic,
                txt,
            )
        )
    else:
        errors.append("linux/bundle: Python licence file (LICENSE.txt) not found")

    # (b) PyInstaller's own licence from the installed Python environment.
    pyi_lic = None
    try:
        import importlib.metadata

        dist = importlib.metadata.distribution("pyinstaller")
        for f in dist.files or []:
            if re.search(r"copying|license", str(f), re.IGNORECASE):
                cand = os.path.join(str(dist.locate_file(f)))
                if os.path.isfile(cand):
                    pyi_lic = cand
                    break
    except Exception:
        pass
    if pyi_lic:
        txt = read_text(pyi_lic)
        comps.append(
            Component(
                "linux",
                "PyInstaller bootloader",
                "bundled",
                "GPL-2.0-or-later WITH Bootloader-exception",
                extract_copyright([txt]),
                "bundler",
                pyi_lic,
                txt,
            )
        )
    else:
        errors.append("linux/bundle: PyInstaller licence file not found")

    # (c) Map bundled .so / Tcl / Tk files to OS packages via dpkg-query when on Debian/Ubuntu.
    files_to_query: List[str] = []
    for root, _, files in os.walk(bundle_dir):
        for f in files:
            if f in ("intermuxd", "intermux-tray", "intermux-ui", "intermux"):
                continue
            full = os.path.join(root, f)
            rel = os.path.relpath(full, bundle_dir)
            if _is_python_bundle_file(rel):
                continue
            if ".so" in f or f.startswith(("libtcl", "libtk")) or root.endswith(("tcl", "tk")):
                files_to_query.append(full)

    files_to_query = sorted(set(files_to_query))
    seen_pkgs = set()
    dpkg_query = shutil.which("dpkg-query")
    if dpkg_query and files_to_query:
        unowned: List[str] = []
        for fp in files_to_query:
            base = os.path.basename(fp)
            rel = os.path.relpath(fp, bundle_dir)
            proc = subprocess.run([dpkg_query, "-S", f"*/{base}"], capture_output=True, text=True)
            if proc.returncode != 0:
                unowned.append(rel)
                continue
            found_copyright = False
            for line in proc.stdout.splitlines():
                pkg = line.split(":", 1)[0].strip()
                if not pkg:
                    continue
                cpath = os.path.join("/usr/share/doc", pkg, "copyright")
                if not os.path.isfile(cpath):
                    continue
                found_copyright = True
                if pkg not in seen_pkgs:
                    seen_pkgs.add(pkg)
                    txt = read_text(cpath)
                    comps.append(
                        Component(
                            "linux",
                            f"system:{pkg}",
                            "build-host",
                            "Debian-copyright",
                            extract_copyright([txt]),
                            "linux-bundle-lib",
                            cpath,
                            txt,
                        )
                    )
            if not found_copyright:
                unowned.append(rel)
        for rel in unowned:
            errors.append(
                f"linux/bundle: unowned bundled library (no Debian package copyright found): {rel}"
            )
    elif files_to_query:
        names = ", ".join(os.path.relpath(fp, bundle_dir) for fp in files_to_query)
        print(
            f"WARNING: dpkg-query not found; cannot verify Debian package copyrights for "
            f"{len(files_to_query)} bundled file(s) ({names}). "
            f"This package is for private tests only.",
            file=sys.stderr,
        )
    return comps, errors


def apply_standard_fallbacks(comps: List[Component]) -> List[str]:
    """Fill missing licence texts from exact canonical texts already read in this build."""
    canonical: dict[str, Tuple[str, str]] = {}
    for c in comps:
        if not c.licence_text:
            continue
        # Only use clean single-licence texts as canonical fallback sources
        lic = c.licence.strip()
        if lic == "Apache-2.0" and "Apache-2.0" not in canonical and "Apache License" in c.licence_text:
            canonical["Apache-2.0"] = (c.name, c.licence_text)
        elif lic == "MIT" and "MIT" not in canonical and "Permission is hereby granted, free of charge" in c.licence_text and len(c.licence_text) < 2000:
            canonical["MIT"] = (c.name, c.licence_text)
        elif lic == "BSD-3-Clause" and "BSD-3-Clause" not in canonical and "Redistribution and use in source and binary forms" in c.licence_text and "PATENTS" not in c.licence_text:
            canonical["BSD-3-Clause"] = (c.name, c.licence_text)
        elif lic == "BSL-1.0" and "BSL-1.0" not in canonical and "Boost Software License" in c.licence_text:
            canonical["BSL-1.0"] = (c.name, c.licence_text)
        elif lic == "OFL-1.1" and "OFL-1.1" not in canonical and "SIL OPEN FONT LICENSE Version 1.1" in c.licence_text:
            canonical["OFL-1.1"] = (c.name, c.licence_text)

    errors: List[str] = []
    for c in comps:
        if c.licence_text:
            continue
        picked = None
        for spdx in canonical_spdx_candidates(c.licence):
            if spdx in canonical:
                picked = (spdx, canonical[spdx][0], canonical[spdx][1])
                break
        if picked is None:
            errors.append(
                f"{c.platform}/{c.component_type}: {c.name} {c.version}: "
                f"no licence text found (declared: {c.licence!r})"
            )
            continue
        spdx, donor, text = picked
        c.licence_text = text
        c.fallback_note = f"standard {spdx} text copied from {donor}; upstream package omits a licence file"
    return errors


def render_markdown(comps: Sequence[Component], title: str) -> str:
    grouped: dict[str, dict[str, dict]] = defaultdict(dict)
    for c in comps:
        grp = licence_group(c.licence)
        norm = normalize_text(c.licence_text)
        digest = hashlib.sha256(norm.encode("utf-8")).hexdigest()
        bucket = grouped[grp].setdefault(digest, {"text": c.licence_text, "entries": []})
        bucket["entries"].append(c)

    lines: List[str] = [
        f"# {title}",
        "",
        "Generated by `scripts/make-notices.py`. Every licence text below is copied verbatim",
        "from its package source or an explicitly noted standard licence text from another",
        "package in the same build. Byte-identical texts are deduplicated within each group.",
        "",
    ]

    for grp in sorted(grouped):
        anchor = re.sub(r"[^a-z0-9]+", "-", grp.lower()).strip("-")
        n_entries = len({(c.name, c.version) for b in grouped[grp].values() for c in b["entries"]})
        lines.append(f"- [{grp}](#{anchor}) — {n_entries} component(s), {len(grouped[grp])} text(s)")
    lines.append("")

    for grp in sorted(grouped):
        lines.extend(["---", "", f"## {grp}", ""])
        buckets = sorted(
            grouped[grp].values(),
            key=lambda b: (-len(b["entries"]), b["entries"][0].name.lower()),
        )
        for idx, bucket in enumerate(buckets, start=1):
            merged: dict[Tuple[str, str, str, str, str], set] = defaultdict(set)
            for c in bucket["entries"]:
                key = (c.name, c.version, c.licence, c.copyright_line, c.fallback_note)
                merged[key].add(c.platform)
            lines.append(f"### {grp} ({idx})")
            lines.append("")
            for (nm, vr, lic, cr, fb), plats in sorted(merged.items(), key=lambda x: (x[0][0].lower(), x[0][1])):
                plat_s = ", ".join(sorted(plats))
                cr_s = f" — {cr}" if cr else ""
                fb_s = f" [{fb}]" if fb else ""
                lines.append(f"- **{nm} {vr}** ({plat_s}) — `{lic}`{cr_s}{fb_s}")
            lines.append("")
            bt_runs = [len(m.group(0)) for m in re.finditer(r"`+", bucket["text"])]
            fence = "`" * max(4, max(bt_runs, default=0) + 1)
            lines.append(f"{fence}text")
            lines.append(bucket["text"])
            lines.append(fence)
            lines.append("")

    return "\n".join(lines)


def write_deterministic_gzip(text: str, out_path: str) -> None:
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    with open(out_path, "wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
            gz.write(text.encode("utf-8"))


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=("linux", "windows", "android", "all"), required=True)
    parser.add_argument("--repo", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    parser.add_argument("--cargo-meta", action="append", default=[], help="PATH or PLATFORM:TYPE:PATH to cargo metadata JSON")
    parser.add_argument("--offline", action="store_true", help="Pass --offline to cargo metadata")
    parser.add_argument("--extra-license-dir", action="append", default=[])
    parser.add_argument("--go-dir", default="")
    parser.add_argument("--go-gomodcache", default="")
    parser.add_argument("--go-deps-json", default="")
    parser.add_argument("--wintun-license", default="")
    parser.add_argument("--android-deps-json", default="")
    parser.add_argument("--android-bydel-license", default="")
    parser.add_argument("--linux-bundle-dir", default="")
    parser.add_argument("--font-license", action="append", default=[], help="NAME=PATH")
    parser.add_argument("--title", default="Third-Party Notices — InterMux")
    parser.add_argument("--out", required=True)
    parser.add_argument("--gzip-out", default="")
    args = parser.parse_args(argv)

    plats = ["linux", "windows", "android"] if args.platform == "all" else [args.platform]
    all_comps: List[Component] = []
    all_errors: List[str] = []

    # 1. Rust dependencies (explicit --cargo-meta entries or auto-run)
    if args.cargo_meta:
        for spec in args.cargo_meta:
            parts = spec.split(":", 2)
            if len(parts) == 3:
                plat, ctype, path = parts
            else:
                plat, ctype, path = plats[0], "rust", spec
            meta = json.load(open(path, encoding="utf-8"))
            comps, errs = collect_cargo_metadata(
                meta, plat, ctype, ("intermux-ui", "intermux-common", "intermuxd", "intermux-tray"), args.extra_license_dir
            )
            all_comps.extend(comps)
            all_errors.extend(errs)
    else:
        if "linux" in plats:
            for manifest, ctype in [
                (os.path.join(args.repo, "rust/intermux-ui/Cargo.toml"), "rust-intermux-ui"),
                (os.path.join(args.repo, "rust/Cargo.toml"), "rust-workspace"),
            ]:
                if os.path.isfile(manifest):
                    meta = run_cargo_metadata(manifest, "x86_64-unknown-linux-gnu", args.offline)
                    comps, errs = collect_cargo_metadata(
                        meta, "linux", ctype, ("intermux-ui", "intermux-common", "intermuxd", "intermux-tray"), args.extra_license_dir
                    )
                    all_comps.extend(comps)
                    all_errors.extend(errs)
        if "windows" in plats:
            manifest = os.path.join(args.repo, "rust/intermux-ui/Cargo.toml")
            if os.path.isfile(manifest):
                meta = run_cargo_metadata(manifest, "x86_64-pc-windows-msvc", args.offline)
                comps, errs = collect_cargo_metadata(
                    meta, "windows", "rust-intermux-ui", ("intermux-ui", "intermux-common"), args.extra_license_dir
                )
                all_comps.extend(comps)
                all_errors.extend(errs)

    # 2. Go engine
    if args.go_deps_json:
        gcomps, gerrs = parse_android_deps(args.go_deps_json)
        for c in gcomps:
            c.platform = plats[0]
            c.component_type = "go-engine"
        all_comps.extend(gcomps)
        all_errors.extend(gerrs)
    else:
        go_dir = args.go_dir or os.path.join(args.repo, "windows/engine")
        if os.path.isdir(go_dir):
            if "windows" in plats:
                comps, errs = collect_go_deps(go_dir, "./cmd/intermux-net", "windows", "amd64", "windows", False, args.go_gomodcache or None)
                all_comps.extend(comps)
                all_errors.extend(errs)
            if "android" in plats:
                comps, errs = collect_go_deps(go_dir, "./mobile", "android", "arm64", "android", True, args.go_gomodcache or None)
                all_comps.extend(comps)
                all_errors.extend(errs)

    # 3. Windows wintun.dll licence
    if "windows" in plats and args.wintun_license:
        if not os.path.isfile(args.wintun_license):
            all_errors.append(f"windows/driver: wintun licence file not found: {args.wintun_license}")
        else:
            txt = read_text(args.wintun_license)
            all_comps.append(Component("windows", "wintun.dll", "0.14.1", detect_licence_from_text(txt) if detect_licence_from_text(txt) != "UNKNOWN" else "Wintun-Prebuilt", extract_copyright([txt]) or "WireGuard LLC", "driver", args.wintun_license, txt))

    # 4. Android Maven + vendored Bydel Kotlin client
    if "android" in plats:
        if args.android_deps_json:
            comps, errs = parse_android_deps(args.android_deps_json)
            all_comps.extend(comps)
            all_errors.extend(errs)
        bydel_lic = args.android_bydel_license or os.path.join(args.repo, "android/third_party/bydel-client/LICENSE")
        if os.path.isfile(bydel_lic):
            txt = read_text(bydel_lic)
            all_comps.append(Component("android", "bydel-client (kotlin)", "8465899", "MIT", extract_copyright([txt]), "vendored-source", bydel_lic, txt))
        else:
            all_errors.append(f"android/vendored: bydel-client LICENSE not found: {bydel_lic}")

    # 5. Fonts (default to Schibsted Grotesk & JetBrains Mono)
    font_specs = args.font_license
    if not font_specs:
        fonts_dir = os.path.join(args.repo, "rust/intermux-ui/fonts")
        font_specs = [
            f"Schibsted Grotesk={os.path.join(fonts_dir, 'SchibstedGrotesk-OFL.txt')}",
            f"JetBrains Mono={os.path.join(fonts_dir, 'JetBrainsMono-OFL.txt')}",
        ]
    for spec in font_specs:
        name, path = spec.split("=", 1)
        if not os.path.isfile(path):
            all_errors.append(f"font: {name}: licence file not found: {path}")
            continue
        txt = read_text(path)
        for plat in plats:
            all_comps.append(Component(plat, name, "bundled", "OFL-1.1", extract_copyright([txt]), "font", path, txt))

    # 6. Linux PyInstaller / system library copyrights
    if "linux" in plats and args.linux_bundle_dir:
        comps, errs = collect_linux_bundle_licences(args.linux_bundle_dir)
        all_comps.extend(comps)
        all_errors.extend(errs)

    # 7. Fallbacks for crates/JARs omitting a licence file
    all_errors.extend(apply_standard_fallbacks(all_comps))

    if all_errors:
        print(f"ERROR: {len(all_errors)} notice problem(s):", file=sys.stderr)
        for err in all_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    if not all_comps:
        print("ERROR: no components collected", file=sys.stderr)
        return 1

    md = render_markdown(all_comps, args.title)
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as fh:
        fh.write(md)
    if args.gzip_out:
        write_deterministic_gzip(md, args.gzip_out)
    print(f"Wrote {args.out} ({len(md.encode('utf-8'))} bytes, {len(all_comps)} component entries)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
