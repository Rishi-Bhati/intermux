package engine

import (
	"encoding/json"
	"net/netip"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

const sidA = "S-1-5-21-1-1001"
const sidB = "S-1-5-21-1-1002"

var fakeNow = time.Date(2026, 12, 6, 12, 0, 0, 0, time.UTC)

func watchFixture(t *testing.T) (*Engine, *fakeNICProvider, *fakePIDResolver) {
	t.Helper()
	np := &fakeNICProvider{list: []nics.NICInfo{
		{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true},
		{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist")},
	}}
	pr := &fakePIDResolver{procs: map[uint32]pidmap.ProcInfo{
		1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\firefox.exe`, UserSID: sidA, StartTime: 111},
		2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\chat.exe`, UserSID: sidA, StartTime: 222},
		3000: {PID: 3000, PPID: 1, Exe: `C:\Apps\firefox.exe`, UserSID: sidB, StartTime: 333},
	}}
	eng := New(Config{
		Mode: "wintun", EnforceSID: true, NICProvider: np, PIDLookup: pr, Dialer: &recordingDialer{},
		JournalPath: filepath.Join(t.TempDir(), "journal.json"),
		Now:         func() time.Time { return fakeNow },
	})
	t.Cleanup(func() { _ = eng.Close() })
	return eng, np, pr
}

func flowTo(t *testing.T, eng *Engine, pid uint32, exe, sid string) (string, error) {
	t.Helper()
	_, iface, _, _, err := eng.resolveFlow(pid, exe, sid)
	return iface, err
}

func TestWatchWaitResumeMoveAndEvents(t *testing.T) {
	eng, np, _ := watchFixture(t)
	flags := RouteFlags{Restore: true, Network: sp("mist")}
	if _, err := eng.BindRegisterFlags("b1", "Wi-Fi", `C:\Apps\firefox.exe`, []uint32{1000}, Caller{SID: sidA}, "keep", nil, nil, false, flags); err != nil {
		t.Fatal(err)
	}

	// Network goes away: the route stays, waits, and its traffic is blocked (never Ethernet).
	np.list[1].Up = false
	eng.WatchNetworks()
	st := eng.Status()["bindings"].([]BindingRecord)
	if len(st) != 1 || !st[0].Waiting {
		t.Fatalf("expected waiting binding: %+v", st)
	}
	np.list[1].Up = true // back up, but the watcher has not seen it: still blocked
	if _, err := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); err == nil {
		t.Fatal("waiting route must block traffic")
	}

	// Same adapter on the same SSID: resumed.
	eng.WatchNetworks()
	if iface, err := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); err != nil || iface != "Wi-Fi" {
		t.Fatalf("resumed flow: iface=%s err=%v", iface, err)
	}

	// Adapter joins another SSID: blocked at once (before the watcher runs), then waiting.
	np.list[1].SSID = sp("cafe")
	if _, err := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); err == nil {
		t.Fatal("route tied to mist must not use cafe")
	}
	eng.WatchNetworks()

	// The adapter disappears and a new one joins mist: the route moves there.
	np.list = []nics.NICInfo{np.list[0], {Name: "Wi-Fi 2", IfIndex: 30, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist")}}
	eng.WatchNetworks()
	if iface, err := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); err != nil || iface != "Wi-Fi 2" {
		t.Fatalf("moved flow: iface=%s err=%v", iface, err)
	}

	ev := eng.Events(0, sidA)["events"].([]Event)
	kinds := []string{}
	for _, e := range ev {
		kinds = append(kinds, e.Kind)
	}
	want := []string{"waiting", "restored", "waiting", "moved"}
	if len(kinds) != len(want) {
		t.Fatalf("events %v, want %v", kinds, want)
	}
	for i := range want {
		if kinds[i] != want[i] {
			t.Fatalf("events %v, want %v", kinds, want)
		}
	}
	last := ev[len(ev)-1]
	if last.Iface != "Wi-Fi 2" || last.FromIface != "Wi-Fi" || last.Network == nil || *last.Network != "mist" ||
		last.AppName != "firefox.exe" || last.Time != fakeNow.Unix() || last.RouteKind != "binding" {
		t.Fatalf("moved event: %+v", last)
	}
	if got := eng.Events(0, sidB)["events"].([]Event); len(got) != 0 {
		t.Fatalf("another user's events leaked: %+v", got)
	}
	if got := eng.Events(ev[1].ID, sidA)["events"].([]Event); len(got) != 2 {
		t.Fatalf("since filter: %+v", got)
	}
}

