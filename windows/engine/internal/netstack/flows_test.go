package netstack

import (
	"io"
	"net"
	"net/netip"
	"testing"
	"time"

	"gvisor.dev/gvisor/pkg/tcpip/checksum"
	"gvisor.dev/gvisor/pkg/tcpip/header"
)

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func TestResetFlowsEndsTrackedTCPAndUDP(t *testing.T) {
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); _, _ = io.Copy(c, c) }()
		}
	}()
	udpSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer udpSrv.Close()
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := udpSrv.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = udpSrv.WriteTo(buf[:n], addr)
		}
	}()

	for _, track := range []bool{true, false} {
		dev := newFakeTUNDevice()
		stk, err := New(Config{Device: dev, Resolver: &testResolver{}, Dialer: &localLoopDialer{}, TrackFlows: track})
		if err != nil {
			t.Fatal(err)
		}
		client := netip.MustParseAddr("198.19.0.1")
		pub := netip.MustParseAddr("203.0.113.10")
		src := netip.AddrPortFrom(client, 40100)
		dst := netip.AddrPortFrom(pub, uint16(ln.Addr().(*net.TCPAddr).Port))
		dev.inCh <- buildTCPSYN(src, dst, 7000)
		synAck := waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
				return false
			}
			h := header.TCP(header.IPv4(b).Payload())
			return h.DestinationPort() == 40100 && h.Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
		})
		srvSeq := header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()
		dev.inCh <- buildTCPAckDataFin(src, dst, 7001, srvSeq+1, header.TCPFlagAck, nil)

		usrc := netip.AddrPortFrom(client, 40101)
		udst := netip.AddrPortFrom(pub, uint16(udpSrv.LocalAddr().(*net.UDPAddr).Port))
		pkt, _, _ := BuildUDPPacket(usrc, udst, []byte("ping"))
		dev.inCh <- pkt
		_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber
		})

		if !track {
			if stk.FlowCount() != 0 || stk.ResetFlows(func(Decision) bool { return true }) != 0 {
				t.Fatal("flows tracked with TrackFlows off")
			}
			_ = stk.Close()
			continue
		}
		waitFor(t, "two tracked flows", func() bool { return stk.FlowCount() == 2 })
		if n := stk.ResetFlows(func(d Decision) bool { return d.BindingID == "other" }); n != 0 {
			t.Fatalf("reset %d flows of another route", n)
		}
		if n := stk.ResetFlows(func(d Decision) bool { return d.BindingID == "b1" && d.PID == 1000 }); n != 2 {
			t.Fatalf("reset %d flows, want 2", n)
		}
		_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
				return false
			}
			h := header.TCP(header.IPv4(b).Payload())
			return h.DestinationPort() == 40100 && h.Flags().Contains(header.TCPFlagRst)
		})
		waitFor(t, "the UDP session to go", func() bool { return stk.NAT().Len() == 0 && stk.FlowCount() == 0 })
		_ = stk.Close()
	}
}

