//go:build linux

package droid

import (
	"context"
	"errors"
	"net/netip"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/sys/unix"
	"gvisor.dev/gvisor/pkg/tcpip/header"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

// needPing skips a test on a host that does not allow unprivileged ICMP sockets
// (net.ipv4.ping_group_range) or has no loopback address of that family.
func needPing(t *testing.T, to unix.Sockaddr, domain, proto int) {
	t.Helper()
	fd, err := unix.Socket(domain, unix.SOCK_DGRAM|unix.SOCK_CLOEXEC, proto)
	if err != nil {
		t.Skipf("no unprivileged ICMP sockets here: %v", err)
	}
	defer unix.Close(fd)
	if err := unix.Connect(fd, to); err != nil {
		t.Skipf("no loopback route: %v", err)
	}
}

// pinLog records the handles sockets were pinned to, and can refuse.
type pinLog struct {
	mu      sync.Mutex
	handles []uint64
	fail    error
}

func (p *pinLog) pin(h uint64, fd uintptr) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.handles = append(p.handles, h)
	return p.fail
}

func (p *pinLog) take() []uint64 {
	p.mu.Lock()
	defer p.mu.Unlock()
	out := p.handles
	p.handles = nil
	return out
}

func echoDialer(p *pinLog) (*netDialer, nics.PinnedTarget) {
	reg := newNetRegistry()
	list := reg.set([]Network{{Iface: "wlan0", Transport: TransportWiFi, Handle: 100}})
	return &netDialer{reg: reg, pin: p.pin, timeout: time.Second}, nics.PinnedTarget{IfIndex: list[0].index}
}

func TestEchoTargetPingsOnThePinnedNetwork(t *testing.T) {
	needPing(t, &unix.SockaddrInet4{Addr: [4]byte{127, 0, 0, 1}}, unix.AF_INET, unix.IPPROTO_ICMP)
	p := &pinLog{}
	d, target := echoDialer(p)
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()

	big := strings.Repeat("x", 4000)
	for _, payload := range []string{"hello", "", big} {
		ttl, reply, ok := d.EchoTarget(ctx, target, netip.MustParseAddr("127.0.0.1"), 33, []byte(payload))
		if !ok || string(reply) != payload || ttl == 0 {
			t.Fatalf("%d bytes: ok %v ttl %d reply %d bytes", len(payload), ok, ttl, len(reply))
		}
	}
	if got := p.take(); len(got) != 3 || got[0] != 100 {
		t.Fatalf("pinned to %v, want handle 100 for each ping", got)
	}

	// A network that is gone, or a pin Android refuses, sends nothing.
	if _, _, ok := d.EchoTarget(ctx, nics.PinnedTarget{IfIndex: 999}, netip.MustParseAddr("127.0.0.1"), 64, nil); ok || len(p.take()) != 0 {
		t.Fatal("a ping left for a network that is not present")
	}
	p.fail = errors.New("refused")
	if _, _, ok := d.EchoTarget(ctx, target, netip.MustParseAddr("127.0.0.1"), 64, nil); ok {
		t.Fatal("a ping left on a socket that could not be pinned")
	}
}

func TestEchoTargetIPv6(t *testing.T) {
	lo := netip.MustParseAddr("::1")
	needPing(t, &unix.SockaddrInet6{Addr: lo.As16()}, unix.AF_INET6, unix.IPPROTO_ICMPV6)
	p := &pinLog{}
	d, target := echoDialer(p)
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	ttl, reply, ok := d.EchoTarget(ctx, target, lo, 64, []byte("hello6"))
	if !ok || string(reply) != "hello6" || ttl == 0 {
		t.Fatalf("ok %v ttl %d reply %q", ok, ttl, reply)
	}
	if got := p.take(); len(got) != 1 || got[0] != 100 {
		t.Fatalf("pinned to %v", got)
	}
}

func TestEchoTargetStopsWithItsContext(t *testing.T) {
	needPing(t, &unix.SockaddrInet4{Addr: [4]byte{127, 0, 0, 1}}, unix.AF_INET, unix.IPPROTO_ICMP)
	d, target := echoDialer(&pinLog{})
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, _, ok := d.EchoTarget(ctx, target, netip.MustParseAddr("127.0.0.1"), 64, nil); ok {
		t.Fatal("a ping left after its context ended")
	}
}

