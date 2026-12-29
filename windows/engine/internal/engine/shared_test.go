package engine

import (
	"maps"
	"net/netip"
	"slices"
	"strings"
	"testing"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/socks"
)

// Two people are signed in: A runs firefox (1000) and chat (2000), B runs firefox (3000).
var (
	userA   = Caller{SID: sidA}
	userB   = Caller{SID: sidB}
	adminA  = Caller{SID: sidA, Admin: true}
	system  = Caller{SID: "S-1-5-18", Admin: true}
	nobody  = Caller{}
	servers = []string{"9.9.9.9"}
	other   = []string{"8.8.8.8"}
	public  = dns.PublicFallback // what an adapter without servers of its own gets
)

const firefox, chat = `C:\Apps\firefox.exe`, `C:\Apps\chat.exe`

func mbit(v float64) *float64 { return &v }

func mustBind(t *testing.T, eng *Engine, id, iface, app string, pid uint32, c Caller, dnsMode any, down *float64) map[string]any {
	t.Helper()
	res, err := eng.BindRegisterFlags(id, iface, app, []uint32{pid}, c, dnsMode, down, nil, false, DefaultRouteFlags())
	if err != nil {
		t.Fatalf("bind %s: %v", id, err)
	}
	return res
}

func wantDenied(t *testing.T, what string, err error, words ...string) {
	t.Helper()
	if err == nil {
		t.Fatalf("%s was allowed", what)
	}
	for _, w := range append([]string{"permission_denied: "}, words...) {
		if !strings.Contains(err.Error(), w) {
			t.Fatalf("%s: %q does not say %q", what, err, w)
		}
	}
}

func routeIDs(st map[string]any) []string {
	ids := []string{}
	for _, b := range st["bindings"].([]BindingRecord) {
		ids = append(ids, b.ID)
	}
	for _, a := range st["adoptions"].([]AdoptionRecord) {
		ids = append(ids, a.ID)
	}
	for _, p := range st["pins"].([]PinRecord) {
		ids = append(ids, p.AppName)
	}
	slices.Sort(ids)
	return ids
}

func wantRoutes(t *testing.T, st map[string]any, want ...string) {
	t.Helper()
	if got := routeIDs(st); !slices.Equal(got, want) {
		t.Fatalf("routes %v, want %v", got, want)
	}
}

// dnsOf are the servers that answer the name lookups of a process, from the way its flows go.
func dnsOf(t *testing.T, eng *Engine, pid uint32) []string {
	t.Helper()
	return flowOf(t, eng, pid, 53).DNSServers
}

// limitOf is the download limit of a process's flows, 0 for none.
func limitOf(t *testing.T, eng *Engine, pid uint32) float64 {
	t.Helper()
	d := flowOf(t, eng, pid, 443)
	if v := eng.shaping.GetOrCreate(d.LimitKey).Down.CurrentMbit(); d.IsBound && v != nil {
		return *v
	}
	return 0
}

func flowOf(t *testing.T, eng *Engine, pid uint32, port uint16) netstack.Decision {
	t.Helper()
	pr := eng.pidLookup.(*fakePIDResolver)
	pr.udp = map[uint16]uint32{1000: 1000, 2000: 2000, 3000: 3000}
	d, err := eng.Resolve(17, netip.AddrPortFrom(netip.MustParseAddr("198.19.0.1"), uint16(pid)), netip.AddrPortFrom(netip.MustParseAddr("203.0.113.10"), port))
	if err != nil {
		t.Fatal(err)
	}
	return d
}

func wantSettings(t *testing.T, eng *Engine, who string, pid uint32, servers []string, down float64) {
	t.Helper()
	if got := dnsOf(t, eng, pid); !slices.Equal(got, servers) {
		t.Fatalf("%s: DNS servers %v, want %v", who, got, servers)
	}
	if got := limitOf(t, eng, pid); got != down {
		t.Fatalf("%s: limit %v, want %v", who, got, down)
	}
}

