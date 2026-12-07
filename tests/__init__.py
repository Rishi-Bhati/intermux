"""Tests never read or write the real user's config: routes.json goes to a throw-away directory."""
import atexit
import os
import shutil
import tempfile

_CONFIG = tempfile.mkdtemp(prefix="intermux-test-config-")
os.environ["XDG_CONFIG_HOME"] = _CONFIG
atexit.register(shutil.rmtree, _CONFIG, ignore_errors=True)

# The flow reset runs `ss`, `nft` and `conntrack` on the real machine. No test may reach them: the engine
# tests get harmless stand-ins, and tests of the reset itself use the real functions kept here with the
# system calls mocked.
from intermux.system import flows as _flows  # noqa: E402

REAL_FLOWS = {name: getattr(_flows, name) for name in ("reset_host_flows", "reset_namespace_flows", "drop_window")}
_flows.reset_host_flows = lambda pids: _flows.ResetResult()
_flows.reset_namespace_flows = lambda ns: _flows.ResetResult()
_flows.drop_window = lambda ns=None: None
