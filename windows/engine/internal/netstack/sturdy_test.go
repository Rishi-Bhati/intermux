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

	"gvisor.dev/gvisor/pkg/tcpip/header"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

type scriptedTUN struct {
	mu      sync.Mutex
	reads   []func([]byte) (int, error)
	writes  [][]byte
	closed  atomic.Bool
	closeCh chan struct{}
}

func newScriptedTUN(reads ...func([]byte) (int, error)) *scriptedTUN {
	return &scriptedTUN{
		reads:   reads,
		closeCh: make(chan struct{}),
	}
}

func (s *scriptedTUN) Name() string        { return "InterMux" }
func (s *scriptedTUN) MTU() uint32         { return 1500 }
func (s *scriptedTUN) LUID() uint64        { return 2 }
func (s *scriptedTUN) IfIndex() uint32     { return 98 }
func (s *scriptedTUN) AddrV4() netip.Prefix { return netip.MustParsePrefix("198.19.0.1/24") }
func (s *scriptedTUN) AddrV6() netip.Prefix { return netip.MustParsePrefix("fd00:696d:7800::1/64") }
func (s *scriptedTUN) Stats() tun.Stats    { return tun.Stats{} }
func (s *scriptedTUN) CleanupRoutes() error { return nil }

func (s *scriptedTUN) Read(p []byte) (int, error) {
	s.mu.Lock()
	var fn func([]byte) (int, error)
	if len(s.reads) > 0 {
		fn = s.reads[0]
		s.reads = s.reads[1:]
	}
	s.mu.Unlock()
	if fn != nil {
		return fn(p)
	}
	<-s.closeCh
	return 0, errors.New("closed")
}

func (s *scriptedTUN) Write(p []byte) (int, error) {
	s.mu.Lock()
	s.writes = append(s.writes, append([]byte(nil), p...))
	s.mu.Unlock()
	return len(p), nil
}

func (s *scriptedTUN) Close() error {
	if s.closed.CompareAndSwap(false, true) {
		close(s.closeCh)
	}
	return nil
}

func TestSturdyLinkEndpointDropsOversizedAndRetriesTransient(t *testing.T) {
	dnsPkt, _, _ := BuildUDPPacket(
		netip.MustParseAddrPort("198.19.0.1:43001"),
		netip.MustParseAddrPort("198.19.0.2:53"),
		dns.BuildProbeQuery(),
	)

	dev := newScriptedTUN(
		func([]byte) (int, error) { return 0, io.ErrShortBuffer },
		func([]byte) (int, error) { return 0, errors.New("transient io glitch") },
		func(p []byte) (int, error) {
			copy(p, dnsPkt)
			return len(dnsPkt), nil
		},
	)

	dnsSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer dnsSrv.Close()
	dnsPort := dnsSrv.LocalAddr().(*net.UDPAddr).Port
	go func() {
		buf := make([]byte, 512)
		n, addr, err := dnsSrv.ReadFrom(buf)
		if err != nil || n < 12 {
			return
		}
		resp := append([]byte(nil), buf[:n]...)
		binary.BigEndian.PutUint16(resp[2:4], 0x8180)
		_, _ = dnsSrv.WriteTo(resp, addr)
	}()

	var errCalled atomic.Bool
	stk, err := New(Config{
		Device:     dev,
		Resolver:   &testResolver{dnsPort: dnsPort},
		Dialer:     &localLoopDialer{dnsPort: dnsPort},
		DNS:        dns.NewManager(&localLoopDialer{dnsPort: dnsPort}),
		Counters:   counters.NewRegistry(),
		Shaping:    shaping.NewManager(),
		OnTUNError: func(err error) {
			if err != nil {
				errCalled.Store(true)
			}
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer stk.Close()

	// Wait for the valid packet after oversized + transient error to be answered.
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		dev.mu.Lock()
		nWrites := len(dev.writes)
		dev.mu.Unlock()
		if nWrites > 0 {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	dev.mu.Lock()
	nWrites := len(dev.writes)
	dev.mu.Unlock()
	if nWrites == 0 {
		t.Fatal("expected packet loop to survive oversized + transient error and answer subsequent packet")
	}
	if stk.ep.oversizedDrops.Load() != 1 {
		t.Fatalf("expected 1 oversized drop, got %d", stk.ep.oversizedDrops.Load())
	}
	if errCalled.Load() {
		t.Fatal("did not expect OnTUNError for transient/oversized errors")
	}
}

func TestNetstackPort53TCPDNSForwarding(t *testing.T) {
	// Framed RFC 1035 TCP DNS stub server.
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	tcpDNSPort := ln.Addr().(*net.TCPAddr).Port
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				var lenBuf [2]byte
				if _, err := io.ReadFull(conn, lenBuf[:]); err != nil {
					return
				}
				n := int(binary.BigEndian.Uint16(lenBuf[:]))
				msg := make([]byte, n)
				if _, err := io.ReadFull(conn, msg); err != nil {
					return
				}
				binary.BigEndian.PutUint16(msg[2:4], 0x8180)
				_, _ = conn.Write(lenBuf[:])
				_, _ = conn.Write(msg)
			}(c)
		}
	}()

	dev := newFakeTUNDevice()
	dialer := &tcpRedirectDialer{port: tcpDNSPort}
	stk, err := New(Config{
		Device:   dev,
		Resolver: &testResolver{},
		Dialer:   dialer,
		DNS:      dns.NewManager(dialer),
		Counters: counters.NewRegistry(),
		Shaping:  shaping.NewManager(),
	})
	if err != nil {
		t.Fatal(err)
	}
	defer stk.Close()

	src := netip.MustParseAddrPort("198.19.0.1:44001")
	dst := netip.MustParseAddrPort("198.19.0.2:53")
	dev.inCh <- buildTCPSYN(src, dst, 9000)

	synAck := waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		if b[0]>>4 != 4 {
			return false
		}
		ip := header.IPv4(b)
		if ip.TransportProtocol() != header.TCPProtocolNumber {
			return false
		}
		tcph := header.TCP(ip.Payload())
		return tcph.DestinationPort() == 44001 && tcph.Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
	})
	srvSeq := header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()

	q := dns.BuildProbeQuery()
	framed := make([]byte, 2+len(q))
	binary.BigEndian.PutUint16(framed[:2], uint16(len(q)))
	copy(framed[2:], q)
	dev.inCh <- buildTCPAckDataFin(src, dst, 9001, srvSeq+1, header.TCPFlagAck|header.TCPFlagPsh|header.TCPFlagFin, framed)

	var got []byte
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
			if tcph.DestinationPort() == 44001 && len(tcph.Payload()) > 0 {
				got = append(got, tcph.Payload()...)
				if len(got) >= 2+len(q) && dns.IsValidProbeReply(got[2:]) {
					return
				}
			}
		case <-deadline:
			t.Fatalf("timed out waiting for TCP DNS reply, got %x", got)
		}
	}
}

