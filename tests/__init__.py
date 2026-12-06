"""Tests never read or write the real user's config: routes.json goes to a throw-away directory."""
import atexit
import os
import shutil
import tempfile

_CONFIG = tempfile.mkdtemp(prefix="intermux-test-config-")
os.environ["XDG_CONFIG_HOME"] = _CONFIG
atexit.register(shutil.rmtree, _CONFIG, ignore_errors=True)