// setAll makes routes of both users: A on Ethernet and Wi-Fi, B on Wi-Fi.
func setAll(t *testing.T) *Engine {
	t.Helper()
	eng, _, _ := watchFixture(t)
	mustBind(t, eng, "a-eth", "Ethernet", chat, 2000, userA, servers, mbit(5))
	mustBind(t, eng, "b-wifi", "Wi-Fi", firefox, 3000, userB, []string{"1.1.1.1"}, mbit(20))
	mustBind(t, eng, "a-wifi", "Wi-Fi", firefox, 1000, userA, "keep", nil)
	if _, err := eng.PinExe(chat, "Ethernet", sidA, DefaultRouteFlags()); err != nil {
		t.Fatal(err)
	}
	if _, err := eng.PinExe(`C:\Apps\mail.exe`, "Wi-Fi", sidB, DefaultRouteFlags()); err != nil {
		t.Fatal(err)
	}
	return eng
}

func TestResetOfOneUserLeavesTheOther(t *testing.T) {
	eng := setAll(t)
	eng.counters.FlowStart("Wi-Fi", "b-wifi", 3000).AddTX(100)
	res := eng.Reset(false, userA)
	if res["removed_bindings"] != 2 || res["removed_pins"] != 1 {
		t.Fatalf("reset: %+v", res)
	}
	wantRoutes(t, eng.Status(), "b-wifi", "mail.exe")
	// B's app stays on its network with its servers and limit. A's settings are gone with A's routes.
	if iface, err := flowTo(t, eng, 3000, firefox, sidB); err != nil || iface != "Wi-Fi" {
		t.Fatalf("B's app uses %q (%v)", iface, err)
	}
	wantSettings(t, eng, "B", 3000, []string{"1.1.1.1"}, 20)
	mustBind(t, eng, "a-eth", "Ethernet", chat, 2000, userA, "keep", nil)
	wantSettings(t, eng, "A", 2000, public, 0)
	if _, err := eng.RemoveRoute("a-eth", sidA); err != nil {
		t.Fatal(err)
	}
	if c := eng.Counters(nil, nil, nil).Bindings["b-wifi"]; c.TXBytes != 100 {
		t.Fatalf("B's traffic numbers are gone: %+v", c)
	}
	// And A's own apps really are off their routes.
	if iface, _ := flowTo(t, eng, 1000, firefox, sidA); iface != "Ethernet" {
		t.Fatalf("A's app still uses %q", iface)
	}
}

func TestResetByAnAdministratorOrAloneRemovesEverything(t *testing.T) {
	for name, c := range map[string]Caller{"administrator": adminA, "SYSTEM": system} {
		eng := setAll(t)
		eng.Reset(false, c)
		wantRoutes(t, eng.Status())
		if len(eng.dnsMgr.Snapshot())+len(eng.shaping.Snapshot()) != 0 {
			t.Fatalf("%s: adapter settings stay", name)
		}
	}
	// The only user of a computer needs no administrator rights, as before.
	eng, _, _ := watchFixture(t)
	mustBind(t, eng, "a", "Wi-Fi", firefox, 1000, userA, servers, mbit(5))
	if _, err := eng.SetDNS("Ethernet", servers, userA); err != nil {
		t.Fatal(err)
	}
	eng.Reset(false, userA)
	wantRoutes(t, eng.Status())
	if len(eng.dnsMgr.Snapshot())+len(eng.shaping.Snapshot()) != 0 {
		t.Fatal("adapter settings stay")
	}
}

