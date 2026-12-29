package engine

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/checksum"
	"gvisor.dev/gvisor/pkg/tcpip/header"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

type pipeTUNDev struct {
	inCh   chan []byte
	outCh  chan []byte
	closed atomic.Bool
	closeC chan struct{}
}

func newPipeTUNDev() *pipeTUNDev {
	return &pipeTUNDev{
		inCh:   make(chan []byte, 256),
		outCh:  make(chan []byte, 256),
		closeC: make(chan struct{}),
	}
}

func (d *pipeTUNDev) Name() string         { return "InterMux" }
func (d *pipeTUNDev) MTU() uint32          { return 1500 }
func (d *pipeTUNDev) LUID() uint64         { return 999 }
func (d *pipeTUNDev) IfIndex() uint32      { return 99 }
func (d *pipeTUNDev) AddrV4() netip.Prefix { return netip.MustParsePrefix("198.19.0.1/24") }
func (d *pipeTUNDev) AddrV6() netip.Prefix { return netip.MustParsePrefix("fd00:696d:7800::1/64") }
func (d *pipeTUNDev) Stats() tun.Stats     { return tun.Stats{} }
func (d *pipeTUNDev) CleanupRoutes() error { return nil }

func (d *pipeTUNDev) Read(p []byte) (int, error) {
	select {
	case <-d.closeC:
		return 0, errors.New("closed")
	case pkt := <-d.inCh:
		n := copy(p, pkt)
		return n, nil
	}
}

func (d *pipeTUNDev) Write(p []byte) (int, error) {
	cp := make([]byte, len(p))
	copy(cp, p)
	select {
	case <-d.closeC:
		return 0, errors.New("closed")
	case d.outCh <- cp:
		return len(p), nil
	}
}

func (d *pipeTUNDev) Close() error {
	if d.closed.CompareAndSwap(false, true) {
		close(d.closeC)
	}
	return nil
}

type taggedLoopDialer struct {
	mu     sync.Mutex
	tcpIfs []uint32
}

func (d *taggedLoopDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	d.mu.Lock()
	d.tcpIfs = append(d.tcpIfs, ifIndex)
	d.mu.Unlock()
	_, port, _ := net.SplitHostPort(addr)
	return (&net.Dialer{}).DialContext(ctx, "tcp4", net.JoinHostPort("127.0.0.1", port))
}

func (d *taggedLoopDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	return &taggedPacketConn{PacketConn: pc, ifIndex: ifIndex}, nil
}

type taggedPacketConn struct {
	net.PacketConn
	ifIndex uint32
}

func (p *taggedPacketConn) WriteTo(b []byte, addr net.Addr) (int, error) {
	u := *addr.(*net.UDPAddr)
	u.IP = net.ParseIP("127.0.0.1")
	tagged := append([]byte(fmt.Sprintf("if=%d:", p.ifIndex)), b...)
	if _, err := p.PacketConn.WriteTo(tagged, &u); err != nil {
		return 0, err
	}
	return len(b), nil
}

func tcpipAddr(a netip.Addr) tcpip.Address {
	a = a.Unmap()
	if a.Is4() {
		raw := a.As4()
		return tcpip.AddrFrom4(raw)
	}
	raw := a.As16()
	return tcpip.AddrFrom16(raw)
}

