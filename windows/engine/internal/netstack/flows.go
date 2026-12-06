package netstack

import "sync"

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
