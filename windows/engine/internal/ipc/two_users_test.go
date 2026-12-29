package ipc

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math/rand/v2"
	"strings"
	"sync"
	"testing"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

// twoAdapters is a computer with a second adapter, so that the users can also be apart.
type twoAdapters struct{ stubProvider }

func (twoAdapters) List(context.Context, bool) ([]nics.NICInfo, error) {
	return []nics.NICInfo{
		{Name: "Wi-Fi", IfIndex: 7, Kind: nics.KindWifi, Up: true, Bindable: true, DefaultRoute: true},
		{Name: "Ethernet", IfIndex: 8, Kind: nics.KindEthernet, Up: true, Bindable: true},
	}, nil
}

func (p twoAdapters) GetByName(ctx context.Context, name string) (nics.NICInfo, error) {
	list, _ := p.List(ctx, true)
	for _, n := range list {
		if strings.EqualFold(n.Name, name) {
			return n, nil
		}
	}
	return nics.NICInfo{}, errors.New("no such adapter")
}

var (
	anna      = engine.Caller{SID: "S-1-5-21-1-1001"}
	ben       = engine.Caller{SID: "S-1-5-21-1-1002"}
	annaAdmin = engine.Caller{SID: anna.SID, Admin: true}
)

// sharedPC serves two users: each has an app on Wi-Fi, Anna one more on Ethernet.
func sharedPC(t *testing.T) *Handler {
	t.Helper()
	eng := engine.New(engine.Config{Mode: "wintun", EnforceSID: true, NICProvider: twoAdapters{}, PIDLookup: stubResolver{}})
	t.Cleanup(func() { _ = eng.Close() })
	h := NewServiceHandler(eng, `C:\Program Files\InterMux\intermux-net.exe`)
	send(t, h, anna, `bind_register`, `{"id":"anna1","iface":"Wi-Fi","app":"C:\\a.exe","pids":[1001]}`)
	send(t, h, anna, `pin_exe`, `{"iface":"Ethernet","app":"C:\\a2.exe"}`)
	send(t, h, ben, `adopt_pids`, `{"id":"beef0001","iface":"Wi-Fi","app":"C:\\b.exe","pids":[1002]}`)
	return h
}

func request(action, params string) []byte {
	return []byte(`{"v":1,"action":"` + action + `","params":` + params + `}`)
}

func send(t *testing.T, h *Handler, c engine.Caller, action, params string) map[string]any {
	t.Helper()
	r := h.Handle(request(action, params), c)
	if !r.OK {
		t.Fatalf("%s %s: %+v", action, params, r.Error)
	}
	raw, _ := json.Marshal(r.Data)
	var m map[string]any
	_ = json.Unmarshal(raw, &m)
	return m
}

func refused(t *testing.T, h *Handler, c engine.Caller, action, params string) string {
	t.Helper()
	r := h.Handle(request(action, params), c)
	if r.OK || r.Error.Code != "permission_denied" {
		t.Fatalf("%s %s: want permission_denied, got %+v", action, params, r)
	}
	return r.Error.Message
}

// What an ordinary user may not do while another user has routes, and an administrator may.
func TestOneUserCannotChangeWhatAnotherUses(t *testing.T) {
	for _, c := range []struct{ action, params string }{
		{"set_settings", `{"reconnect_on_move":false}`},
	} {
		h := sharedPC(t)
		msg := refused(t, h, anna, c.action, c.params)
		if !strings.HasPrefix(msg, "Another user of this computer has routes") || !strings.Contains(msg, "Only an administrator") {
			t.Fatalf("%s: unclear message %q", c.action, msg)
		}
		send(t, h, annaAdmin, c.action, c.params)

		h = sharedPC(t)
		send(t, h, ben, "reset", `{}`)
		send(t, h, anna, c.action, c.params)
	}
}

