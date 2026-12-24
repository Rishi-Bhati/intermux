package netstack

import (
	"context"
	"net/netip"
	"sync"
	"testing"
	"time"

	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/header"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

// echoingDialer answers pings itself. With hold set, no ping is ever answered: each waits for
// its context to end.
type echoingDialer struct {
	localLoopDialer
	hold bool

	mu       sync.Mutex
	targets  []uint32
	inFlight int
	most     int
	ended    int
}

func (d *echoingDialer) EchoTarget(ctx context.Context, target nics.PinnedTarget, dst netip.Addr, ttl uint8, payload []byte) (uint8, []byte, bool) {
	d.mu.Lock()
	d.targets = append(d.targets, target.IfIndex)
	d.inFlight++
	d.most = max(d.most, d.inFlight)
	d.mu.Unlock()
	if d.hold {
		<-ctx.Done()
	}
	d.mu.Lock()
	d.inFlight--
	d.ended++
	d.mu.Unlock()
	return 57, payload, !d.hold
}

func (d *echoingDialer) counts() (started, most, ended int) {
	d.mu.Lock()
	defer d.mu.Unlock()
	return len(d.targets), d.most, d.ended
}

func buildICMPv6EchoReq(src, dst netip.Addr, ident, seq uint16, payload []byte) []byte {
	raw, err := BuildICMPv6EchoReply(src, dst, 64, ident, seq, payload)
	if err != nil {
		panic(err)
	}
	ic := header.ICMPv6(raw[header.IPv6MinimumSize:])
	ic.SetType(header.ICMPv6EchoRequest)
	ic.SetChecksum(0)
	s, d := tcpip.AddrFrom16(src.As16()), tcpip.AddrFrom16(dst.As16())
	ic.SetChecksum(header.ICMPv6Checksum(header.ICMPv6ChecksumParams{Header: ic, Src: s, Dst: d}))
	return raw
}

func echoStack(t *testing.T, dialer nics.OutboundDialer, res FlowResolver) (*Stack, *fakeTUNDevice) {
	t.Helper()
	dev := newFakeTUNDevice()
	s, err := New(Config{Device: dev, Resolver: res, Dialer: dialer})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = s.Close() })
	return s, dev
}

func TestPingGoesThroughTheEchoDialer(t *testing.T) {
	d := &echoingDialer{}
	_, dev := echoStack(t, d, &testResolver{hasGlobalV6: true})

	dev.inCh <- buildICMPEchoReq(netip.MustParseAddr("198.19.0.1"), netip.MustParseAddr("203.0.113.9"), 7, 3, []byte("ping4"))
	waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		ip := header.IPv4(b)
		if b[0]>>4 != 4 || ip.TransportProtocol() != header.ICMPv4ProtocolNumber {
			return false
		}
		ic := header.ICMPv4(ip.Payload())
		return ic.Type() == header.ICMPv4EchoReply && ic.Ident() == 7 && ic.Sequence() == 3 && ip.TTL() == 57 &&
			ip.SourceAddress().String() == "203.0.113.9" && string(ic.Payload()) == "ping4"
	})

	// testResolver gives no IPv6 source address: the dialer does not need one.
	dev.inCh <- buildICMPv6EchoReq(netip.MustParseAddr("fd00::2"), netip.MustParseAddr("2001:db8::9"), 8, 4, []byte("ping6"))
	waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
		ip := header.IPv6(b)
		if b[0]>>4 != 6 || ip.TransportProtocol() != header.ICMPv6ProtocolNumber {
			return false
		}
		ic := header.ICMPv6(ip.Payload())
		return ic.Type() == header.ICMPv6EchoReply && ic.Ident() == 8 && ic.Sequence() == 4 && ip.HopLimit() == 57 &&
			ip.SourceAddress().String() == "2001:db8::9" && string(ic.Payload()) == "ping6"
	})
	d.mu.Lock()
	defer d.mu.Unlock()
	if len(d.targets) != 2 || d.targets[0] != 20 || d.targets[1] != 20 {
		t.Fatalf("pings left on %v, want the resolved network (20) twice", d.targets)
	}
}

func TestPingsInFlightAreBoundedAndEnd(t *testing.T) {
	d := &echoingDialer{hold: true}
	s, dev := echoStack(t, d, &testResolver{hasGlobalV6: true})
	for i := 0; i < 2*defaultMaxICMPInFlight; i++ {
		dev.inCh <- buildICMPEchoReq(netip.MustParseAddr("198.19.0.1"), netip.MustParseAddr("203.0.113.9"), 7, uint16(i), nil)
	}
	wait := func(what string, limit time.Duration, ok func() bool) {
		t.Helper()
		for end := time.Now().Add(limit); !ok(); time.Sleep(10 * time.Millisecond) {
			if time.Now().After(end) {
				started, most, ended := d.counts()
				t.Fatalf("%s: started %d, most at once %d, ended %d", what, started, most, ended)
			}
		}
	}
	wait("slots fill up", 2*time.Second, func() bool { n, _, _ := d.counts(); return n == defaultMaxICMPInFlight })
	// All of them time out, which frees their slots.
	wait("pings time out", icmpEchoTimeout+2*time.Second, func() bool { _, _, n := d.counts(); return n == defaultMaxICMPInFlight })
	if started, most, _ := d.counts(); started != defaultMaxICMPInFlight || most != defaultMaxICMPInFlight {
		t.Fatalf("started %d, most at once %d, want %d", started, most, defaultMaxICMPInFlight)
	}
	wait("slots are free again", time.Second, func() bool { return len(s.icmpSem) == 0 })

	// Closing the stack ends a waiting ping at once.
	dev.inCh <- buildICMPEchoReq(netip.MustParseAddr("198.19.0.1"), netip.MustParseAddr("203.0.113.9"), 7, 999, nil)
	wait("next ping starts", time.Second, func() bool { n, _, _ := d.counts(); return n == defaultMaxICMPInFlight+1 })
	_ = s.Close()
	wait("close ends it", time.Second, func() bool { _, _, n := d.counts(); return n == defaultMaxICMPInFlight+1 })
}
