package netstack

import (
	"context"
	"net/netip"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

// icmpEchoTimeout is how long a routed ping waits for its reply. At most defaultMaxICMPInFlight
// pings wait at once; more are dropped.
const icmpEchoTimeout = 3 * time.Second

// EchoDialer is an outbound dialer that also sends pings itself, on the same network its TCP and
// UDP sockets use (Android). Without it the stack uses the platform's own echo call (Windows).
type EchoDialer interface {
	// EchoTarget sends one ICMP echo request to dst and waits for the reply until ctx ends. It
	// returns the reply's TTL (hop limit) and data; ok is false when no reply came. It never
	// falls back to another network.
	EchoTarget(ctx context.Context, target nics.PinnedTarget, dst netip.Addr, ttl uint8, payload []byte) (replyTTL uint8, reply []byte, ok bool)
}

func (s *Stack) echoV4(dec Decision, dst netip.Addr, ttl uint8, payload []byte) (uint8, []byte, bool) {
	if ed, ok := s.cfg.Dialer.(EchoDialer); ok {
		return s.echoDialer(ed, dec, dst, ttl, payload)
	}
	if !dec.LocalV4.IsValid() {
		return 0, nil, false
	}
	return sendICMPEchoV4(dec.LocalV4, dst, ttl, uint32(icmpEchoTimeout.Milliseconds()), payload)
}

// canEchoV6: the platform's echo call needs a source address; an EchoDialer picks its own.
func (s *Stack) canEchoV6(dec Decision) bool {
	_, ok := s.cfg.Dialer.(EchoDialer)
	return ok || dec.LocalV6.IsValid()
}

func (s *Stack) echoV6(dec Decision, dst netip.Addr, hopLimit uint8, payload []byte) (uint8, []byte, bool) {
	if ed, ok := s.cfg.Dialer.(EchoDialer); ok {
		return s.echoDialer(ed, dec, dst, hopLimit, payload)
	}
	reply, ok := sendICMPEchoV6(dec.LocalV6, dst, hopLimit, uint32(icmpEchoTimeout.Milliseconds()), payload)
	return 64, reply, ok
}

func (s *Stack) echoDialer(ed EchoDialer, dec Decision, dst netip.Addr, ttl uint8, payload []byte) (uint8, []byte, bool) {
	ctx, cancel := context.WithTimeout(s.ctx, icmpEchoTimeout)
	defer cancel()
	return ed.EchoTarget(ctx, dec.Target(), dst, ttl, payload)
}