// DNS servers and limits need no permission: they are one's own.
func TestAdapterSettingsOverThePipeAreOnesOwn(t *testing.T) {
	h := sharedPC(t)
	send(t, h, ben, "set_dns", `{"iface":"Wi-Fi","dns":["1.1.1.1"]}`)
	send(t, h, ben, "set_limit", `{"iface":"Wi-Fi","down":20,"up":null}`)
	send(t, h, anna, "bind_register", `{"id":"anna3","iface":"Wi-Fi","app":"C:\\a.exe","pids":[1001],"dns":["9.9.9.9"],"limit":{"down":1,"up":null}}`)
	for c, want := range map[engine.Caller]string{
		anna:      `map[Wi-Fi:[9.9.9.9]] map[Wi-Fi:map[down:1 up:<nil>]]`,
		annaAdmin: `map[Wi-Fi:[9.9.9.9]] map[Wi-Fi:map[down:1 up:<nil>]]`,
		ben:       `map[Wi-Fi:[1.1.1.1]] map[Wi-Fi:map[down:20 up:<nil>]]`,
	} {
		st := send(t, h, c, "status", `{}`)
		if got := fmt.Sprint(st["dns"], " ", st["limits"]); got != want {
			t.Errorf("%+v sees %s, want %s", c, got, want)
		}
	}
	send(t, h, anna, "reset", `{}`)
	if st := send(t, h, ben, "status", `{}`); len(st["dns"].(map[string]any)) != 1 || len(st["limits"].(map[string]any)) != 1 {
		t.Errorf("Anna's reset took Ben's settings: %+v", st)
	}
	send(t, h, annaAdmin, "reset", `{}`)
	if st := send(t, h, ben, "status", `{}`); len(st["dns"].(map[string]any)) != 0 || len(st["limits"].(map[string]any)) != 0 {
		t.Errorf("an administrator's reset left %+v", st)
	}
}

// A route belongs to one user. Administrator rights of another user do not change that, except
// for reset, teardown_idle and what is shown.
func TestRoutesBelongToOneUser(t *testing.T) {
	h := sharedPC(t)
	for _, c := range []engine.Caller{anna, annaAdmin} {
		for _, r := range []struct{ action, params string }{
			{"bind_register", `{"iface":"Wi-Fi","app":"C:\\b.exe","pids":[1002]}`},
			{"bind_register", `{"id":"beef0001","iface":"Wi-Fi","app":"C:\\a.exe","pids":[1001]}`},
			{"bind_unregister", `{"id":"beef0001"}`},
			{"adopt_pids", `{"iface":"Wi-Fi","app":"C:\\b.exe","pids":[1002]}`},
			{"adopt_pids", `{"id":"beef0001","iface":"Wi-Fi","app":"C:\\a.exe","pids":[1001]}`},
			{"release_adoption", `{"id":"beef0001"}`},
			{"remove_route", `{"id":"beef0001"}`},
			{"move_route", `{"id":"beef0001","iface":"Ethernet"}`},
			{"set_route_options", `{"id":"beef0001","restore":false}`},
		} {
			// bind_unregister answers "not removed" when it knows no such binding.
			if r.action == "bind_unregister" {
				if res := h.Handle(request(r.action, r.params), c); res.OK && res.Data.(map[string]any)["removed"] != false {
					t.Fatalf("%s: %+v", r.action, res)
				}
				continue
			}
			refused(t, h, c, r.action, r.params)
		}
	}
	if st := send(t, h, ben, "status", `{}`); len(st["adoptions"].([]any)) != 1 {
		t.Fatalf("Ben's route is gone: %+v", st)
	}
}

func TestStatusAndCountersShowOnlyOnesOwn(t *testing.T) {
	h := sharedPC(t)
	count := func(c engine.Caller) string {
		st := send(t, h, c, "status", `{}`)
		n := func(key string) int { l, _ := st[key].([]any); return len(l) }
		return fmt.Sprint(n("bindings"), n("adoptions"), n("pins"))
	}
	for c, want := range map[engine.Caller]string{anna: "1 0 1", ben: "0 1 0", annaAdmin: "1 1 1"} {
		if got := count(c); got != want {
			t.Errorf("%+v sees %s, want %s", c, got, want)
		}
	}
	raw, _ := json.Marshal(h.Handle(request("counters", `{}`), ben).Data)
	if strings.Contains(string(raw), "anna1") {
		t.Errorf("Ben sees Anna's route: %s", raw)
	}
	raw, _ = json.Marshal(h.Handle(request("status", `{}`), ben).Data)
	if strings.Contains(string(raw), "a2.exe") || strings.Contains(string(raw), anna.SID) {
		t.Errorf("Ben sees Anna's app: %s", raw)
	}
}

