package engine

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

type fakeNICProvider struct {
	list []nics.NICInfo
}

func (f *fakeNICProvider) List(ctx context.Context, includeAll bool) ([]nics.NICInfo, error) {
	return f.list, nil
}

func (f *fakeNICProvider) GetByName(ctx context.Context, name string) (nics.NICInfo, error) {
	for _, n := range f.list {
		if strings.EqualFold(n.Name, name) {
			return n, nil
		}
	}
	return nics.NICInfo{}, fmt.Errorf("not found: %s", name)
}

func (f *fakeNICProvider) DefaultPhysical(ctx context.Context) (nics.NICInfo, error) {
	for _, n := range f.list {
		if n.DefaultRoute && n.Up {
			return n, nil
		}
	}
	return f.list[0], nil
}

type fakePIDResolver struct {
	procs map[uint32]pidmap.ProcInfo
	udp   map[uint16]uint32
	tcp   map[uint16]uint32
}

func (f *fakePIDResolver) LookupTCP(srcIP netip.Addr, srcPort uint16, dstIP netip.Addr, dstPort uint16) (uint32, string, string, bool) {
	if pid, ok := f.tcp[srcPort]; ok {
		p := f.procs[pid]
		return pid, p.Exe, p.UserSID, true
	}
	return 0, "", "", false
}
func (f *fakePIDResolver) LookupUDP(srcIP netip.Addr, srcPort uint16) (uint32, string, string, bool) {
	if pid, ok := f.udp[srcPort]; ok {
		p := f.procs[pid]
		return pid, p.Exe, p.UserSID, true
	}
	return 0, "", "", false
}
func (f *fakePIDResolver) InspectPID(pid uint32) (pidmap.ProcInfo, bool) {
	p, ok := f.procs[pid]
	return p, ok
}
func (f *fakePIDResolver) SnapshotProcs() []pidmap.ProcInfo {
	var out []pidmap.ProcInfo
	for _, p := range f.procs {
		out = append(out, p)
	}
	return out
}
func (f *fakePIDResolver) LivePIDs(pids []uint32) []uint32 {
	var live []uint32
	for _, pid := range pids {
		if _, ok := f.procs[pid]; ok {
			live = append(live, pid)
		}
	}
	return live
}
func (f *fakePIDResolver) TerminatePIDs(pids []uint32, expectedSID string, force bool) ([]uint32, []uint32) {
	return pids, nil
}

type recordingDialer struct {
	lastIfIndex uint32
}

func (d *recordingDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	d.lastIfIndex = ifIndex
	return (&net.Dialer{}).DialContext(ctx, network, addr)
}

func (d *recordingDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	d.lastIfIndex = ifIndex
	return net.ListenPacket("udp4", "127.0.0.1:0")
}

type fakeTUNDev struct {
	closed atomic.Bool
	closeC chan struct{}
}

func newFakeTUNDev() *fakeTUNDev {
	return &fakeTUNDev{closeC: make(chan struct{})}
}
func (d *fakeTUNDev) Name() string        { return "InterMux" }
func (d *fakeTUNDev) MTU() uint32         { return 1500 }
func (d *fakeTUNDev) LUID() uint64        { return 999 }
func (d *fakeTUNDev) IfIndex() uint32     { return 99 }
func (d *fakeTUNDev) AddrV4() netip.Prefix { return netip.MustParsePrefix("198.19.0.1/24") }
func (d *fakeTUNDev) AddrV6() netip.Prefix { return netip.MustParsePrefix("fd00:696d:7800::1/64") }
func (d *fakeTUNDev) Stats() tun.Stats    { return tun.Stats{} }
func (d *fakeTUNDev) CleanupRoutes() error { return nil }
func (d *fakeTUNDev) Read(p []byte) (int, error) {
	<-d.closeC
	return 0, errors.New("closed")
}
func (d *fakeTUNDev) Write(p []byte) (int, error) { return len(p), nil }
func (d *fakeTUNDev) Close() error {
	if d.closed.CompareAndSwap(false, true) {
		close(d.closeC)
	}
	return nil
}

// fakeVPNRouter keeps a route table of its own and, like the real router, adds a default route only
// where the table has none. The engine's network watcher calls it beside the test.
type fakeVPNRouter struct {
	mu      sync.Mutex
	table   map[uint64]bool // LUIDs of the adapters with an added default route
	added   []string
	removed []string
}

