package netstack

import (
	"context"
	"net"
	"net/netip"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
)

const (
	DefaultUDPIdleTimeout    = 90 * time.Second
	DefaultMaxPendingPackets = 64
	DefaultSendQueueSize     = 128
)

// NATKey uniquely identifies an active UDP flow in the NAT table by (app src, dst).
type NATKey struct {
	Src netip.AddrPort
	Dst netip.AddrPort
}

// Normalized returns a canonical NATKey with unmapped IP addresses.
func (k NATKey) Normalized() NATKey {
	return NATKey{
		Src: netip.AddrPortFrom(k.Src.Addr().Unmap(), k.Src.Port()),
		Dst: netip.AddrPortFrom(k.Dst.Addr().Unmap(), k.Dst.Port()),
	}
}

// NATState represents the lifecycle state of a NATEntry.
type NATState int

const (
	NATPending NATState = iota
	NATActive
	NATClosed
)

// NATConfig configures a NATTable.
type NATConfig struct {
	IdleTimeout time.Duration
	MaxPending  int
	Now         func() time.Time
}

// NATEntry holds per-flow UDP NAT state, pending packet queue, and outgoing socket.
type NATEntry struct {
	Key        NATKey
	maxPending int
	doneCh     chan struct{}

	mu         sync.Mutex
	state      NATState
	pending    [][]byte
	dropped    uint64
	lastActive time.Time
	sendCh     chan []byte
	remote     net.PacketConn
	flow       *counters.FlowTracker
	cancel     context.CancelFunc
}

// EnqueueOrSend either queues pkt while owner lookup is pending (up to MaxPending, dropping excess)
// or returns the active send channel for non-blocking forwarding.
func (e *NATEntry) EnqueueOrSend(pkt []byte, now time.Time) (queued bool, sendCh chan<- []byte, doneCh <-chan struct{}, dropped bool) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.state == NATClosed {
		return false, nil, e.doneCh, false
	}
	e.lastActive = now
	if e.state == NATPending {
		if len(e.pending) >= e.maxPending {
			e.dropped++
			return false, nil, e.doneCh, true
		}
		cp := make([]byte, len(pkt))
		copy(cp, pkt)
		e.pending = append(e.pending, cp)
		return true, nil, e.doneCh, false
	}
	return false, e.sendCh, e.doneCh, false
}