func TestWatchRemovesRouteWhenRestoreOff(t *testing.T) {
	eng, np, _ := watchFixture(t)
	if _, err := eng.AdoptPIDsFlags("aa11bb22", "Wi-Fi", `C:\Apps\chat.exe`, []uint32{2000}, sidA, RouteFlags{Restore: false, Network: sp("mist")}); err != nil {
		t.Fatal(err)
	}
	np.list[1].Up = false
	eng.WatchNetworks()
	if n := len(eng.Status()["adoptions"].([]AdoptionRecord)); n != 0 {
		t.Fatalf("adoption should be removed, %d left", n)
	}
	// The app now uses the default network.
	if iface, err := flowTo(t, eng, 2000, `C:\Apps\chat.exe`, sidA); err != nil || iface != "Ethernet" {
		t.Fatalf("after removal: iface=%s err=%v", iface, err)
	}
	ev := eng.Events(0, sidA)["events"].([]Event)
	if len(ev) != 1 || ev[0].Kind != "removed" || ev[0].RouteKind != "adoption" {
		t.Fatalf("events: %+v", ev)
	}
}

func TestRemoveRouteAndSetRouteOptions(t *testing.T) {
	eng, _, _ := watchFixture(t)
	if _, err := eng.BindRegister("b1", "Wi-Fi", `C:\Apps\firefox.exe`, []uint32{1000}, sidA, "keep", nil, nil, false); err != nil {
		t.Fatal(err)
	}
	if b := eng.Status()["bindings"].([]BindingRecord)[0]; !b.Restore || b.Network != nil {
		t.Fatalf("default flags: %+v", b.RouteFlags)
	}
	off := false
	if _, err := eng.SetRouteOptions("b1", sidB, &off, false, nil); err == nil {
		t.Fatal("another user changed the route")
	}
	res, err := eng.SetRouteOptions("b1", sidA, &off, true, sp("mist"))
	if err != nil || res["restore"] != false || *(res["network"].(*string)) != "mist" {
		t.Fatalf("set options: %+v %v", res, err)
	}
	if _, err := eng.SetRouteOptions("nope", sidA, &off, false, nil); err == nil {
		t.Fatal("unknown id accepted")
	}

	if _, err := eng.RemoveRoute("b1", sidB); err == nil {
		t.Fatal("another user removed the route")
	}
	res, err = eng.RemoveRoute("b1", sidA)
	if err != nil || res["removed"] != true {
		t.Fatalf("remove: %+v %v", res, err)
	}
	// Nothing was killed and the app falls back to the default network.
	if iface, err := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); err != nil || iface != "Ethernet" {
		t.Fatalf("after remove_route: iface=%s err=%v", iface, err)
	}
	if res, _ := eng.RemoveRoute("b1", sidA); res["removed"] != false {
		t.Fatal("second remove should report false")
	}
}

