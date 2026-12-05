package netstack

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"net/netip"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"gvisor.dev/gvisor/pkg/tcpip/checksum"
	"gvisor.dev/gvisor/pkg/tcpip/header"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

func TestNATTableInsertLookupQueueLimitAndFakeClockExpiry(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	var mu sync.Mutex
	clock := func() time.Time {
		mu.Lock()
		defer mu.Unlock()
		return now
	}
	advance := func(d time.Duration) {
		mu.Lock()
		now = now.Add(d)
		mu.Unlock()
	}

	tbl := NewNATTable(NATConfig{
		IdleTimeout: 90 * time.Second,
		MaxPending:  64,
		Now:         clock,
	})

	key := NATKey{
		Src: netip.MustParseAddrPort("198.19.0.1:51000"),
		Dst: netip.MustParseAddrPort("1.1.1.1:443"),
	}

	entry, isNew, evicted := tbl.LookupOrCreate(key)
	if !isNew || evicted != nil || tbl.Len() != 1 {
		t.Fatalf("unexpected LookupOrCreate result: isNew=%v evicted=%v len=%d", isNew, evicted, tbl.Len())
	}

	// Enqueue 64 packets while pending -> all succeed; 65th..70th must drop.
	for i := 0; i < 64; i++ {
		queued, _, _, dropped := entry.EnqueueOrSend([]byte{byte(i)}, clock())
		if !queued || dropped {
			t.Fatalf("packet %d should be queued while pending", i)
		}
	}
	for i := 64; i < 70; i++ {
		queued, _, _, dropped := entry.EnqueueOrSend([]byte{byte(i)}, clock())
		if queued || !dropped {
			t.Fatalf("packet %d should drop after 64 pending limit", i)
		}
	}
	if entry.PendingLen() != 64 || entry.Dropped() != 6 {
		t.Fatalf("unexpected pending=%d dropped=%d", entry.PendingLen(), entry.Dropped())
	}

	// Lookup existing entry returns same pointer and refreshes idle timer.
	advance(50 * time.Second)
	if got, ok := tbl.Get(key); !ok || got != entry {
		t.Fatal("expected tbl.Get hit before expiry")
	}
	entry2, isNew2, _ := tbl.LookupOrCreate(key)
	if isNew2 || entry2 != entry {
		t.Fatal("expected existing entry lookup")
	}

	// Advance 50s (total 100s from start, but only 50s since refresh) -> still alive.
	advance(50 * time.Second)
	if exp := tbl.SweepExpired(); len(exp) != 0 {
		t.Fatalf("expected no expiry at 50s after touch, got %d", len(exp))
	}

	// Advance another 40s (90s idle since touch) -> expires!
	advance(40 * time.Second)
	if _, ok := tbl.Get(key); ok {
		t.Fatal("expected tbl.Get miss once idle timeout elapsed")
	}
	exp := tbl.SweepExpired()
	if len(exp) != 1 || exp[0] != entry {
		t.Fatalf("expected entry to expire at 90s, got %+v", exp)
	}
	exp[0].Close()
	if tbl.Len() != 0 {
		t.Fatalf("expected empty table after sweep, got %d", tbl.Len())
	}
}