func (v *fakeVPNRouter) EnsureDefaultRoutes(ctx context.Context, nic nics.NICInfo, j *journal.Journal) ([]nics.VPNRouteHandle, error) {
	v.mu.Lock()
	defer v.mu.Unlock()
	if nic.DefaultRoute || v.table[nic.LUID] {
		return nil, nil
	}
	if v.table == nil {
		v.table = map[uint64]bool{}
	}
	v.table[nic.LUID] = true
	v.added = append(v.added, nic.Name)
	return []nics.VPNRouteHandle{{
		LUID:   nic.LUID,
		Prefix: netip.MustParsePrefix("0.0.0.0/0"),
		Metric: 4096,
	}}, nil
}

func (v *fakeVPNRouter) RemoveDefaultRoutes(handles []nics.VPNRouteHandle, j *journal.Journal) error {
	v.mu.Lock()
	defer v.mu.Unlock()
	for _, h := range handles {
		delete(v.table, h.LUID)
		v.removed = append(v.removed, fmt.Sprintf("%d:%s", h.LUID, h.Prefix))
	}
	return nil
}

// adapterGone does what Windows does when an adapter disappears: its routes go with it.
func (v *fakeVPNRouter) adapterGone(luid uint64) {
	v.mu.Lock()
	defer v.mu.Unlock()
	delete(v.table, luid)
}

// calls returns copies of what was added and removed so far.
func (v *fakeVPNRouter) calls() (added, removed []string) {
	v.mu.Lock()
	defer v.mu.Unlock()
	return slices.Clone(v.added), slices.Clone(v.removed)
}

// waitRemoved waits until every added route is gone again. A pass of the watcher that began before
// the last route left may add the default route once more and clears it at its end.
func (v *fakeVPNRouter) waitRemoved(t *testing.T, when string, atLeast int) {
	t.Helper()
	for end := time.Now().Add(5 * time.Second); ; time.Sleep(time.Millisecond) {
		added, removed := v.calls()
		if len(added) == len(removed) && len(removed) >= atLeast {
			return
		}
		if time.Now().After(end) {
			t.Fatalf("%s: added=%v removed=%v, want all removed and at least %d", when, added, removed, atLeast)
		}
	}
}

func TestFlowRoutingKillSwitchAndCrossSID(t *testing.T) {
	np := &fakeNICProvider{
		list: []nics.NICInfo{
			{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true},
			{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true},
		},
	}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\app.exe`, UserSID: "S-1-5-21-1-1001"},
			1001: {PID: 1001, PPID: 1000, Exe: `C:\Apps\child.exe`, UserSID: "S-1-5-21-1-1001"},
			2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\other.exe`, UserSID: "S-1-5-21-1-1002"},
		},
	}
	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &recordingDialer{},
	})
	defer eng.Close()

	// Cross-SID bind registration must be refused.
	if _, err := eng.BindRegister("b-bad", "Wi-Fi", `C:\Apps\other.exe`, []uint32{2000}, "S-1-5-21-1-1001", "keep", nil, nil, false); err == nil {
		t.Fatal("expected cross-SID BindRegister to fail")
	}

	// Same-SID bind registration succeeds and child inherits Wi-Fi (IfIndex 20).
	if _, err := eng.BindRegister("b1", "Wi-Fi", `C:\Apps\app.exe`, []uint32{1000}, "S-1-5-21-1-1001", "keep", nil, nil, false); err != nil {
		t.Fatalf("BindRegister failed: %v", err)
	}
	idx, iface, _, bound, err := eng.resolveFlow(1001, `C:\Apps\child.exe`, "S-1-5-21-1-1001")
	if err != nil || !bound || idx != 20 || iface != "Wi-Fi" {
		t.Fatalf("unexpected child flow resolution: idx=%d iface=%s bound=%v err=%v", idx, iface, bound, err)
	}

	// Unbound PID routes to DefaultPhysical (Ethernet, IfIndex 10).
	idx, iface, _, bound, err = eng.resolveFlow(9999, `C:\Apps\unbound.exe`, "S-1-5-21-1-1001")
	if err != nil || bound || idx != 10 || iface != "Ethernet" {
		t.Fatalf("unexpected unbound flow resolution: idx=%d iface=%s bound=%v err=%v", idx, iface, bound, err)
	}

	// Kill switch: bringing Wi-Fi down must fail closed, never fall back to Ethernet.
	np.list[1].Up = false
	if _, _, _, _, err := eng.resolveFlow(1000, `C:\Apps\app.exe`, "S-1-5-21-1-1001"); err == nil {
		t.Fatal("expected kill-switch error when bound interface goes down")
	}
}

