package droid

import (
	"context"
	"encoding/json"
	"fmt"
	"net"
	"net/netip"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// fakePlatform records what the engine asks of Android.
type fakePlatform struct {
	mu      sync.Mutex
	owners  map[string]int // "proto src dst" or "* dst" -> uid
	lookups int
	calls   []string // "apply [..]", "hold cellular true", "notify text"
}

func newFakePlatform() *fakePlatform { return &fakePlatform{owners: map[string]int{}} }

func (f *fakePlatform) OwnerUID(proto int, srcIP string, srcPort int, dstIP string, dstPort int) int {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.lookups++
	src := netip.AddrPortFrom(netip.MustParseAddr(srcIP), uint16(srcPort))
	if uid, ok := f.owners[fmt.Sprintf("%d %s", proto, src)]; ok {
		return uid
	}
	return -1
}

func (f *fakePlatform) own(proto int, src string, uid int) {
	f.mu.Lock()
	f.owners[fmt.Sprintf("%d %s", proto, src)] = uid
	f.mu.Unlock()
}

func (f *fakePlatform) ApplyRoutedApps(p string) { f.record("apply " + p) }
func (f *fakePlatform) HoldNetwork(t string, hold bool) {
	f.record(fmt.Sprintf("hold %s %v", t, hold))
}
func (f *fakePlatform) Notify(j string) {
	var n struct{ Text string }
	_ = json.Unmarshal([]byte(j), &n)
	f.record("notify " + n.Text)
}
func (f *fakePlatform) Log(level int, msg string) {}

func (f *fakePlatform) record(s string) {
	f.mu.Lock()
	f.calls = append(f.calls, s)
	f.mu.Unlock()
}

// take returns the calls recorded since the last take.
func (f *fakePlatform) take() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	out := f.calls
	f.calls = nil
	return out
}

func (f *fakePlatform) lookupCount() int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.lookups
}

// clock is a settable time source with a captured AfterFunc.
type clock struct {
	mu      sync.Mutex
	now     time.Time
	pending func()
	delay   time.Duration
}

func newClock() *clock { return &clock{now: time.Unix(1765000000, 0)} }

func (c *clock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *clock) advance(d time.Duration) {
	c.mu.Lock()
	c.now = c.now.Add(d)
	c.mu.Unlock()
}

func (c *clock) AfterFunc(d time.Duration, f func()) func() bool {
	c.mu.Lock()
	c.pending, c.delay = f, d
	c.mu.Unlock()
	return func() bool {
		c.mu.Lock()
		defer c.mu.Unlock()
		c.pending = nil
		return true
	}
}

// fire advances past the scheduled timer and runs it.
func (c *clock) fire(t *testing.T) {
	t.Helper()
	c.mu.Lock()
	f, d := c.pending, c.delay
	c.pending = nil
	c.mu.Unlock()
	if f == nil {
		t.Fatal("no watcher pass scheduled")
	}
	c.advance(d)
	f()
}

func (c *clock) scheduled() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.pending != nil
}

type testEnv struct {
	t    *testing.T
	dir  string
	plat *fakePlatform
	clk  *clock
	core *Core
	boot int64
	dns  *dnsNet
}

func newEnv(t *testing.T) *testEnv {
	t.Helper()
	e := &testEnv{t: t, dir: t.TempDir(), plat: newFakePlatform(), clk: newClock(), boot: 1764990000, dns: &dnsNet{}}
	e.open()
	return e
}

func (e *testEnv) open() {
	e.t.Helper()
	c, err := New(e.dir, e.plat, Options{
		Now:       e.clk.Now,
		AfterFunc: e.clk.AfterFunc,
		BootEpoch: func() int64 { return e.boot },
		Pin:       func(uint64, uintptr) error { return nil },
		Dialer:    e.dns,
	})
	if err != nil {
		e.t.Fatal(err)
	}
	e.core = c
}

// call runs an op and returns its result, failing on an error reply.
func (e *testEnv) call(op string, args any) any {
	e.t.Helper()
	ok, res, code := e.try(op, args)
	if !ok {
		e.t.Fatalf("%s failed: %s %v", op, code, res)
	}
	return res
}

// try runs an op: ok, result (or message), code.
func (e *testEnv) try(op string, args any) (bool, any, string) {
	e.t.Helper()
	req, _ := json.Marshal(map[string]any{"op": op, "args": args})
	var reply struct {
		OK     bool   `json:"ok"`
		Result any    `json:"result"`
		Error  string `json:"error"`
		Code   string `json:"code"`
	}
	if err := json.Unmarshal([]byte(e.core.Call(string(req))), &reply); err != nil {
		e.t.Fatal(err)
	}
	if !reply.OK {
		return false, reply.Error, reply.Code
	}
	return true, reply.Result, ""
}