func TestPinsRouteAppsStartedElsewhere(t *testing.T) {
	eng, np, _ := watchFixture(t)
	res, err := eng.PinExe(`C:\Apps\Firefox.EXE`, "wi-fi", sidA, RouteFlags{Restore: true, Network: sp("mist")})
	if err != nil {
		t.Fatal(err)
	}
	pin := res["pin"].(PinRecord)
	if pin.Iface != "Wi-Fi" || pin.Waiting || res["created"] != true {
		t.Fatalf("pin: %+v", res)
	}
	// User A's Firefox started from the Start menu is routed; user B's is not.
	if iface, err := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); err != nil || iface != "Wi-Fi" {
		t.Fatalf("pinned flow: iface=%s err=%v", iface, err)
	}
	if iface, _ := flowTo(t, eng, 3000, `C:\Apps\firefox.exe`, sidB); iface != "Ethernet" {
		t.Fatalf("other user's process routed by the pin: %s", iface)
	}
	// Pinning again updates the same pin.
	res, _ = eng.PinExe(`c:\apps\firefox.exe`, "Ethernet", sidA, RouteFlags{Restore: true})
	if res["created"] != false || res["pin"].(PinRecord).ID != pin.ID {
		t.Fatalf("re-pin: %+v", res)
	}
	if n := len(eng.Status()["pins"].([]PinRecord)); n != 1 {
		t.Fatalf("pins: %d", n)
	}
	if res, _ := eng.UnpinExe(`C:\Apps\firefox.exe`, sidB); res["removed"] != false {
		t.Fatal("user B removed user A's pin")
	}
	if res, _ := eng.UnpinExe(`C:\Apps\firefox.exe`, sidA); res["removed"] != true {
		t.Fatal("unpin failed")
	}
	if iface, _ := flowTo(t, eng, 1000, `C:\Apps\firefox.exe`, sidA); iface != "Ethernet" {
		t.Fatalf("unpinned flow: %s", iface)
	}

	// A pin for a network that is gone is created waiting (blocked), or refused without restore.
	np.list[1].Up = false
	res, err = eng.PinExe(`C:\Apps\chat.exe`, "Wi-Fi", sidA, RouteFlags{Restore: true, Network: sp("mist")})
	if err != nil || !res["pin"].(PinRecord).Waiting {
		t.Fatalf("waiting pin: %+v %v", res, err)
	}
	if _, err := flowTo(t, eng, 2000, `C:\Apps\chat.exe`, sidA); err == nil {
		t.Fatal("waiting pin must block")
	}
	if _, err := eng.PinExe(`C:\Apps\other.exe`, "Wi-Fi", sidA, RouteFlags{Restore: false}); err == nil {
		t.Fatal("pin without restore on a down adapter should fail")
	}
}