func TestVerifyAndAdoptionLimit(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte("203.0.113.42\n"))
	}))
	defer srv.Close()

	dialer := &recordingDialer{}
	np := &fakeNICProvider{
		list: []nics.NICInfo{
			{Name: "Wi-Fi", IfIndex: 25, Kind: nics.KindWifi, Up: true, Bindable: true, DefaultRoute: true},
		},
	}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			500: {PID: 500, PPID: 1, Exe: `C:\app.exe`, UserSID: "S-1-5-21-1-1001"},
		},
	}
	eng := New(Config{
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      dialer,
		EnforceSID:  true,
		VerifyURL:   srv.URL,
	})
	defer eng.Close()

	res, err := eng.Verify("Wi-Fi")
	if err != nil || res.PublicIP == nil || *res.PublicIP != "203.0.113.42" || dialer.lastIfIndex != 25 {
		t.Fatalf("Verify failed: res=%+v err=%v lastIf=%d", res, err, dialer.lastIfIndex)
	}

	for i := 0; i < MaxAdoptionsPerUser; i++ {
		if _, err := eng.AdoptPIDs("", "Wi-Fi", `C:\app.exe`, []uint32{500}, "S-1-5-21-1-1001"); err != nil {
			t.Fatalf("AdoptPIDs #%d failed: %v", i, err)
		}
	}
	if _, err := eng.AdoptPIDs("", "Wi-Fi", `C:\app.exe`, []uint32{500}, "S-1-5-21-1-1001"); err == nil {
		t.Fatal("expected 21st adoption to be rejected")
	}
}

func TestLazyWintunLifecycleVPNRoutesAndRollback(t *testing.T) {
	np := &fakeNICProvider{
		list: []nics.NICInfo{
			{Name: "Ethernet", IfIndex: 10, LUID: 110, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"192.168.1.10/24"}},
			{Name: "VPN", IfIndex: 30, LUID: 130, Kind: nics.KindVPN, Up: true, Bindable: true, DefaultRoute: false, IPv4CIDRs: []string{"10.8.0.2/24"}},
		},
	}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			100: {PID: 100, PPID: 1, Exe: `C:\Apps\a.exe`, UserSID: "S-1-5-21-1-1001"},
			101: {PID: 101, PPID: 1, Exe: `C:\Apps\b.exe`, UserSID: "S-1-5-21-1-1001"},
		},
	}

	var openCalls atomic.Int32
	var shouldFail atomic.Bool
	var lastDev *fakeTUNDev
	vpn := &fakeVPNRouter{}
	jPath := filepath.Join(t.TempDir(), "journal.json")

	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &recordingDialer{},
		VPNRouter:   vpn,
		JournalPath: jPath,
		TUNOpener: func(cfg tun.Config) (tun.Device, error) {
			openCalls.Add(1)
			if shouldFail.Load() {
				return nil, errors.New("wintun boom")
			}
			lastDev = newFakeTUNDev()
			return lastDev, nil
		},
	})
	defer eng.Close()

	// 1. StartWintun does NOT open Wintun yet.
	if err := eng.StartWintun(1500); err != nil {
		t.Fatalf("StartWintun failed: %v", err)
	}
	if eng.TunUp() || openCalls.Load() != 0 {
		t.Fatalf("expected lazy Wintun to remain down after StartWintun")
	}

	// 2. Failed Wintun open on first BindRegister leaves zero half-made state.
	shouldFail.Store(true)
	if _, err := eng.BindRegister("b-fail", "VPN", `C:\Apps\a.exe`, []uint32{100}, "S-1-5-21-1-1001", "keep", nil, nil, false); err == nil {
		t.Fatal("expected BindRegister to fail when Wintun fails")
	}
	if eng.TunUp() {
		t.Fatal("expected tun_up false after failed BindRegister")
	}
	if st := eng.Status(); len(st["bindings"].([]BindingRecord)) != 0 || st["tun_error"] == "" {
		t.Fatalf("expected rolled-back bindings and reported tun_error, got %+v", st)
	}
	vpn.waitRemoved(t, "after the failed BindRegister", 1)

	// 3. First successful BindRegister opens Wintun once + adds VPN default route.
	shouldFail.Store(false)
	if _, err := eng.BindRegister("b1", "VPN", `C:\Apps\a.exe`, []uint32{100}, "S-1-5-21-1-1001", "keep", nil, nil, false); err != nil {
		t.Fatalf("BindRegister failed: %v", err)
	}
	if !eng.TunUp() || openCalls.Load() != 2 {
		t.Fatalf("expected Wintun up on first binding: up=%v calls=%d", eng.TunUp(), openCalls.Load())
	}

	// 4. Second binding/adoption is idempotent (does NOT reopen Wintun).
	if _, err := eng.AdoptPIDs("a1", "VPN", `C:\Apps\b.exe`, []uint32{101}, "S-1-5-21-1-1001"); err != nil {
		t.Fatalf("AdoptPIDs failed: %v", err)
	}
	if openCalls.Load() != 2 {
		t.Fatalf("expected idempotent Wintun open count 2, got %d", openCalls.Load())
	}

	if added, removed := vpn.calls(); len(added) != len(removed)+1 {
		t.Fatalf("expected one VPN route in place: added=%v removed=%v", added, removed)
	}

	// 5. Removing first binding keeps Wintun up and VPN route active.
	if _, err := eng.BindUnregister("b1", "", "", "S-1-5-21-1-1001"); err != nil {
		t.Fatal(err)
	}
	if !eng.TunUp() {
		t.Fatal("expected Wintun to remain up while adoption a1 is active")
	}

	// 6. Releasing last adoption tears down Wintun and removes VPN default route.
	if _, err := eng.ReleaseAdoption("a1", "S-1-5-21-1-1001"); err != nil {
		t.Fatal(err)
	}
	if eng.TunUp() || !lastDev.closed.Load() {
		t.Fatal("expected Wintun closed when last binding/adoption removed")
	}
	vpn.waitRemoved(t, "after the last binding on the VPN left", 2)
}

