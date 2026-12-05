package pidmap

import (
	"net/netip"
	"sync"
	"sync/atomic"
	"time"
)

const (
	DefaultNormalDeadline = 50 * time.Millisecond
	DefaultLoadDeadline   = 250 * time.Millisecond
	DefaultLoadThreshold  = 64
	DefaultInitialBackoff = 1 * time.Millisecond
	DefaultMaxBackoff     = 10 * time.Millisecond
	maxProcCacheEntries   = 4096
	pidReuseClockSlack    = int64(1_000_000) // 100 ms in 100-ns Windows FILETIME units
)

// IsPIDReused reports whether procStartTime is newer than socketCreateTS (beyond clock slack),
// indicating the PID was recycled after the UDP socket was created.
func IsPIDReused(socketCreateTS int64, procStartTime uint64) bool {
	if socketCreateTS <= 0 || procStartTime == 0 {
		return false
	}
	return procStartTime > uint64(socketCreateTS+pidReuseClockSlack)
}

// IsSystemPID reports whether pid belongs to Windows System Idle (0) or System (4).
func IsSystemPID(pid uint32) bool {
	return pid == 0 || pid == 4
}

// TCPRow represents one connection row from GetExtendedTcpTable (TCP_TABLE_OWNER_PID_CONNECTIONS).
type TCPRow struct {
	LocalAddr  netip.Addr
	LocalPort  uint16
	RemoteAddr netip.Addr
	RemotePort uint16
	State      uint32
	PID        uint32
}

// UDPRow represents one endpoint row from GetExtendedUdpTable (UDP_TABLE_OWNER_MODULE).
type UDPRow struct {
	LocalAddr       netip.Addr
	LocalPort       uint16
	PID             uint32
	CreateTimestamp int64
}

// TableSource supplies TCP/UDP connection/endpoint tables for matching and testing.
type TableSource interface {
	ReadTCP(isV6 bool) ([]TCPRow, error)
	ReadUDP(isV6 bool) ([]UDPRow, error)
}

// ProcessInspector resolves PID metadata (exe path, SID, process creation timestamp).
type ProcessInspector interface {
	InspectPID(pid uint32) (ProcInfo, bool)
}

// WaitConfig controls retry deadlines, load threshold, and exponential backoff.
type WaitConfig struct {
	NormalDeadline time.Duration
	LoadDeadline   time.Duration
	LoadThreshold  int64
	InitialBackoff time.Duration
	MaxBackoff     time.Duration
}

func (c WaitConfig) withDefaults() WaitConfig {
	if c.NormalDeadline <= 0 {
		c.NormalDeadline = DefaultNormalDeadline
	}
	if c.LoadDeadline <= 0 {
		c.LoadDeadline = DefaultLoadDeadline
	}
	if c.LoadThreshold <= 0 {
		c.LoadThreshold = DefaultLoadThreshold
	}
	if c.InitialBackoff <= 0 {
		c.InitialBackoff = DefaultInitialBackoff
	}
	if c.MaxBackoff <= 0 {
		c.MaxBackoff = DefaultMaxBackoff
	}
	return c
}

// MatchTCPRow matches a TCP connection strictly by (local addr, local port, remote addr, remote port),
// skipping PID 0 and 4. Allows unspecified local address only if remote addr+port match.
func MatchTCPRow(rows []TCPRow, srcIP netip.Addr, srcPort uint16, dstIP netip.Addr, dstPort uint16) (uint32, bool) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()

	var wildcardPID uint32
	for _, r := range rows {
		if IsSystemPID(r.PID) {
			continue
		}
		if r.LocalPort != srcPort || r.RemotePort != dstPort {
			continue
		}
		if r.RemoteAddr.Unmap() != dstIP {
			continue
		}
		lAddr := r.LocalAddr.Unmap()
		if lAddr == srcIP {
			return r.PID, true
		}
		if lAddr.IsUnspecified() && wildcardPID == 0 {
			wildcardPID = r.PID
		}
	}
	if wildcardPID != 0 {
		return wildcardPID, true
	}
	return 0, false
}