func TestBuildPacketsChecksums(t *testing.T) {
	// IPv4 UDP packet.
	raw4, p4, err := BuildUDPPacket(
		netip.MustParseAddrPort("1.1.1.1:53"),
		netip.MustParseAddrPort("198.19.0.1:55555"),
		[]byte("hello-udp4"),
	)
	if err != nil || p4 != header.IPv4ProtocolNumber {
		t.Fatalf("BuildUDPPacket v4 failed: %v", err)
	}
	ip4 := header.IPv4(raw4)
	if !ip4.IsValid(len(raw4)) || !ip4.IsChecksumValid() {
		t.Fatal("invalid IPv4 header/checksum")
	}
	udp4 := header.UDP(ip4.Payload())
	if !udp4.IsChecksumValid(ip4.SourceAddress(), ip4.DestinationAddress(), checksum.Checksum(udp4.Payload(), 0)) {
		t.Fatal("invalid IPv4 UDP checksum")
	}

	// IPv6 UDP packet.
	raw6, p6, err := BuildUDPPacket(
		netip.MustParseAddrPort("[2001:4860:4860::8888]:443"),
		netip.MustParseAddrPort("[fd00:696d:7800::1]:55556"),
		[]byte("hello-udp6"),
	)
	if err != nil || p6 != header.IPv6ProtocolNumber {
		t.Fatalf("BuildUDPPacket v6 failed: %v", err)
	}
	ip6 := header.IPv6(raw6)
	if !ip6.IsValid(len(raw6)) {
		t.Fatal("invalid IPv6 header")
	}
	udp6 := header.UDP(ip6.Payload())
	if !udp6.IsChecksumValid(ip6.SourceAddress(), ip6.DestinationAddress(), checksum.Checksum(udp6.Payload(), 0)) {
		t.Fatal("invalid IPv6 UDP checksum")
	}

	// ICMPv6 Destination Unreachable.
	icmp6Pkt, err := BuildICMPv6DstUnreachable(
		netip.MustParseAddr("2001:4860:4860::8888"),
		netip.MustParseAddr("fd00:696d:7800::1"),
		header.ICMPv6NetworkUnreachable,
		raw6,
	)
	if err != nil {
		t.Fatalf("BuildICMPv6DstUnreachable failed: %v", err)
	}
	ip6u := header.IPv6(icmp6Pkt)
	if !ip6u.IsValid(len(icmp6Pkt)) {
		t.Fatal("invalid ICMPv6 wrapper IPv6 header")
	}
	ic6 := header.ICMPv6(ip6u.Payload())
	if ic6.Type() != header.ICMPv6DstUnreachable || ic6.Code() != header.ICMPv6NetworkUnreachable {
		t.Fatalf("unexpected ICMPv6 type/code: %d/%d", ic6.Type(), ic6.Code())
	}
	wantCsum := header.ICMPv6Checksum(header.ICMPv6ChecksumParams{
		Header: ic6,
		Src:    ip6u.SourceAddress(),
		Dst:    ip6u.DestinationAddress(),
	})
	if ic6.Checksum() != 0 {
		// Recompute with zeroed checksum field to verify.
		ic6Copy := append([]byte(nil), ic6...)
		header.ICMPv6(ic6Copy).SetChecksum(0)
		expected := header.ICMPv6Checksum(header.ICMPv6ChecksumParams{
			Header: header.ICMPv6(ic6Copy),
			Src:    ip6u.SourceAddress(),
			Dst:    ip6u.DestinationAddress(),
		})
		if ic6.Checksum() != expected {
			t.Fatalf("ICMPv6 checksum mismatch: got %x want %x (zero-check=%x)", ic6.Checksum(), expected, wantCsum)
		}
	}
}

type fakeTUNDevice struct {
	addrV4  netip.Prefix
	addrV6  netip.Prefix
	inCh    chan []byte
	outCh   chan []byte
	closed  atomic.Bool
	closeCh chan struct{}
}

func newFakeTUNDevice() *fakeTUNDevice {
	return &fakeTUNDevice{
		addrV4:  netip.MustParsePrefix("198.19.0.1/24"),
		addrV6:  netip.MustParsePrefix("fd00:696d:7800::1/64"),
		inCh:    make(chan []byte, 256),
		outCh:   make(chan []byte, 256),
		closeCh: make(chan struct{}),
	}
}

func (f *fakeTUNDevice) Name() string        { return "InterMux" }
func (f *fakeTUNDevice) MTU() uint32         { return 1500 }
func (f *fakeTUNDevice) LUID() uint64        { return 1 }
func (f *fakeTUNDevice) IfIndex() uint32     { return 99 }
func (f *fakeTUNDevice) AddrV4() netip.Prefix { return f.addrV4 }
func (f *fakeTUNDevice) AddrV6() netip.Prefix { return f.addrV6 }
func (f *fakeTUNDevice) Stats() tun.Stats    { return tun.Stats{} }
func (f *fakeTUNDevice) CleanupRoutes() error { return nil }

func (f *fakeTUNDevice) Read(p []byte) (int, error) {
	select {
	case pkt := <-f.inCh:
		if len(pkt) > len(p) {
			return 0, io.ErrShortBuffer
		}
		copy(p, pkt)
		return len(pkt), nil
	case <-f.closeCh:
		return 0, errors.New("closed")
	}
}