func buildTestTCPSegment(src, dst netip.AddrPort, seq, ack uint32, flags header.TCPFlags, payload []byte) []byte {
	total := header.IPv4MinimumSize + header.TCPMinimumSize + len(payload)
	buf := make([]byte, total)
	s4 := tcpipAddr(src.Addr())
	d4 := tcpipAddr(dst.Addr())
	ip := header.IPv4(buf[:header.IPv4MinimumSize])
	ip.Encode(&header.IPv4Fields{
		TotalLength: uint16(total),
		TTL:         64,
		Protocol:    uint8(header.TCPProtocolNumber),
		SrcAddr:     s4,
		DstAddr:     d4,
	})
	ip.SetChecksum(^ip.CalculateChecksum())
	copy(buf[header.IPv4MinimumSize+header.TCPMinimumSize:], payload)
	tcpHdr := header.TCP(buf[header.IPv4MinimumSize:])
	tcpHdr.Encode(&header.TCPFields{
		SrcPort:    src.Port(),
		DstPort:    dst.Port(),
		SeqNum:     seq,
		AckNum:     ack,
		DataOffset: header.TCPMinimumSize,
		Flags:      flags,
		WindowSize: 65535,
	})
	xsum := header.PseudoHeaderChecksum(header.TCPProtocolNumber, s4, d4, uint16(header.TCPMinimumSize+len(payload)))
	xsum = checksum.Combine(xsum, checksum.Checksum(payload, 0))
	tcpHdr.SetChecksum(^tcpHdr.CalculateChecksum(xsum))
	return buf
}

func buildTestUDPPacket(src, dst netip.AddrPort, payload []byte) []byte {
	udpLen := header.UDPMinimumSize + len(payload)
	total := header.IPv4MinimumSize + udpLen
	buf := make([]byte, total)
	s4 := tcpipAddr(src.Addr())
	d4 := tcpipAddr(dst.Addr())
	ip := header.IPv4(buf[:header.IPv4MinimumSize])
	ip.Encode(&header.IPv4Fields{
		TotalLength: uint16(total),
		TTL:         64,
		Protocol:    uint8(header.UDPProtocolNumber),
		SrcAddr:     s4,
		DstAddr:     d4,
	})
	ip.SetChecksum(^ip.CalculateChecksum())
	copy(buf[header.IPv4MinimumSize+header.UDPMinimumSize:], payload)
	udpHdr := header.UDP(buf[header.IPv4MinimumSize : header.IPv4MinimumSize+header.UDPMinimumSize])
	udpHdr.Encode(&header.UDPFields{
		SrcPort: src.Port(),
		DstPort: dst.Port(),
		Length:  uint16(udpLen),
	})
	xsum := header.PseudoHeaderChecksum(header.UDPProtocolNumber, s4, d4, uint16(udpLen))
	xsum = checksum.Combine(xsum, checksum.Checksum(payload, 0))
	sum := ^udpHdr.CalculateChecksum(xsum)
	if sum == 0 {
		sum = 0xffff
	}
	udpHdr.SetChecksum(sum)
	return buf
}

func waitPacket(t *testing.T, dev *pipeTUNDev, match func([]byte) bool) []byte {
	t.Helper()
	timer := time.NewTimer(3 * time.Second)
	defer timer.Stop()
	for {
		select {
		case pkt := <-dev.outCh:
			if match(pkt) {
				return pkt
			}
		case <-timer.C:
			t.Fatal("timed out waiting for packet")
		}
	}
}

func startEchoServers(t *testing.T) (uint16, uint16) {
	t.Helper()
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); _, _ = io.Copy(c, c) }()
		}
	}()
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = pc.Close() })
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := pc.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = pc.WriteTo(buf[:n], addr)
		}
	}()
	return uint16(ln.Addr().(*net.TCPAddr).Port), uint16(pc.LocalAddr().(*net.UDPAddr).Port)
}