func TestSturdyLinkEndpointFatalRecreatesOnceAndReportsError(t *testing.T) {
	dnsPkt, _, _ := BuildUDPPacket(
		netip.MustParseAddrPort("198.19.0.1:43002"),
		netip.MustParseAddrPort("198.19.0.2:53"),
		dns.BuildProbeQuery(),
	)

	dnsSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer dnsSrv.Close()
	dnsPort := dnsSrv.LocalAddr().(*net.UDPAddr).Port
	go func() {
		buf := make([]byte, 512)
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

	dev1 := newScriptedTUN(
		func([]byte) (int, error) { return 0, tun.ErrSessionDead },
	)
	dev2 := newScriptedTUN(
		func(p []byte) (int, error) {
			copy(p, dnsPkt)
			return len(dnsPkt), nil
		},
		func([]byte) (int, error) { return 0, tun.ErrSessionDead },
	)

	var recreateCalls atomic.Int32
	errCh := make(chan string, 4)
	stk, err := New(Config{
		Device:   dev1,
		Resolver: &testResolver{dnsPort: dnsPort},
		Dialer:   &localLoopDialer{dnsPort: dnsPort},
		DNS:      dns.NewManager(&localLoopDialer{dnsPort: dnsPort}),
		RecreateTUN: func(ctx context.Context) (tun.Device, error) {
			recreateCalls.Add(1)
			return dev2, nil
		},
		OnTUNError: func(err error) {
			if err == nil {
				errCh <- ""
			} else {
				errCh <- err.Error()
			}
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer stk.Close()

	// Expect nil clear after successful recreation, then fatal error on second session death.
	var gotClear, gotFatal bool
	deadline := time.After(2 * time.Second)
	for !(gotClear && gotFatal) {
		select {
		case msg := <-errCh:
			if msg == "" {
				gotClear = true
			} else {
				gotFatal = true
			}
		case <-deadline:
			t.Fatalf("timed out waiting for recreate+fatal sequence: gotClear=%v gotFatal=%v", gotClear, gotFatal)
		}
	}
	if recreateCalls.Load() != 1 {
		t.Fatalf("expected exactly 1 recreate attempt, got %d", recreateCalls.Load())
	}

	// Verify dev2 handled the valid packet before its fatal error.
	writeDeadline := time.Now().Add(2 * time.Second)
	nWrites := 0
	for time.Now().Before(writeDeadline) {
		dev2.mu.Lock()
		nWrites = len(dev2.writes)
		dev2.mu.Unlock()
		if nWrites > 0 {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	if nWrites == 0 {
		t.Fatal("expected recreated device to forward DNS response before second fatal error")
	}
}

type fullRingTUN struct {
	scriptedTUN
}

func (f *fullRingTUN) Write(p []byte) (int, error) {
	return 0, tun.ErrRingFull
}

func TestSturdyLinkEndpointRingFullWriteDropsAndCounts(t *testing.T) {
	dev := &fullRingTUN{scriptedTUN: *newScriptedTUN()}
	stk, err := New(Config{
		Device:   dev,
		Resolver: &testResolver{},
		Dialer:   &localLoopDialer{},
	})
	if err != nil {
		t.Fatal(err)
	}
	defer stk.Close()

	stk.writeUDPReply(
		netip.MustParseAddrPort("1.1.1.1:53"),
		netip.MustParseAddrPort("198.19.0.1:41000"),
		[]byte("drop-me"),
	)
	if stk.ep.txDrops.Load() != 1 {
		t.Fatalf("expected 1 txDrop on ErrRingFull, got %d", stk.ep.txDrops.Load())
	}
}

type tcpRedirectDialer struct {
	port int
}

func (d *tcpRedirectDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	return (&net.Dialer{}).DialContext(ctx, "tcp4", net.JoinHostPort("127.0.0.1", strconvItoa(d.port)))
}

func (d *tcpRedirectDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	return net.ListenPacket("udp4", "127.0.0.1:0")
}

func strconvItoa(n int) string {
	if n == 0 {
		return "0"
	}
	var b [16]byte
	i := len(b)
	for n > 0 {
		i--
		b[i] = byte('0' + n%10)
		n /= 10
	}
	return string(b[i:])
}