func TestTeardownIdleResetAndRecreateNoDeadlock(t *testing.T) {
	np := &fakeNICProvider{
		list: []nics.NICInfo{
			{Name: "Ethernet", IfIndex: 10, LUID: 110, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"192.168.1.10/24"}},
		},
	}
	live := map[uint32]bool{100: true}
	var liveMu sync.Mutex
	pr := &dynamicPIDResolver{
		base: &fakePIDResolver{
			procs: map[uint32]pidmap.ProcInfo{
				100: {PID: 100, PPID: 1, Exe: `C:\Apps\a.exe`, UserSID: "S-1-5-21-1-1001"},
			},
		},
		isLive: func(pid uint32) bool {
			liveMu.Lock()
			defer liveMu.Unlock()
			return live[pid]
		},
	}

	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &recordingDialer{},
		JournalPath: filepath.Join(t.TempDir(), "journal.json"),
		VPNRouter:   &fakeVPNRouter{},
		TUNOpener: func(cfg tun.Config) (tun.Device, error) {
			return newFakeTUNDev(), nil
		},
	})
	defer eng.Close()

	if err := eng.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	if _, err := eng.BindRegister("b1", "Ethernet", `C:\Apps\a.exe`, []uint32{100}, "S-1-5-21-1-1001", "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}
	if !eng.TunUp() {
		t.Fatal("expected tun_up true")
	}

	// TeardownIdle when PID 100 exits removes binding and closes Wintun.
	liveMu.Lock()
	live[100] = false
	liveMu.Unlock()
	eng.TeardownIdle(Caller{SID: "S-1-5-21-1-1001"})
	if eng.TunUp() {
		t.Fatal("expected tun_up false after TeardownIdle")
	}

	// Re-register and verify Reset tears down Wintun and concurrent recreateTUN does not deadlock.
	liveMu.Lock()
	live[100] = true
	liveMu.Unlock()
	if _, err := eng.BindRegister("b2", "Ethernet", `C:\Apps\a.exe`, []uint32{100}, "S-1-5-21-1-1001", "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}
	if !eng.TunUp() {
		t.Fatal("expected tun_up true after b2")
	}
	recCtx, recCancel := context.WithCancel(context.Background())
	eng.lockTUN()
	done := make(chan error, 1)
	go func() {
		_, rerr := eng.recreateTUN(recCtx)
		done <- rerr
	}()
	recCancel()
	if rerr := <-done; rerr == nil {
		t.Fatal("expected cancelled recreateTUN to abort instead of blocking")
	}
	eng.unlockTUN()

	eng.Reset(false, Caller{SID: "S-1-5-21-1-1001"})
	if eng.TunUp() {
		t.Fatal("expected tun_up false after Reset")
	}
}

type dynamicPIDResolver struct {
	base   *fakePIDResolver
	isLive func(uint32) bool
}

func (d *dynamicPIDResolver) LookupTCP(srcIP netip.Addr, srcPort uint16, dstIP netip.Addr, dstPort uint16) (uint32, string, string, bool) {
	return d.base.LookupTCP(srcIP, srcPort, dstIP, dstPort)
}
func (d *dynamicPIDResolver) LookupUDP(srcIP netip.Addr, srcPort uint16) (uint32, string, string, bool) {
	return d.base.LookupUDP(srcIP, srcPort)
}
func (d *dynamicPIDResolver) InspectPID(pid uint32) (pidmap.ProcInfo, bool) {
	return d.base.InspectPID(pid)
}
func (d *dynamicPIDResolver) SnapshotProcs() []pidmap.ProcInfo {
	return d.base.SnapshotProcs()
}
func (d *dynamicPIDResolver) LivePIDs(pids []uint32) []uint32 {
	var out []uint32
	for _, p := range pids {
		if d.isLive(p) {
			out = append(out, p)
		}
	}
	return out
}
func (d *dynamicPIDResolver) TerminatePIDs(pids []uint32, expectedSID string, force bool) ([]uint32, []uint32) {
	return d.base.TerminatePIDs(pids, expectedSID, force)
}

func TestResolveDNSRoutingForBoundUnboundAndSvchost(t *testing.T) {
	np := &fakeNICProvider{
		list: []nics.NICInfo{
			{
				Name:         "Ethernet",
				IfIndex:      10,
				Kind:         nics.KindEthernet,
				Up:           true,
				Bindable:     true,
				DefaultRoute: true,
				IPv4CIDRs:    []string{"192.168.1.50/24"},
				DNSServers:   []string{"192.168.1.1"},
			},
			{
				Name:       "VPN",
				IfIndex:    30,
				Kind:       nics.KindVPN,
				Up:         true,
				Bindable:   true,
				IPv4CIDRs:  []string{"10.8.0.2/24"},
				DNSServers: []string{"10.8.0.1"},
			},
		},
	}
	pr := &fakePIDResolver{
		procs: map[uint32]pidmap.ProcInfo{
			100: {PID: 100, Exe: `C:\Apps\bound.exe`, UserSID: "S-1-5-21-1-1001"},
			200: {PID: 200, Exe: `C:\Windows\System32\svchost.exe`, UserSID: "S-1-5-18"},
			300: {PID: 300, Exe: `C:\Apps\unbound.exe`, UserSID: "S-1-5-21-1-1001"},
		},
		udp: map[uint16]uint32{
			40100: 100,
			40200: 200,
			40300: 300,
		},
	}

	eng := New(Config{
		Mode:        "wintun",
		EnforceSID:  true,
		NICProvider: np,
		PIDLookup:   pr,
		Dialer:      &recordingDialer{},
	})
	defer eng.Close()

	if _, err := eng.BindRegister("b1", "VPN", `C:\Apps\bound.exe`, []uint32{100}, "S-1-5-21-1-1001", "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}

	dnsDst := netip.MustParseAddrPort("198.19.0.2:53")

	// Bound app port 53 -> VPN adapter + VPN DNS servers.
	decBound, err := eng.Resolve(17, netip.MustParseAddrPort("198.19.0.1:40100"), dnsDst)
	if err != nil || !decBound.IsDNS || decBound.IfIndex != 30 || decBound.DNSServers[0] != "10.8.0.1" {
		t.Fatalf("unexpected bound DNS decision: %+v err=%v", decBound, err)
	}

	// svchost.exe port 53 -> default adapter + default DNS servers.
	decSvc, err := eng.Resolve(17, netip.MustParseAddrPort("198.19.0.1:40200"), dnsDst)
	if err != nil || !decSvc.IsDNS || decSvc.IfIndex != 10 || !reflect.DeepEqual(decSvc.DNSServers, []string{"192.168.1.1", "1.1.1.1", "9.9.9.9"}) {
		t.Fatalf("unexpected svchost DNS decision: %+v err=%v", decSvc, err)
	}

	// Unbound app port 53 -> default adapter + default DNS servers.
	decUnbound, err := eng.Resolve(17, netip.MustParseAddrPort("198.19.0.1:40300"), dnsDst)
	if err != nil || !decUnbound.IsDNS || decUnbound.IfIndex != 10 || decUnbound.DNSServers[0] != "192.168.1.1" {
		t.Fatalf("unexpected unbound DNS decision: %+v err=%v", decUnbound, err)
	}
}

func TestLiveMembersMergesSortedWithoutDuplicates(t *testing.T) {
	got := liveMembers([]uint32{30, 10}, []uint32{10, 20})
	if len(got) != 3 || got[0] != 10 || got[1] != 20 || got[2] != 30 {
		t.Fatalf("liveMembers = %v", got)
	}
	if got := liveMembers(nil, nil); got == nil || len(got) != 0 {
		t.Fatalf("liveMembers(nil, nil) = %#v, want empty non-nil", got)
	}
}