func (f *fakeTUNDevice) Write(p []byte) (int, error) {
	if f.closed.Load() {
		return 0, errors.New("closed")
	}
	cp := append([]byte(nil), p...)
	select {
	case f.outCh <- cp:
	default:
	}
	return len(p), nil
}

func (f *fakeTUNDevice) Close() error {
	if f.closed.CompareAndSwap(false, true) {
		close(f.closeCh)
	}
	return nil
}

type testResolver struct {
	delay       time.Duration
	hasGlobalV6 bool
	dnsPort     int
}

func (r *testResolver) Resolve(proto uint8, src, dst netip.AddrPort) (Decision, error) {
	if r.delay > 0 {
		time.Sleep(r.delay)
	}
	dec := Decision{
		PID:         1000,
		IfaceName:   "Wi-Fi",
		IfIndex:     20,
		IfIndex6:    20,
		LocalV4:     netip.MustParseAddr("127.0.0.1"),
		HasGlobalV6: r.hasGlobalV6,
		BindingID:   "b1",
		IsBound:     true,
		IsDNS:       dst.Port() == 53,
	}
	if dst.Port() == 53 {
		dec.DNSServers = []string{"127.0.0.1"}
	}
	return dec, nil
}

type localLoopDialer struct {
	dnsPort int
}

func (d *localLoopDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	_, port, _ := net.SplitHostPort(addr)
	return (&net.Dialer{}).DialContext(ctx, "tcp4", net.JoinHostPort("127.0.0.1", port))
}

func (d *localLoopDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		return nil, err
	}
	return &dnsRedirectPC{PacketConn: pc, dnsPort: d.dnsPort}, nil
}

type dnsRedirectPC struct {
	net.PacketConn
	dnsPort int
}

func (p *dnsRedirectPC) WriteTo(b []byte, addr net.Addr) (int, error) {
	u := *addr.(*net.UDPAddr)
	u.IP = net.ParseIP("127.0.0.1")
	if u.Port == 53 && p.dnsPort != 0 {
		u.Port = p.dnsPort
	}
	return p.PacketConn.WriteTo(b, &u)
}

func buildTCPSYN(src, dst netip.AddrPort, seq uint32) []byte {
	if src.Addr().Is4() {
		total := header.IPv4MinimumSize + header.TCPMinimumSize
		buf := make([]byte, total)
		s4 := tcpipAddrFromNetip(src.Addr())
		d4 := tcpipAddrFromNetip(dst.Addr())
		ip := header.IPv4(buf[:header.IPv4MinimumSize])
		ip.Encode(&header.IPv4Fields{
			TotalLength: uint16(total),
			TTL:         64,
			Protocol:    uint8(header.TCPProtocolNumber),
			SrcAddr:     s4,
			DstAddr:     d4,
		})
		ip.SetChecksum(^ip.CalculateChecksum())
		tcpHdr := header.TCP(buf[header.IPv4MinimumSize:])
		tcpHdr.Encode(&header.TCPFields{
			SrcPort:    src.Port(),
			DstPort:    dst.Port(),
			SeqNum:     seq,
			DataOffset: header.TCPMinimumSize,
			Flags:      header.TCPFlagSyn,
			WindowSize: 65535,
		})
		xsum := header.PseudoHeaderChecksum(header.TCPProtocolNumber, s4, d4, uint16(header.TCPMinimumSize))
		tcpHdr.SetChecksum(^tcpHdr.CalculateChecksum(xsum))
		return buf
	}

	total := header.IPv6MinimumSize + header.TCPMinimumSize
	buf := make([]byte, total)
	s6 := tcpipAddrFromNetip(src.Addr())
	d6 := tcpipAddrFromNetip(dst.Addr())
	ip := header.IPv6(buf[:header.IPv6MinimumSize])
	ip.Encode(&header.IPv6Fields{
		PayloadLength:     header.TCPMinimumSize,
		TransportProtocol: header.TCPProtocolNumber,
		HopLimit:          64,
		SrcAddr:           s6,
		DstAddr:           d6,
	})
	tcpHdr := header.TCP(buf[header.IPv6MinimumSize:])
	tcpHdr.Encode(&header.TCPFields{
		SrcPort:    src.Port(),
		DstPort:    dst.Port(),
		SeqNum:     seq,
		DataOffset: header.TCPMinimumSize,
		Flags:      header.TCPFlagSyn,
		WindowSize: 65535,
	})
	xsum := header.PseudoHeaderChecksum(header.TCPProtocolNumber, s6, d6, uint16(header.TCPMinimumSize))
	tcpHdr.SetChecksum(^tcpHdr.CalculateChecksum(xsum))
	return buf
}

