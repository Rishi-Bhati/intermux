"""Static checks on release download URLs, tags, installer scripts and website copy."""

from __future__ import annotations

import json
import re
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

from intermux import config, updates

ROOT = Path(__file__).resolve().parents[1]
TAG = f"linux-v{config.VERSION}"
REPO = "Rishi-Bhati/intermux"
RAW_GET = f"https://raw.githubusercontent.com/{REPO}/main/get"


class ReleaseLinkConsistencyTests(unittest.TestCase):
    def test_release_tag_matches_across_docs_and_packaging(self) -> None:
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        expected_url = f"https://github.com/{REPO}/releases/tag/{TAG}"
        self.assertIn(expected_url, readme)
        self.assertNotIn(f"windows-v{config.VERSION}", readme)

        pkgbuild = (ROOT / "packaging/arch/PKGBUILD").read_text(encoding="utf-8")
        self.assertIn(f"pkgver={config.VERSION}", pkgbuild)
        self.assertIn(f'_tag="{TAG}"', pkgbuild)

        spec = (ROOT / "packaging/fedora/intermux.spec").read_text(encoding="utf-8")
        self.assertIn(f"Version:        {config.VERSION}", spec)
        self.assertIn(f"%global tag {TAG}", spec)

        metainfo = ET.fromstring((ROOT / "packaging/linux/intermux.metainfo.xml").read_text(encoding="utf-8"))
        releases = metainfo.findall("./releases/release")
        self.assertTrue(releases)
        self.assertEqual(releases[0].attrib["version"], config.VERSION)

    def test_linux_tarball_name_matches_workflow_installer_and_website(self) -> None:
        workflow = (ROOT / ".github/workflows/build_linux.yml").read_text(encoding="utf-8")
        installer = (ROOT / "get/install.sh").read_text(encoding="utf-8")
        site_cfg = (ROOT / "website/lib/config.ts").read_text(encoding="utf-8")

        tarball = "intermux-linux-x86_64.tar.gz"
        self.assertIn(f"TARBALL: {tarball}", workflow)
        self.assertIn(f'ASSET="{tarball}"', installer)
        self.assertIn(f'export const TARBALL = "{tarball}";', site_cfg)
        self.assertIn(f'export const VERSION = "{config.VERSION}";', site_cfg)

    def test_website_redirects_match_raw_installers(self) -> None:
        next_cfg = (ROOT / "website/next.config.ts").read_text(encoding="utf-8")
        self.assertIn(f'const raw = "{RAW_GET}";', next_cfg)
        for route, target in (("/install", "install.sh"), ("/install.sh", "install.sh"), ("/install.ps1", "install.ps1")):
            self.assertRegex(
                next_cfg,
                rf'source:\s*"{re.escape(route)}".*destination:\s*`\$\{{raw\}}/{re.escape(target)}`',
            )

        installer_sh = (ROOT / "get/install.sh").read_text(encoding="utf-8")
        self.assertIn('RAW_URL="https://raw.githubusercontent.com/$REPO/main/get/install.sh"', installer_sh)

    def test_install_scripts_resolve_single_release_tag(self) -> None:
        ps1 = (ROOT / "get/install.ps1").read_text(encoding="utf-8")
        self.assertIn("$AssetName   = 'InterMux.exe'", ps1)
        self.assertIn("Where-Object { -not $_.prerelease }", ps1)
        self.assertNotIn("-Version 2.0", ps1)

        pattern = re.search(r"-replace '(\^[^']+)'", ps1)
        self.assertIsNotNone(pattern)
        for tag in (TAG, f"windows-v{config.VERSION}", f"v{config.VERSION}", config.VERSION):
            self.assertEqual(re.sub(pattern.group(1), "", tag), config.VERSION)

        sh = (ROOT / "get/install.sh").read_text(encoding="utf-8")
        self.assertIn('TAG="linux-v$(normalize_version "$VERSION")"', sh)
        self.assertIn('"$GH_URL/releases/latest"', sh)

    def test_all_release_links_pass_updater_allowlist(self) -> None:
        manifest = json.loads((ROOT / "update.json").read_text(encoding="utf-8"))
        for channel in manifest["channels"].values():
            self.assertTrue(updates.allowed_link(channel["notes_url"]), channel["notes_url"])

        self.assertTrue(updates.allowed_link(f"https://github.com/{REPO}/releases/tag/{TAG}"))
        self.assertTrue(updates.allowed_link(f"https://github.com/{REPO}/releases"))
        self.assertFalse(updates.allowed_link(f"https://github.com/{REPO}/releases/latest"))
        self.assertFalse(updates.allowed_link(f"https://github.com/{REPO}/releases/download/{TAG}/InterMux.exe"))

    def test_website_copy_matches_stable_3_0_release(self) -> None:
        install_tsx = (ROOT / "website/components/Install.tsx").read_text(encoding="utf-8")
        self.assertNotIn("Preview", install_tsx)
        self.assertIn("LATEST_RELEASE_URL", install_tsx)

        hero_tsx = (ROOT / "website/components/Hero.tsx").read_text(encoding="utf-8")
        self.assertNotIn("Version {VERSION}, beta", hero_tsx)

        docs_tsx = (ROOT / "website/app/docs/page.tsx").read_text(encoding="utf-8")
        self.assertNotIn("Version {VERSION}, beta", docs_tsx)
        self.assertNotRegex(docs_tsx, r"(?i)\bbeta\b")

        footer_tsx = (ROOT / "website/components/Footer.tsx").read_text(encoding="utf-8")
        self.assertNotRegex(footer_tsx, r"(?i)\bbeta\b")

        faq_tsx = (ROOT / "website/components/Faq.tsx").read_text(encoding="utf-8")
        self.assertNotIn("Windows edition is also in development", faq_tsx)

        llms = (ROOT / "website/public/llms.txt").read_text(encoding="utf-8")
        self.assertNotIn("Windows edition in development", llms)
        self.assertIn("https://intermux.me/install.ps1", llms)


if __name__ == "__main__":
    unittest.main()
