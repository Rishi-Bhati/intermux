package droid

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestRouteWaitResumeMoveAndRemove(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.plat.take()
	e.route("rmnet0", "app", appUID)
	eqList(t, "route", e.plat.take(), []string{"hold cellular true", `apply ["app"]`})
	r := e.savedRoute("rmnet0", "app")
	if !r.Active || r.Waiting || r.Network == nil || *r.Network != "Jio" || r.UID != appUID || r.Name != "App" {
		t.Fatalf("saved %+v", r)
	}

	// Mobile data drops: nothing changes inside the grace time.
	e.nets(wifi("wlan0", "mist", 100))
	if r := e.savedRoute("rmnet0", "app"); r.Waiting || !e.clk.scheduled() {
		t.Fatal("waiting before the grace time ended")
	}
	e.plat.take()
	e.clk.fire(t)
	if r := e.savedRoute("rmnet0", "app"); !r.Active || !r.Waiting {
		t.Fatalf("after grace: %+v", r)
	}
	// It stays in the VPN (traffic blocked, not leaked) and mobile data stays requested.
	eqList(t, "wait", e.plat.take(), []string{"notify Jio is gone. App paused until it returns."})

	// Back on the same interface: resumed at once.
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 202))
	if r := e.savedRoute("rmnet0", "app"); r.Waiting {
		t.Fatal("not resumed")
	}
	eqList(t, "resume", e.plat.take(), []string{"notify Jio is back. App is routed through it again."})

	// Back on another interface with the same carrier: the route follows it.
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.fire(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet1", "Jio", 203))
	if e.savedRoute("rmnet0", "app") != nil {
		t.Fatal("old lane still has the route")
	}
	if r := e.savedRoute("rmnet1", "app"); r == nil || !r.Active || r.Waiting {
		t.Fatalf("moved route %+v", r)
	}
	got := e.notices()
	if got[len(got)-1] != "Jio is back on rmnet1. App is routed through it again." {
		t.Fatalf("notices %q", got)
	}

	// Restore off: the route is removed when the network goes, with Undo.
	e.call("set_route_options", map[string]any{"iface": "rmnet1", "app": "app", "restore": false})
	e.plat.take()
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.fire(t)
	if e.savedRoute("rmnet1", "app") != nil {
		t.Fatal("route not removed")
	}
	eqList(t, "remove", e.plat.take(), []string{
		"notify Jio is gone. App now uses the default network.", "apply []", "hold cellular false",
	})
	e.core.mu.RLock()
	rr := e.core.store.RecentlyRemoved
	undo := e.core.store.Notices[len(e.core.store.Notices)-1].Undo.(map[string]any)
	e.core.mu.RUnlock()
	if len(rr) != 1 || rr[0].Route.App != "app" || rr[0].Route.Iface != "rmnet1" || rr[0].RemovedAt != e.clk.Now().Unix() {
		t.Fatalf("recently removed %+v", rr)
	}
	if undo["op"] != "restore_route" {
		t.Fatalf("undo %v", undo)
	}
}

func TestGraceTimeForgivesABlip(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.advance(time.Second)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	if e.clk.scheduled() {
		t.Fatal("timer left behind")
	}
	if r := e.savedRoute("rmnet0", "app"); r.Waiting || len(e.notices()) != 0 {
		t.Fatalf("blip caused a change: %+v %q", r, e.notices())
	}
}

func TestAutoRestoreOffRemovesAWaitingRoute(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.fire(t)
	res := e.call("set_settings", map[string]any{"auto_restore": false}).(map[string]any)
	if res["settings"].(map[string]any)["auto_restore"] != false {
		t.Fatalf("settings %v", res)
	}
	if e.savedRoute("rmnet0", "app") != nil {
		t.Fatal("waiting route kept with auto_restore off")
	}
}