func TestLiveMoveFlowResetParity(t *testing.T) {
	tcpPort, udpPort := startEchoServers(t)
	client := netip.MustParseAddr("198.19.0.1")
	pub := netip.MustParseAddr("203.0.113.10")
	tcpDst := netip.AddrPortFrom(pub, tcpPort)
	udpDst := netip.AddrPortFrom(pub, udpPort)

	for _, resetOnMove := range []bool{false, true} {
		t.Run(fmt.Sprintf("reset=%v", resetOnMove), func(t *testing.T) {
			dev := newPipeTUNDev()
			np := &fakeNICProvider{list: []nics.NICInfo{
				{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"10.0.0.2/24"}, Gateways: []string{"10.0.0.1"}},
				{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist"), IPv4CIDRs: []string{"192.168.1.2/24"}, Gateways: []string{"192.168.1.1"}},
				{Name: "Cellular", IfIndex: 30, Kind: nics.KindMobile, Up: true, Bindable: true, IPv4CIDRs: []string{"172.20.1.2/24"}, Gateways: []string{"172.20.1.1"}},
			}}
			pr := &fakePIDResolver{
				procs: map[uint32]pidmap.ProcInfo{
					1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\browser.exe`, UserSID: sidA, StartTime: 10},
					2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\other.exe`, UserSID: sidA, StartTime: 20},
				},
				tcp: map[uint16]uint32{40100: 1000},
				udp: map[uint16]uint32{40101: 1000, 40102: 1000, 40200: 2000},
			}
			dialer := &taggedLoopDialer{}
			eng := New(Config{
				Mode:            "wintun",
				EnforceSID:      true,
				NICProvider:     np,
				PIDLookup:       pr,
				Dialer:          dialer,
				JournalPath:     filepath.Join(t.TempDir(), "journal.json"),
				TUNOpener:       func(tun.Config) (tun.Device, error) { return dev, nil },
				ReconnectOnMove: &resetOnMove,
			})
			t.Cleanup(func() { _ = eng.Close() })
			if err := eng.StartWintun(1500); err != nil {
				t.Fatal(err)
			}

			// Keep a second app bound so Wintun stays up across drop_live + adopt.
			if _, err := eng.BindRegister("b-other", "Ethernet", `C:\Apps\other.exe`, []uint32{2000}, sidA, "keep", nil, nil, false); err != nil {
				t.Fatal(err)
			}
			if _, err := eng.AdoptPIDs("a1b2c3d4", "Wi-Fi", `C:\Apps\browser.exe`, []uint32{1000}, sidA); err != nil {
				t.Fatal(err)
			}

			// Open TCP + UDP flows for browser.exe (Wi-Fi, IfIndex 20) and UDP for other.exe (Ethernet, IfIndex 10).
			tcpSrc := netip.AddrPortFrom(client, 40100)
			dev.inCh <- buildTestTCPSegment(tcpSrc, tcpDst, 5000, 0, header.TCPFlagSyn, nil)
			synAck := waitPacket(t, dev, func(b []byte) bool {
				return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.TCPProtocolNumber &&
					header.TCP(header.IPv4(b).Payload()).DestinationPort() == 40100 &&
					header.TCP(header.IPv4(b).Payload()).Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
			})
			srvSeq := header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()
			dev.inCh <- buildTestTCPSegment(tcpSrc, tcpDst, 5001, srvSeq+1, header.TCPFlagAck, nil)

			sendUDP := func(srcPort uint16, msg string) {
				dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, srcPort), udpDst, []byte(msg))
			}
			waitUDPEcho := func(srcPort uint16) string {
				pkt := waitPacket(t, dev, func(b []byte) bool {
					return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
						header.UDP(header.IPv4(b).Payload()).DestinationPort() == srcPort
				})
				return string(header.UDP(header.IPv4(pkt).Payload()).Payload())
			}

			sendUDP(40101, "one")
			if got := waitUDPEcho(40101); got != "if=20:one" {
				t.Fatalf("initial browser UDP = %q, want if=20:one", got)
			}
			sendUDP(40200, "stay")
			if got := waitUDPEcho(40200); got != "if=10:stay" {
				t.Fatalf("other UDP = %q, want if=10:stay", got)
			}

			// Simulate bridge.rs live move (drop_live -> adopt on Cellular).
			if _, err := eng.RemoveRoute("a1b2c3d4", sidA); err != nil {
				t.Fatal(err)
			}
			if _, err := eng.AdoptPIDs("e5f6a7b8", "Cellular", `C:\Apps\browser.exe`, []uint32{1000}, sidA); err != nil {
				t.Fatal(err)
			}

			if !resetOnMove {
				// Current Windows behaviour: existing UDP 5-tuple stays on Wi-Fi (IfIndex 20)
				// and existing TCP connection keeps relaying without RST.
				sendUDP(40101, "two")
				if got := waitUDPEcho(40101); got != "if=20:two" {
					t.Fatalf("without reset, browser UDP = %q, want if=20:two", got)
				}
				dev.inCh <- buildTestTCPSegment(tcpSrc, tcpDst, 5001, srvSeq+1, header.TCPFlagAck|header.TCPFlagPsh, []byte("ping"))
				echo := waitPacket(t, dev, func(b []byte) bool {
					if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
						return false
					}
					h := header.TCP(header.IPv4(b).Payload())
					return h.DestinationPort() == 40100 && len(h.Payload()) > 0
				})
				if got := string(header.TCP(header.IPv4(echo).Payload()).Payload()); got != "ping" {
					t.Fatalf("without reset, TCP echo = %q", got)
				}
				return
			}

			// Parity enabled: TCP receives RST immediately.
			_ = waitPacket(t, dev, func(b []byte) bool {
				if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
					return false
				}
				h := header.TCP(header.IPv4(b).Payload())
				return h.DestinationPort() == 40100 && h.Flags().Contains(header.TCPFlagRst)
			})

			// Old UDP 5-tuple answers with ICMPv4 Port Unreachable so QUIC closes it.
			sendUDP(40101, "stale")
			_ = waitPacket(t, dev, func(b []byte) bool {
				ip := header.IPv4(b)
				if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
					return false
				}
				ic := header.ICMPv4(ip.Payload())
				if ic.Type() != header.ICMPv4DstUnreachable || ic.Code() != header.ICMPv4PortUnreachable {
					return false
				}
				inner := header.IPv4(ic.Payload())
				return header.UDP(inner.Payload()).SourcePort() == 40101
			})

			// A new UDP socket on browser.exe routes through Cellular (IfIndex 30) at once.
			sendUDP(40102, "new")
			if got := waitUDPEcho(40102); got != "if=30:new" {
				t.Fatalf("after move, new UDP = %q, want if=30:new", got)
			}

			// Unmoved app on Ethernet (IfIndex 10) keeps its existing UDP session untouched.
			sendUDP(40200, "still")
			if got := waitUDPEcho(40200); got != "if=10:still" {
				t.Fatalf("other UDP after move = %q, want if=10:still", got)
			}
		})
	}
}

