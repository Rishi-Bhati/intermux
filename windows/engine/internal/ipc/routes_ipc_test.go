package ipc

import (
	"encoding/json"
	"testing"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

func TestRouteActions(t *testing.T) {
	eng := engine.New(engine.Config{Mode: "wintun", EnforceSID: true, NICProvider: stubProvider{}, PIDLookup: stubResolver{}})
	defer eng.Close()
	h := NewServiceHandler(eng, `C:\Program Files\InterMux\intermux-net.exe`)
	const me, other = "S-1-5-21-1-1001", "S-1-5-21-1-1002"

	ok := func(payload, sid string) map[string]any {
		t.Helper()
		r := h.Handle([]byte(payload), engine.Caller{SID: sid})
		if !r.OK {
			t.Fatalf("%s failed: %+v", payload, r.Error)
		}
		raw, _ := json.Marshal(r.Data)
		var m map[string]any
		_ = json.Unmarshal(raw, &m)
		return m
	}
	fail := func(payload, sid, code string) {
		t.Helper()
		r := h.Handle([]byte(payload), engine.Caller{SID: sid})
		if r.OK || r.Error.Code != code {
			t.Fatalf("%s: want %s, got %+v", payload, code, r)
		}
	}

	res := ok(`{"v":1,"action":"bind_register","params":{"id":"b1","iface":"Wi-Fi","app":"C:\\app.exe","pids":[1001],"restore":false,"network":"mist"}}`, me)
	b := res["binding"].(map[string]any)
	if b["restore"] != false || b["network"] != "mist" || b["waiting"] != false {
		t.Fatalf("flags not stored: %+v", b)
	}
	fail(`{"v":1,"action":"bind_register","params":{"iface":"Wi-Fi","app":"C:\\app.exe","pids":[1001],"restore":"yes"}}`, me, "invalid_request")
	fail(`{"v":1,"action":"bind_register","params":{"iface":"Wi-Fi","app":"C:\\app.exe","pids":[1001],"network":5}}`, me, "invalid_request")
	fail(`{"v":1,"action":"adopt_pids","params":{"iface":"Wi-Fi","app":"C:\\app.exe","pids":[1001],"network":"a\u0001b"}}`, me, "invalid_request")

	res = ok(`{"v":1,"action":"set_route_options","params":{"id":"b1","restore":true,"network":null}}`, me)
	if res["restore"] != true || res["network"] != nil {
		t.Fatalf("set_route_options: %+v", res)
	}
	fail(`{"v":1,"action":"set_route_options","params":{"id":"b1","restore":true}}`, other, "permission_denied")
	fail(`{"v":1,"action":"set_route_options","params":{"id":"../x"}}`, me, "invalid_request")
	fail(`{"v":1,"action":"set_route_options","params":{"id":"zzz"}}`, me, "not_found")

	res = ok(`{"v":1,"action":"move_route","params":{"id":"b1","iface":"Wi-Fi","pids":[1001],"restore":false,"network":"mist"}}`, me)
	if res["id"] != "b1" || res["iface"] != "Wi-Fi" || res["restore"] != false || res["network"] != "mist" {
		t.Fatalf("move_route: %+v", res)
	}
	fail(`{"v":1,"action":"move_route","params":{"id":"b1","iface":"Wi-Fi","pids":[1002]}}`, me, "permission_denied")
	fail(`{"v":1,"action":"move_route","params":{"id":"b1","iface":"Wi-Fi"}}`, other, "permission_denied")
	fail(`{"v":1,"action":"move_route","params":{"id":"../x","iface":"Wi-Fi"}}`, me, "invalid_request")
	fail(`{"v":1,"action":"move_route","params":{"id":"b1","iface":""}}`, me, "invalid_request")
	fail(`{"v":1,"action":"move_route","params":{"id":"zzz","iface":"Wi-Fi"}}`, me, "not_found")

	res = ok(`{"v":1,"action":"status","params":{}}`, me)
	if res["settings"].(map[string]any)["reconnect_on_move"] != true {
		t.Fatalf("default status settings: %+v", res["settings"])
	}
	res = ok(`{"v":1,"action":"set_settings","params":{"reconnect_on_move":false}}`, me)
	if res["settings"].(map[string]any)["reconnect_on_move"] != false {
		t.Fatalf("set_settings false: %+v", res)
	}
	fail(`{"v":1,"action":"set_settings","params":{"reconnect_on_move":"no"}}`, me, "invalid_request")
	fail(`{"v":1,"action":"set_settings","params":{"reconnect_on_move":null}}`, me, "invalid_request")
	fail(`{"v":1,"action":"set_settings","params":{"reconnect_on_move":true}}`, "", "permission_denied")

	fail(`{"v":1,"action":"remove_route","params":{"id":"b1"}}`, other, "permission_denied")
	if res = ok(`{"v":1,"action":"remove_route","params":{"id":"b1"}}`, me); res["removed"] != true {
		t.Fatalf("remove_route: %+v", res)
	}

	res = ok(`{"v":1,"action":"pin_exe","params":{"app":"C:\\app.exe","iface":"Wi-Fi","network":"mist","restore":true}}`, me)
	if res["pin"].(map[string]any)["owner_sid"] != me {
		t.Fatalf("pin_exe: %+v", res)
	}
	fail(`{"v":1,"action":"pin_exe","params":{"iface":"Wi-Fi"}}`, me, "invalid_request")
	fail(`{"v":1,"action":"pin_exe","params":{"app":"C:\\app.exe","iface":"Wi-Fi"}}`, "", "permission_denied")
	if res = ok(`{"v":1,"action":"unpin_exe","params":{"app":"C:\\app.exe"}}`, other); res["removed"] != false {
		t.Fatal("another user unpinned")
	}
	if res = ok(`{"v":1,"action":"unpin_exe","params":{"app":"c:\\APP.exe"}}`, me); res["removed"] != true {
		t.Fatal("unpin failed")
	}

	res = ok(`{"v":1,"action":"events","params":{"since":0}}`, me)
	if _, has := res["boot"]; !has || res["events"] == nil {
		t.Fatalf("events: %+v", res)
	}
	fail(`{"v":1,"action":"events","params":{"since":-1}}`, me, "invalid_request")
	fail(`{"v":1,"action":"events","params":{"since":"0"}}`, me, "invalid_request")
}
