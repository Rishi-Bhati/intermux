"""Takes personal details out of report texts.

The Windows window (rust/intermux-ui/src/wincore/clean.rs) and the Android app (bridge/Cleaner.kt)
follow the same rules in the same order. tests/data/report_cleaning.json holds the cases that all
three test suites run, so change a rule in all three.

One Cleaner serves one report: a value gets the same placeholder everywhere in it, so a reader can
still see that two lines are about the same address.
"""

from __future__ import annotations

import re
from typing import Callable, Dict, Iterable, List, Optional, Tuple

# Account and computer names that say nothing about a person and are ordinary words in a log.
GENERIC_NAMES = frozenset(
    "localhost localdomain ubuntu debian fedora archlinux arch linux android windows root user "
    "intermux public default".split())
KEPT_PROFILES = frozenset(["public", "default", "default user", "all users"])
NO_VALUE = frozenset(["true", "false", "null", "none", "nil", "<unknown ssid>"])

# So many names, and so long ones, are learned from texts. A log could hold any number of them.
MAX_LEARNED, MAX_LEARNED_LENGTH = 200, 128

# A finished placeholder is kept as private-use characters until the end, so no later rule changes it.
_OPEN, _CLOSE, _DIGIT0 = "\ue000", "\ue001", 0xE010
_RESERVED_RE = re.compile("[\ue000-\ue01f]")
_HELD_RE = re.compile("\ue000([\ue010-\ue019]+)\ue001")

_URL_RE = re.compile(r"://([^\s\"'<>]+)")
_TOKEN_RE = re.compile(
    r"(?<![A-Za-z0-9])(?:r[sp]k_[0-9A-Fa-f]+|gh[pousr]_[A-Za-z0-9]{10,}|github_pat_[A-Za-z0-9_]+)")
_JWT_PART_RE = re.compile(r"[A-Za-z0-9_-]+")
_JWT_START_RE = re.compile(r"(?<![A-Za-z0-9])eyJ(?=[A-Za-z0-9_-])")
_JWT_REST_RE = re.compile(r"\.[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)?")
# A login after "Basic" is base64, which has capitals or digits inside: "basic functions" is no login.
_BEARER_RE = re.compile(
    r"(?<![A-Za-z0-9])((?i:bearer)[ \t]+(?=[^\s\"'<>,;]{8})|(?i:authorization[ \t]+basic)[ \t]+"
    r"|(?i:basic)[ \t]+(?=[A-Za-z0-9+/]{8})(?=.[a-z+/]*[A-Z0-9]))[^\s\"'<>,;]+")
_SECRET_RE = re.compile(
    r"(authorization|cookie|token|password|passwd|passphrase|secret|api[_-]?key|psk"
    r"|pwd|access[_-]?key|session[_-]?id)"
    r"\\*[\"']?[ \t]*[:=]=?[ \t]*", re.IGNORECASE)
# Only the word itself ignores capitals: with the flag, [A-Za-z] in front would also mean İ, ı and ſ.
_SSID_RE = re.compile(r"(?<![A-Za-z0-9])(?i:ssid)(?: [0-9]+)?\\*[\"']?[ \t]*([:=])=?[ \t]*")
_LOCAL = r"[^\s@<>\"'(),;:\\/\[\]=]"
_LABEL = r"(?:[^\W_]|-)+"
_EMAIL_RE = re.compile(rf"(?<!{_LOCAL}){_LOCAL}+@(?:{_LABEL}\.)+[^\W\d_]{{2,}}")
_SID_RE = re.compile(r"(?<![A-Za-z0-9-])[Ss]-1-(?:5-21|12-1)(?:-[0-9]+)+")
_HOME_RE = re.compile("((?:/home|/run/media|(?<![\\w.~\ue001-])/media)/)[^/\\s\"'<>:,;)]+")
# The same folders in a part of a URL: %2Fhome%2Fmira.
_ENCODED_HOME_RE = re.compile(
    r"((?:%2F|%5C)(?:home|run%2Fmedia|Users|Documents%20and%20Settings)(?:%2F|%5C))"
    r"[^\s\"'<>:,;)&/\\]+?(?=%2F|%5C|[\s\"'<>:,;)&/\\]|\Z)", re.IGNORECASE)