func TestWatchRetargetResetsFlowsWhenEnabled(t *testing.T) {
	_, udpPort := startEchoServers(t)
	client := netip.MustParseAddr("198.19.0.1")
	pub := netip.MustParseAddr("203.0.113.10")
	udpDst := netip.AddrPortFrom(pub, udpPort)

	dev := newPipeTUNDev()
	np := &fakeNICProvider{list: []nics.NICInfo{
		{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"10.0.0.2/24"}, Gateways: []string{"10.0.0.1"}},
		{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist"), IPv4CIDRs: []string{"192.168.1.2/24"}, Gateways: []string{"192.168.1.1"}},
	}}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\browser.exe`, UserSID: sidA, StartTime: 10},
		},
		udp: map[uint16]uint32{40301: 1000, 40302: 1000},
	}
	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &taggedLoopDialer{},
		JournalPath: filepath.Join(t.TempDir(), "journal.json"),
		TUNOpener:   func(tun.Config) (tun.Device, error) { return dev, nil },
	})
	t.Cleanup(func() { _ = eng.Close() })
	if err := eng.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	flags := RouteFlags{Restore: true, Network: sp("mist")}
	if _, err := eng.BindRegisterFlags("b1", "Wi-Fi", `C:\Apps\browser.exe`, []uint32{1000}, Caller{SID: sidA}, "keep", nil, nil, false, flags); err != nil {
		t.Fatal(err)
	}

	dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, 40301), udpDst, []byte("hello"))
	pkt := waitPacket(t, dev, func(b []byte) bool {
		return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
			header.UDP(header.IPv4(b).Payload()).DestinationPort() == 40301
	})
	if got := string(header.UDP(header.IPv4(pkt).Payload()).Payload()); got != "if=20:hello" {
		t.Fatalf("initial UDP = %q, want if=20:hello", got)
	}

	// Adapter Wi-Fi disappears and Wi-Fi 2 joins "mist": WatchNetworks emits ActMove.
	np.list = []nics.NICInfo{
		np.list[0],
		{Name: "Wi-Fi 2", IfIndex: 40, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist"), IPv4CIDRs: []string{"192.168.2.2/24"}, Gateways: []string{"192.168.2.1"}},
	}
	eng.WatchNetworks()

	// Old 5-tuple receives ICMP Port Unreachable; new socket reaches Wi-Fi 2 (IfIndex 40).
	dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, 40301), udpDst, []byte("stale"))
	_ = waitPacket(t, dev, func(b []byte) bool {
		ip := header.IPv4(b)
		if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4DstUnreachable && ic.Code() == header.ICMPv4PortUnreachable &&
			header.UDP(header.IPv4(ic.Payload()).Payload()).SourcePort() == 40301
	})

	dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, 40302), udpDst, []byte("fresh"))
	pkt2 := waitPacket(t, dev, func(b []byte) bool {
		return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
			header.UDP(header.IPv4(b).Payload()).DestinationPort() == 40302
	})
	if got := string(header.UDP(header.IPv4(pkt2).Payload()).Payload()); got != "if=40:fresh" {
		t.Fatalf("retargeted UDP = %q, want if=40:fresh", got)
	}
}

func TestAdoptUnroutedAppResetsFlowsWhenEnabled(t *testing.T) {
	_, udpPort := startEchoServers(t)
	client := netip.MustParseAddr("198.19.0.1")
	pub := netip.MustParseAddr("203.0.113.10")
	udpDst := netip.AddrPortFrom(pub, udpPort)

	dev := newPipeTUNDev()
	np := &fakeNICProvider{list: []nics.NICInfo{
		{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"10.0.0.2/24"}, Gateways: []string{"10.0.0.1"}},
		{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, IPv4CIDRs: []string{"192.168.1.2/24"}, Gateways: []string{"192.168.1.1"}},
	}}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\browser.exe`, UserSID: sidA, StartTime: 10},
			2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\other.exe`, UserSID: sidA, StartTime: 20},
		},
		udp: map[uint16]uint32{40401: 1000, 40402: 1000},
	}
	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &taggedLoopDialer{},
		JournalPath: filepath.Join(t.TempDir(), "journal.json"),
		TUNOpener:   func(tun.Config) (tun.Device, error) { return dev, nil },
	})
	t.Cleanup(func() { _ = eng.Close() })
	if err := eng.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	if _, err := eng.BindRegister("b-other", "Wi-Fi", `C:\Apps\other.exe`, []uint32{2000}, sidA, "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}

	// browser.exe starts unrouted on Default (Ethernet, IfIndex 10).
	dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, 40401), udpDst, []byte("default"))
	pkt := waitPacket(t, dev, func(b []byte) bool {
		return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
			header.UDP(header.IPv4(b).Payload()).DestinationPort() == 40401
	})
	if got := string(header.UDP(header.IPv4(pkt).Payload()).Payload()); got != "if=10:default" {
		t.Fatalf("initial default UDP = %q, want if=10:default", got)
	}

	if _, err := eng.AdoptPIDs("a1b2c3d4", "Wi-Fi", `C:\Apps\browser.exe`, []uint32{1000}, sidA); err != nil {
		t.Fatal(err)
	}

	// Existing default flow gets ICMP Port Unreachable; new socket routes to Wi-Fi (IfIndex 20).
	dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, 40401), udpDst, []byte("stale"))
	_ = waitPacket(t, dev, func(b []byte) bool {
		ip := header.IPv4(b)
		if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4DstUnreachable && ic.Code() == header.ICMPv4PortUnreachable &&
			header.UDP(header.IPv4(ic.Payload()).Payload()).SourcePort() == 40401
	})

	dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, 40402), udpDst, []byte("routed"))
	pkt2 := waitPacket(t, dev, func(b []byte) bool {
		return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
			header.UDP(header.IPv4(b).Payload()).DestinationPort() == 40402
	})
	if got := string(header.UDP(header.IPv4(pkt2).Payload()).Payload()); got != "if=20:routed" {
		t.Fatalf("adopted UDP = %q, want if=20:routed", got)
	}
}

func TestMoveRouteSoleRouteKeepsTUNUpAndResetsOnlyMovedApp(t *testing.T) {
	tcpPort, udpPort := startEchoServers(t)
	client := netip.MustParseAddr("198.19.0.1")
	pub := netip.MustParseAddr("203.0.113.10")
	tcpDst := netip.AddrPortFrom(pub, tcpPort)
	udpDst := netip.AddrPortFrom(pub, udpPort)

	dev := newPipeTUNDev()
	var tunOpens atomic.Int32
	np := &fakeNICProvider{list: []nics.NICInfo{
		{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"10.0.0.2/24"}, Gateways: []string{"10.0.0.1"}},
		{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist"), IPv4CIDRs: []string{"192.168.1.2/24"}, Gateways: []string{"192.168.1.1"}},
		{Name: "Cellular", IfIndex: 30, Kind: nics.KindMobile, Up: true, Bindable: true, IPv4CIDRs: []string{"172.20.1.2/24"}, Gateways: []string{"172.20.1.1"}},
	}}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\browser.exe`, UserSID: sidA, StartTime: 10},
			2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\bg.exe`, UserSID: sidA, StartTime: 20},
		},
		tcp: map[uint16]uint32{40500: 1000},
		udp: map[uint16]uint32{40501: 1000, 40502: 1000, 40600: 2000},
	}
	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &taggedLoopDialer{},
		JournalPath: filepath.Join(t.TempDir(), "journal.json"),
		TUNOpener: func(tun.Config) (tun.Device, error) {
			tunOpens.Add(1)
			return dev, nil
		},
	})
	t.Cleanup(func() { _ = eng.Close() })
	if err := eng.StartWintun(1500); err != nil {
		t.Fatal(err)
	}

	// Only ONE active route exists (browser.exe on Wi-Fi). bg.exe is unrouted on Default (Ethernet).
	if _, err := eng.BindRegister("b-only", "Wi-Fi", `C:\Apps\browser.exe`, []uint32{1000}, sidA, "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}
	stkBefore := eng.netStk
	if tunOpens.Load() != 1 || stkBefore == nil {
		t.Fatalf("expected 1 TUN open and active netstack, got opens=%d", tunOpens.Load())
	}

	// Open TCP + UDP for browser.exe (Wi-Fi, 20) and UDP for unrouted bg.exe (Default Ethernet, 10).
	tcpSrc := netip.AddrPortFrom(client, 40500)
	dev.inCh <- buildTestTCPSegment(tcpSrc, tcpDst, 6000, 0, header.TCPFlagSyn, nil)
	synAck := waitPacket(t, dev, func(b []byte) bool {
		return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.TCPProtocolNumber &&
			header.TCP(header.IPv4(b).Payload()).DestinationPort() == 40500 &&
			header.TCP(header.IPv4(b).Payload()).Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
	})
	srvSeq := header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()
	dev.inCh <- buildTestTCPSegment(tcpSrc, tcpDst, 6001, srvSeq+1, header.TCPFlagAck, nil)

	sendUDP := func(srcPort uint16, msg string) {
		dev.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, srcPort), udpDst, []byte(msg))
	}
	waitUDPEcho := func(srcPort uint16) string {
		pkt := waitPacket(t, dev, func(b []byte) bool {
			return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
				header.UDP(header.IPv4(b).Payload()).DestinationPort() == srcPort
		})
		return string(header.UDP(header.IPv4(pkt).Payload()).Payload())
	}

	sendUDP(40501, "one")
	if got := waitUDPEcho(40501); got != "if=20:one" {
		t.Fatalf("initial browser UDP = %q, want if=20:one", got)
	}
	sendUDP(40600, "bg1")
	if got := waitUDPEcho(40600); got != "if=10:bg1" {
		t.Fatalf("unrouted bg UDP = %q, want if=10:bg1", got)
	}

	// Single-step move of the sole active route to Cellular (IfIndex 30).
	res, err := eng.MoveRoute("b-only", "Cellular", []uint32{1000}, sidA, nil, true, nil)
	if err != nil {
		t.Fatal(err)
	}
	if res["iface"] != "Cellular" {
		t.Fatalf("MoveRoute iface = %v, want Cellular", res["iface"])
	}
	if dev.closed.Load() || tunOpens.Load() != 1 || eng.netStk != stkBefore {
		t.Fatalf("TUN/netstack restarted on sole-route MoveRoute (closed=%v opens=%d sameStk=%v)",
			dev.closed.Load(), tunOpens.Load(), eng.netStk == stkBefore)
	}

	// Moved app gets TCP RST and UDP ICMPv4 Port Unreachable on its old flows.
	_ = waitPacket(t, dev, func(b []byte) bool {
		if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
			return false
		}
		h := header.TCP(header.IPv4(b).Payload())
		return h.DestinationPort() == 40500 && h.Flags().Contains(header.TCPFlagRst)
	})
	sendUDP(40501, "stale")
	_ = waitPacket(t, dev, func(b []byte) bool {
		ip := header.IPv4(b)
		if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4DstUnreachable && ic.Code() == header.ICMPv4PortUnreachable &&
			header.UDP(header.IPv4(ic.Payload()).Payload()).SourcePort() == 40501
	})

	// New socket of moved app goes through Cellular (IfIndex 30); unrouted bg.exe stays intact.
	sendUDP(40502, "two")
	if got := waitUDPEcho(40502); got != "if=30:two" {
		t.Fatalf("moved browser UDP = %q, want if=30:two", got)
	}
	sendUDP(40600, "bg2")
	if got := waitUDPEcho(40600); got != "if=10:bg2" {
		t.Fatalf("unrouted bg UDP after move = %q, want if=10:bg2", got)
	}
}

func TestReconnectOnMovePersistenceWaitRemoveAndRuntimeToggle(t *testing.T) {
	_, udpPort := startEchoServers(t)
	client := netip.MustParseAddr("198.19.0.1")
	pub := netip.MustParseAddr("203.0.113.10")
	udpDst := netip.AddrPortFrom(pub, udpPort)

	dir := t.TempDir()
	journalPath := filepath.Join(dir, "journal.json")
	statePath := filepath.Join(dir, StateFileName)

	np := &fakeNICProvider{list: []nics.NICInfo{
		{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"10.0.0.2/24"}, Gateways: []string{"10.0.0.1"}},
		{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist"), IPv4CIDRs: []string{"192.168.1.2/24"}, Gateways: []string{"192.168.1.1"}},
		{Name: "Cellular", IfIndex: 30, Kind: nics.KindMobile, Up: true, Bindable: true, IPv4CIDRs: []string{"172.20.1.2/24"}, Gateways: []string{"172.20.1.1"}},
	}}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\browser.exe`, UserSID: sidA, StartTime: 10},
			2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\keep.exe`, UserSID: sidA, StartTime: 20},
		},
		udp: map[uint16]uint32{40701: 1000, 40702: 1000, 40703: 1000, 40704: 1000},
	}

	dev1 := newPipeTUNDev()
	eng1 := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &taggedLoopDialer{},
		JournalPath: journalPath,
		StatePath:   statePath,
		TUNOpener:   func(tun.Config) (tun.Device, error) { return dev1, nil },
	})
	if err := eng1.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	if s := eng1.Status()["settings"].(map[string]any)["reconnect_on_move"]; s != true {
		t.Fatalf("default reconnect_on_move = %v, want true", s)
	}
	off := false
	res, err := eng1.SetSettings(&off, Caller{SID: sidA})
	if err != nil {
		t.Fatal(err)
	}
	if res["settings"].(map[string]any)["reconnect_on_move"] != false {
		t.Fatalf("SetSettings(false) = %+v", res)
	}
	_ = eng1.Close()

	// Restart engine from persisted state: reconnect_on_move must still be false.
	dev2 := newPipeTUNDev()
	eng2 := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &taggedLoopDialer{},
		JournalPath: journalPath,
		StatePath:   statePath,
		TUNOpener:   func(tun.Config) (tun.Device, error) { return dev2, nil },
	})
	t.Cleanup(func() { _ = eng2.Close() })
	if err := eng2.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	if s := eng2.Status()["settings"].(map[string]any)["reconnect_on_move"]; s != false {
		t.Fatalf("persisted reconnect_on_move = %v, want false", s)
	}

	if _, err := eng2.BindRegister("b-keep", "Ethernet", `C:\Apps\keep.exe`, []uint32{2000}, sidA, "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}
	if _, err := eng2.BindRegister("b1", "Wi-Fi", `C:\Apps\browser.exe`, []uint32{1000}, sidA, "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}

	sendUDP := func(srcPort uint16, msg string) {
		dev2.inCh <- buildTestUDPPacket(netip.AddrPortFrom(client, srcPort), udpDst, []byte(msg))
	}
	waitUDPEcho := func(srcPort uint16) string {
		pkt := waitPacket(t, dev2, func(b []byte) bool {
			return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber &&
				header.UDP(header.IPv4(b).Payload()).DestinationPort() == srcPort
		})
		return string(header.UDP(header.IPv4(pkt).Payload()).Payload())
	}

	// Flow opened while reconnect_on_move=false stays open across MoveRoute, then resets once toggled true!
	sendUDP(40701, "a")
	if got := waitUDPEcho(40701); got != "if=20:a" {
		t.Fatalf("initial UDP = %q", got)
	}
	if _, err := eng2.MoveRoute("b1", "Cellular", []uint32{1000}, sidA, nil, false, nil); err != nil {
		t.Fatal(err)
	}
	sendUDP(40701, "b")
	if got := waitUDPEcho(40701); got != "if=20:b" {
		t.Fatalf("with reconnect_on_move=false, expected old flow on Wi-Fi (20), got %q", got)
	}

	// Toggle reconnect_on_move ON at runtime while Wintun is already up (TrackFlows was on).
	on := true
	if _, err := eng2.SetSettings(&on, Caller{SID: sidA}); err != nil {
		t.Fatal(err)
	}
	sendUDP(40702, "c")
	if got := waitUDPEcho(40702); got != "if=30:c" {
		t.Fatalf("new flow on Cellular = %q", got)
	}

	// Wait (network loss) resets the flow.
	np.list = []nics.NICInfo{np.list[0], np.list[1]}
	eng2.WatchNetworks()
	sendUDP(40702, "stale-wait")
	_ = waitPacket(t, dev2, func(b []byte) bool {
		ip := header.IPv4(b)
		if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4DstUnreachable && ic.Code() == header.ICMPv4PortUnreachable &&
			header.UDP(header.IPv4(ic.Payload()).Payload()).SourcePort() == 40702
	})

	// Resume on Cellular, open a flow, then RemoveRoute back to default: flow resets with Port Unreachable.
	np.list = append(np.list, nics.NICInfo{Name: "Cellular", IfIndex: 30, Kind: nics.KindMobile, Up: true, Bindable: true, IPv4CIDRs: []string{"172.20.1.2/24"}, Gateways: []string{"172.20.1.1"}})
	eng2.WatchNetworks()
	sendUDP(40703, "d")
	if got := waitUDPEcho(40703); got != "if=30:d" {
		t.Fatalf("resumed UDP = %q", got)
	}
	if _, err := eng2.RemoveRoute("b1", sidA); err != nil {
		t.Fatal(err)
	}
	sendUDP(40703, "stale-remove")
	_ = waitPacket(t, dev2, func(b []byte) bool {
		ip := header.IPv4(b)
		if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4DstUnreachable && ic.Code() == header.ICMPv4PortUnreachable &&
			header.UDP(header.IPv4(ic.Payload()).Payload()).SourcePort() == 40703
	})
}