func TestResetOverThePipeIsOnesOwn(t *testing.T) {
	h := sharedPC(t)
	send(t, h, ben, "reset", `{"kill_apps":true}`)
	if st := send(t, h, annaAdmin, "status", `{}`); len(st["bindings"].([]any)) != 1 || len(st["adoptions"].([]any)) != 0 || len(st["pins"].([]any)) != 1 {
		t.Fatalf("after Ben's reset: %+v", st)
	}
	h = sharedPC(t)
	send(t, h, anna, "reset", `{}`)
	if st := send(t, h, annaAdmin, "status", `{}`); len(st["bindings"].([]any)) != 0 || len(st["adoptions"].([]any)) != 1 || len(st["pins"].([]any)) != 0 {
		t.Fatalf("after Anna's reset: %+v", st)
	}
	h = sharedPC(t)
	send(t, h, annaAdmin, "reset", `{}`)
	if st := send(t, h, annaAdmin, "status", `{}`); len(st["bindings"].([]any))+len(st["adoptions"].([]any))+len(st["pins"].([]any)) != 0 {
		t.Fatalf("after an administrator's reset: %+v", st)
	}
}

// Without a known user nothing is answered but ping, whatever is added to the protocol later.
func TestAnUnknownCallerGetsOnlyPing(t *testing.T) {
	h := sharedPC(t)
	for action := range validActions {
		for _, c := range []engine.Caller{{}, {Admin: true}} {
			r := h.Handle(request(action, `{}`), c)
			if action == "ping" {
				if !r.OK {
					t.Errorf("ping: %+v", r.Error)
				}
			} else if r.OK || r.Error.Code != "permission_denied" {
				t.Errorf("%s: %+v", action, r)
			}
		}
	}
}

func TestNobodyStopsTheServiceOverThePipe(t *testing.T) {
	refused(t, sharedPC(t), annaAdmin, "shutdown", `{}`)
}

func TestCompanyAccountsAreAccepted(t *testing.T) {
	for _, sid := range []string{"S-1-5-21-1-2-3-1001", "S-1-5-18", "S-1-12-1-111-222-333-444"} {
		if _, err := ValidateSID(sid); err != nil {
			t.Error(err)
		}
	}
	for _, sid := range []string{"", "S-1-5", "S-1-13-1", "S-1-12-1-1)(A;;GA;;;WD"} {
		if _, err := ValidateSID(sid); err == nil {
			t.Errorf("%q was accepted", sid)
		}
	}
}

// The limit is for each user: the other one still gets a route.
func TestRoutesOfOneUserHaveALimit(t *testing.T) {
	h := sharedPC(t)
	bind := func(c engine.Caller, id string, pid int) Response {
		return h.Handle(request("bind_register", fmt.Sprintf(`{"id":"%s","iface":"Wi-Fi","app":"C:\\a.exe","pids":[%d]}`, id, pid)), c)
	}
	last := ""
	for i := 0; i < engine.MaxBindingsPerUser; i++ {
		last = fmt.Sprintf("ben%d", i)
		if r := bind(ben, last, 1002); !r.OK {
			t.Fatalf("route %d: %+v", i, r.Error)
		}
	}
	if r := bind(ben, "onemore", 1002); r.OK || r.Error.Code != "no_slot" {
		t.Fatalf("%+v", r)
	}
	if r := bind(ben, last, 1002); !r.OK {
		t.Fatalf("a route that is there already: %+v", r.Error)
	}
	if r := bind(anna, "anna9", 1001); !r.OK {
		t.Fatalf("%+v", r.Error)
	}
	for what, params := range map[string]string{
		"a path longer than any":  `{"iface":"Wi-Fi","app":"` + strings.Repeat("a", MaxAppBytes+1) + `"}`,
		"a path with a line end":  `{"iface":"Wi-Fi","app":"C:\\a\nb.exe"}`,
		"more processes than any": `{"iface":"Wi-Fi","app":"C:\\a.exe","pids":[` + strings.Repeat("1001,", MaxPIDs) + `1001]}`,
		"an id that is none":      `{"id":"` + strings.Repeat("a", 65) + `","iface":"Wi-Fi","app":"C:\\a.exe","pids":[1001]}`,
	} {
		if r := h.Handle(request("bind_register", params), anna); r.OK || r.Error.Code != "invalid_request" {
			t.Errorf("%s: %+v", what, r)
		}
	}
}

