package droid

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"strings"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

const (
	appUID   = 10100
	otherUID = 10200
)

func ap(s string) netip.AddrPort { return netip.MustParseAddrPort(s) }

// routedEnv: Wi-Fi "mist" (wlan0, default, IPv6) and mobile data "Jio" (rmnet0, IPv4 only);
// the app is routed to mobile data.
func routedEnv(t *testing.T) *testEnv {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.plat.own(6, "10.111.0.2:40000", appUID)
	e.plat.own(17, "10.111.0.2:40001", appUID)
	e.plat.own(6, "[fd00:696d::2]:40002", appUID)
	e.plat.own(6, "10.111.0.2:40003", otherUID)
	return e
}

func TestResolveRoutesTheAppsUIDOutItsNetwork(t *testing.T) {
	e := routedEnv(t)
	d, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("1.1.1.1:443"))
	if err != nil {
		t.Fatal(err)
	}
	cellNet, _ := findNetwork(e.core.nets, "rmnet0")
	if d.IfaceName != "rmnet0" || d.IfIndex != cellNet.index || !d.IsBound || d.PID != appUID || d.BindingID != "app" || d.IsDNS {
		t.Fatalf("decision %+v", d)
	}
	if h, ok := e.core.reg.handle(d.IfIndex); !ok || h != 200 {
		t.Fatalf("index %d maps to handle %d", d.IfIndex, h)
	}
	if d.HasGlobalV6 {
		t.Fatal("mobile data has no global IPv6")
	}
	// The owner is cached per 5-tuple.
	before := e.plat.lookupCount()
	if _, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("1.1.1.1:443")); err != nil {
		t.Fatal(err)
	}
	if e.plat.lookupCount() != before {
		t.Fatal("second lookup of the same flow crossed into the platform")
	}
	if _, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("1.0.0.1:443")); err != nil {
		t.Fatal(err)
	}
	if e.plat.lookupCount() != before+1 {
		t.Fatal("a new flow must be looked up")
	}
}

func TestUIDCacheExpiresAndStaysBounded(t *testing.T) {
	c := newUIDCache(time.Second, 4)
	now := time.Unix(100, 0)
	k := func(p uint16) uidKey {
		return uidKey{6, ap("10.0.0.1:1"), netip.AddrPortFrom(netip.MustParseAddr("1.1.1.1"), p)}
	}
	c.put(k(1), 7, now)
	if uid, ok := c.get(k(1), now.Add(500*time.Millisecond)); !ok || uid != 7 {
		t.Fatal("fresh entry missing")
	}
	if _, ok := c.get(k(1), now.Add(2*time.Second)); ok {
		t.Fatal("expired entry returned")
	}
	for p := uint16(2); p < 20; p++ {
		c.put(k(p), int(p), now)
	}
	if c.len() > 4 {
		t.Fatalf("cache grew to %d", c.len())
	}
}

func TestLANDestinationsLeaveThroughTheirOwnNetwork(t *testing.T) {
	e := routedEnv(t)
	// A printer on the Wi-Fi LAN while the app is routed to mobile data.
	d, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("192.168.1.20:631"))
	if err != nil {
		t.Fatal(err)
	}
	if d.IfaceName != "wlan0" || !d.IsBound || d.BindingID != "app" {
		t.Fatalf("LAN flow went to %s", d.IfaceName)
	}
	// The route network's own subnet stays on it.
	d, _ = e.core.Resolve(6, ap("10.111.0.2:40000"), ap("100.64.10.22:80"))
	if d.IfaceName != "rmnet0" {
		t.Fatalf("own-subnet flow went to %s", d.IfaceName)
	}

	// chooseEgress prefers the longest prefix.
	list, _ := ParseNetworks(`[{"iface":"a","handle":1,"transport":"wifi","addrs":["10.0.0.2/8"]},
		{"iface":"b","handle":2,"transport":"ethernet","addrs":["10.1.2.3/24"]},
		{"iface":"c","handle":3,"transport":"cellular","addrs":["100.70.0.1/32"]}]`)
	route := list[2]
	if n, lan := chooseEgress(route, list, netip.MustParseAddr("10.1.2.9")); n.Iface != "b" || !lan {
		t.Fatalf("10.1.2.9 -> %s", n.Iface)
	}
	if n, _ := chooseEgress(route, list, netip.MustParseAddr("10.9.9.9")); n.Iface != "a" {
		t.Fatalf("10.9.9.9 -> %s", n.Iface)
	}
	if n, lan := chooseEgress(route, list, netip.MustParseAddr("8.8.8.8")); n.Iface != "c" || lan {
		t.Fatalf("8.8.8.8 -> %s", n.Iface)
	}
}