// Both users are on Wi-Fi. What one of them sets, in whatever order and with whatever rights, is
// for that user's apps, and nobody has to ask.
func TestAdapterSettingsBelongToOneUser(t *testing.T) {
	eng := setAll(t)
	wantSettings(t, eng, "A", 1000, public, 0)
	wantSettings(t, eng, "B", 3000, []string{"1.1.1.1"}, 20)
	for _, c := range []Caller{userA, adminA} {
		if _, err := eng.SetDNS("Wi-Fi", servers, c); err != nil {
			t.Fatal(err)
		}
		if _, err := eng.SetLimit("wi-fi", mbit(1), nil, c); err != nil {
			t.Fatal(err)
		}
		wantSettings(t, eng, "A", 1000, servers, 1)
		wantSettings(t, eng, "A on the other adapter", 2000, servers, 5)
		wantSettings(t, eng, "B", 3000, []string{"1.1.1.1"}, 20)
		if _, err := eng.SetLimit("Wi-Fi", nil, nil, c); err != nil {
			t.Fatal(err)
		}
		wantSettings(t, eng, "A without a limit", 1000, servers, 0)
	}
	if _, err := eng.SetDNS("Wi-Fi", other, system); err != nil {
		t.Fatal(err)
	}
	wantSettings(t, eng, "A", 1000, servers, 0)
	wantSettings(t, eng, "B", 3000, []string{"1.1.1.1"}, 20)

	// Each sees their own.
	for _, c := range []struct {
		who  Caller
		dns  map[string][]string
		down map[string]float64
	}{
		{userA, map[string][]string{"Ethernet": servers, "Wi-Fi": servers}, map[string]float64{"Ethernet": 5}},
		{adminA, map[string][]string{"Ethernet": servers, "Wi-Fi": servers}, map[string]float64{"Ethernet": 5}},
		{userB, map[string][]string{"Wi-Fi": {"1.1.1.1"}}, map[string]float64{"Wi-Fi": 20}},
		{nobody, map[string][]string{}, map[string]float64{}},
	} {
		st := eng.StatusFor(c.who)
		down := map[string]float64{}
		for iface, l := range st["limits"].(map[string]shaping.LimitSnapshot) {
			down[iface] = *l.Down
		}
		if got := st["dns"].(map[string][]string); !maps.EqualFunc(got, c.dns, slices.Equal) || !maps.Equal(down, c.down) {
			t.Errorf("%+v sees %v %v", c.who, got, down)
		}
	}
}

func TestSharedSettingsNeedAnAdministrator(t *testing.T) {
	eng := setAll(t)
	off, on := false, true
	_, err := eng.SetSettings(&off, userA)
	wantDenied(t, "set_settings", err, "Another user", "administrator")
	if !eng.reconnectOnMove {
		t.Fatal("the setting changed")
	}
	if _, err := eng.SetSettings(&on, userA); err != nil {
		t.Fatalf("a request that changes nothing: %v", err)
	}
	if _, err := eng.SetSettings(&off, adminA); err != nil || eng.reconnectOnMove {
		t.Fatalf("administrator: %v", err)
	}
	eng.Reset(false, userB)
	if _, err := eng.SetSettings(&on, userA); err != nil || !eng.reconnectOnMove {
		t.Fatalf("alone: %v", err)
	}
}

func TestANewRouteBringsItsOwnSettings(t *testing.T) {
	eng, _, _ := watchFixture(t)
	mustBind(t, eng, "b", "Wi-Fi", firefox, 3000, userB, []string{"1.1.1.1"}, mbit(20))
	mustBind(t, eng, "a", "Wi-Fi", firefox, 1000, userA, servers, mbit(1))
	wantSettings(t, eng, "A", 1000, servers, 1)
	wantSettings(t, eng, "B", 3000, []string{"1.1.1.1"}, 20)
}

// Each user's routes have that user's own DNS servers and limits.
func TestNobodyInheritsAnotherUsersSettings(t *testing.T) {
	starts := map[string]func(eng *Engine) error{
		"bind": func(eng *Engine) error {
			_, err := eng.BindRegister("a", "Wi-Fi", firefox, []uint32{1000}, sidA, "keep", nil, nil, false)
			return err
		},
		"adopt": func(eng *Engine) error {
			_, err := eng.AdoptPIDs("aa11bb22", "Wi-Fi", firefox, []uint32{1000}, sidA)
			return err
		},
		"pin": func(eng *Engine) error {
			_, err := eng.PinExe(firefox, "Wi-Fi", sidA, DefaultRouteFlags())
			return err
		},
		"move": func(eng *Engine) error {
			if _, err := eng.BindRegister("a", "Ethernet", firefox, []uint32{1000}, sidA, "keep", nil, nil, false); err != nil {
				return err
			}
			_, err := eng.MoveRoute("a", "Wi-Fi", nil, sidA, nil, false, nil)
			return err
		},
	}
	for name, start := range starts {
		eng, _, _ := watchFixture(t)
		for _, c := range []Caller{userB, {SID: sidB, Admin: true}, system} {
			if _, err := eng.SetDNS("Wi-Fi", other, c); err != nil {
				t.Fatal(err)
			}
			if _, err := eng.SetLimit("Wi-Fi", mbit(1), nil, c); err != nil {
				t.Fatal(err)
			}
		}
		if err := start(eng); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		wantSettings(t, eng, name, 1000, public, 0)
		// One's own do hold, also when they were there first.
		if _, err := eng.SetDNS("Wi-Fi", servers, userA); err != nil {
			t.Fatal(err)
		}
		wantSettings(t, eng, name, 1000, servers, 0)
	}
}