func buildTCPAckDataFin(src, dst netip.AddrPort, seq, ack uint32, flags header.TCPFlags, payload []byte) []byte {
	tcpLen := header.TCPMinimumSize + len(payload)
	total := header.IPv4MinimumSize + tcpLen
	buf := make([]byte, total)
	s4 := tcpipAddrFromNetip(src.Addr())
	d4 := tcpipAddrFromNetip(dst.Addr())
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
	xsum := header.PseudoHeaderChecksum(header.TCPProtocolNumber, s4, d4, uint16(tcpLen))
	xsum = checksum.Combine(xsum, checksum.Checksum(payload, 0))
	tcpHdr.SetChecksum(^tcpHdr.CalculateChecksum(xsum))
	return buf
}

func buildICMPEchoReq(src, dst netip.Addr, ident, seq uint16, payload []byte) []byte {
	icmpLen := header.ICMPv4MinimumSize + len(payload)
	total := header.IPv4MinimumSize + icmpLen
	buf := make([]byte, total)
	s4 := tcpipAddrFromNetip(src)
	d4 := tcpipAddrFromNetip(dst)
	ip := header.IPv4(buf[:header.IPv4MinimumSize])
	ip.Encode(&header.IPv4Fields{
		TotalLength: uint16(total),
		TTL:         64,
		Protocol:    uint8(header.ICMPv4ProtocolNumber),
		SrcAddr:     s4,
		DstAddr:     d4,
	})
	ip.SetChecksum(^ip.CalculateChecksum())
	ic := header.ICMPv4(buf[header.IPv4MinimumSize:])
	ic.SetType(header.ICMPv4Echo)
	ic.SetIdent(ident)
	ic.SetSequence(seq)
	copy(buf[header.IPv4MinimumSize+header.ICMPv4MinimumSize:], payload)
	ic.SetChecksum(^checksum.Checksum(buf[header.IPv4MinimumSize:], 0))
	return buf
}

func waitOutPacket(t *testing.T, dev *fakeTUNDevice, timeout time.Duration, pred func([]byte) bool) []byte {
	t.Helper()
	deadline := time.After(timeout)
	for {
		select {
		case pkt := <-dev.outCh:
			if pred(pkt) {
				return pkt
			}
		case <-deadline:
			t.Fatal("timed out waiting for expected packet from netstack")
			return nil
		}
	}
}