func TestMulticastAndBroadcastAreDropped(t *testing.T) {
	e := routedEnv(t)
	for _, dst := range []string{"224.0.0.251:5353", "255.255.255.255:67", "192.168.1.255:137", "[ff02::fb]:5353"} {
		if _, err := e.core.Resolve(17, ap("10.111.0.2:40001"), ap(dst)); !errors.Is(err, ErrNotUnicast) {
			t.Fatalf("%s: %v", dst, err)
		}
	}
	if e.core.stats.droppedMulticast.Load() != 4 {
		t.Fatal("drops not counted")
	}
}

func TestIPv6IsRefusedWithoutGlobalIPv6(t *testing.T) {
	e := routedEnv(t)
	d, err := e.core.Resolve(6, ap("[fd00:696d::2]:40002"), ap("[2606:4700::1111]:443"))
	if err != nil {
		t.Fatal(err)
	}
	if d.HasGlobalV6 {
		t.Fatal("IPv6 must be refused on mobile data without global IPv6")
	}
	// On the Wi-Fi, which has global IPv6, it is allowed.
	e.call("move_app", map[string]any{"iface": "rmnet0", "app": "app", "to": "wlan0", "running_policy": "adopt"})
	d, err = e.core.Resolve(6, ap("[fd00:696d::2]:40002"), ap("[2606:4700::1111]:443"))
	if err != nil || !d.HasGlobalV6 || d.IfaceName != "wlan0" {
		t.Fatalf("after move: %+v %v", d, err)
	}
}

func TestUnknownAndUnroutedOwnersAreRefusedAndCounted(t *testing.T) {
	e := routedEnv(t)
	if _, err := e.core.Resolve(6, ap("10.111.0.2:49999"), ap("1.1.1.1:443")); !errors.Is(err, ErrUnattributed) {
		t.Fatalf("unknown owner: %v", err)
	}
	if _, err := e.core.Resolve(6, ap("10.111.0.2:40003"), ap("1.1.1.1:443")); !errors.Is(err, ErrUnrouted) {
		t.Fatalf("UID without route: %v", err)
	}
	if _, err := e.core.Resolve(132, ap("10.111.0.2:0"), ap("1.1.1.1:0")); !errors.Is(err, ErrUnsupported) {
		t.Fatalf("SCTP: %v", err)
	}
	st := e.core.statsJSON()
	if st["unattributed"] != uint64(1) || st["unrouted"] != uint64(1) || st["unsupported"] != uint64(1) {
		t.Fatalf("stats %v", st)
	}
}

func TestWaitingOrGoneNetworkBlocksFlows(t *testing.T) {
	e := routedEnv(t)
	e.nets(wifi("wlan0", "mist", 100)) // mobile data gone, still in its grace time
	if _, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("1.1.1.1:443")); !errors.Is(err, ErrBlocked) {
		t.Fatalf("gone network: %v", err)
	}
	e.clk.fire(t)
	if r := e.savedRoute("rmnet0", "app"); !r.Waiting {
		t.Fatal("route should wait")
	}
	if _, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("8.8.8.8:443")); !errors.Is(err, ErrBlocked) {
		t.Fatalf("waiting route: %v", err)
	}
	// Same interface but another carrier: still blocked (never sent another way).
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Airtel", 201))
	if _, err := e.core.Resolve(6, ap("10.111.0.2:40000"), ap("8.8.4.4:443")); !errors.Is(err, ErrBlocked) {
		t.Fatalf("other carrier: %v", err)
	}
}