func TestARouteThatFollowsItsNetworkGetsNobodysSettings(t *testing.T) {
	eng, np, _ := watchFixture(t)
	flags := RouteFlags{Restore: true, Network: sp("mist")}
	if _, err := eng.BindRegisterFlags("a", "Wi-Fi", firefox, []uint32{1000}, userA, "keep", nil, nil, false, flags); err != nil {
		t.Fatal(err)
	}
	second := np.list[1]
	second.Name, second.IfIndex, second.SSID = "Wi-Fi 2", 30, sp("cafe")
	np.list = append(np.list, second)
	if _, err := eng.SetDNS("Wi-Fi 2", servers, userB); err != nil {
		t.Fatal(err)
	}
	np.list[1].SSID, np.list[2].SSID = sp("cafe"), sp("mist")
	eng.WatchNetworks()
	eng.WatchNetworks()
	if iface, err := flowTo(t, eng, 1000, firefox, sidA); err != nil || iface != "Wi-Fi 2" {
		t.Fatalf("the route did not follow: %q %v", iface, err)
	}
	wantSettings(t, eng, "A", 1000, public, 0)
}

// Two users who ask for a SOCKS proxy on the same adapter get one each, with a password each.
func TestAProxyBelongsToOneUser(t *testing.T) {
	eng, _, _ := watchFixture(t)
	ask := func(id string, pid uint32, c Caller) (int, *socks.Credential) {
		res, err := eng.BindRegisterFlags(id, "Wi-Fi", firefox, []uint32{pid}, c, "keep", nil, nil, true, DefaultRouteFlags())
		if err != nil {
			t.Fatal(err)
		}
		return res["socks_port"].(int), res["socks_auth"].(*socks.Credential)
	}
	portA, credA := ask("a", 1000, userA)
	portB, credB := ask("b", 3000, userB)
	if portA == portB || credA.Password == credB.Password {
		t.Fatal("both users have the same proxy")
	}
	if got := eng.StatusFor(userB)["socks_proxies"].(map[string]int); len(got) != 1 || got["Wi-Fi"] != portB {
		t.Fatalf("B sees %v", got)
	}
	eng.Reset(false, userA)
	if again, _ := ask("b", 3000, userB); again != portB {
		t.Fatal("A's reset took B's proxy away")
	}
}

func TestAUserSeesOnlyTheirOwnRoutes(t *testing.T) {
	eng := setAll(t)
	for _, id := range []string{"a-eth", "a-wifi", "b-wifi"} {
		eng.counters.FlowStart("", id, 0).AddTX(1)
	}
	for _, pid := range []uint32{1000, 3000, 7777} {
		eng.counters.FlowStart("", "", pid).AddTX(1)
	}
	wantRoutes(t, eng.StatusFor(userA), "a-eth", "a-wifi", "chat.exe")
	wantRoutes(t, eng.StatusFor(userB), "b-wifi", "mail.exe")
	wantRoutes(t, eng.StatusFor(nobody))
	wantRoutes(t, eng.StatusFor(system), "a-eth", "a-wifi", "b-wifi", "chat.exe", "mail.exe")

	keys := func(s counters.Snapshot) (ids []string, pids []uint32) {
		for id := range s.Bindings {
			ids = append(ids, id)
		}
		for pid := range s.PIDs {
			pids = append(pids, pid)
		}
		slices.Sort(ids)
		slices.Sort(pids)
		return ids, pids
	}
	ids, pids := keys(eng.CountersFor(nil, nil, nil, userB))
	if slices.ContainsFunc(ids, func(id string) bool { return strings.HasPrefix(id, "a-") }) || !slices.Contains(ids, "b-wifi") || !slices.Equal(pids, []uint32{3000}) {
		t.Fatalf("B sees %v %v", ids, pids)
	}
	if ids, pids = keys(eng.CountersFor(nil, []string{"a-wifi"}, []uint32{1000}, userB)); len(ids)+len(pids) != 0 {
		t.Fatalf("B asks for A's and gets %v %v", ids, pids)
	}
	if ids, _ = keys(eng.CountersFor(nil, nil, nil, system)); !slices.Contains(ids, "a-wifi") {
		t.Fatalf("an administrator sees %v", ids)
	}
}

