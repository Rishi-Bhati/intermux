package pidmap

import (
	"net/netip"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

type fakeTableSource struct {
	mu       sync.Mutex
	tcpRows  [][]TCPRow
	udpRows  [][]UDPRow
	tcpReads atomic.Int32
	udpReads atomic.Int32
	readDelay time.Duration
}

func (f *fakeTableSource) ReadTCP(isV6 bool) ([]TCPRow, error) {
	if f.readDelay > 0 {
		time.Sleep(f.readDelay)
	}
	idx := int(f.tcpReads.Add(1)) - 1
	f.mu.Lock()
	defer f.mu.Unlock()
	if len(f.tcpRows) == 0 {
		return nil, nil
	}
	if idx >= len(f.tcpRows) {
		idx = len(f.tcpRows) - 1
	}
	return f.tcpRows[idx], nil
}

func (f *fakeTableSource) ReadUDP(isV6 bool) ([]UDPRow, error) {
	if f.readDelay > 0 {
		time.Sleep(f.readDelay)
	}
	idx := int(f.udpReads.Add(1)) - 1
	f.mu.Lock()
	defer f.mu.Unlock()
	if len(f.udpRows) == 0 {
		return nil, nil
	}
	if idx >= len(f.udpRows) {
		idx = len(f.udpRows) - 1
	}
	return f.udpRows[idx], nil
}

type fakeInspector struct {
	procs map[uint32]ProcInfo
}

func (f *fakeInspector) InspectPID(pid uint32) (ProcInfo, bool) {
	p, ok := f.procs[pid]
	return p, ok
}

func TestMatchersSkipSystemPIDsAndPickExact(t *testing.T) {
	src := netip.MustParseAddr("198.19.0.1")
	dst := netip.MustParseAddr("1.1.1.1")

	tcpRows := []TCPRow{
		{LocalAddr: src, LocalPort: 50000, RemoteAddr: netip.MustParseAddr("8.8.8.8"), RemotePort: 443, PID: 999},
		{LocalAddr: src, LocalPort: 50000, RemoteAddr: dst, RemotePort: 443, PID: 4},
	}
	if pid, ok := MatchTCPRow(tcpRows, src, 50000, dst, 443); ok {
		t.Fatalf("expected PID 4 (System) and mismatched remote not to match, got pid=%d", pid)
	}

	tcpRows = append(tcpRows, TCPRow{LocalAddr: src, LocalPort: 50000, RemoteAddr: dst, RemotePort: 443, PID: 1234})
	if pid, ok := MatchTCPRow(tcpRows, src, 50000, dst, 443); !ok || pid != 1234 {
		t.Fatalf("expected PID 1234, got pid=%d ok=%v", pid, ok)
	}

	udpRows := []UDPRow{
		{LocalAddr: netip.IPv4Unspecified(), LocalPort: 60000, PID: 4, CreateTimestamp: 9999},
		{LocalAddr: netip.IPv4Unspecified(), LocalPort: 60000, PID: 2000, CreateTimestamp: 100},
		{LocalAddr: src, LocalPort: 60000, PID: 2001, CreateTimestamp: 50},
		{LocalAddr: src, LocalPort: 60000, PID: 2002, CreateTimestamp: 200},
	}
	row, ok := MatchUDPRow(udpRows, src, 60000)
	if !ok || row.PID != 2002 {
		t.Fatalf("expected exact local IP + newest CreateTimestamp (2002), got %+v ok=%v", row, ok)
	}
}

func TestTableLookupWaitAndCoalescing(t *testing.T) {
	src := netip.MustParseAddr("198.19.0.1")
	dst := netip.MustParseAddr("93.184.216.34")

	// Table is empty for the first 2 reads, then populated on read 3 for 20 distinct ports.
	var finalRows []TCPRow
	for i := 0; i < 20; i++ {
		finalRows = append(finalRows, TCPRow{
			LocalAddr:  src,
			LocalPort:  uint16(40000 + i),
			RemoteAddr: dst,
			RemotePort: 443,
			PID:        uint32(3000 + i),
		})
	}
	fs := &fakeTableSource{
		readDelay: 2 * time.Millisecond,
		tcpRows: [][]TCPRow{
			nil,
			nil,
			finalRows,
		},
	}
	insp := &fakeInspector{procs: map[uint32]ProcInfo{}}
	for i := 0; i < 20; i++ {
		pid := uint32(3000 + i)
		insp.procs[pid] = ProcInfo{PID: pid, Exe: `c:\apps\app.exe`, UserSID: "S-1-5-21-1-1001", StartTime: 555}
	}

	tl := NewTableLookup(fs, insp, WaitConfig{
		NormalDeadline: 50 * time.Millisecond,
		LoadDeadline:   250 * time.Millisecond,
		LoadThreshold:  64,
		InitialBackoff: 1 * time.Millisecond,
		MaxBackoff:     10 * time.Millisecond,
	})

	var wg sync.WaitGroup
	errs := make(chan string, 20)
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func(idx int) {
			defer wg.Done()
			pid, exe, sid, ok := tl.LookupTCP(src, uint16(40000+idx), dst, 443)
			if !ok || pid != uint32(3000+idx) || exe == "" || sid == "" {
				errs <- "lookup failed"
			}
		}(i)
	}
	wg.Wait()
	close(errs)
	for msg := range errs {
		t.Fatal(msg)
	}

	reads := fs.tcpReads.Load()
	if reads > 6 {
		t.Fatalf("expected coalesced reads (<=6) for 20 concurrent waiters across 3 attempts, got %d", reads)
	}
}