// MatchUDPRow matches a UDP socket by local port (+ local addr when not wildcard),
// skipping PID 0 and 4. Prefers exact IP matches over wildcard matches and newer CreateTimestamp.
func MatchUDPRow(rows []UDPRow, srcIP netip.Addr, srcPort uint16) (UDPRow, bool) {
	srcIP = srcIP.Unmap()

	var bestExact UDPRow
	hasExact := false
	var bestWildcard UDPRow
	hasWildcard := false

	for _, r := range rows {
		if IsSystemPID(r.PID) || r.LocalPort != srcPort {
			continue
		}
		lAddr := r.LocalAddr.Unmap()
		if lAddr == srcIP {
			if !hasExact || r.CreateTimestamp > bestExact.CreateTimestamp {
				bestExact = r
				hasExact = true
			}
			continue
		}
		if lAddr.IsUnspecified() {
			if !hasWildcard || r.CreateTimestamp > bestWildcard.CreateTimestamp {
				bestWildcard = r
				hasWildcard = true
			}
		}
	}
	if hasExact {
		return bestExact, true
	}
	if hasWildcard {
		return bestWildcard, true
	}
	return UDPRow{}, false
}

type tableReader[T any] struct {
	mu      sync.Mutex
	gen     uint64
	reading bool
	doneCh  chan struct{}
	rows    []T
	err     error
}

func (tr *tableReader[T]) currentGen() uint64 {
	tr.mu.Lock()
	g := tr.gen
	tr.mu.Unlock()
	return g
}

// readAfter ensures a table snapshot from generation > minGen, coalescing concurrent readers
// so one table read serves every waiting goroutine.
func (tr *tableReader[T]) readAfter(minGen uint64, joinInProgress bool, fetch func() ([]T, error)) ([]T, uint64, error) {
	tr.mu.Lock()
	if tr.gen > minGen && !tr.reading {
		rows, gen, err := tr.rows, tr.gen, tr.err
		tr.mu.Unlock()
		return rows, gen, err
	}
	if tr.reading {
		if joinInProgress || tr.gen >= minGen {
			ch := tr.doneCh
			tr.mu.Unlock()
			<-ch
			tr.mu.Lock()
			rows, gen, err := tr.rows, tr.gen, tr.err
			tr.mu.Unlock()
			return rows, gen, err
		}
		// Wait for current read to finish before triggering a fresh read after it.
		ch := tr.doneCh
		tr.mu.Unlock()
		<-ch
		return tr.readAfter(minGen, false, fetch)
	}

	tr.reading = true
	ch := make(chan struct{})
	tr.doneCh = ch
	tr.mu.Unlock()

	rows, err := fetch()

	tr.mu.Lock()
	tr.rows = rows
	tr.err = err
	tr.gen++
	gen := tr.gen
	tr.reading = false
	close(ch)
	tr.mu.Unlock()
	return rows, gen, err
}

type procCacheKey struct {
	pid       uint32
	startTime uint64
}

// ProcCache caches (pid, process creation time) -> ProcInfo to avoid PID reuse hazards.
type ProcCache struct {
	mu      sync.RWMutex
	entries map[procCacheKey]ProcInfo
}

func NewProcCache() *ProcCache {
	return &ProcCache{entries: make(map[procCacheKey]ProcInfo)}
}

func (c *ProcCache) Get(pid uint32, startTime uint64) (ProcInfo, bool) {
	if c == nil || IsSystemPID(pid) || startTime == 0 {
		return ProcInfo{}, false
	}
	c.mu.RLock()
	p, ok := c.entries[procCacheKey{pid: pid, startTime: startTime}]
	c.mu.RUnlock()
	return p, ok
}

func (c *ProcCache) Put(p ProcInfo) {
	if c == nil || IsSystemPID(p.PID) || p.StartTime == 0 {
		return
	}
	c.mu.Lock()
	if len(c.entries) >= maxProcCacheEntries {
		c.entries = make(map[procCacheKey]ProcInfo, maxProcCacheEntries/4)
	}
	c.entries[procCacheKey{pid: p.PID, startTime: p.StartTime}] = p
	c.mu.Unlock()
}

// TableLookup coordinates coalesced IP Helper table lookups with backoff and PID reuse checks.
type TableLookup struct {
	source    TableSource
	inspector ProcessInspector
	cfg       WaitConfig
	now       func() time.Time
	sleep     func(time.Duration)

	inFlight atomic.Int64
	tcpV4    tableReader[TCPRow]
	tcpV6    tableReader[TCPRow]
	udpV4    tableReader[UDPRow]
	udpV6    tableReader[UDPRow]
}

