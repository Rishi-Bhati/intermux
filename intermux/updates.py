"""Update notices: is a newer InterMux published, and how does this copy get it?

InterMux reads one public file on GitHub, compares versions, and says so. It never downloads or installs
anything. The file comes from the network, so it is treated as hostile: a size and time limit, a strict
parse, and links only to this project's releases or website.

rust/intermux-ui/src/updates.rs and the Android app follow the same rules; tests/data/update-vectors.json
holds them. The window and the command line share one state file.
"""

from __future__ import annotations

import json
import os
import re
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field, replace
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Tuple

from intermux.config import VERSION

MANIFEST_URL = "https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/update.json"
# The same words for everyone: no version, system or identifier.
USER_AGENT = "InterMux"
TIMEOUT = 5.0
MAX_BYTES = 32 * 1024
MAX_STATE_BYTES = 256 * 1024
MAX_SUMMARY = 200
MAX_NUMBER = 2**31 - 1
DAY = 24 * 60 * 60
PLATFORM = "linux"
INSTALL_METHODS = ("script", "tarball", "deb", "rpm", "aur")

_NUMBER = "[0-9]{1,6}"
_VERSION_RE = re.compile(
    rf"(?:(?:linux|windows|android)-)?v?({_NUMBER})(?:\.({_NUMBER}))?(?:\.({_NUMBER}))?"
    rf"(?:[-~]?(alpha|beta|rc)(?:\.?({_NUMBER}(?:\.{_NUMBER})*))?)?(?:\+a?({_NUMBER}))?"
)
_LINK_RE = re.compile(
    r"https://github\.com/Rishi-Bhati/intermux/releases(?:/tag/[A-Za-z0-9._+-]+)?"
    r"|https://(?:www\.)?intermux\.me(?:/[A-Za-z0-9._+/-]*)?"
)
# Controls, invisible characters and those that change the reading direction.
_HIDDEN_RE = re.compile(
    "[\x00-\x1f\x7f-\x9f\xad\u061c\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff\ufff9-\ufffb\U000e0000-\U000e007f]"
)


class BadManifest(ValueError):
    """The update file breaks a rule, so nothing in it is used."""


@dataclass(frozen=True, order=True)
class Version:
    """A version in this project's spellings; compares in release order. `build` is Android's and not compared."""

    core: Tuple[int, int, int]
    # ("beta", (2, 1)) for 3.0.0-beta.2.1; a release sorts after every pre-release.
    stage: str
    numbers: Tuple[int, ...]
    build: int = field(default=0, compare=False)

    @property
    def beta(self) -> bool:
        return self.stage != "~"

    def __str__(self) -> str:
        text = ".".join(map(str, self.core))
        return f"{text}-{'.'.join([self.stage, *map(str, self.numbers)])}" if self.beta else text


def parse_version(text: str) -> Optional[Version]:
    """Read "3.0.0-beta.2.1", "3.0.0~beta2.1", "linux-v3.0.0-beta.2.1", "3.0.0+a3" and the like."""
    match = _VERSION_RE.fullmatch(text) if len(text) <= 64 else None
    if match is None:
        return None
    major, minor, patch, stage, numbers, build = match.groups()
    return Version(
        (int(major), int(minor or 0), int(patch or 0)),
        stage or "~",  # sorts after the letters
        tuple(int(n) for n in numbers.split(".")) if numbers else (),
        int(build or 0),
    )


def allowed_link(url: str) -> bool:
    """True for a release page of this project or a page on intermux.me, and nothing else."""
    return len(url) <= 300 and ".." not in url and _LINK_RE.fullmatch(url) is not None


def plain_text(text: str) -> str:
    """One line of plain text: no control, invisible or direction characters, at most 200 characters."""
    text = re.sub("[\t\n\v\f\r\x85\u2028\u2029]", " ", text)
    text = " ".join(part for part in _HIDDEN_RE.sub("", text).split(" ") if part)
    return text if len(text) <= MAX_SUMMARY else text[: MAX_SUMMARY - 1] + "…"


@dataclass(frozen=True)
class Offer:
    """A newer version for this platform."""

    version: Version
    notes_url: str
    summary: str = ""
    build: int = 0

    @property
    def key(self) -> str:
        """What "Skip this version" remembers."""
        return f"{self.version}+a{self.build}" if self.build else str(self.version)


@dataclass(frozen=True)
class _Channel:
    version: Version
    notes_url: str
    summary: str
    platforms: Dict[str, Tuple[int, int]]  # build, min_sdk


def _expect(ok: bool, what: str) -> None:
    if not ok:
        raise BadManifest(what)


def _number(value: Any, what: str) -> int:
    _expect(type(value) is int and 0 <= value <= MAX_NUMBER, what)
    return int(value)