func TestTableLookupLoadThresholdExtendsDeadline(t *testing.T) {
	src := netip.MustParseAddr("198.19.0.1")
	fs := &fakeTableSource{}
	tl := NewTableLookup(fs, nil, WaitConfig{
		NormalDeadline: 10 * time.Millisecond,
		LoadDeadline:   40 * time.Millisecond,
		LoadThreshold:  4,
		InitialBackoff: 1 * time.Millisecond,
		MaxBackoff:     5 * time.Millisecond,
	})

	// Under normal load (<4), deadline is ~10ms.
	start := time.Now()
	if _, _, _, ok := tl.LookupUDP(src, 12345); ok {
		t.Fatal("expected miss")
	}
	normalElapsed := time.Since(start)
	if normalElapsed >= 30*time.Millisecond {
		t.Fatalf("normal deadline took too long: %v", normalElapsed)
	}

	// Simulate > LoadThreshold concurrent lookups in flight.
	tl.inFlight.Store(10)
	start = time.Now()
	if _, _, _, ok := tl.LookupUDP(src, 12345); ok {
		t.Fatal("expected miss")
	}
	loadElapsed := time.Since(start)
	tl.inFlight.Store(0)
	if loadElapsed < 35*time.Millisecond {
		t.Fatalf("expected extended load deadline (>=35ms), got %v", loadElapsed)
	}
}

func TestProcCacheDetectsPIDReuse(t *testing.T) {
	c := NewProcCache()
	c.Put(ProcInfo{PID: 500, StartTime: 1000, Exe: `c:\a.exe`, UserSID: "S-1"})
	if _, ok := c.Get(500, 1000); !ok {
		t.Fatal("expected hit for matching (pid, startTime)")
	}
	if _, ok := c.Get(500, 2000); ok {
		t.Fatal("expected miss when process StartTime changes (PID reused)")
	}
	if _, ok := c.Get(4, 1000); ok {
		t.Fatal("expected system PID 4 never cached")
	}
}

func TestUDPLookupRejectsPIDReuseViaCreateTimestamp(t *testing.T) {
	src := netip.MustParseAddr("198.19.0.1")
	const sockTS = int64(10_000_000_000)

	fs := &fakeTableSource{
		udpRows: [][]UDPRow{
			{
				{
					LocalAddr:       src,
					LocalPort:       53535,
					PID:             777,
					CreateTimestamp: sockTS,
				},
			},
		},
	}

	// Case 1: process started AFTER socket CreateTimestamp -> PID was reused -> reject attribution.
	reusedInsp := &fakeInspector{
		procs: map[uint32]ProcInfo{
			777: {PID: 777, StartTime: uint64(sockTS + 5_000_000), Exe: `c:\new\other.exe`, UserSID: "S-1-5-21-1-999"},
		},
	}
	tlReused := NewTableLookup(fs, reusedInsp, WaitConfig{
		NormalDeadline: 5 * time.Millisecond,
		InitialBackoff: 1 * time.Millisecond,
	})
	if pid, _, _, ok := tlReused.LookupUDP(src, 53535); ok {
		t.Fatalf("expected reused PID to be rejected, got pid=%d", pid)
	}

	// Case 2: process started BEFORE socket CreateTimestamp -> valid attribution.
	validInsp := &fakeInspector{
		procs: map[uint32]ProcInfo{
			777: {PID: 777, StartTime: uint64(sockTS - 5_000_000), Exe: `c:\apps\real.exe`, UserSID: "S-1-5-21-1-1001"},
		},
	}
	tlValid := NewTableLookup(fs, validInsp, WaitConfig{
		NormalDeadline: 5 * time.Millisecond,
		InitialBackoff: 1 * time.Millisecond,
	})
	pid, exe, sid, ok := tlValid.LookupUDP(src, 53535)
	if !ok || pid != 777 || exe != `c:\apps\real.exe` || sid != "S-1-5-21-1-1001" {
		t.Fatalf("expected valid attribution, got pid=%d exe=%q sid=%q ok=%v", pid, exe, sid, ok)
	}
}
