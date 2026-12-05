package nics

import (
	"net/netip"
	"testing"
)

func TestSelectDefaultRouteAdapterFromFakeForwardTable(t *testing.T) {
	ifaces := []InterfaceMeta{
		{IfIndex: 1, LUID: 101, Name: "Loopback", Up: true, IfaceMetricV4: 5, Exclude: true},
		{IfIndex: 2, LUID: 102, Name: "InterMux", Up: true, IfaceMetricV4: 5, Exclude: true},
		{IfIndex: 10, LUID: 110, Name: "Ethernet", Up: false, IfaceMetricV4: 5},
		{IfIndex: 20, LUID: 120, Name: "Wi-Fi", Up: true, IfaceMetricV4: 35, IfaceMetricV6: 40},
		{IfIndex: 30, LUID: 130, Name: "WireGuard VPN", Up: true, IfaceMetricV4: 5, IfaceMetricV6: 5},
		{IfIndex: 40, LUID: 140, Name: "USB Tether", Up: true, IfaceMetricV4: 15},
	}

	routes := []ForwardRoute{
		// Excluded InterMux interface must never be picked even at metric 0.
		{IfIndex: 2, LUID: 102, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 0},
		// Down interface must be ignored even at lowest metric.
		{IfIndex: 10, LUID: 110, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 0},
		// Non-default prefix ignored.
		{IfIndex: 40, LUID: 140, Prefix: netip.MustParsePrefix("10.0.0.0/8"), RouteMetric: 0},
		// Wi-Fi: route 10 + iface 35 = 45.
		{IfIndex: 20, LUID: 120, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 10},
		// VPN: route 20 + iface 5 = 25 (must win regardless of KindVPN!).
		{IfIndex: 30, LUID: 130, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 20},
		// USB Tether: route 15 + iface 15 = 30.
		{IfIndex: 40, LUID: 140, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 15},
		// IPv6 default route on Wi-Fi: route 5 + iface 40 = 45.
		{IfIndex: 20, LUID: 120, Prefix: netip.MustParsePrefix("::/0"), RouteMetric: 5},
	}

	best4, metric4, ok := SelectDefaultRouteAdapter(routes, ifaces, 4)
	if !ok {
		t.Fatal("expected IPv4 default route adapter")
	}
	if best4.Name != "WireGuard VPN" || best4.IfIndex != 30 || metric4 != 25 {
		t.Fatalf("unexpected v4 winner: %+v metric=%d", best4, metric4)
	}

	best6, metric6, ok := SelectDefaultRouteAdapter(routes, ifaces, 6)
	if !ok {
		t.Fatal("expected IPv6 default route adapter")
	}
	if best6.Name != "Wi-Fi" || best6.IfIndex != 20 || metric6 != 45 {
		t.Fatalf("unexpected v6 winner: %+v metric=%d", best6, metric6)
	}

	if !HasDefaultRoute(routes, 130, 30, 4) {
		t.Fatal("expected HasDefaultRoute true for LUID 130")
	}
	if !HasDefaultRoute(routes, 0, 30, 4) {
		t.Fatal("expected HasDefaultRoute true via IfIndex fallback")
	}
	if HasDefaultRoute(routes, 140, 40, 6) {
		t.Fatal("expected HasDefaultRoute false for LUID 140 IPv6")
	}

	// Verify metric tie-breaking chooses lowest IfIndex deterministically.
	tiedRoutes := []ForwardRoute{
		{IfIndex: 40, LUID: 140, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 10}, // 10+15=25
		{IfIndex: 30, LUID: 130, Prefix: netip.MustParsePrefix("0.0.0.0/0"), RouteMetric: 20}, // 20+5=25
	}
	bestTie, mTie, ok := SelectDefaultRouteAdapter(tiedRoutes, ifaces, 4)
	if !ok || bestTie.IfIndex != 30 || mTie != 25 {
		t.Fatalf("unexpected tie-break winner: %+v metric=%d ok=%v", bestTie, mTie, ok)
	}
}

func TestNICGlobalIPv6AndTarget(t *testing.T) {
	noGlobal := NICInfo{
		IfIndex:   7,
		IPv4CIDRs: []string{"169.254.1.5/16", "192.168.1.10/24"},
		IPv6CIDRs: []string{"fe80::1/64", "fd00::1/64"},
	}
	if noGlobal.HasGlobalIPv6() {
		t.Fatal("expected ULA/link-local only adapter not to report global IPv6")
	}
	v4, ok := noGlobal.PrimaryIPv4()
	if !ok || v4.String() != "192.168.1.10" {
		t.Fatalf("unexpected PrimaryIPv4: %v ok=%v", v4, ok)
	}

	withGlobal := NICInfo{
		IfIndex:   8,
		IfIndex6:  9,
		IPv4CIDRs: []string{"10.0.0.5/24"},
		IPv6CIDRs: []string{"fd00::1/64", "2001:db8::5/64"},
	}
	if !withGlobal.HasGlobalIPv6() {
		t.Fatal("expected 2001:db8::5 to count as global IPv6")
	}
	tgt := withGlobal.Target()
	if tgt.IfIndex != 8 || tgt.IfIndex6 != 9 || tgt.LocalV4.String() != "10.0.0.5" || tgt.LocalV6.String() != "2001:db8::5" {
		t.Fatalf("unexpected PinnedTarget: %+v", tgt)
	}
}