func TestNetstackTCPDialRSTHalfCloseUDPDNSAndIPv6Refusal(t *testing.T) {
	// Local TCP echo server (with half-close support).
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	tcpPort := uint16(ln.Addr().(*net.TCPAddr).Port)
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				_, _ = io.Copy(conn, conn)
			}(c)
		}
	}()

	// Local UDP echo server.
	udpSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer udpSrv.Close()
	udpPort := uint16(udpSrv.LocalAddr().(*net.UDPAddr).Port)
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := udpSrv.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = udpSrv.WriteTo(append([]byte("pong:"), buf[:n]...), addr)
		}
	}()

	// Local DNS stub server.
	dnsSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer dnsSrv.Close()
	dnsPort := dnsSrv.LocalAddr().(*net.UDPAddr).Port
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := dnsSrv.ReadFrom(buf)
			if err != nil || n < 12 {
				return
			}
			resp := append([]byte(nil), buf[:n]...)
			binary.BigEndian.PutUint16(resp[2:4], 0x8180)
			_, _ = dnsSrv.WriteTo(resp, addr)
		}
	}()

	dev := newFakeTUNDevice()
	cnt := counters.NewRegistry()
	shp := shaping.NewManager()
	dnsMgr := dns.NewManager(&localLoopDialer{dnsPort: dnsPort})

	stk, err := New(Config{
		Device:   dev,
		Resolver: &testResolver{delay: 5 * time.Millisecond, hasGlobalV6: false, dnsPort: dnsPort},
		Dialer:   &localLoopDialer{dnsPort: dnsPort},
		DNS:      dnsMgr,
		Counters: cnt,
		Shaping:  shp,
	})
	if err != nil {
		t.Fatalf("netstack.New failed: %v", err)
	}
	defer stk.Close()

	clientIP := netip.MustParseAddr("198.19.0.1")
	pubIP := netip.MustParseAddr("203.0.113.10")

	// 1. TCP SYN to unreachable port -> immediate RST (dial-before-handshake).
	closedLn, _ := net.Listen("tcp4", "127.0.0.1:0")
	closedPort := uint16(closedLn.Addr().(*net.TCPAddr).Port)
	_ = closedLn.Close()

	dev.inCh <- buildTCPSYN(
		netip.AddrPortFrom(clientIP, 40001),
		netip.AddrPortFrom(pubIP, closedPort),
		1000,
	)
	rstPkt := waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.TCPProtocolNumber {
			return false
		}
		tcph := header.TCP(ip.Payload())
		return tcph.DestinationPort() == 40001 && tcph.Flags().Contains(header.TCPFlagRst)
	})
	if rstPkt == nil {
		t.Fatal("expected RST for refused dial")
	}

	// 2. IPv6 TCP SYN when adapter has no global IPv6 -> immediate RST.
	dev.inCh <- buildTCPSYN(
		netip.AddrPortFrom(netip.MustParseAddr("fd00:696d:7800::1"), 40002),
		netip.AddrPortFrom(netip.MustParseAddr("2001:4860:4860::8888"), 443),
		2000,
	)
	_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 6 {
			return false
		}
		ip6 := header.IPv6(b)
		if ip6.TransportProtocol() != header.TCPProtocolNumber {
			return false
		}
		tcph := header.TCP(ip6.Payload())
		return tcph.DestinationPort() == 40002 && tcph.Flags().Contains(header.TCPFlagRst)
	})

	// 3. Successful TCP handshake + data echo + half-close + counters.
	dstTCP := netip.AddrPortFrom(pubIP, tcpPort)
	srcTCP := netip.AddrPortFrom(clientIP, 40003)
	dev.inCh <- buildTCPSYN(srcTCP, dstTCP, 5000)

	synAck := waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.TCPProtocolNumber {
			return false
		}
		tcph := header.TCP(ip.Payload())
		return tcph.DestinationPort() == 40003 &&
			tcph.Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
	})
	srvSeq := header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()
	// Complete 3-way handshake ACK + send payload + FIN (half-close).
	dev.inCh <- buildTCPAckDataFin(srcTCP, dstTCP, 5001, srvSeq+1, header.TCPFlagAck|header.TCPFlagPsh|header.TCPFlagFin, []byte("hello-tcp"))

	var echoed string
	deadline := time.After(2 * time.Second)
	for {
		select {
		case b := <-dev.outCh:
			if b[0]>>4 != 4 {
				continue
			}
			ip := header.IPv4(b)
			if ip.TransportProtocol() != header.TCPProtocolNumber {
				continue
			}
			tcph := header.TCP(ip.Payload())
			if tcph.DestinationPort() != 40003 {
				continue
			}
			if len(tcph.Payload()) > 0 {
				echoed += string(tcph.Payload())
				dev.inCh <- buildTCPAckDataFin(srcTCP, dstTCP, 5001+uint32(len("hello-tcp"))+1, tcph.SequenceNumber()+uint32(len(tcph.Payload())), header.TCPFlagAck, nil)
			}
			if tcph.Flags().Contains(header.TCPFlagFin) && echoed == "hello-tcp" {
				goto tcpDone
			}
		case <-deadline:
			t.Fatalf("timed out waiting for TCP echo+FIN, echoed=%q", echoed)
		}
	}