func TestStatePersistsAndReloadsWithPIDReuseCheck(t *testing.T) {
	dir := t.TempDir()
	np := &fakeNICProvider{list: []nics.NICInfo{
		{Name: "Ethernet", IfIndex: 10, Kind: nics.KindEthernet, Up: true, Bindable: true, DefaultRoute: true},
		{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, SSID: sp("mist")},
	}}
	procs := map[uint32]pidmap.ProcInfo{
		1000: {PID: 1000, PPID: 1, Exe: `C:\Apps\firefox.exe`, UserSID: sidA, StartTime: 111},
		2000: {PID: 2000, PPID: 1, Exe: `C:\Apps\chat.exe`, UserSID: sidA, StartTime: 222},
		2500: {PID: 2500, PPID: 1, Exe: `C:\Apps\game.exe`, UserSID: sidA, StartTime: 250},
	}
	var opens atomic.Int32
	mk := func(pr *fakePIDResolver) *Engine {
		return New(Config{
			Mode: "wintun", EnforceSID: true, NICProvider: np, PIDLookup: pr, Dialer: &recordingDialer{},
			JournalPath: filepath.Join(dir, "journal.json"),
			Now:         func() time.Time { return fakeNow },
			TUNOpener: func(tun.Config) (tun.Device, error) {
				opens.Add(1)
				return newFakeTUNDev(), nil
			},
		})
	}

	e1 := mk(&fakePIDResolver{procs: procs})
	if err := e1.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	if _, err := e1.BindRegisterFlags("b1", "Wi-Fi", `C:\Apps\firefox.exe`, []uint32{1000}, Caller{SID: sidA}, "keep", nil, nil, false, RouteFlags{Restore: true, Network: sp("mist")}); err != nil {
		t.Fatal(err)
	}
	if _, err := e1.AdoptPIDs("aa11bb22", "Wi-Fi", `C:\Apps\chat.exe`, []uint32{2000}, sidA); err != nil {
		t.Fatal(err)
	}
	if _, err := e1.AdoptPIDs("cc33dd44", "Wi-Fi", `C:\Apps\game.exe`, []uint32{2500}, sidA); err != nil {
		t.Fatal(err)
	}
	if _, err := e1.PinExe(`C:\Apps\mail.exe`, "Wi-Fi", sidA, RouteFlags{Restore: true}); err != nil {
		t.Fatal(err)
	}
	_ = e1.Close()

	raw, err := os.ReadFile(filepath.Join(dir, StateFileName))
	if err != nil {
		t.Fatal(err)
	}
	var st persistedState
	if err := json.Unmarshal(raw, &st); err != nil || len(st.Routes) != 4 {
		t.Fatalf("saved state: %s (%v)", raw, err)
	}

	// Service restart: firefox still runs, chat's PID was reused by another process, game exited.
	procs2 := map[uint32]pidmap.ProcInfo{
		1000: procs[1000],
		2000: {PID: 2000, PPID: 1, Exe: `C:\Other\x.exe`, UserSID: sidA, StartTime: 999},
	}
	e2 := mk(&fakePIDResolver{procs: procs2})
	defer e2.Close()
	if err := e2.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	s := e2.Status()
	b := s["bindings"].([]BindingRecord)
	if len(b) != 1 || b[0].ID != "b1" || b[0].Network == nil || *b[0].Network != "mist" || !b[0].Restore {
		t.Fatalf("bindings after reload: %+v", b)
	}
	if a := s["adoptions"].([]AdoptionRecord); len(a) != 0 {
		t.Fatalf("dead/reused adoptions should be dropped: %+v", a)
	}
	if p := s["pins"].([]PinRecord); len(p) != 1 || p[0].App != `C:\Apps\mail.exe` {
		t.Fatalf("pins after reload: %+v", p)
	}
	if !e2.TunUp() {
		t.Fatal("capture adapter should come up for reloaded routes")
	}
	if iface, _, _, _, err := e2.resolveFlow(1000, `C:\Apps\firefox.exe`, sidA); err != nil || iface == 0 {
		t.Fatalf("reloaded binding does not route: %d %v", iface, err)
	}
	if _, name, _, bound, _ := e2.resolveFlow(4000, `C:\Apps\mail.exe`, sidA); !bound || name != "Wi-Fi" {
		t.Fatalf("reloaded pin does not route: %s %v", name, bound)
	}
	// The dropped routes are gone from the file too.
	raw, _ = os.ReadFile(filepath.Join(dir, StateFileName))
	_ = json.Unmarshal(raw, &st)
	if len(st.Routes) != 2 {
		t.Fatalf("state after reload should hold 2 routes: %s", raw)
	}
	if _, err := readState(filepath.Join(dir, StateFileName)); err != nil {
		t.Fatal(err)
	}
	// Legacy routes-state.json without "settings" defaults reconnect_on_move to true.
	legacyPath := filepath.Join(dir, "legacy-state.json")
	if err := os.WriteFile(legacyPath, []byte(`{"version":1,"routes":[]}`), 0o600); err != nil {
		t.Fatal(err)
	}
	legacy, err := readState(legacyPath)
	if err != nil || !legacy.Settings.ReconnectOnMove {
		t.Fatalf("legacy state = %+v (%v), want reconnect_on_move=true", legacy, err)
	}
}

func TestCorruptStateIsKeptAsBad(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, StateFileName)
	// Written the way the engine writes it: on Windows the engine locks the folder down at start,
	// and a file that only had inherited permissions would become unreadable and unrenamable.
	if err := journal.WriteProtectedFile(path, []byte("{not json")); err != nil {
		t.Fatal(err)
	}
	np := &fakeNICProvider{list: []nics.NICInfo{{Name: "Ethernet", IfIndex: 10, Up: true, Bindable: true, DefaultRoute: true}}}
	e := New(Config{Mode: "wintun", NICProvider: np, PIDLookup: &fakePIDResolver{}, Dialer: &recordingDialer{},
		JournalPath: filepath.Join(dir, "journal.json"), TUNOpener: func(tun.Config) (tun.Device, error) { return newFakeTUNDev(), nil }})
	defer e.Close()
	if err := e.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path + ".bad"); err != nil {
		t.Fatalf("corrupt state not kept: %v", err)
	}
	if raw, _ := os.ReadFile(path); len(raw) == 0 {
		t.Fatal("a fresh state file should be written")
	}
}