def _channel(name: str, data: Any) -> _Channel:
    _expect(isinstance(data, dict), f"{name} is not an object")
    text, url, summary = data.get("version"), data.get("notes_url"), data.get("summary", "")
    version = parse_version(text) if isinstance(text, str) else None
    if version is None or (name == "stable" and version.beta):
        raise BadManifest(f"{name} has a bad version")
    _expect(isinstance(url, str) and allowed_link(url), f"{name} has a bad link")
    _expect(isinstance(summary, str), f"{name} has a bad summary")
    listed = data.get("platforms")
    _expect(isinstance(listed, dict), f"{name} has no platforms")
    platforms = {}
    for platform in ("linux", "windows", "android"):
        if platform in listed:
            entry = listed[platform]
            _expect(isinstance(entry, dict), f"{name}: {platform} is not an object")
            platforms[platform] = (_number(entry.get("build", 0), "bad build"),
                                   _number(entry.get("min_sdk", 0), "bad min_sdk"))
    return _Channel(version, url, plain_text(summary), platforms)


def _no_constant(name: str) -> None:
    raise BadManifest(f"{name} is not JSON")


def parse_manifest(data: bytes) -> Dict[str, _Channel]:
    """The channels of an update file. Raises BadManifest unless every part that is used is valid."""
    _expect(len(data) <= MAX_BYTES, "too large")
    try:
        doc = json.loads(data.decode("utf-8"), parse_constant=_no_constant)
        json.dumps(doc, ensure_ascii=False).encode("utf-8")  # half a surrogate pair fails here
    except BadManifest:
        raise
    except (ValueError, RecursionError) as exc:
        raise BadManifest(f"not JSON: {type(exc).__name__}") from exc
    _expect(isinstance(doc, dict), "not an object")
    _expect(type(doc.get("schema")) is int and doc["schema"] == 1, "unknown schema")
    channels = doc.get("channels")
    _expect(isinstance(channels, dict), "no channels")
    return {name: _channel(name, channels[name]) for name in ("stable", "beta") if name in channels}


def pick(channels: Dict[str, _Channel], platform: str, current: str, include_beta: Optional[bool] = None,
         sdk: int = 0) -> Optional[Offer]:
    """The newest version this copy should hear about. include_beta None follows the running version."""
    running = parse_version(current)
    if running is None:
        return None
    if include_beta is None:
        include_beta = running.beta
    best = (running, running.build)
    offer = None
    for name in ("stable", "beta") if include_beta else ("stable",):
        channel = channels.get(name)
        if channel is None or platform not in channel.platforms:
            continue
        build, min_sdk = channel.platforms[platform]
        if min_sdk <= sdk and (channel.version, build) > best:
            best = (channel.version, build)
            offer = Offer(channel.version, channel.notes_url, channel.summary, build)
    return offer


def due(on: bool, last_try: int, now: int) -> bool:
    """True when the check on open should run: switched on, and a day since the last try."""
    return on and not 0 <= now - last_try < DAY


def install_method(folder: Optional[Path] = None) -> str:
    """How this copy was installed; the installers and packages write `install_method` beside the program."""
    if folder is None:
        if not getattr(sys, "frozen", False):
            return "source"
        folder = Path(sys.executable).resolve().parent
    try:
        with open(folder / "install_method", encoding="utf-8") as file:
            method = file.read(32).strip()
    except (OSError, ValueError):
        return "source"
    return method if method in INSTALL_METHODS else "source"


def update_command(method: str, version: Version) -> Optional[str]:
    """The command that updates this kind of install, or None when there is none to show."""
    if method in ("script", "tarball"):
        command = "curl -fsSL https://intermux.me/install.sh | sh"
        # The installer picks a pre-release only when it is named.
        return f"{command} -s -- --version {version}" if version.beta else command
    return {"deb": "sudo apt install --only-upgrade intermux", "rpm": "sudo dnf upgrade intermux"}.get(method)


# ---- state file -----------------------------------------------------------------------------------------


@dataclass
class State:
    """`~/.config/intermux/updates.json`, shared with the window."""

    check_on_open: bool = True
    include_beta: Optional[bool] = None  # None follows the running version
    last_try: int = 0
    last_check: int = 0
    skipped: str = ""
    manifest: str = ""  # the last valid update file, as received

    def offer(self, current: Optional[str] = None) -> Optional[Offer]:
        """The newer version in the last answer; read as strictly as an answer from the network."""
        current = VERSION if current is None else current
        try:
            return pick(parse_manifest(self.manifest.encode("utf-8")), PLATFORM, current, self.include_beta)
        except ValueError:
            return None

    def notice(self, current: Optional[str] = None) -> Optional[Offer]:
        """The offer, unless the user skipped it."""
        offer = self.offer(current)
        return offer if offer is not None and offer.key != self.skipped else None


def state_path() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME") or ""
    root = Path(base) if os.path.isabs(base) else Path.home() / ".config"
    return root / "intermux" / "updates.json"


