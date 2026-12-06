#!/bin/bash
# Saved routes, Remove route / Undo, auto-restore and route_on_start, end to end with real root, namespaces,
# cgroups and nftables, inside a throw-away container. It never touches the host's network: every interface
# lives in the container's own network namespace.
#
#   docker run --rm --privileged --cgroupns=host --cpus 4 --memory 4g \
#       -v "$PWD:/src:ro" ubuntu:22.04 bash /src/tests/e2e/restore-e2e.sh
#
# --cgroupns=host is needed because the nftables rule that marks a moved app's packets counts cgroup levels
# from the real root. The test creates and removes cgroup directories (user.slice/user-4242.slice/... and
# intermux/) in that tree; nothing else on the host is touched.
set -eu
export DEBIAN_FRONTEND=noninteractive
UIDN=4242
SLICE=/sys/fs/cgroup/user.slice/user-$UIDN.slice
HAD_USER_SLICE=0; [ -d /sys/fs/cgroup/user.slice ] && HAD_USER_SLICE=1

apt-get update -qq >/dev/null
apt-get install -y -qq iproute2 iptables nftables procps python3 curl sudo util-linux >/dev/null 2>&1 \
  || { echo "FAIL could not install the test tools"; exit 1; }

cleanup() {
  [ -n "${WATCH_PID:-}" ] && kill "$WATCH_PID" 2>/dev/null || true
  [ -n "${SERVER_PID:-}" ] && kill "$SERVER_PID" 2>/dev/null || true
  pkill -f 'probe-app|probe-two' 2>/dev/null || true
  sleep 0.5
  rmdir /sys/fs/cgroup/intermux/* /sys/fs/cgroup/intermux 2>/dev/null || true
  rmdir "$SLICE"/session-1.scope "$SLICE" 2>/dev/null || true
  [ "$HAD_USER_SLICE" = 0 ] && rmdir /sys/fs/cgroup/user.slice 2>/dev/null || true
}
trap cleanup EXIT

useradd -m -u $UIDN tester
echo "tester ALL=(root) NOPASSWD: ALL" > /etc/sudoers.d/tester; chmod 440 /etc/sudoers.d/tester
# pkexec stand-in: the bridge asks for it, root runs the helper for uid 4242.
cat > /usr/local/bin/pkexec <<SH
#!/bin/sh
exec sudo -n env PKEXEC_UID=$UIDN "\$@"
SH
chmod 755 /usr/local/bin/pkexec
mkdir -p "$SLICE/session-1.scope"

# --- the network: a "world" namespace that answers with the address it saw the client at ----------------------
ip netns add world
ip -n world link set lo up
ip -n world addr add 10.99.0.1/32 dev lo
for pair in "up0 w0 10.77" "up1 w1 10.78" "def0 d0 10.88"; do
  set -- $pair
  ip link add "$1" type veth peer name "$2" netns world
  ip addr add "$3.0.2/24" dev "$1"; ip link set "$1" up
  ip -n world addr add "$3.0.1/24" dev "$2"; ip -n world link set "$2" up
done
ip route del default 2>/dev/null || true       # the container's own way out: only the test network is left
ip route add default via 10.88.0.1 dev def0 metric 100
ip route add default via 10.77.0.1 dev up0 metric 600
ip route add default via 10.78.0.1 dev up1 metric 700
sysctl -qw net.ipv4.ip_forward=1 >/dev/null
cat > /tmp/server.py <<'PY'
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = self.client_address[0].encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("10.99.0.1", 8080), H).serve_forever()
PY
ip netns exec world python3 /tmp/server.py & SERVER_PID=$!
sleep 1
[ "$(curl -s --max-time 3 http://10.99.0.1:8080/)" = "10.88.0.2" ] && echo "OK   test network: the default network reaches the server" \
  || { echo "FAIL test network does not work"; exit 1; }

# --- the apps: a client that asks the server which address it came from, four times a second -------------------
cat > /usr/local/bin/probe-app <<'PY'
#!/usr/bin/python3
import os, sys, time, urllib.request
log = open("/tmp/" + os.path.basename(sys.argv[0]) + ".log", "a", buffering=1)
while True:
    now = time.time()
    try:
        seen = urllib.request.urlopen("http://10.99.0.1:8080/", timeout=1).read().decode()
    except Exception:
        seen = "ERR"
    log.write("%.3f %d %s\n" % (now, os.getpid(), seen))
    time.sleep(0.25)
PY
cp /usr/local/bin/probe-app /usr/local/bin/probe-two
chmod 755 /usr/local/bin/probe-app /usr/local/bin/probe-two
for f in probe-app probe-two; do : > /tmp/$f.log; chmod 666 /tmp/$f.log; done

# --- the root watcher, as the systemd unit runs it -------------------------------------------------------------
PYTHONPATH=/src PYTHONDONTWRITEBYTECODE=1 python3 -m intermux watch > /tmp/watch.log 2>&1 & WATCH_PID=$!
sleep 1

set +e
PYTHONPATH=/src PYTHONDONTWRITEBYTECODE=1 python3 /src/tests/e2e/restore_e2e.py
RC=$?
if [ $RC -ne 0 ]; then echo "--- watcher log (tail)"; tail -40 /tmp/watch.log; fi
exit $RC