// Activate transitions a pending NATEntry to active, returning queued packets and the send channel.
func (e *NATEntry) Activate(remote net.PacketConn, flow *counters.FlowTracker, cancel context.CancelFunc, now time.Time, sendQueueSize int) ([][]byte, <-chan []byte, bool) {
	if sendQueueSize <= 0 {
		sendQueueSize = DefaultSendQueueSize
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.state != NATPending {
		return nil, nil, false
	}
	ch := make(chan []byte, sendQueueSize)
	e.state = NATActive
	e.remote = remote
	e.flow = flow
	e.cancel = cancel
	e.sendCh = ch
	e.lastActive = now
	queued := e.pending
	e.pending = nil
	return queued, ch, true
}

// Touch refreshes lastActive when downstream traffic arrives.
func (e *NATEntry) Touch(now time.Time) {
	e.mu.Lock()
	if e.state != NATClosed {
		e.lastActive = now
	}
	e.mu.Unlock()
}

// PendingLen returns the number of currently queued pending packets.
func (e *NATEntry) PendingLen() int {
	e.mu.Lock()
	defer e.mu.Unlock()
	return len(e.pending)
}

// Dropped returns the number of packets dropped on this entry due to pending queue overflow.
func (e *NATEntry) Dropped() uint64 {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.dropped
}

// State returns the current NATState.
func (e *NATEntry) State() NATState {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.state
}

// Close closes the NAT entry, cancels goroutines, closes the socket, and closes the flow tracker.
func (e *NATEntry) Close() {
	e.mu.Lock()
	if e.state == NATClosed {
		e.mu.Unlock()
		return
	}
	e.state = NATClosed
	e.pending = nil
	close(e.doneCh)
	cancel := e.cancel
	remote := e.remote
	flow := e.flow
	e.cancel = nil
	e.remote = nil
	e.flow = nil
	e.sendCh = nil
	e.mu.Unlock()

	if cancel != nil {
		cancel()
	}
	if remote != nil {
		_ = remote.Close()
	}
	if flow != nil {
		flow.Close()
	}
}

// NATTable manages active and pending UDP NAT sessions keyed by (src, dst).
type NATTable struct {
	idleTimeout time.Duration
	maxPending  int
	now         func() time.Time

	mu      sync.Mutex
	entries map[NATKey]*NATEntry
	dropped atomic.Uint64
}

// NewNATTable constructs an initialized NATTable.
func NewNATTable(cfg NATConfig) *NATTable {
	if cfg.IdleTimeout <= 0 {
		cfg.IdleTimeout = DefaultUDPIdleTimeout
	}
	if cfg.MaxPending <= 0 {
		cfg.MaxPending = DefaultMaxPendingPackets
	}
	if cfg.Now == nil {
		cfg.Now = time.Now
	}
	return &NATTable{
		idleTimeout: cfg.IdleTimeout,
		maxPending:  cfg.MaxPending,
		now:         cfg.Now,
		entries:     make(map[NATKey]*NATEntry),
	}
}

// LookupOrCreate returns the existing non-expired entry or inserts a new pending entry.
// Any evicted expired entry is returned so the caller can Close() it outside table locks.
func (t *NATTable) LookupOrCreate(key NATKey) (entry *NATEntry, isNew bool, evicted *NATEntry) {
	key = key.Normalized()
	now := t.now()

	t.mu.Lock()
	if existing, ok := t.entries[key]; ok {
		existing.mu.Lock()
		expired := existing.state == NATClosed || now.Sub(existing.lastActive) >= t.idleTimeout
		if !expired {
			existing.lastActive = now
			existing.mu.Unlock()
			t.mu.Unlock()
			return existing, false, nil
		}
		existing.mu.Unlock()
		delete(t.entries, key)
		evicted = existing
	}

	e := &NATEntry{
		Key:        key,
		maxPending: t.maxPending,
		doneCh:     make(chan struct{}),
		state:      NATPending,
		lastActive: now,
	}
	t.entries[key] = e
	t.mu.Unlock()
	return e, true, evicted
}

// Get looks up a non-expired NATEntry without creating one.
func (t *NATTable) Get(key NATKey) (*NATEntry, bool) {
	key = key.Normalized()
	now := t.now()
	t.mu.Lock()
	e, ok := t.entries[key]
	if !ok {
		t.mu.Unlock()
		return nil, false
	}
	e.mu.Lock()
	expired := e.state == NATClosed || now.Sub(e.lastActive) >= t.idleTimeout
	e.mu.Unlock()
	if expired {
		t.mu.Unlock()
		return nil, false
	}
	t.mu.Unlock()
	return e, true
}

// RemoveIfSame removes entry from the table if it is still the registered entry for key.
func (t *NATTable) RemoveIfSame(key NATKey, entry *NATEntry) {
	key = key.Normalized()
	t.mu.Lock()
	if cur, ok := t.entries[key]; ok && cur == entry {
		delete(t.entries, key)
	}
	t.mu.Unlock()
	if entry != nil {
		entry.Close()
	}
}

// SweepExpired removes all entries whose idle time >= IdleTimeout and returns them for closing.
func (t *NATTable) SweepExpired() []*NATEntry {
	now := t.now()
	var expired []*NATEntry

	t.mu.Lock()
	for k, e := range t.entries {
		e.mu.Lock()
		isExp := e.state == NATClosed || now.Sub(e.lastActive) >= t.idleTimeout
		e.mu.Unlock()
		if isExp {
			delete(t.entries, k)
			expired = append(expired, e)
		}
	}
	t.mu.Unlock()
	return expired
}

// CloseAll removes and returns every entry in the table.
func (t *NATTable) CloseAll() []*NATEntry {
	t.mu.Lock()
	all := make([]*NATEntry, 0, len(t.entries))
	for k, e := range t.entries {
		delete(t.entries, k)
		all = append(all, e)
	}
	t.mu.Unlock()
	return all
}

// Len returns the number of entries currently stored in the table.
func (t *NATTable) Len() int {
	t.mu.Lock()
	defer t.mu.Unlock()
	return len(t.entries)
}

func (t *NATTable) RecordDrop() {
	t.dropped.Add(1)
}

func (t *NATTable) DroppedPackets() uint64 {
	return t.dropped.Load()
}