_PROFILE_RE = re.compile(
    r"((?:\\{1,4}|/)(?:Users|Documents and Settings)(?:\\{1,4}|/))([^\\/:*?\"<>|\r\n\t]+)", re.IGNORECASE)
_RUN_USER_RE = re.compile(r"/run/user/[0-9]+")
_MAC_RE = re.compile(r"(?<![0-9A-Za-z])[0-9A-Fa-f]{2}([:-])[0-9A-Fa-f]{2}(?:\1[0-9A-Fa-f]{2}){4,}(?![0-9A-Za-z])"
                     r"|(?<![0-9A-Za-z.])[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}(?!\.?[0-9A-Za-z])")
_COLONS_RE = re.compile(r"[0-9A-Fa-f:]+")
_V4_TAIL_RE = re.compile(r"(?:\.[0-9]{1,3}){3}(?![0-9])")
_IPV4_RE = re.compile(r"(?<![0-9])(?<![0-9]\.)[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?![0-9])")


class Cleaner:
    def __init__(self, home: Optional[str] = None, users: Iterable[Optional[str]] = (),
                 hosts: Iterable[Optional[str]] = (), networks: Iterable[Optional[str]] = (),
                 carriers: Iterable[Optional[str]] = ()) -> None:
        self._home = _home_pattern(home)
        self._people: Dict[str, str] = {}
        for names, word in ((users, "USER"), (hosts, "HOST")):
            for name in names:
                if name and len(name) >= 2 and name.lower() not in GENERIC_NAMES:
                    self._people.setdefault(_fold(name), word)
        self._people_re = _words(self._people)
        self._names: Dict[str, str] = {}
        self._learned = 0  # of _names, from texts
        self._numbers: Dict[str, Dict[str, int]] = {}
        self._held: List[str] = []
        for kind, names in (("CARRIER", carriers), ("NETWORK", networks)):
            for name in names:
                self._add_name(name, kind)

    def _add_name(self, name: Optional[str], kind: str) -> None:
        if name and name.strip() and name.lower() not in NO_VALUE:
            # As clean() reads it: a name must not match inside a placeholder.
            self._names.setdefault(_RESERVED_RE.sub("?", name), kind)

    def learn(self, text: str) -> None:
        """Notes the Wi-Fi names a text mentions. Call it for every text before the first clean()."""
        at = 0
        while self._learned < MAX_LEARNED:
            match = _SSID_RE.search(text, at)
            if not match:
                break
            start, end = _value(text, match.end(), ",;" if match[1] == ":" else None)
            at = max(end, match.end())
            if end - start <= MAX_LEARNED_LENGTH:
                known = len(self._names)
                self._add_name(text[start:end], "NETWORK")
                self._learned += len(self._names) - known

    def clean(self, text: str) -> str:
        """The text without personal details."""
        self._held = []
        hold = self._hold
        text = _RESERVED_RE.sub("?", text)
        text = _URL_RE.sub(self._url, text)
        text = _TOKEN_RE.sub(lambda m: hold("TOKEN"), text)
        text = self._jwt(text)
        text = _BEARER_RE.sub(lambda m: m[1] + hold("TOKEN"), text)
        text = self._values(text, _SECRET_RE, lambda value, m: hold("TOKEN"), _secret_stop)
        text = _EMAIL_RE.sub(lambda m: self._number("EMAIL", m[0].lower()), text)
        text = _SID_RE.sub(lambda m: self._number("SID", m[0].upper()), text)
        if self._home:
            text = self._home.sub(lambda m: hold("~"), text)
        text = _HOME_RE.sub(lambda m: m[1] + hold("USER"), text)
        text = _ENCODED_HOME_RE.sub(lambda m: m[1] + hold("USER"), text)
        text = _PROFILE_RE.sub(self._profile, text)
        text = _RUN_USER_RE.sub(lambda m: "/run/user/" + hold("UID"), text)
        # Known names first: one with a space or a quote goes on where the value after `ssid=` ends.
        names = _words([n for n in self._names if len(n) >= 2])
        if names:
            text = names.sub(lambda m: self._name(m[0]), text)
        text = self._values(text, _SSID_RE, self._ssid, lambda m: ",;" if m[1] == ":" else None)
        if self._people_re:
            out, at = [], 0
            for match in self._people_re.finditer(_fold(text)):
                out += [text[at:match.start()], hold(self._people[match[0]])]
                at = match.end()
            text = "".join([*out, text[at:]])
        text = _MAC_RE.sub(lambda m: self._number("MAC", re.sub("[:.-]", "", m[0]).lower()), text)
        text = self._ipv6(text)
        text = _IPV4_RE.sub(self._ipv4, text)
        return self._put_back(text)

    def file_name(self, name: str) -> str:
        """A file name without personal details that is still a file name."""
        return re.sub(r"[\\/:*?\"<>|]", "_", self.clean(name))

    def _hold(self, placeholder: str) -> str:
        self._held.append(placeholder)
        return _OPEN + "".join(chr(_DIGIT0 + int(d)) for d in str(len(self._held) - 1)) + _CLOSE

    def _put_back(self, text: str) -> str:
        return _HELD_RE.sub(lambda m: self._held[int("".join(chr(ord(c) - _DIGIT0 + 48) for c in m[1]))], text)

    def _number(self, kind: str, value: str) -> str:
        """`IPv4-2`: the number belongs to the value for the whole report."""
        known = self._numbers.setdefault(kind, {})
        return self._hold(f"{kind}-{known.setdefault(value, len(known) + 1)}")

    def _name(self, name: str) -> str:
        return self._number(self._names.get(name, "NETWORK"), name)

    def _ssid(self, value: str, match: "re.Match[str]") -> str:
        return value if _HELD_RE.fullmatch(value) else self._name(self._put_back(value))

    def _jwt(self, text: str) -> str:
        """`eyJ….eyJ….sig`. Every run of letters is read once, however many `eyJ` are in it."""
        out, at = [], 0
        for part in _JWT_PART_RE.finditer(text):
            if part.start() < at:
                continue
            start = _JWT_START_RE.search(text, part.start(), part.end())
            rest = _JWT_REST_RE.match(text, part.end()) if start else None
            if start and rest:
                out += [text[at:start.start()], self._hold("TOKEN")]
                at = rest.end()
        return "".join([*out, text[at:]])

    def _url(self, match: "re.Match[str]") -> str:
        rest = match[1]
        cut = min((i for i in (rest.find("?"), rest.find("#")) if i >= 0), default=-1)
        query = ""
        if cut >= 0:
            rest, query = rest[:cut], self._hold("?QUERY")
        host, slash, path = rest.partition("/")
        if "@" in host:
            host = self._hold("LOGIN@") + host.rpartition("@")[2]
        return "://" + host + slash + path + query

    def _profile(self, match: "re.Match[str]") -> str:
        """`C:\\Users\\NAME`. A name may have spaces; without a folder after it, it ends at punctuation."""
        name = match[2]
        rest = ""
        if match.string[match.end():match.end() + 1] not in ("\\", "/"):
            cut = min((i for i in (name.find(c, 1) for c in "',;()[]{}") if i > 0), default=len(name))
            name, rest = name[:cut], name[cut:]
        if name.strip().lower() in KEPT_PROFILES:
            return match[0]
        return match[1] + self._hold("USER") + rest

    def _values(self, text: str, key: "re.Pattern[str]", make: Callable[[str, "re.Match[str]"], str],
                stop: Callable[["re.Match[str]"], Optional[str]]) -> str:
        """Replaces the value after every `key=` or `"key": `."""
        out, at = [], 0
        while True:
            match = key.search(text, at)
            if not match:
                return "".join([*out, text[at:]])
            start, end = _value(text, match.end(), stop(match))
            out.append(text[at:start])
            value = text[start:end]
            out.append(make(value, match) if value and value.lower() not in NO_VALUE else value)
            at = max(end, match.end())

    def _ipv6(self, text: str) -> str:
        out, at = [], 0
        for match in _COLONS_RE.finditer(text):
            if match.start() < at or ":" not in match[0]:
                continue
            start, end = match.span()
            if start and text[start - 1].isalnum():  # "inet6:fe80::1", but not "core::fade"
                start = text.index(":", start)
                if text[start:start + 2] == "::":
                    continue
            if text[start:start + 1] == ":" and text[start:start + 2] != "::":
                start += 1
            tail = _V4_TAIL_RE.match(text, end)
            if tail and text[end - 1] != ":":
                end = tail.end()
            elif text[start:end].endswith(":") and not text[start:end].endswith("::"):
                end -= 1
            if text[end:end + 1].isalnum() or not _is_ipv6(text[start:end].partition(".")[0]):
                continue
            out += [text[at:start], self._number("IPv6", text[start:end].lower())]
            at = end
        return "".join([*out, text[at:]])

    def _ipv4(self, match: "re.Match[str]") -> str:
        if any(int(part) > 255 for part in match[0].split(".")):
            return match[0]
        return self._number("IPv4", match[0])


