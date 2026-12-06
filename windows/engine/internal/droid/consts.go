// Package droid is the Android edition of the InterMux engine: route state, saved routes,
// per-app flow resolution (by Android UID), network-pinned dialing and the bridge ops the
// Android UI sends. It reuses the shared gVisor stack (netstack), DNS forwarding (dns),
// counters, shaping and the network watcher's decisions (routewatch).
//
// Everything here except the socket pin (pin_android.go) and the tun file descriptor
// (fdtun_linux.go) is plain Go and is tested on the Linux host.
package droid

import "net/netip"

// The VPN interface Android builds for InterMux (fixed; the Kotlin VpnService uses the same values).
var (
	TunAddrV4 = netip.MustParsePrefix("10.111.0.2/32")
	TunAddrV6 = netip.MustParsePrefix("fd00:696d::2/128")
	// DNSAddrV4 and DNSAddrV6 are the engine's virtual resolver: the DNS servers of the VPN.
	DNSAddrV4 = netip.MustParseAddr("10.111.0.1")
	DNSAddrV6 = netip.MustParseAddr("fd00:696d::1")
	// CaptureRoutes are the VPN routes: everything of the routed apps enters the tun.
	CaptureRoutes = []string{"0.0.0.0/0", "::/0"}
)

const (
	// DefaultMTU is the tun MTU when AttachTun gets none.
	DefaultMTU = 1500
	// RunningWindow is how recently an app must have had traffic to count as running.
	RunningWindowSec = 30
	// LossGraceSec is how long a route's network must stay gone before the route waits or is removed.
	LossGraceSec = 2
	// StartupGraceSec: after the first network list since Init, a route's network that has not
	// been seen yet is not "gone" (Android reports its networks one by one, a few seconds apart).
	StartupGraceSec = 5
)

// Constants is the reply of the "constants" op.
func Constants() map[string]any {
	return map[string]any{
		"tun_v4":  TunAddrV4.String(),
		"tun_v6":  TunAddrV6.String(),
		"dns_v4":  DNSAddrV4.String(),
		"dns_v6":  DNSAddrV6.String(),
		"routes":  CaptureRoutes,
		"mtu":     DefaultMTU,
		"metered": false,
	}
}
