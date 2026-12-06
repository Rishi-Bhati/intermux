package droid

import (
	"encoding/json"
	"strings"
	"testing"
)

// simCell is a mobile data network that carries a SIM (sub id) and slot.
func simCell(iface, carrier string, handle uint64, subID, slot int, title string) map[string]any {
	n := cell(iface, carrier, handle)
	n["sub_id"], n["sim_slot"], n["title"] = subID, slot, title
	return n
}

// simLane is the lane Kotlin lists for a SIM that is not the default data SIM.
func simLane(subID, slot int, carrier string) map[string]any {
	title := "SIM " + string(rune('0'+slot)) + " · " + carrier
	return map[string]any{
		"id": "sim" + string(rune('0'+subID)), "handle": 0, "transport": "cellular", "iface": "sim" + string(rune('0'+subID)),
		"ssid": nil, "carrier": carrier, "title": title, "addrs": []string{}, "dns": []string{}, "gateway": nil,
		"metered": true, "validated": false, "default": false,
		"sub_id": subID, "sim_slot": slot, "state": "unavailable",
		"reason": title + " is not the default data SIM. Apps routed here wait until you set it for mobile data in Android settings.",
	}
}

func (e *testEnv) lane(iface string) map[string]any {
	e.t.Helper()
	snap := e.core.Snapshot()
	for _, l := range snap["interfaces"].([]any) {
		if row := l.(map[string]any); row["name"] == iface {
			return row
		}
	}
	e.t.Fatalf("no lane %s", iface)
	return nil
}