func TestRemoveUndoForgetAndStart(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("wlan0", "app", appUID)
	e.plat.take()

	res := e.call("remove_route", map[string]any{"iface": "wlan0", "app": "app"}).(map[string]any)
	undo := res["undo"].(map[string]any)
	if undo["op"] != "restore_route" || e.savedRoute("wlan0", "app") != nil {
		t.Fatalf("remove: %v", res)
	}
	eqList(t, "remove", e.plat.take(), []string{"apply []", "hold wifi false"})
	if ok, _, code := e.try("remove_route", map[string]any{"iface": "wlan0", "app": "app"}); ok || code != "not_saved" {
		t.Fatalf("second remove: %v %s", ok, code)
	}

	e.call("restore_route", undo["args"])
	if r := e.savedRoute("wlan0", "app"); r == nil || !r.Active || r.Waiting {
		t.Fatalf("undo: %+v", r)
	}
	eqList(t, "undo", e.plat.take(), []string{"hold wifi true", `apply ["app"]`})

	// Restore while the network is away waits (restore on) instead of failing.
	e.call("remove_route", map[string]any{"iface": "wlan0", "app": "app"})
	e.nets(cell("rmnet0", "Jio", 200))
	e.call("restore_route", map[string]any{"iface": "wlan0", "app": "app"})
	if r := e.savedRoute("wlan0", "app"); !r.Active || !r.Waiting {
		t.Fatalf("restore with the network away: %+v", r)
	}
	// start_app needs the network.
	if ok, _, code := e.try("start_app", map[string]any{"iface": "wlan0", "app": "app"}); ok || code != "network_missing" {
		t.Fatalf("start without network: %v %s", ok, code)
	}
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	if r := e.savedRoute("wlan0", "app"); r.Waiting {
		t.Fatal("not resumed")
	}

	// Forget deletes it everywhere.
	e.call("forget_route", map[string]any{"iface": "wlan0", "app": "app"})
	if e.savedRoute("wlan0", "app") != nil {
		t.Fatal("forget kept the route")
	}
	if ok, _, code := e.try("forget_route", map[string]any{"iface": "wlan0", "app": "app"}); ok || code != "not_saved" {
		t.Fatalf("forget twice: %s", code)
	}
	if ok, _, code := e.try("start_app", map[string]any{"iface": "wlan0", "app": "app"}); ok || code != "not_saved" {
		t.Fatalf("start unknown: %s", code)
	}

	// A saved route that is not active starts with start_app.
	e.route("wlan0", "app", appUID)
	e.route("rmnet0", "app", appUID) // one UID, one network: wlan0 becomes saved only
	if r := e.savedRoute("wlan0", "app"); r.Active {
		t.Fatal("two active routes for one app")
	}
	res = e.call("start_app", map[string]any{"iface": "wlan0", "app": "app"}).(map[string]any)
	if res["launch"] != true || !e.savedRoute("wlan0", "app").Active || e.savedRoute("rmnet0", "app").Active {
		t.Fatalf("start_app: %v", res)
	}
}

func TestMoveAppIsLiveAndUndoable(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("wlan0", "app", appUID)
	e.plat.take()
	res := e.call("move_app", map[string]any{"iface": "wlan0", "app": "app", "to": "rmnet0", "running_policy": "close"}).(map[string]any)
	if res["launch"] != false {
		t.Fatal("a move never restarts the app on Android")
	}
	if e.savedRoute("wlan0", "app") != nil || !e.savedRoute("rmnet0", "app").Active {
		t.Fatal("route not moved")
	}
	if n := e.savedRoute("rmnet0", "app").Network; n == nil || *n != "Jio" {
		t.Fatal("network identity not updated")
	}
	eqList(t, "move", e.plat.take(), []string{"hold cellular true", "hold wifi false"})
	undo := res["undo"].(map[string]any)
	e.call(undo["op"].(string), undo["args"])
	if !e.savedRoute("wlan0", "app").Active {
		t.Fatal("undo did not move back")
	}
	if ok, _, code := e.try("move_app", map[string]any{"iface": "wlan0", "app": "app", "to": "eth0"}); ok || code != "network_missing" {
		t.Fatalf("move to a missing lane: %s", code)
	}
}

func TestBatchErrors(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100))
	res := e.call("batch", map[string]any{"ops": []any{
		map[string]any{"op": "bind", "iface": "rmnet0", "app": "app", "uid": appUID},
		map[string]any{"op": "bind", "iface": "wlan0", "app": "app"},
		map[string]any{"op": "adopt", "iface": "wlan0", "app": "app", "uid": appUID, "dns": []string{"1.1.1.1"}, "limit": map[string]any{"down": 5, "up": nil}},
	}}).([]any)
	codes := []string{}
	for _, r := range res {
		m := r.(map[string]any)
		if m["ok"] == true {
			codes = append(codes, "ok")
			if m["data"].(map[string]any)["launch"] != false {
				t.Fatal("adopt must not launch")
			}
		} else {
			codes = append(codes, m["error"].(map[string]any)["code"].(string))
		}
	}
	eqList(t, "batch", codes, []string{"network_missing", "invalid_request", "ok"})
	e.core.mu.RLock()
	lo := e.core.store.Lanes["wlan0"]
	e.core.mu.RUnlock()
	if lo.Down == nil || *lo.Down != 5 || lo.DNS.([]any)[0] != "1.1.1.1" {
		t.Fatalf("lane options %+v", lo)
	}
}

