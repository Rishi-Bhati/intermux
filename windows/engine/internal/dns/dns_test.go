package dns

import (
	"context"
	"encoding/binary"
	"net"
	"net/netip"
	"reflect"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

type mockDialer struct{}

func (mockDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	return (&net.Dialer{}).DialContext(ctx, network, addr)
}

func (mockDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	return net.ListenPacket(network, "127.0.0.1:0")
}

func TestValidateServersAndProbe(t *testing.T) {
	valid, err := ValidateServers([]string{"1.1.1.1", "8.8.8.8", "1.1.1.1"})
	if err != nil || len(valid) != 2 {
		t.Fatalf("unexpected valid servers: %v err=%v", valid, err)
	}
	for _, bad := range []string{"127.0.0.1", "169.254.1.1", "224.0.0.1", "0.0.0.0", "255.255.255.255", "not-an-ip"} {
		if _, err := ValidateServer(bad); err == nil {
			t.Fatalf("expected error for %q", bad)
		}
	}

	q := BuildProbeQuery()
	if len(q) != 17 || binary.BigEndian.Uint16(q[:2]) != ProbeQID {
		t.Fatalf("unexpected probe query: %x", q)
	}

	resp := append([]byte(nil), q...)
	binary.BigEndian.PutUint16(resp[2:4], 0x8180) // QR=1, NOERROR
	if !IsValidProbeReply(resp) {
		t.Fatal("expected valid probe reply")
	}
	binary.BigEndian.PutUint16(resp[2:4], 0x8182) // SERVFAIL
	if IsValidProbeReply(resp) {
		t.Fatal("expected SERVFAIL to be invalid probe reply")
	}
}

func TestForwardUDP(t *testing.T) {
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer pc.Close()

	go func() {
		buf := make([]byte, 512)
		n, addr, err := pc.ReadFrom(buf)
		if err != nil || n < 12 {
			return
		}
		reply := make([]byte, n)
		copy(reply, buf[:n])
		binary.BigEndian.PutUint16(reply[2:4], 0x8180)
		_, _ = pc.WriteTo(reply, addr)
	}()

	stubAddr := pc.LocalAddr().(*net.UDPAddr)
	mgr := NewManager(&stubPortDialer{port: stubAddr.Port})
	q := BuildProbeQuery()
	reply, err := mgr.ForwardUDP(context.Background(), q, 1, []string{"127.0.0.1"})
	if err != nil {
		t.Fatalf("ForwardUDP failed: %v", err)
	}
	if !IsValidProbeReply(reply) {
		t.Fatalf("unexpected DNS reply: %x", reply)
	}
}

type stubPortDialer struct {
	port int
}

func (s *stubPortDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	return (&net.Dialer{}).DialContext(ctx, network, addr)
}

func (s *stubPortDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	pc, err := net.ListenPacket(network, "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	return &portRedirectPacketConn{PacketConn: pc, port: s.port}, nil
}

type portRedirectPacketConn struct {
	net.PacketConn
	port int
}

func (p *portRedirectPacketConn) WriteTo(b []byte, addr net.Addr) (int, error) {
	u := *addr.(*net.UDPAddr)
	u.Port = p.port
	return p.PacketConn.WriteTo(b, &u)
}

func TestOrderServers(t *testing.T) {
	ordered := OrderServers([]string{"10.0.0.1", "1.1.1.1", "9.9.9.9"}, []string{"1.1.1.1"})
	if ordered[0] != "1.1.1.1" || ordered[1] != "10.0.0.1" {
		t.Fatalf("unexpected ordering: %v", ordered)
	}
	_ = time.Second
}

func TestResolvePolicyBoundUnboundAndSvchost(t *testing.T) {
	mgr := NewManager(mockDialer{})
	mgr.SetPolicy("Wi-Fi", []string{"8.8.8.8", "8.8.4.4"}, false)

	boundTarget := nics.PinnedTarget{IfIndex: 20, LocalV4: netip.MustParseAddr("192.168.1.50")}
	defTarget := nics.PinnedTarget{IfIndex: 10, LocalV4: netip.MustParseAddr("10.0.0.50")}

	// 1. Bound app uses explicit binding DNS policy pinned to bound adapter.
	d1 := mgr.ResolvePolicy(PolicyInput{
		Bound:         true,
		BoundIface:    "Wi-Fi",
		BoundTarget:   boundTarget,
		BoundNICDNS:   []string{"192.168.1.1"},
		DefaultIface:  "Ethernet",
		DefaultTarget: defTarget,
		DefaultNICDNS: []string{"10.0.0.1"},
		ExePath:       `C:\Apps\curl.exe`,
	})
	if d1.IsDefault || d1.Target.IfIndex != 20 || !reflect.DeepEqual(d1.Servers, []string{"8.8.8.8", "8.8.4.4"}) {
		t.Fatalf("unexpected bound explicit policy: %+v", d1)
	}

	// 2. Bound app without explicit policy ("auto") uses bound adapter's own DNS servers.
	d2 := mgr.ResolvePolicy(PolicyInput{
		Bound:         true,
		BoundIface:    "VPN",
		BoundTarget:   nics.PinnedTarget{IfIndex: 30, LocalV4: netip.MustParseAddr("10.8.0.2")},
		BoundNICDNS:   []string{"10.8.0.1"},
		DefaultIface:  "Ethernet",
		DefaultTarget: defTarget,
		DefaultNICDNS: []string{"10.0.0.1"},
		ExePath:       `C:\Apps\browser.exe`,
	})
	if d2.IsDefault || d2.Target.IfIndex != 30 || d2.Servers[0] != "10.8.0.1" {
		t.Fatalf("unexpected bound auto policy: %+v", d2)
	}

	// 3. Unbound app uses default adapter DNS servers + PublicFallback pinned to default adapter.
	d3 := mgr.ResolvePolicy(PolicyInput{
		Bound:         false,
		DefaultIface:  "Ethernet",
		DefaultTarget: defTarget,
		DefaultNICDNS: []string{"10.0.0.1"},
		ExePath:       `C:\Apps\other.exe`,
	})
	if !d3.IsDefault || d3.Target.IfIndex != 10 || !reflect.DeepEqual(d3.Servers, []string{"10.0.0.1", "1.1.1.1", "9.9.9.9"}) {
		t.Fatalf("unexpected unbound policy: %+v", d3)
	}

	// 4. svchost.exe (DNS Client service) always uses default adapter even if matched by a rule.
	d4 := mgr.ResolvePolicy(PolicyInput{
		Bound:         true,
		BoundIface:    "Wi-Fi",
		BoundTarget:   boundTarget,
		BoundNICDNS:   []string{"192.168.1.1"},
		DefaultIface:  "Ethernet",
		DefaultTarget: defTarget,
		DefaultNICDNS: nil, // tests fallback to 1.1.1.1 / 9.9.9.9
		ExePath:       `C:\Windows\System32\svchost.exe`,
	})
	if !d4.IsDefault || !d4.IsSvchost || d4.Target.IfIndex != 10 || !reflect.DeepEqual(d4.Servers, PublicFallback) {
		t.Fatalf("unexpected svchost policy: %+v", d4)
	}
}

func TestIsDNSClientServicePaths(t *testing.T) {
	for _, p := range []string{
		`C:\Windows\System32\svchost.exe`,
		`c:/windows/system32/svchost.exe`,
		`D:\Windows\System32\..\System32\svchost.exe`,
	} {
		if !IsDNSClientService(p) {
			t.Fatalf("expected %q to be recognized as DNS Client service", p)
		}
	}
	for _, p := range []string{
		"",
		`C:\Temp\svchost.exe`,
		`C:\Windows\SysWOW64\svchost.exe`,
		`C:\Apps\curl.exe`,
	} {
		if IsDNSClientService(p) {
			t.Fatalf("expected %q NOT to be recognized as DNS Client service", p)
		}
	}
}