func (e *testEnv) nets(list ...map[string]any) {
	e.t.Helper()
	b, _ := json.Marshal(list)
	if err := e.core.UpdateNetworks(string(b)); err != nil {
		e.t.Fatal(err)
	}
}

func wifi(iface, ssid string, handle uint64) map[string]any {
	return map[string]any{
		"id": iface, "handle": handle, "transport": "wifi", "iface": iface, "ssid": ssid, "carrier": nil,
		"title": ssid, "addrs": []string{"192.168.1.5/24", "2001:db8:1::5/64", "fe80::1/64"},
		"dns": []string{"192.168.1.1"}, "gateway": "192.168.1.1", "metered": false, "validated": true, "default": true,
	}
}

func cell(iface, carrier string, handle uint64) map[string]any {
	return map[string]any{
		"id": iface, "handle": fmt.Sprint(handle), "transport": "cellular", "iface": iface, "ssid": nil, "carrier": carrier,
		"title": carrier, "addrs": []string{"100.64.10.20/30"}, "dns": []string{"100.64.0.53", "100.64.0.54"},
		"gateway": "100.64.10.21", "metered": true, "validated": true, "default": false,
	}
}

// route routes app (uid) through iface with a batch op and checks it worked.
func (e *testEnv) route(iface, app string, uid int) {
	e.t.Helper()
	res := e.call("batch", map[string]any{"ops": []any{map[string]any{"op": "bind", "iface": iface, "app": app, "uid": uid, "name": strings.ToUpper(app[:1]) + app[1:]}}})
	items := res.([]any)
	if items[0].(map[string]any)["ok"] != true {
		e.t.Fatalf("route %s on %s: %v", app, iface, items[0])
	}
}

func (e *testEnv) savedRoute(iface, app string) *SavedRoute {
	e.core.mu.RLock()
	defer e.core.mu.RUnlock()
	if r := e.core.store.find(iface, app); r != nil {
		cp := *r
		return &cp
	}
	return nil
}

func (e *testEnv) notices() []string {
	e.core.mu.RLock()
	defer e.core.mu.RUnlock()
	var out []string
	for _, n := range e.core.store.Notices {
		out = append(out, n.Text)
	}
	return out
}

func eqList(t *testing.T, what string, got, want []string) {
	t.Helper()
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Fatalf("%s:\n got  %q\n want %q", what, got, want)
	}
}

// dnsNet is a network without a way out, so no test depends on the internet: only the DNS
// servers in answers reply, at once, and every other server fails at once.
type dnsNet struct{ answers []string }

func (d *dnsNet) DialTCP(context.Context, uint32, string, string) (net.Conn, error) {
	return nil, ErrNoNetwork
}

func (d *dnsNet) ListenUDP(context.Context, uint32, string) (net.PacketConn, error) {
	return &dnsNetConn{answers: d.answers}, nil
}

type dnsNetConn struct {
	net.PacketConn // nil: a test that needs more than a probe must bring its own dialer
	answers        []string
	reply          []byte
}

func (c *dnsNetConn) Close() error                { return nil }
func (c *dnsNetConn) SetDeadline(time.Time) error { return nil }

func (c *dnsNetConn) WriteTo(b []byte, to net.Addr) (int, error) {
	if !slices.Contains(c.answers, to.(*net.UDPAddr).IP.String()) {
		return 0, ErrNoNetwork
	}
	c.reply = append([]byte(nil), b...)
	c.reply[2] |= 0x80 // the question back, marked as an answer
	return len(b), nil
}

func (c *dnsNetConn) ReadFrom(b []byte) (int, net.Addr, error) { return copy(b, c.reply), nil, nil }

// loopDialer sends every flow to a local server instead of the real destination and records
// which network (dialer index) each socket was opened on.
type loopDialer struct {
	mu      sync.Mutex
	indexes []uint32
}

func (d *loopDialer) note(i uint32) {
	d.mu.Lock()
	d.indexes = append(d.indexes, i)
	d.mu.Unlock()
}

func (d *loopDialer) opened() []uint32 {
	d.mu.Lock()
	defer d.mu.Unlock()
	return append([]uint32(nil), d.indexes...)
}

func (d *loopDialer) DialTCP(ctx context.Context, i uint32, network, addr string) (net.Conn, error) {
	d.note(i)
	_, port, _ := net.SplitHostPort(addr)
	return (&net.Dialer{}).DialContext(ctx, "tcp4", net.JoinHostPort("127.0.0.1", port))
}

func (d *loopDialer) ListenUDP(ctx context.Context, i uint32, network string) (net.PacketConn, error) {
	d.note(i)
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	return loopPC{pc}, nil
}

type loopPC struct{ net.PacketConn }

func (p loopPC) WriteTo(b []byte, addr net.Addr) (int, error) {
	u := *addr.(*net.UDPAddr)
	u.IP = net.IPv4(127, 0, 0, 1)
	return p.PacketConn.WriteTo(b, &u)
}