func TestStateSurvivesRestartButNotRebootWithoutRouteOnStart(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100))
	e.route("wlan0", "app", appUID)
	e.call("set_limit", map[string]any{"iface": "wlan0", "down": 2.5, "up": nil})

	// Engine restart in the same boot: the route stays active.
	e.core.Shutdown()
	e.open()
	if r := e.savedRoute("wlan0", "app"); r == nil || !r.Active {
		t.Fatalf("after restart: %+v", r)
	}
	e.core.syncPlatform()
	if got := e.plat.take(); got[len(got)-1] != `apply ["app"]` {
		t.Fatalf("restart sync %q", got)
	}
	if lim := e.core.shaping.Snapshot()["wlan0"]; lim.Down == nil || *lim.Down != 2.5 {
		t.Fatal("limit not restored")
	}

	// Reboot: saved but not active; with route_on_start it comes back.
	e.core.Shutdown()
	e.boot += 3600
	e.open()
	if r := e.savedRoute("wlan0", "app"); r == nil || r.Active {
		t.Fatalf("after reboot: %+v", r)
	}
	e.nets(wifi("wlan0", "mist", 100))
	e.call("start_app", map[string]any{"iface": "wlan0", "app": "app"})
	e.call("set_settings", map[string]any{"route_on_start": true})
	e.core.Shutdown()
	e.boot += 3600
	e.open()
	if r := e.savedRoute("wlan0", "app"); !r.Active {
		t.Fatal("route_on_start did not keep the route")
	}

	// A corrupt file is kept aside and the engine starts empty.
	e.core.Shutdown()
	path := filepath.Join(e.dir, StoreFile)
	if err := os.WriteFile(path, []byte("{broken"), 0o600); err != nil {
		t.Fatal(err)
	}
	e.open()
	if len(e.core.store.Routes) != 0 {
		t.Fatal("corrupt store loaded")
	}
	if _, err := os.Stat(path + ".bad"); err != nil {
		t.Fatal("corrupt file not kept")
	}
}

func TestStoreRulesMatchTheDesktop(t *testing.T) {
	s := NewStore()
	for i := 0; i < 30; i++ {
		r := newSavedRoute("app"+string(rune('a'+i%26))+string(rune('0'+i/26)), "", "wlan0")
		s.upsert(r)
		s.removeToRecent("wlan0", r.App, int64(i))
	}
	if len(s.RecentlyRemoved) != RecentlyRemovedMax || s.RecentlyRemoved[0].RemovedAt != 29 {
		t.Fatalf("recently removed %d", len(s.RecentlyRemoved))
	}
	for i := 0; i < 15; i++ {
		s.pushNotice("n", nil)
	}
	if len(s.Notices) != NoticesMax || s.Notices[0].ID != 6 || s.NextNoticeID != 16 {
		t.Fatalf("notices %d first %d next %d", len(s.Notices), s.Notices[0].ID, s.NextNoticeID)
	}
	// Defaults for missing fields; bad entries dropped; bad choices reset.
	parsed, err := ParseStore([]byte(`{"routes":[{"app":"","iface":"wlan0"},{"app":"x","iface":"wlan0","running_choice":"nuke"}],"notices":[{"id":9,"text":"t"}],"next_notice_id":3}`))
	if err != nil {
		t.Fatal(err)
	}
	r := parsed.Routes[0]
	if len(parsed.Routes) != 1 || r.RunningChoice != "ask" || !r.Restore || r.DNS != "keep" || !parsed.Settings.AutoRestore || !parsed.Settings.ReconnectOnMove || parsed.NextNoticeID != 10 {
		t.Fatalf("parsed %+v", parsed)
	}
	for _, text := range []string{"", "[]", "5", `{"routes":5}`} {
		if _, err := ParseStore([]byte(text)); err == nil {
			t.Fatalf("%q parsed as a store", text)
		}
	}
}

func TestReconnectOnMovePersists(t *testing.T) {
	e := newEnv(t)
	if s := e.core.Snapshot()["settings"].(map[string]any)["reconnect_on_move"]; s != true {
		t.Fatalf("default reconnect_on_move = %v, want true", s)
	}
	res := e.call("set_settings", map[string]any{"reconnect_on_move": false}).(map[string]any)
	if res["settings"].(map[string]any)["reconnect_on_move"] != false {
		t.Fatalf("set_settings = %+v", res)
	}
	e.core.Shutdown()
	e.open()
	if s := e.core.Snapshot()["settings"].(map[string]any)["reconnect_on_move"]; s != false {
		t.Fatalf("after reload reconnect_on_move = %v, want false", s)
	}
}