func TestReviveRoutes(t *testing.T) {
	table := map[uint32]pidmap.ProcInfo{
		10: {PID: 10, StartTime: 5},
		11: {PID: 11, StartTime: 7},
	}
	inspect := func(pid uint32) (pidmap.ProcInfo, bool) { p, ok := table[pid]; return p, ok }
	in := []persistedRoute{
		{Kind: "pin", ID: "pin-1"},
		{Kind: "binding", ID: "b-alive", Procs: []persistedProc{{10, 5}, {12, 9}}},
		{Kind: "binding", ID: "b-reused", Procs: []persistedProc{{11, 6}}},
		{Kind: "adoption", ID: "a-nostart", Procs: []persistedProc{{10, 0}}},
		{Kind: "adoption", ID: "a-none"},
		{Kind: "bogus", ID: "x"},
	}
	out := reviveRoutes(in, inspect)
	if len(out) != 2 || out[0].ID != "pin-1" || out[1].ID != "b-alive" || len(out[1].Procs) != 1 || out[1].Procs[0].PID != 10 {
		t.Fatalf("revived: %+v", out)
	}
}

var _ = netip.Addr{}

// Windows removes the default route of a VPN adapter together with the adapter. A route has to work
// again when the VPN reconnects, whether the adapter comes back as a new one or as the same one.
func TestVPNDefaultRouteIsAddedAgainWhenTheAdapterReturns(t *testing.T) {
	eng, np, _ := watchFixture(t)
	vpn := &fakeVPNRouter{}
	eng.vpnRouter = vpn
	eng.tunOpener = func(tun.Config) (tun.Device, error) { return newFakeTUNDev(), nil }
	eng.wintunEnabled = true // without StartWintun, so no background watcher runs
	ethernet := np.list[0]
	adapter := nics.NICInfo{Name: "VPN", IfIndex: 30, LUID: 130, Kind: nics.KindVPN, Up: true, Bindable: true}
	np.list = []nics.NICInfo{ethernet, adapter}
	expect := func(step string, added, removed int) {
		t.Helper()
		gotAdded, gotRemoved := vpn.calls()
		if len(gotAdded) != added || len(gotRemoved) != removed {
			t.Fatalf("%s: added=%v removed=%v, want %d and %d", step, gotAdded, gotRemoved, added, removed)
		}
	}

	if _, err := eng.PinExe(`C:\Apps\chat.exe`, "VPN", sidA, DefaultRouteFlags()); err != nil {
		t.Fatal(err)
	}
	adapter.DefaultRoute = true
	np.list = []nics.NICInfo{ethernet, adapter}
	eng.WatchNetworks()
	expect("pinned", 1, 0)

	// The adapter disappears and a new one with the same name appears.
	vpn.adapterGone(130)
	np.list = []nics.NICInfo{ethernet}
	eng.WatchNetworks()
	if !eng.Status()["pins"].([]PinRecord)[0].Waiting {
		t.Fatal("the pin should wait for its network")
	}
	adapter.IfIndex, adapter.LUID, adapter.DefaultRoute = 31, 131, false
	np.list = []nics.NICInfo{ethernet, adapter}
	eng.WatchNetworks()
	expect("new adapter", 2, 1)
	if _, removed := vpn.calls(); removed[0] != "130:0.0.0.0/0" {
		t.Fatalf("the old adapter's route should be cleared: %v", removed)
	}
	if eng.Status()["pins"].([]PinRecord)[0].Waiting {
		t.Fatal("the pin should be restored")
	}

	// It reconnects between two passes of the watcher: only the default route is lost.
	vpn.adapterGone(131)
	eng.WatchNetworks()
	expect("same adapter without its route", 3, 1)

	if _, err := eng.UnpinExe(`C:\Apps\chat.exe`, sidA); err != nil {
		t.Fatal(err)
	}
	expect("unpinned", 3, 2)
}