tcpDone:
	if snap := cnt.Snapshot(); snap.Bindings["b1"].TXBytes == 0 || snap.Bindings["b1"].RXBytes == 0 {
		t.Fatalf("expected non-zero TCP counters, got %+v", snap.Bindings["b1"])
	}

	// 4. UDP NAT flow with pending queue -> echo reply back from dst.
	srcUDP := netip.AddrPortFrom(clientIP, 41001)
	dstUDP := netip.AddrPortFrom(pubIP, udpPort)
	for i := 0; i < 2; i++ {
		pkt, _, _ := BuildUDPPacket(srcUDP, dstUDP, []byte("hello"))
		dev.inCh <- pkt
	}
	_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.UDPProtocolNumber {
			return false
		}
		u := header.UDP(ip.Payload())
		return u.DestinationPort() == 41001 && string(u.Payload()) == "pong:hello"
	})

	// 5. IPv6 UDP when adapter lacks global IPv6 -> ICMPv6 Destination Unreachable.
	v6Src := netip.AddrPortFrom(netip.MustParseAddr("fd00:696d:7800::1"), 41002)
	v6Dst := netip.AddrPortFrom(netip.MustParseAddr("2001:4860:4860::8888"), 443)
	v6Pkt, _, _ := BuildUDPPacket(v6Src, v6Dst, []byte("quic-init"))
	dev.inCh <- v6Pkt
	_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 6 {
			return false
		}
		ip6 := header.IPv6(b)
		if ip6.TransportProtocol() != header.ICMPv6ProtocolNumber {
			return false
		}
		ic6 := header.ICMPv6(ip6.Payload())
		return ic6.Type() == header.ICMPv6DstUnreachable && ic6.Code() == header.ICMPv6NetworkUnreachable
	})

	// 6. Port 53 UDP DNS query to Wintun gateway IP (198.19.0.2:53) -> reply from 198.19.0.2:53.
	dnsSrc := netip.AddrPortFrom(clientIP, 42001)
	dnsDst := netip.AddrPortFrom(netip.MustParseAddr("198.19.0.2"), 53)
	dnsReq, _, _ := BuildUDPPacket(dnsSrc, dnsDst, dns.BuildProbeQuery())
	dev.inCh <- dnsReq
	_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.UDPProtocolNumber {
			return false
		}
		u := header.UDP(ip.Payload())
		return u.SourcePort() == 53 && u.DestinationPort() == 42001 &&
			netipAddrFromTCPIP(ip.SourceAddress()) == dnsDst.Addr() &&
			dns.IsValidProbeReply(u.Payload())
	})

	// 7. ICMPv4 Echo Request to Wintun gateway (198.19.0.2) -> local Echo Reply.
	dev.inCh <- buildICMPEchoReq(clientIP, netip.MustParseAddr("198.19.0.2"), 7, 1, []byte("ping"))
	_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4EchoReply && ic.Ident() == 7 && ic.Sequence() == 1
	})

	// 8. Port 53 IPv6 UDP DNS query to Wintun v6 gateway ([fd00:696d:7800::2]:53) works even when !HasGlobalV6.
	v6DNSSrc := netip.AddrPortFrom(netip.MustParseAddr("fd00:696d:7800::1"), 42002)
	v6DNSDst := netip.AddrPortFrom(netip.MustParseAddr("fd00:696d:7800::2"), 53)
	v6DNSReq, _, _ := BuildUDPPacket(v6DNSSrc, v6DNSDst, dns.BuildProbeQuery())
	dev.inCh <- v6DNSReq
	_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 6 {
			return false
		}
		ip6 := header.IPv6(b)
		if ip6.TransportProtocol() != header.UDPProtocolNumber {
			return false
		}
		u := header.UDP(ip6.Payload())
		return u.SourcePort() == 53 && u.DestinationPort() == 42002 &&
			netipAddrFromTCPIP(ip6.SourceAddress()) == v6DNSDst.Addr() &&
			dns.IsValidProbeReply(u.Payload())
	})
}

type blockingDialer struct {
	unblock chan struct{}
}