func TestReplyTTLFromControlMessage(t *testing.T) {
	if got := replyTTL(nil); got != defaultReplyTTL {
		t.Fatalf("no control message: %d", got)
	}
	if got := replyTTL([]byte{1, 2, 3}); got != defaultReplyTTL {
		t.Fatalf("garbage: %d", got)
	}
}

// echoLoop is loopDialer that answers pings and records the network each one left on.
type echoLoop struct {
	loopDialer
	mu    sync.Mutex
	pings []uint32
}

func (d *echoLoop) EchoTarget(ctx context.Context, target nics.PinnedTarget, dst netip.Addr, ttl uint8, payload []byte) (uint8, []byte, bool) {
	d.mu.Lock()
	d.pings = append(d.pings, target.IfIndex)
	d.mu.Unlock()
	return 60, payload, true
}

func (d *echoLoop) take() []uint32 {
	d.mu.Lock()
	defer d.mu.Unlock()
	out := d.pings
	d.pings = nil
	return out
}

// ping writes an echo request into the tun and reports whether a reply came back.
func ping(t *testing.T, peer *os.File, dst string, seq uint16, limit time.Duration) bool {
	t.Helper()
	src := netip.MustParseAddr("10.111.0.2")
	pkt, err := netstack.BuildICMPv4EchoReply(src, netip.MustParseAddr(dst), 64, 5, seq, []byte("ping"))
	if err != nil {
		t.Fatal(err)
	}
	ic := header.ICMPv4(pkt[header.IPv4MinimumSize:])
	ic.SetType(header.ICMPv4Echo)
	ic.SetChecksum(0)
	ic.SetChecksum(header.ICMPv4Checksum(ic, 0))
	if _, err := peer.Write(pkt); err != nil {
		t.Fatal(err)
	}
	_ = peer.SetReadDeadline(time.Now().Add(limit))
	buf := make([]byte, 4096)
	for {
		n, err := peer.Read(buf)
		if err != nil {
			return false
		}
		ip := header.IPv4(buf[:n])
		if buf[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			continue
		}
		r := header.ICMPv4(ip.Payload())
		if r.Type() == header.ICMPv4EchoReply && r.Ident() == 5 && r.Sequence() == seq && ip.TTL() == 60 {
			return true
		}
		t.Fatalf("unexpected ICMP type %d code %d seq %d", r.Type(), r.Code(), r.Sequence())
	}
}

func TestPingFollowsTheRouteAndAWaitingRouteGetsNone(t *testing.T) {
	e := &testEnv{t: t, dir: t.TempDir(), plat: newFakePlatform(), clk: newClock(), boot: 1}
	dialer := &echoLoop{}
	c, err := New(e.dir, e.plat, Options{Now: e.clk.Now, BootEpoch: func() int64 { return 1 }, Dialer: dialer,
		AfterFunc: e.clk.AfterFunc})
	if err != nil {
		t.Fatal(err)
	}
	e.core = c
	defer c.Shutdown()
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	wlan, _ := findNetwork(c.nets, "wlan0")
	rmnet, _ := findNetwork(c.nets, "rmnet0")
	fd, peer := pair(t)
	if err := c.AttachTun(fd, 1500); err != nil {
		t.Fatal(err)
	}
	left := func(want ...uint32) {
		t.Helper()
		got := dialer.take()
		if len(got) != len(want) || (len(got) == 1 && got[0] != want[0]) {
			t.Fatalf("pings left on %v, want %v", got, want)
		}
	}

	if !ping(t, peer, "203.0.113.9", 1, 2*time.Second) {
		t.Fatal("no reply on mobile data")
	}
	left(rmnet.index)
	e.call("move_app", map[string]any{"iface": "rmnet0", "app": "app", "to": "wlan0"})
	if !ping(t, peer, "203.0.113.9", 2, 2*time.Second) {
		t.Fatal("no reply on Wi-Fi")
	}
	left(wlan.index)

	// The Wi-Fi goes away: no reply and no ping on mobile data, in the grace time and while waiting.
	e.nets(cell("rmnet0", "Jio", 200))
	if ping(t, peer, "203.0.113.9", 3, 200*time.Millisecond) {
		t.Fatal("reply while the network is gone")
	}
	e.clk.fire(t)
	if r := e.savedRoute("wlan0", "app"); r == nil || !r.Waiting {
		t.Fatal("route should wait")
	}
	if ping(t, peer, "203.0.113.9", 4, 200*time.Millisecond) {
		t.Fatal("reply while the route waits")
	}
	left()
}
