//go:build linux

package droid

import (
	"net"
	"net/netip"
	"os"
	"testing"
	"time"

	"gvisor.dev/gvisor/pkg/tcpip/header"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
)

func udpEcho(t *testing.T) uint16 {
	t.Helper()
	srv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = srv.Close() })
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := srv.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = srv.WriteTo(append([]byte("echo:"), buf[:n]...), addr)
		}
	}()
	return uint16(srv.LocalAddr().(*net.UDPAddr).Port)
}

// sendUDP writes an app datagram into the tun (peer side) and waits for the reply.
func sendUDP(t *testing.T, peer *os.File, src, dst netip.AddrPort, payload string) string {
	t.Helper()
	pkt, _, err := netstack.BuildUDPPacket(src, dst, []byte(payload))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := peer.Write(pkt); err != nil {
		t.Fatal(err)
	}
	_ = peer.SetReadDeadline(time.Now().Add(3 * time.Second))
	buf := make([]byte, 4096)
	for {
		n, err := peer.Read(buf)
		if err != nil {
			t.Fatalf("no reply to %q: %v", payload, err)
		}
		b := buf[:n]
		if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.UDPProtocolNumber {
			continue
		}
		u := header.UDP(header.IPv4(b).Payload())
		if u.DestinationPort() == src.Port() {
			return string(u.Payload())
		}
	}
}

// sendUDPRefused writes an app datagram into the tun and waits for an ICMP port unreachable
// about it (the engine closed that UDP connection).
func sendUDPRefused(t *testing.T, peer *os.File, src, dst netip.AddrPort) {
	t.Helper()
	pkt, _, err := netstack.BuildUDPPacket(src, dst, []byte("stale"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := peer.Write(pkt); err != nil {
		t.Fatal(err)
	}
	_ = peer.SetReadDeadline(time.Now().Add(3 * time.Second))
	buf := make([]byte, 4096)
	for {
		n, err := peer.Read(buf)
		if err != nil {
			t.Fatalf("no port unreachable: %v", err)
		}
		ip := header.IPv4(buf[:n])
		if buf[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			continue
		}
		icmp := header.ICMPv4(ip.Payload())
		if icmp.Type() == header.ICMPv4DstUnreachable && icmp.Code() == header.ICMPv4PortUnreachable &&
			header.UDP(header.IPv4(icmp.Payload()).Payload()).SourcePort() == src.Port() {
			return
		}
		if header.UDP(ip.Payload()).DestinationPort() == src.Port() {
			t.Fatal("the closed connection got a reply")
		}
	}
}

func TestStackKeepsFlowsAcrossTunSwapAndResetsThemOnMove(t *testing.T) {
	e := &testEnv{t: t, dir: t.TempDir(), plat: newFakePlatform(), clk: newClock(), boot: 1}
	dialer := &loopDialer{}
	c, err := New(e.dir, e.plat, Options{Now: time.Now, BootEpoch: func() int64 { return 1 }, Dialer: dialer,
		AfterFunc: e.clk.AfterFunc})
	if err != nil {
		t.Fatal(err)
	}
	e.core = c
	defer c.Shutdown()
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("wlan0", "app", appUID)
	e.plat.own(17, "10.111.0.2:40001", appUID)
	wlan, _ := findNetwork(c.nets, "wlan0")
	rmnet, _ := findNetwork(c.nets, "rmnet0")

	port := udpEcho(t)
	src := ap("10.111.0.2:40001")
	dst := netip.AddrPortFrom(netip.MustParseAddr("198.51.100.7"), port)

	fd1, peer1 := pair(t)
	if err := c.AttachTun(fd1, 1500); err != nil {
		t.Fatal(err)
	}
	if got := sendUDP(t, peer1, src, dst, "one"); got != "echo:one" {
		t.Fatalf("reply %q", got)
	}
	stk := c.stk.Load()

	// The VPN is rebuilt (another allowed list): the new descriptor goes under the same stack
	// and the app's UDP session carries on with its socket.
	fd2, peer2 := pair(t)
	if err := c.AttachTun(fd2, 1500); err != nil {
		t.Fatal(err)
	}
	if c.stk.Load() != stk {
		t.Fatal("the stack was restarted")
	}
	if got := sendUDP(t, peer2, src, dst, "two"); got != "echo:two" {
		t.Fatalf("reply after swap %q", got)
	}
	if got := dialer.opened(); len(got) != 1 || got[0] != wlan.index {
		t.Fatalf("sockets opened %v, want one on wlan0 (%d)", got, wlan.index)
	}
	if stk.NAT().Len() != 1 || stk.FlowCount() != 1 {
		t.Fatalf("NAT %d flows %d", stk.NAT().Len(), stk.FlowCount())
	}
	if !c.Snapshot()["engine"].(map[string]any)["vpn_active"].(bool) {
		t.Fatal("vpn_active should be true")
	}

	// Moving the app drops its session and closes that connection: the old socket gets a port
	// unreachable (a QUIC connection would otherwise carry on and keep the old network's address
	// at the server), and a new socket leaves through mobile data.
	e.call("move_app", map[string]any{"iface": "wlan0", "app": "app", "to": "rmnet0", "running_policy": "adopt"})
	if stk.NAT().Len() != 0 || stk.FlowCount() != 0 {
		t.Fatalf("after move: NAT %d flows %d", stk.NAT().Len(), stk.FlowCount())
	}
	sendUDPRefused(t, peer2, src, dst)
	if got := dialer.opened(); len(got) != 1 {
		t.Fatalf("sockets opened %v for a closed connection", got)
	}
	e.plat.own(17, "10.111.0.2:40002", appUID)
	if got := sendUDP(t, peer2, ap("10.111.0.2:40002"), dst, "three"); got != "echo:three" {
		t.Fatalf("reply after move %q", got)
	}
	if got := dialer.opened(); len(got) != 2 || got[1] != rmnet.index {
		t.Fatalf("sockets opened %v, want the second on rmnet0 (%d)", got, rmnet.index)
	}

	c.DetachTun()
	if c.stk.Load() != nil || c.tunAttached() {
		t.Fatal("stack still running after DetachTun")
	}
	if c.Snapshot()["engine"].(map[string]any)["vpn_active"].(bool) {
		t.Fatal("vpn_active after DetachTun")
	}
	// With the tun gone no route is "routed"; a new tun brings the state back.
	if s, _ := bindingStatus(t, e, "app"); s == "routed" {
		t.Fatal("route still routed after DetachTun")
	}
	fd3, _ := pair(t)
	if err := c.AttachTun(fd3, 1500); err != nil {
		t.Fatal(err)
	}
	if s, errText := bindingStatus(t, e, "app"); s != "routed" || errText != nil {
		t.Fatalf("after AttachTun: %s %v", s, errText)
	}
}