func (d *blockingDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	if d.unblock != nil {
		select {
		case <-d.unblock:
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}
	_, port, _ := net.SplitHostPort(addr)
	return (&net.Dialer{}).DialContext(ctx, "tcp4", net.JoinHostPort("127.0.0.1", port))
}

func (d *blockingDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	return net.ListenPacket("udp4", "127.0.0.1:0")
}

func TestNetstackTrueHalfCloseAndInFlightDialCap(t *testing.T) {
	// Server waits for client EOF, then writes "after-fin" before closing.
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	port := uint16(ln.Addr().(*net.TCPAddr).Port)
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				got, _ := io.ReadAll(conn)
				_, _ = conn.Write(append(got, []byte(":after-fin")...))
			}(c)
		}
	}()

	dev := newFakeTUNDevice()
	dialer := &blockingDialer{}
	stk, err := New(Config{
		Device:      dev,
		Resolver:    &testResolver{},
		Dialer:      dialer,
		Counters:    counters.NewRegistry(),
		Shaping:     shaping.NewManager(),
		MaxTCPDials: 2,
	})
	if err != nil {
		t.Fatal(err)
	}
	defer stk.Close()

	clientIP := netip.MustParseAddr("198.19.0.1")
	pubIP := netip.MustParseAddr("203.0.113.10")
	dst := netip.AddrPortFrom(pubIP, port)

	// Open 3 connections concurrently with MaxTCPDials=2 and leave first two open (no FIN yet).
	// Because dialSem is released after handshake, the 3rd must still succeed.
	var seqs [3]uint32
	for i := 0; i < 3; i++ {
		src := netip.AddrPortFrom(clientIP, uint16(45000+i))
		dev.inCh <- buildTCPSYN(src, dst, uint32(1000+i))
		synAck := waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			if b[0]>>4 != 4 {
				return false
			}
			ip := header.IPv4(b)
			if ip.TransportProtocol() != header.TCPProtocolNumber {
				return false
			}
			tcph := header.TCP(ip.Payload())
			return tcph.DestinationPort() == uint16(45000+i) &&
				tcph.Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
		})
		seqs[i] = header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()
		dev.inCh <- buildTCPAckDataFin(src, dst, uint32(1001+i), seqs[i]+1, header.TCPFlagAck|header.TCPFlagPsh, []byte("req"))
	}

	// Send FIN on connection 0; server should receive EOF and reply "req:after-fin".
	src0 := netip.AddrPortFrom(clientIP, 45000)
	dev.inCh <- buildTCPAckDataFin(src0, dst, 1001+3, seqs[0]+1, header.TCPFlagAck|header.TCPFlagFin, nil)

	var resp string
	deadline := time.After(2 * time.Second)
	for {
		select {
		case b := <-dev.outCh:
			if b[0]>>4 != 4 {
				continue
			}
			ip := header.IPv4(b)
			if ip.TransportProtocol() != header.TCPProtocolNumber {
				continue
			}
			tcph := header.TCP(ip.Payload())
			if tcph.DestinationPort() != 45000 {
				continue
			}
			if len(tcph.Payload()) > 0 {
				resp += string(tcph.Payload())
				dev.inCh <- buildTCPAckDataFin(src0, dst, 1005, tcph.SequenceNumber()+uint32(len(tcph.Payload())), header.TCPFlagAck, nil)
			}
			if tcph.Flags().Contains(header.TCPFlagFin) && resp == "req:after-fin" {
				goto halfCloseOK
			}
		case <-deadline:
			t.Fatalf("timed out waiting for true half-close reply, got %q", resp)
		}
	}
halfCloseOK:
	// Now verify dial semaphore rejects when MaxTCPDials (2) dials are blocked in flight.
	unblock := make(chan struct{})
	defer close(unblock)
	dev2 := newFakeTUNDevice()
	stk2, err := New(Config{
		Device:         dev2,
		Resolver:       &testResolver{},
		Dialer:         &blockingDialer{unblock: unblock},
		Counters:       counters.NewRegistry(),
		Shaping:        shaping.NewManager(),
		MaxTCPDials:    2,
		TCPDialTimeout: 2 * time.Second,
	})
	if err != nil {
		t.Fatal(err)
	}
	defer stk2.Close()

	for i := 0; i < 2; i++ {
		dev2.inCh <- buildTCPSYN(netip.AddrPortFrom(clientIP, uint16(46000+i)), dst, 100)
	}
	time.Sleep(40 * time.Millisecond)
	dev2.inCh <- buildTCPSYN(netip.AddrPortFrom(clientIP, 46002), dst, 100)
	_ = waitOutPacket(t, dev2, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.TCPProtocolNumber {
			return false
		}
		tcph := header.TCP(ip.Payload())
		return tcph.DestinationPort() == 46002 && tcph.Flags().Contains(header.TCPFlagRst)
	})
}