func TestDNSPerAppAndFallback(t *testing.T) {
	e := routedEnv(t)
	if e.core.dnsAttribution() != nil {
		t.Fatal("no DNS seen yet")
	}
	d, err := e.core.Resolve(17, ap("10.111.0.2:40001"), ap("10.111.0.1:53"))
	if err != nil {
		t.Fatal(err)
	}
	if !d.IsDNS || d.IfaceName != "rmnet0" || strings.Join(d.DNSServers, ",") != "100.64.0.53,100.64.0.54,1.1.1.1,9.9.9.9" {
		t.Fatalf("per-app DNS %+v", d)
	}
	if e.core.dnsAttribution() != DNSPerApp {
		t.Fatal("attribution should be per_app")
	}

	// The resolver asks for the app (owner unknown): all routes share mobile data, so it goes there.
	d, err = e.core.Resolve(17, ap("10.111.0.2:50000"), ap("10.111.0.1:53"))
	if err != nil || !d.IsDNS || d.IfaceName != "rmnet0" || d.IsBound {
		t.Fatalf("fallback through the shared route network: %+v %v", d, err)
	}
	if e.core.dnsAttribution() != DNSFallback {
		t.Fatal("attribution should be fallback")
	}
	// A lane DNS setting applies to the fallback through that lane.
	e.call("set_dns", map[string]any{"iface": "rmnet0", "dns": []string{"9.9.9.9"}})
	d, _ = e.core.Resolve(17, ap("10.111.0.2:50001"), ap("10.111.0.1:53"))
	if strings.Join(d.DNSServers, ",") != "9.9.9.9" {
		t.Fatalf("lane DNS not used: %v", d.DNSServers)
	}

	// Routes on two networks: the default network's own resolvers.
	e.route("wlan0", "other", otherUID)
	d, err = e.core.Resolve(17, ap("10.111.0.2:50002"), ap("10.111.0.1:53"))
	if err != nil || d.IfaceName != "wlan0" || d.DNSServers[0] != "192.168.1.1" {
		t.Fatalf("fallback through the default network: %+v %v", d, err)
	}
	// Private DNS (TCP 853) of the resolver takes the same way, to its own server.
	d, err = e.core.Resolve(6, ap("10.111.0.2:50003"), ap("1.1.1.1:853"))
	if err != nil || d.IsDNS || d.IfaceName != "wlan0" {
		t.Fatalf("DoT fallback: %+v %v", d, err)
	}
	st := e.core.statsJSON()
	if st["dns_per_app"] != uint64(1) || st["dns_fallback"] != uint64(4) {
		t.Fatalf("stats %v", st)
	}
}

func TestDialerPinsEverySocketAndFailsClosed(t *testing.T) {
	reg := newNetRegistry()
	list, _ := ParseNetworks(`[{"iface":"wlan0","handle":"42","transport":"wifi","addrs":["127.0.0.1/8"]}]`)
	stored := reg.set(list)
	var pinned []uint64
	d := &netDialer{reg: reg, timeout: 2 * time.Second, pin: func(h uint64, fd uintptr) error {
		pinned = append(pinned, h)
		return nil
	}}

	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		if c, err := ln.Accept(); err == nil {
			c.Close()
		}
	}()
	conn, err := d.DialTCP(context.Background(), stored[0].index, "tcp4", ln.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	conn.Close()
	pc, err := d.ListenUDP(context.Background(), stored[0].index, "udp4")
	if err != nil {
		t.Fatal(err)
	}
	if la := pc.LocalAddr().(*net.UDPAddr); !la.IP.IsUnspecified() {
		t.Fatalf("UDP source should be unspecified, got %v", la)
	}
	pc.Close()
	if len(pinned) != 2 || pinned[0] != 42 || pinned[1] != 42 {
		t.Fatalf("pins %v", pinned)
	}

	// Unknown index (a network that left): no socket at all.
	if _, err := d.DialTCP(context.Background(), 99, "tcp4", ln.Addr().String()); !errors.Is(err, ErrNoNetwork) {
		t.Fatalf("unknown network: %v", err)
	}
	reg.set(nil)
	if _, err := d.ListenUDP(context.Background(), stored[0].index, "udp4"); !errors.Is(err, ErrNoNetwork) {
		t.Fatalf("gone network: %v", err)
	}
	// A failed pin fails the dial; there is no fallback to the default network.
	reg.set(list)
	d.pin = func(uint64, uintptr) error { return errors.New("EPERM") }
	if _, err := d.DialTCP(context.Background(), stored[0].index, "tcp4", ln.Addr().String()); err == nil {
		t.Fatal("dial succeeded without a pin")
	}
	// The same handle keeps its index across updates.
	again := reg.set(list)
	if again[0].index != stored[0].index {
		t.Fatal("index changed for the same handle")
	}
}