func TestSimIdentityIsTheSubscriptionNotTheCarrier(t *testing.T) {
	list, err := ParseNetworks(mustJSON(simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Jio")))
	if err != nil || len(list) != 2 {
		t.Fatalf("%v %v", list, err)
	}
	a, b := list[0].Identity(), list[1].Identity()
	if a == nil || *a != "sim:3" || b == nil || *b != "sim:4" {
		t.Fatalf("identities %v %v: two SIMs of one carrier must differ", a, b)
	}
	if list[1].Usable() || !list[1].Unavailable() || list[1].Handle != 0 {
		t.Fatalf("placeholder %+v", list[1])
	}
	// Without a subscription the carrier is the identity, as before.
	plain, _ := ParseNetworks(mustJSON(cell("rmnet0", "Jio", 200)))
	if id := plain[0].Identity(); id == nil || *id != "Jio" {
		t.Fatalf("plain identity %v", id)
	}
	// A bogus state or a SIM on Wi-Fi is dropped.
	odd := wifi("wlan0", "mist", 100)
	odd["sub_id"], odd["state"], odd["reason"] = 2, "weird", "x"
	got, _ := ParseNetworks(mustJSON(odd))
	if got[0].SubID != nil || got[0].State != "" || got[0].Reason != "" {
		t.Fatalf("odd %+v", got[0])
	}
}

func mustJSON(list ...map[string]any) string {
	b, _ := json.Marshal(list)
	return string(b)
}

func TestSecondSimLaneIsListedUnavailableWithItsReason(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	live, ph := e.lane("rmnet0"), e.lane("sim4")
	if live["state"] != "up" || live["title"] != "SIM 1 · Jio" || live["sub_id"] != 3 || live["sim_slot"] != 1 || live["bindable"] != true {
		t.Fatalf("live lane %v", live)
	}
	if ph["state"] != "unavailable" || ph["title"] != "SIM 2 · Airtel" || ph["sub_id"] != 4 || ph["sim_slot"] != 2 ||
		ph["carrier"] != "Airtel" || ph["bindable"] != true || ph["can_check_ip"] != false || ph["kind"] != "mobile" {
		t.Fatalf("placeholder lane %v", ph)
	}
	if r, _ := ph["reason"].(string); !strings.Contains(r, "is not the default data SIM") {
		t.Fatalf("reason %q", r)
	}
	if _, has := live["reason"]; has {
		t.Fatal("a live lane has no reason")
	}
}

func TestRoutesToTheOtherSimWaitWithoutLeakingAndFollowTheSwitch(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	e.plat.take()

	// Route one app to SIM 2 (not the default data SIM): saved, active, waiting, nothing started.
	res := e.call("batch", map[string]any{"ops": []any{map[string]any{"op": "bind", "iface": "sim4", "app": "maps", "name": "Maps", "uid": 10300, "restore": false}}})
	item := res.([]any)[0].(map[string]any)
	if item["ok"] != true {
		t.Fatalf("batch %v", item)
	}
	data := item["data"].(map[string]any)
	if data["launch"] != false || data["waiting"] != true || len(data["warnings"].([]any)) != 1 {
		t.Fatalf("data %v", data)
	}
	r := e.savedRoute("sim4", "maps")
	if r == nil || !r.Active || !r.Waiting || r.Network == nil || *r.Network != "sim:4" {
		t.Fatalf("saved %+v", r)
	}
	// The app is in the VPN (blocked, not leaked) but no network is held for the empty lane.
	eqList(t, "route", e.plat.take(), []string{`apply ["maps"]`})
	e.core.mu.RLock()
	_, hold := e.core.desiredLocked()
	e.core.mu.RUnlock()
	if len(hold) != 0 {
		t.Fatalf("holds %v", hold)
	}
	if cfg := e.core.VPNConfig(); cfg["ready"] != false {
		t.Fatalf("vpn config %v", cfg)
	}
	b := e.binding("maps")
	if b["status"] != "waiting" {
		t.Fatalf("binding %v", b)
	}
	// restore:false is overridden for SIM routes: the SIM is a setting, not a lost network.
	e.clk.advance(60e9)
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	if r := e.savedRoute("sim4", "maps"); r == nil || !r.Waiting {
		t.Fatalf("dropped %+v", r)
	}

	// A route to SIM 1 (live) too.
	e.route("rmnet0", "browser", 10400)
	e.plat.take()

	// The user makes SIM 2 the default data SIM: SIM 2 comes up on rmnet0, SIM 1 turns unavailable.
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Airtel", 201, 4, 2, "SIM 2 · Airtel"), simLane(3, 1, "Jio"))
	if r := e.savedRoute("rmnet0", "maps"); r == nil || !r.Active || r.Waiting {
		t.Fatalf("maps did not follow its SIM: %+v", r)
	}
	if e.savedRoute("sim4", "maps") != nil {
		t.Fatal("old placeholder lane still has the route")
	}
	if r := e.savedRoute("sim3", "browser"); r == nil || !r.Active || !r.Waiting || *r.Network != "sim:3" {
		t.Fatalf("browser did not wait on SIM 1: %+v", r)
	}
	if e.savedRoute("rmnet0", "browser") != nil {
		t.Fatal("browser stayed on the lane the other SIM now uses")
	}
	notices := e.notices()
	want := []string{
		"SIM 1 · Jio is no longer the default data SIM. Browser waits until you set it for mobile data in Android settings.",
		"SIM 2 · Airtel is the default data SIM now. Maps is routed through it again.",
	}
	if len(notices) < 2 || notices[len(notices)-2] != want[0] || notices[len(notices)-1] != want[1] {
		t.Fatalf("notices %q", notices)
	}
	// The held network follows the live route only.
	e.core.mu.RLock()
	_, hold = e.core.desiredLocked()
	e.core.mu.RUnlock()
	if !hold["cellular"] || len(hold) != 1 {
		t.Fatalf("holds %v", hold)
	}

	// And back: SIM 1 is the default data SIM again.
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 202, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	if r := e.savedRoute("rmnet0", "browser"); r == nil || r.Waiting {
		t.Fatalf("browser did not return: %+v", r)
	}
	if r := e.savedRoute("sim4", "maps"); r == nil || !r.Waiting {
		t.Fatalf("maps did not wait on SIM 2: %+v", r)
	}
	if e.savedRoute("rmnet0", "maps") != nil {
		t.Fatal("maps stayed on rmnet0")
	}
}

func (e *testEnv) binding(app string) map[string]any {
	e.t.Helper()
	for _, b := range e.core.Snapshot()["bindings"].([]any) {
		if row := b.(map[string]any); row["app"] == app {
			return row
		}
	}
	e.t.Fatalf("no binding %s", app)
	return nil
}

func TestSameCarrierOnBothSimsKeepsTheSimsApart(t *testing.T) {
	e := newEnv(t)
	e.nets(simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Jio"))
	e.route("rmnet0", "browser", 10400)
	// SIM 2 (also Jio) becomes the default: the route on SIM 1 must wait, not ride SIM 2.
	e.nets(simCell("rmnet0", "Jio", 201, 4, 2, "SIM 2 · Jio"), simLane(3, 1, "Jio"))
	r := e.savedRoute("sim3", "browser")
	if r == nil || !r.Waiting {
		t.Fatalf("browser %+v", r)
	}
	if e.savedRoute("rmnet0", "browser") != nil {
		t.Fatal("route rode the other SIM")
	}
}

func TestOldCarrierRoutesMigrateToTheSim(t *testing.T) {
	// Saved by an older build: identity is the carrier name.
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "browser", 10400)
	e.route("wlan0", "chat", 10500)
	if r := e.savedRoute("rmnet0", "browser"); *r.Network != "Jio" {
		t.Fatalf("saved %+v", r)
	}
	// The user grants the phone permission: the same network now carries its SIM.
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	r := e.savedRoute("rmnet0", "browser")
	if r == nil || *r.Network != "sim:3" || r.Waiting || !r.Active {
		t.Fatalf("migrated %+v", r)
	}
	if c := e.savedRoute("wlan0", "chat"); *c.Network != "mist" {
		t.Fatalf("a Wi-Fi route changed: %+v", c)
	}

	// The carrier is on the second SIM only: the route finds it there and waits on its lane.
	e2 := newEnv(t)
	e2.nets(cell("rmnet0", "Airtel", 200))
	e2.route("rmnet0", "maps", 10300)
	e2.nets(simCell("rmnet0", "Jio", 201, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	if r := e2.savedRoute("sim4", "maps"); r == nil || *r.Network != "sim:4" || !r.Waiting {
		t.Fatalf("second SIM %+v", r)
	}

	// Both SIMs have the carrier: the route's own lane decides, and it is never guessed otherwise.
	e3 := newEnv(t)
	e3.nets(cell("rmnet0", "Jio", 200))
	e3.route("rmnet0", "maps", 10300)
	e3.nets(simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Jio"))
	if r := e3.savedRoute("rmnet0", "maps"); r == nil || *r.Network != "sim:3" || r.Waiting {
		t.Fatalf("shared carrier %+v", r)
	}
	// Ambiguous and not on a live lane: left alone.
	e4 := newEnv(t)
	e4.nets(cell("rmnet0", "Jio", 200))
	e4.route("rmnet0", "maps", 10300)
	e4.nets(simCell("rmnet5", "Jio", 201, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Jio"))
	if r := e4.savedRoute("rmnet0", "maps"); r == nil || *r.Network != "Jio" {
		t.Fatalf("ambiguous %+v", r)
	}
}

func TestRecentlyRemovedRoutesMigrateToo(t *testing.T) {
	e := newEnv(t)
	e.nets(cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "maps", 10300)
	e.call("remove_route", map[string]any{"iface": "rmnet0", "app": "maps"})
	e.nets(simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"))
	e.core.mu.RLock()
	got := *e.core.store.RecentlyRemoved[0].Route.Network
	e.core.mu.RUnlock()
	if got != "sim:3" {
		t.Fatalf("recently removed identity %q", got)
	}
	e.call("restore_route", map[string]any{"iface": "rmnet0", "app": "maps"})
	if r := e.savedRoute("rmnet0", "maps"); r == nil || r.Waiting {
		t.Fatalf("restored %+v", r)
	}
}

func TestMoveAppToTheOtherSimWaits(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"))
	e.route("wlan0", "maps", 10300)
	e.call("move_app", map[string]any{"iface": "wlan0", "app": "maps", "to": "sim4"})
	if r := e.savedRoute("sim4", "maps"); r == nil || !r.Active || !r.Waiting {
		t.Fatalf("moved %+v", r)
	}
	// Back to Wi-Fi works as before.
	e.call("move_app", map[string]any{"iface": "sim4", "app": "maps", "to": "wlan0"})
	if r := e.savedRoute("wlan0", "maps"); r == nil || !r.Active || r.Waiting {
		t.Fatalf("moved back %+v", r)
	}
	// start_app on the waiting lane says it is not available yet.
	e.call("move_app", map[string]any{"iface": "wlan0", "app": "maps", "to": "sim4"})
	if ok, _, code := e.try("start_app", map[string]any{"iface": "sim4", "app": "maps"}); ok || code != "network_missing" {
		t.Fatalf("start_app on a waiting SIM: %v %s", ok, code)
	}
}

func TestSimDetailsAndReasonReachTheSnapshot(t *testing.T) {
	e := newEnv(t)
	if v, ok := e.core.Snapshot()["sim_details"]; !ok || v != nil {
		t.Fatalf("before Kotlin says: %v %v", v, ok)
	}
	e.call("platform_state", map[string]any{"sim_details": "needs_permission"})
	if v := e.core.Snapshot()["sim_details"]; v != "needs_permission" {
		t.Fatalf("sim_details %v", v)
	}
	e.call("platform_state", map[string]any{"sim_details": "ok"})
	if v := e.core.Snapshot()["sim_details"]; v != "ok" {
		t.Fatalf("sim_details %v", v)
	}
}

func TestEthernetLanesAreHeldOnlyWhileRouted(t *testing.T) {
	eth := func(iface, title string, handle uint64) map[string]any {
		return map[string]any{
			"id": iface, "handle": handle, "transport": "ethernet", "iface": iface, "title": title,
			"addrs": []string{"10.0.0." + string(rune('0'+handle%10)) + "/24"}, "dns": []string{"10.0.0.1"}, "gateway": "10.0.0.1",
			"metered": false, "validated": true, "default": false,
		}
	}
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), eth("eth0", "Ethernet 1", 301), eth("eth1", "Ethernet 2", 302))
	if l := e.lane("eth0"); l["title"] != "Ethernet 1" || l["kind"] != "ethernet" || l["transport"] != "ethernet" || l["bindable"] != true {
		t.Fatalf("lane %v", l)
	}
	if l := e.lane("eth1"); l["title"] != "Ethernet 2" {
		t.Fatalf("lane %v", l)
	}
	e.plat.take()
	e.route("eth1", "maps", 10300)
	eqList(t, "route", e.plat.take(), []string{"hold ethernet true", `apply ["maps"]`})
	e.call("remove_route", map[string]any{"iface": "eth1", "app": "maps"})
	eqList(t, "remove", e.plat.take(), []string{"apply []", "hold ethernet false"})
	// The lane's identity is its interface: a route has no network name to follow.
	e.route("eth0", "chat", 10500)
	if r := e.savedRoute("eth0", "chat"); r.Network != nil {
		t.Fatalf("network %v", *r.Network)
	}
	// Unplugged: the route waits; replugged on the same interface it resumes.
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.fire(t)
	if r := e.savedRoute("eth0", "chat"); !r.Waiting {
		t.Fatal("not waiting")
	}
	if l := e.lane("eth0"); l["state"] != "missing" || l["title"] != "Ethernet 1" || l["waiting"] != true {
		t.Fatalf("missing lane %v", l)
	}
	e.nets(wifi("wlan0", "mist", 100), eth("eth0", "Ethernet", 303))
	if r := e.savedRoute("eth0", "chat"); r.Waiting {
		t.Fatal("not resumed")
	}
}

func TestUSBNetworksAreUSBLanes(t *testing.T) {
	e := newEnv(t)
	usb := map[string]any{
		"id": "usb0", "handle": 400, "transport": "usb", "iface": "usb0", "title": "USB", "addrs": []string{"192.168.42.129/24"},
		"dns": []string{"192.168.42.1"}, "gateway": "192.168.42.1", "metered": false, "validated": true, "default": false,
	}
	e.nets(usb)
	l := e.lane("usb0")
	if l["kind"] != "usb" || l["transport"] != "usb" || l["bindable"] != true {
		t.Fatalf("lane %v", l)
	}
	e.plat.take()
	e.route("usb0", "maps", 10300)
	// A USB network is up while it is plugged in: nothing to hold.
	eqList(t, "route", e.plat.take(), []string{`apply ["maps"]`})
}