// After ResetFlows a UDP session's 5-tuple answers with ICMP port unreachable (so a QUIC
// connection ends instead of carrying on over the new network), a new tuple works at once, and
// the old tuple works again after closedUDPReplies answers.
func TestResetUDPAnswersPortUnreachable(t *testing.T) {
	udpSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer udpSrv.Close()
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := udpSrv.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = udpSrv.WriteTo(buf[:n], addr)
		}
	}()

	dev := newFakeTUNDevice()
	stk, err := New(Config{Device: dev, Resolver: &testResolver{}, Dialer: &localLoopDialer{}, TrackFlows: true})
	if err != nil {
		t.Fatal(err)
	}
	defer stk.Close()
	client := netip.MustParseAddr("198.19.0.1")
	pub := netip.MustParseAddr("203.0.113.10")
	port := uint16(udpSrv.LocalAddr().(*net.UDPAddr).Port)
	udst := netip.AddrPortFrom(pub, port)

	isEcho := func(srcPort uint16) func([]byte) bool {
		return func(b []byte) bool {
			if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.UDPProtocolNumber {
				return false
			}
			return header.UDP(header.IPv4(b).Payload()).DestinationPort() == srcPort
		}
	}
	isUnreachable := func(srcPort uint16) func([]byte) bool {
		return func(b []byte) bool {
			ip := header.IPv4(b)
			if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
				return false
			}
			icmp := header.ICMPv4(ip.Payload())
			if icmp.Type() != header.ICMPv4DstUnreachable || icmp.Code() != header.ICMPv4PortUnreachable {
				return false
			}
			if ip.SourceAddress() != tcpipAddrFromNetip(pub) || ip.DestinationAddress() != tcpipAddrFromNetip(client) {
				return false
			}
			inner := header.IPv4(icmp.Payload())
			return header.UDP(inner.Payload()).SourcePort() == srcPort && header.UDP(inner.Payload()).DestinationPort() == port
		}
	}
	send := func(srcPort uint16) {
		pkt, _, _ := BuildUDPPacket(netip.AddrPortFrom(client, srcPort), udst, []byte("quic"))
		dev.inCh <- pkt
	}

	send(40200)
	_ = waitOutPacket(t, dev, 2*time.Second, isEcho(40200))
	waitFor(t, "one tracked flow", func() bool { return stk.FlowCount() == 1 })
	if n := stk.ResetFlows(func(Decision) bool { return true }); n != 1 {
		t.Fatalf("reset %d flows, want 1", n)
	}
	waitFor(t, "the UDP session to go", func() bool { return stk.NAT().Len() == 0 })

	for i := 0; i < closedUDPReplies; i++ {
		send(40200)
		_ = waitOutPacket(t, dev, 2*time.Second, isUnreachable(40200))
		if want := min(i, 1); stk.NAT().Len() != want { // the 40201 session after round 0
			t.Fatalf("%d sessions, want %d: a closed tuple opened a new session", stk.NAT().Len(), want)
		}
		// A new socket (new source port) is routed again at once.
		if i == 0 {
			send(40201)
			_ = waitOutPacket(t, dev, 2*time.Second, isEcho(40201))
		}
	}
	// The mark is used up: the old tuple gets a normal session again.
	send(40200)
	_ = waitOutPacket(t, dev, 2*time.Second, isEcho(40200))
	if stk.closedUDP.len() != 0 {
		t.Fatalf("%d closed marks left", stk.closedUDP.len())
	}
}

func TestClosedUDPSetExpires(t *testing.T) {
	var c closedUDPSet
	now := time.Unix(1000, 0)
	k := NATKey{Src: netip.MustParseAddrPort("198.19.0.1:1"), Dst: netip.MustParseAddrPort("203.0.113.1:443")}
	c.add(k, now)
	if !c.take(k, now.Add(closedUDPTTL-time.Second)) {
		t.Fatal("mark gone before its time")
	}
	if c.take(k, now.Add(closedUDPTTL)) {
		t.Fatal("mark outlived closedUDPTTL")
	}
	c.add(k, now)
	c.sweep(now.Add(closedUDPTTL))
	if c.len() != 0 {
		t.Fatal("sweep kept an expired mark")
	}
}

func TestBuildICMPv4DstUnreachable(t *testing.T) {
	inv, _, _ := BuildUDPPacket(netip.MustParseAddrPort("198.19.0.1:5000"), netip.MustParseAddrPort("203.0.113.1:443"), make([]byte, 1400))
	raw, err := BuildICMPv4DstUnreachable(netip.MustParseAddr("203.0.113.1"), netip.MustParseAddr("198.19.0.1"), header.ICMPv4PortUnreachable, inv)
	if err != nil {
		t.Fatal(err)
	}
	ip := header.IPv4(raw)
	if len(raw) != 576 || !ip.IsChecksumValid() {
		t.Fatalf("len %d, checksum valid %v", len(raw), ip.IsChecksumValid())
	}
	if ^checksum.Checksum(ip.Payload(), 0) != 0 {
		t.Fatal("bad ICMP checksum")
	}
	if _, err := BuildICMPv4DstUnreachable(netip.MustParseAddr("2001:db8::1"), netip.MustParseAddr("198.19.0.1"), 3, inv); err == nil {
		t.Fatal("accepted an IPv6 source")
	}
}