func TestVersionMatchesTheWindowsEngine(t *testing.T) {
	if Version != engine.Version {
		t.Fatalf("droid %s, engine %s", Version, engine.Version)
	}
}

// Android does not say which app sent a ping, so it leaves only when every routed app would send
// it through the same network.
func TestPingLeavesOnlyWhenItsNetworkIsCertain(t *testing.T) {
	e := routedEnv(t) // app -> rmnet0
	v4, v6 := ap("1.1.1.1:0"), ap("[2606:4700::1111]:0")
	src4, src6 := ap("10.111.0.2:0"), ap("[fd00:696d::2]:0")

	d, err := e.core.Resolve(1, src4, v4)
	if err != nil || d.IfaceName != "rmnet0" || d.PID != appUID || d.BindingID != "app" {
		t.Fatalf("one app: %+v %v", d, err)
	}
	if d, err = e.core.Resolve(58, src6, v6); err != nil || d.HasGlobalV6 {
		t.Fatalf("IPv6 on mobile data without it: %+v %v", d, err)
	}
	if _, err = e.core.Resolve(1, src4, ap("224.0.0.1:0")); !errors.Is(err, ErrNotUnicast) {
		t.Fatalf("multicast: %v", err)
	}
	if n := e.plat.lookupCount(); n != 0 {
		t.Fatalf("asked Android for the owner of a ping %d times", n)
	}

	// Two apps on two networks: it could be either one's.
	e.route("wlan0", "other", otherUID)
	if _, err = e.core.Resolve(1, src4, v4); !errors.Is(err, ErrUnattributed) {
		t.Fatalf("two networks: %v", err)
	}
	// A host on the Wi-Fi's own subnet is reached through the Wi-Fi from both routes.
	if d, err = e.core.Resolve(1, src4, ap("192.168.1.20:0")); err != nil || d.IfaceName != "wlan0" {
		t.Fatalf("LAN host: %+v %v", d, err)
	}

	// Both on the Wi-Fi.
	e.call("move_app", map[string]any{"iface": "rmnet0", "app": "app", "to": "wlan0"})
	if d, err = e.core.Resolve(1, src4, v4); err != nil || d.IfaceName != "wlan0" {
		t.Fatalf("shared network: %+v %v", d, err)
	}
	if d, err = e.core.Resolve(58, src6, v6); err != nil || d.IfaceName != "wlan0" || !d.HasGlobalV6 {
		t.Fatalf("shared network, IPv6: %+v %v", d, err)
	}

	// One of them waits: the ping could be its, so nothing leaves.
	e.call("move_app", map[string]any{"iface": "wlan0", "app": "other", "to": "rmnet0"})
	e.nets(wifi("wlan0", "mist", 100))
	if _, err = e.core.Resolve(1, src4, v4); !errors.Is(err, ErrBlocked) {
		t.Fatalf("one network gone: %v", err)
	}
	e.clk.fire(t)
	if r := e.savedRoute("rmnet0", "other"); r == nil || !r.Waiting {
		t.Fatal("route should wait")
	}
	if _, err = e.core.Resolve(1, src4, v4); !errors.Is(err, ErrBlocked) {
		t.Fatalf("one route waits: %v", err)
	}

	// No routes: nothing may leave.
	e.call("reset", nil)
	if _, err = e.core.Resolve(1, src4, v4); !errors.Is(err, ErrUnattributed) {
		t.Fatalf("no routes: %v", err)
	}
}