// The window reads at most 8 MB of an answer, and the engine holds an answer until it is read.
func TestTheLongestStatusCanBeRead(t *testing.T) {
	h := sharedPC(t)
	send(t, h, ben, "reset", `{}`)
	app := func(i int) string { return strings.Repeat(`<"`, MaxAppBytes/2-2) + fmt.Sprintf("%03d", i) }
	pids := strings.Repeat("1002,", MaxPIDs-1) + "1002"
	add := func(n int, action, more string) {
		t.Helper()
		for i := 0; i < n; i++ {
			raw, _ := json.Marshal(app(i))
			send(t, h, ben, action, `{"iface":"Wi-Fi","app":`+string(raw)+more+`}`)
		}
	}
	add(engine.MaxBindingsPerUser, "bind_register", `,"pids":[`+pids+`]`)
	add(engine.MaxAdoptionsPerUser, "adopt_pids", `,"pids":[`+pids+`]`)
	add(engine.MaxPinsPerUser, "pin_exe", "")
	answer := encode(h.Handle(request("status", `{}`), ben))
	if len(answer) < 1<<20 || len(answer) > 8<<20 {
		t.Fatalf("%d bytes", len(answer))
	}
	t.Logf("%d bytes", len(answer))
	var r Response
	if err := json.Unmarshal(answer, &r); err != nil || !r.OK || answer[len(answer)-1] != '\n' {
		t.Fatalf("%v %+v", err, r.Error)
	}
}

// Every action at the same time as every other one, with two users and few names, so that they meet.
// Under the race detector this shows an answer that is written while its route changes.
func TestRequestsAtTheSameTime(t *testing.T) {
	h, dir := loggingPC(t, nil)
	writeLog(t, dir, "logs/engine.log", madeUpLog)
	var wg sync.WaitGroup
	for _, u := range []struct {
		c   engine.Caller
		pid int
	}{{anna, 1001}, {anna, 1001}, {ben, 1002}, {ben, 1002}} {
		requests := []string{
			`bind_register {"id":"r%d","iface":"Wi-Fi","app":"C:\\a.exe","pids":[PID],"limit":{"down":1,"up":null}}`,
			`bind_register {"id":"r%d","iface":"Ethernet","app":"C:\\b.exe","pids":[PID]}`,
			`adopt_pids {"id":"beef%04d","iface":"Wi-Fi","app":"C:\\a.exe","pids":[PID]}`,
			`move_route {"id":"r%d","iface":"Ethernet","pids":[PID],"network":"mist"}`,
			`move_route {"id":"beef%04d","iface":"Ethernet","network":null}`,
			`set_route_options {"id":"r%d","restore":false,"network":"cafe"}`,
			`pin_exe {"iface":"away","app":"C:\\%d.exe"}`,
			`unpin_exe {"app":"C:\\%d.exe"}`,
			`set_limit {"iface":"away %d","down":3,"up":null}`,
			`set_limit {"iface":"away %d","down":null,"up":null}`,
			`status {}`, `counters {}`, `events {}`, `interfaces {}`, `reconnect {}`, `ping {}`,
			`log_tail {"log":"engine"}`, `teardown_idle {}`,
			`remove_route {"id":"r%d"}`, `release_adoption {"id":"beef%04d"}`, `bind_unregister {"id":"r%d"}`,
			`set_settings {"reconnect_on_move":true}`, `reset {}`,
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			rnd := rand.New(rand.NewPCG(1, 2))
			for i := 0; i < 1500; i++ {
				action, params, _ := strings.Cut(requests[rnd.IntN(len(requests))], " ")
				if strings.Contains(params, "%") {
					id := rnd.IntN(3)
					if u.pid == 1002 {
						id += 10
					}
					params = fmt.Sprintf(params, id)
				}
				params = strings.ReplaceAll(params, "PID", fmt.Sprint(u.pid))
				_ = encode(h.Handle(request(action, params), u.c))
			}
		}()
	}
	wg.Wait()
	send(t, h, anna, "status", `{}`)
}