def _fold(name: str) -> str:
    """The same text for every spelling in capitals and small letters, such as ı and i or ς and σ.
    It is as long as `name`, so a place in one is the same place in the other."""
    if name.isascii():
        return name.lower()
    return "".join((up if len(up := c.upper()) == 1 else c).lower()[0] for c in name)


def _is_ipv6(text: str) -> bool:
    groups = text.split(":")
    if text.count("::") > 1 or ":::" in text or any(len(g) > 4 for g in groups):
        return False
    filled = sum(1 for g in groups if g)
    return 1 <= filled <= 7 if "::" in text else filled >= 4


def _secret_stop(match: "re.Match[str]") -> Optional[str]:
    return "" if match[1].lower() in ("authorization", "cookie") else None


def _value(text: str, at: int, stop: Optional[str]) -> Tuple[int, int]:
    """Where the value at `at` starts and ends. A quoted one ends at its quote. Any other ends at a
    character of `stop` or the end of the line, or without `stop` at a space or punctuation."""
    quote = at
    while text[quote:quote + 1] == "\\":
        quote += 1
    if text[quote:quote + 1] in ("\"", "'"):
        mark, escaped, start = text[quote], quote > at, quote + 1
        end = start
        while end < len(text) and text[end] not in "\r\n" and text[end] != mark:
            if text[end] == "\\":
                after = end
                while text[after:after + 1] == "\\":
                    after += 1
                if escaped and text[after:after + 1] == mark:
                    break
                end = after + (after - end) % 2
            else:
                end += 1
        return start, min(end, len(text))
    end = at
    ends = "\r\n\"'" + stop if stop is not None else "\"'<>,;&"
    while end < len(text) and text[end] not in ends and (stop is not None or not text[end].isspace()):
        end += 1
    return at, end


def _home_pattern(home: Optional[str]) -> "Optional[re.Pattern[str]]":
    home = (home or "").rstrip("\\/")
    if not home:
        return None
    if "\\" in home:
        parts = [re.escape(part) for part in re.split(r"[\\/]+", home)]
        return re.compile(r"(?:\\{1,4}|/)".join(parts) + r"(?![\w.-])", re.IGNORECASE)
    return re.compile(re.escape(home) + r"(?![\w.-])")


def _words(names: Iterable[str]) -> "Optional[re.Pattern[str]]":
    """Matches any of the names as a word of its own, the longest first."""
    parts = []
    for name in sorted(names, key=lambda n: (-len(n), n)):
        before = r"(?<![^\W_])" if name[0].isalnum() else ""
        after = r"(?![^\W_])" if name[-1].isalnum() else ""
        parts.append(before + re.escape(name) + after)
    return re.compile("|".join(parts)) if parts else None