def load_state(path: Path) -> State:
    """The saved state; anything missing or of the wrong type means the default."""
    try:
        with open(path, "rb") as file:
            data = json.loads(file.read(MAX_STATE_BYTES + 1).decode("utf-8"))
    except (OSError, ValueError, RecursionError):
        return State()
    state = State()
    if not isinstance(data, dict):
        return state
    for name in ("check_on_open", "include_beta"):
        if isinstance(data.get(name), bool):
            setattr(state, name, data[name])
    for name in ("last_try", "last_check"):
        if type(data.get(name)) is int and data[name] >= 0:
            setattr(state, name, data[name])
    for name in ("skipped", "manifest"):
        if isinstance(data.get(name), str):
            setattr(state, name, data[name])
    return state


def save_state(path: Path, state: State) -> None:
    """Write the state through a temporary file and a rename."""
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".updates.json.", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as file:
            json.dump(vars(state), file, indent=2)
            file.write("\n")
        os.replace(tmp, path)
    except BaseException:
        os.unlink(tmp)
        raise


# ---- the check ------------------------------------------------------------------------------------------


# The bundle's OpenSSL looks where Ubuntu keeps its certificates; other distributions keep them here.
_CA_FILES = ("/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt", "/etc/ssl/ca-bundle.pem",
             "/etc/ssl/cert.pem")


def _get(url: str, timeout: float) -> bytes:
    import http.client
    import ssl
    import urllib.error
    import urllib.request

    class _NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *_args: Any, **_kwargs: Any) -> None:
            return None  # urllib then raises the redirect as an error

    context = ssl.create_default_context()
    for ca_file in _CA_FILES:
        if os.path.isfile(ca_file):
            context.load_verify_locations(ca_file)
            break
    opener = urllib.request.build_opener(_NoRedirect, urllib.request.HTTPSHandler(context=context))
    opener.addheaders = [("User-Agent", USER_AGENT)]
    try:
        with opener.open(url, timeout=timeout) as reply:
            if reply.status != 200:
                raise OSError(f"HTTP {reply.status}")
            return reply.read(MAX_BYTES + 1)
    except urllib.error.HTTPError as exc:
        exc.close()
        raise OSError(f"HTTP {exc.code}") from None
    except http.client.HTTPException as exc:
        raise OSError(f"bad answer: {type(exc).__name__}") from exc


def fetch(url: str = MANIFEST_URL, timeout: float = TIMEOUT) -> bytes:
    """GET the update file. Raises OSError or ValueError on anything but a plain, small 200 in time."""
    answer: List[Any] = []

    def run() -> None:
        try:
            answer.append(_get(url, timeout))
        except (OSError, ValueError) as exc:
            answer.append(exc)

    # The socket timeout covers neither the name lookup nor a server that sends a byte at a time.
    thread = threading.Thread(target=run, name="intermux-updates", daemon=True)
    thread.start()
    thread.join(timeout)
    if not answer:
        raise TimeoutError("the update file took too long")
    if isinstance(answer[0], Exception):
        raise answer[0]
    if len(answer[0]) > MAX_BYTES:
        raise BadManifest("too large")
    return answer[0]


def check(path: Path, now: Optional[int] = None, get: Callable[[], bytes] = fetch) -> Tuple[State, bool]:
    """Ask GitHub now and remember the answer. Returns the state and whether the check worked.

    A failure keeps the last answer. Both count as today's check.
    """
    now = int(time.time()) if now is None else now
    try:
        data = get()
        parse_manifest(data)
        found: Dict[str, Any] = {"last_check": now, "manifest": data.decode("utf-8")}
    except (OSError, ValueError):
        found = {}
    # Read again: the window may have changed a setting meanwhile.
    state = replace(load_state(path), last_try=now, **found)
    try:
        save_state(path, state)
    except OSError:
        pass
    return state, bool(found)


def check_on_open(path: Optional[Path] = None, now: Optional[int] = None,
                  get: Callable[[], bytes] = fetch) -> Optional[Offer]:
    """The check when a window opens: at most once a day, quiet, never as root. Returns what to announce."""
    if os.geteuid() == 0:
        return None
    path = path or state_path()
    now = int(time.time()) if now is None else now
    state = load_state(path)
    if due(state.check_on_open, state.last_try, now):
        state, _ = check(path, now, get)
    return state.notice() if state.check_on_open else None


def describe(offer: Offer, method: str) -> List[str]:
    """What `intermux update --check` prints about a newer version."""
    lines = [f"InterMux {offer.version} is available (you have {VERSION})."]
    if offer.summary:
        lines.append(offer.summary)
    command = update_command(method, offer.version)
    if command:
        lines.append(f"Update with: {command}")
    elif method == "aur":
        lines.append("Update it with your AUR helper, or build the package again.")
    lines.append(f"Release page: {offer.notes_url}")
    return lines