func TestAnotherUsersRouteCannotBeReplacedOrRemoved(t *testing.T) {
	eng := setAll(t)
	_, err := eng.BindRegister("b-wifi", "Ethernet", firefox, []uint32{1000}, sidA, "keep", nil, nil, false)
	wantDenied(t, "bind over another's ID", err)
	_, err = eng.AdoptPIDs("b-wifi", "Ethernet", firefox, []uint32{1000}, sidA)
	wantDenied(t, "adopt over another's ID", err)
	_, err = eng.RemoveRoute("b-wifi", sidA)
	wantDenied(t, "remove", err)
	_, err = eng.MoveRoute("b-wifi", "Ethernet", nil, sidA, nil, false, nil)
	wantDenied(t, "move", err)
	_, err = eng.SetRouteOptions("b-wifi", sidA, new(bool), false, nil)
	wantDenied(t, "options", err)

	// The same app on the same adapter: each user takes away their own, whatever the order.
	for range 20 {
		if res, err := eng.BindUnregister("", "Wi-Fi", firefox, sidA); err != nil || res["id"] != "a-wifi" {
			t.Fatalf("unregister: %+v %v", res, err)
		}
		mustBind(t, eng, "a-wifi", "Wi-Fi", firefox, 1000, userA, "keep", nil)
	}
	if res, err := eng.BindUnregister("", "Wi-Fi", `C:\Apps\mail.exe`, sidA); err != nil || res["removed"] != false {
		t.Fatalf("another's app: %+v %v", res, err)
	}
	if iface, err := flowTo(t, eng, 3000, firefox, sidB); err != nil || iface != "Wi-Fi" {
		t.Fatalf("B's app uses %q (%v)", iface, err)
	}
}

func TestTeardownIdleLeavesTheOthersRoutes(t *testing.T) {
	eng, _, pr := watchFixture(t)
	mustBind(t, eng, "a", "Ethernet", chat, 2000, userA, "keep", nil)
	mustBind(t, eng, "b", "Wi-Fi", firefox, 3000, userB, "keep", nil)
	delete(pr.procs, 2000)
	delete(pr.procs, 3000)
	eng.TeardownIdle(userA)
	wantRoutes(t, eng.Status(), "b")
	eng.TeardownIdle(system)
	wantRoutes(t, eng.Status())
}

func TestNobodyChangesNothing(t *testing.T) {
	eng := setAll(t)
	before := routeIDs(eng.Status())
	_, err := eng.SetDNS("Ethernet", servers, nobody)
	wantDenied(t, "set_dns", err)
	_, err = eng.SetLimit("Ethernet", nil, nil, nobody)
	wantDenied(t, "set_limit", err)
	_, err = eng.SetSettings(new(bool), nobody)
	wantDenied(t, "set_settings", err)
	eng.Reset(true, nobody)
	eng.TeardownIdle(nobody)
	wantRoutes(t, eng.Status(), before...)

	eng, _, _ = watchFixture(t) // also when nobody has a route
	_, err = eng.SetDNS("Ethernet", servers, nobody)
	wantDenied(t, "set_dns", err)
	_, err = eng.SetSettings(new(bool), nobody)
	wantDenied(t, "set_settings", err)
}
