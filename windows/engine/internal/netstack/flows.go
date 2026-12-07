package netstack

import (
	"sync"
	"time"
)

// flowRegistry lists live TCP flows and UDP sessions with the decision that routed them, so the
// engine can end every flow of one app (Config.TrackFlows). Empty and lock-free when off.
type flowRegistry struct {
	mu   sync.Mutex
	next uint64
	m    map[uint64]trackedFlow
}

type trackedFlow struct {
	dec Decision
	h   *flowHandle
}

// flowHandle keeps an abort and the flow's own end apart: once untracked, a flow is never
// aborted, and untracking waits for an abort that already started.
type flowHandle struct {
	mu    sync.Mutex
	ended bool
	abort func()
}

func (h *flowHandle) end(abort bool) {
	h.mu.Lock()
	if !h.ended && abort {
		h.abort()
	}
	h.ended = true
	h.mu.Unlock()
}

func noUntrack() {}

// trackFlow records a live flow; the returned func forgets it. abort ends the flow at once
// (TCP: reset to the app and close the remote socket; UDP: drop the NAT session).
func (s *Stack) trackFlow(dec Decision, abort func()) func() {
	if !s.cfg.TrackFlows {
		return noUntrack
	}
	r := &s.flows
	r.mu.Lock()
	if r.m == nil {
		r.m = make(map[uint64]trackedFlow)
	}
	r.next++
	id := r.next
	h := &flowHandle{abort: abort}
	r.m[id] = trackedFlow{dec: dec, h: h}
	r.mu.Unlock()
	return func() {
		r.mu.Lock()
		delete(r.m, id)
		r.mu.Unlock()
		h.end(false)
	}
}

// ResetFlows ends every tracked flow whose decision matches: TCP flows get a reset (the app
// reconnects), UDP sessions are dropped (the next datagram is routed again). It returns how
// many flows were ended. Only works with Config.TrackFlows.
func (s *Stack) ResetFlows(match func(Decision) bool) int {
	r := &s.flows
	r.mu.Lock()
	var hit []*flowHandle
	for id, f := range r.m {
		if match(f.dec) {
			hit = append(hit, f.h)
			delete(r.m, id)
		}
	}
	r.mu.Unlock()
	for _, h := range hit {
		h.end(true)
	}
	return len(hit)
}

// FlowCount returns the number of tracked flows.
func (s *Stack) FlowCount() int {
	s.flows.mu.Lock()
	defer s.flows.mu.Unlock()
	return len(s.flows.m)
}

// SetLinkMTU changes the MTU the stack uses for the capture device (a new tun can come with
// another MTU without restarting the stack).
func (s *Stack) SetLinkMTU(mtu uint32) {
	if s.ep != nil {
		s.ep.SetMTU(mtu)
	}
}

// A UDP session ended by ResetFlows stays "closed" for a while: the app's next datagrams on that
// same 5-tuple get an ICMP port unreachable instead of a new session. Without it a QUIC
// connection just carries on over the new network (QUIC survives an address change), so the
// server keeps the connection it opened on the old network and, for example, an IP check still
// shows the old network's address. The error makes the app close the connection and open a new
// one, which takes the new path. The mark ends after closedUDPTTL or closedUDPReplies answers,
// so an app that insists on the same socket gets a normal session after a few packets.
const (
	closedUDPTTL     = 2 * time.Minute
	closedUDPReplies = 4
	closedUDPMax     = 4096
)

type closedUDP struct {
	until time.Time
	left  int
}

type closedUDPSet struct {
	mu sync.Mutex
	m  map[NATKey]closedUDP
}

func (c *closedUDPSet) add(key NATKey, now time.Time) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.m == nil {
		c.m = make(map[NATKey]closedUDP)
	}
	if len(c.m) >= closedUDPMax {
		c.sweepLocked(now)
		if len(c.m) >= closedUDPMax {
			return
		}
	}
	c.m[key] = closedUDP{until: now.Add(closedUDPTTL), left: closedUDPReplies}
}

// take reports whether key is marked closed, and counts one answer against it.
func (c *closedUDPSet) take(key NATKey, now time.Time) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	e, ok := c.m[key]
	if !ok {
		return false
	}
	if !now.Before(e.until) {
		delete(c.m, key)
		return false
	}
	e.left--
	if e.left <= 0 {
		delete(c.m, key)
	} else {
		c.m[key] = e
	}
	return true
}

func (c *closedUDPSet) sweep(now time.Time) {
	c.mu.Lock()
	c.sweepLocked(now)
	c.mu.Unlock()
}

func (c *closedUDPSet) sweepLocked(now time.Time) {
	for k, e := range c.m {
		if !now.Before(e.until) {
			delete(c.m, k)
		}
	}
}

func (c *closedUDPSet) len() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return len(c.m)
}