// NewTableLookup initializes a TableLookup using source and inspector.
func NewTableLookup(source TableSource, inspector ProcessInspector, cfg WaitConfig) *TableLookup {
	return &TableLookup{
		source:    source,
		inspector: inspector,
		cfg:       cfg.withDefaults(),
		now:       time.Now,
		sleep:     time.Sleep,
	}
}

func (l *TableLookup) InFlight() int64 {
	return l.inFlight.Load()
}

func (l *TableLookup) deadlineForLoad() time.Duration {
	if l.inFlight.Load() > l.cfg.LoadThreshold {
		return l.cfg.LoadDeadline
	}
	return l.cfg.NormalDeadline
}

// LookupTCP finds the owning PID, exe, and user SID for a TCP connection, retrying with
// coalesced table scans until found or deadline expiry.
func (l *TableLookup) LookupTCP(srcIP netip.Addr, srcPort uint16, dstIP netip.Addr, dstPort uint16) (uint32, string, string, bool) {
	l.inFlight.Add(1)
	defer l.inFlight.Add(-1)

	isV6 := srcIP.Unmap().Is6()
	tr := &l.tcpV4
	if isV6 {
		tr = &l.tcpV6
	}

	start := l.now()
	minGen := tr.currentGen()
	backoff := l.cfg.InitialBackoff
	first := true

	for {
		rows, gen, err := tr.readAfter(minGen, first, func() ([]TCPRow, error) {
			return l.source.ReadTCP(isV6)
		})
		first = false
		if err == nil {
			if pid, ok := MatchTCPRow(rows, srcIP, srcPort, dstIP, dstPort); ok && !IsSystemPID(pid) {
				info := l.inspect(pid)
				return pid, info.Exe, info.UserSID, true
			}
		}

		elapsed := l.now().Sub(start)
		dl := l.deadlineForLoad()
		if elapsed >= dl {
			return 0, "", "", false
		}
		wait := backoff
		if rem := dl - elapsed; wait > rem {
			wait = rem
		}
		l.sleep(wait)
		backoff *= 2
		if backoff > l.cfg.MaxBackoff {
			backoff = l.cfg.MaxBackoff
		}
		minGen = gen
	}
}

// LookupUDP finds the owning PID, exe, and user SID for a UDP socket, retrying with
// coalesced table scans until found or deadline expiry.
func (l *TableLookup) LookupUDP(srcIP netip.Addr, srcPort uint16) (uint32, string, string, bool) {
	l.inFlight.Add(1)
	defer l.inFlight.Add(-1)

	isV6 := srcIP.Unmap().Is6()
	tr := &l.udpV4
	if isV6 {
		tr = &l.udpV6
	}

	start := l.now()
	minGen := tr.currentGen()
	backoff := l.cfg.InitialBackoff
	first := true

	for {
		rows, gen, err := tr.readAfter(minGen, first, func() ([]UDPRow, error) {
			return l.source.ReadUDP(isV6)
		})
		first = false
		if err == nil {
			if row, ok := MatchUDPRow(rows, srcIP, srcPort); ok && !IsSystemPID(row.PID) {
				info := l.inspect(row.PID)
				if !IsPIDReused(row.CreateTimestamp, info.StartTime) {
					return row.PID, info.Exe, info.UserSID, true
				}
			}
		}

		elapsed := l.now().Sub(start)
		dl := l.deadlineForLoad()
		if elapsed >= dl {
			return 0, "", "", false
		}
		wait := backoff
		if rem := dl - elapsed; wait > rem {
			wait = rem
		}
		l.sleep(wait)
		backoff *= 2
		if backoff > l.cfg.MaxBackoff {
			backoff = l.cfg.MaxBackoff
		}
		minGen = gen
	}
}

func (l *TableLookup) inspect(pid uint32) ProcInfo {
	if l.inspector == nil || IsSystemPID(pid) {
		return ProcInfo{PID: pid}
	}
	if info, ok := l.inspector.InspectPID(pid); ok {
		return info
	}
	return ProcInfo{PID: pid}
}
