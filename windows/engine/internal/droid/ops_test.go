package droid

import (
	"bufio"
	"encoding/json"
	"flag"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

var update = flag.Bool("update", false, "rewrite golden files")

func TestCallReplyShapes(t *testing.T) {
	e := newEnv(t)
	for _, c := range []struct{ req, want string }{
		{`not json`, `{"code":"invalid_request","error":"request must be {\"op\":..,\"args\":{..}}","ok":false}`},
		{`{"args":{}}`, `{"code":"invalid_request","error":"request must be {\"op\":..,\"args\":{..}}","ok":false}`},
		{`{"op":"nope"}`, `{"code":"invalid_request","error":"unknown operation \"nope\"","ok":false}`},
		{`{"op":"stop_app","args":{"iface":"wlan0","app":"a"}}`, `{"code":"not_supported","error":"Closing other apps is not available on Android.","ok":false}`},
		{`{"op":"kill_app"}`, `{"code":"not_supported","error":"Closing other apps is not available on Android.","ok":false}`},
		{`{"op":"restart_app"}`, `{"code":"not_supported","error":"Closing other apps is not available on Android.","ok":false}`},
		{`{"op":"version"}`, `{"ok":true,"result":{"version":"` + Version + `"}}`},
		{`{"op":"constants"}`, `{"ok":true,"result":{"dns_v4":"10.111.0.1","dns_v6":"fd00:696d::1","metered":false,"mtu":1500,"routes":["0.0.0.0/0","::/0"],"tun_v4":"10.111.0.2/32","tun_v6":"fd00:696d::2/128"}}`},
		{`{"op":"teardown_idle"}`, `{"ok":true,"result":{"remaining":0,"removed":[]}}`},
		{`{"op":"remove_route","args":{"iface":"x","app":"y"}}`, `{"code":"not_saved","error":"This route is not saved.","ok":false}`},
		{`{"op":"set_limit","args":{"iface":"x","down":"fast"}}`, `{"code":"invalid_request","error":"set_limit needs iface, down and up (Mbit/s or null)","ok":false}`},
		{`{"op":"platform_state","args":{"needs_setup":true}}`, `{"ok":true,"result":{"needs_setup":true,"other_vpn":false}}`},
	} {
		if got := e.core.Call(c.req); got != c.want {
			t.Errorf("%s\n got  %s\n want %s", c.req, got, c.want)
		}
	}
}

func TestVPNConfigFollowsTheRoutes(t *testing.T) {
	e := newEnv(t)
	cfg := e.call("vpn_config", nil).(map[string]any)
	if cfg["ready"] != false || len(cfg["apps"].([]any)) != 0 {
		t.Fatalf("empty config %v", cfg)
	}
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.route("wlan0", "other", otherUID)
	cfg = e.call("vpn_config", nil).(map[string]any)
	b, _ := json.Marshal(map[string]any{"apps": cfg["apps"], "underlying": cfg["underlying"], "ready": cfg["ready"], "dns": cfg["dns"]})
	if string(b) != `{"apps":["app","other"],"dns":["10.111.0.1","fd00:696d::1"],"ready":true,"underlying":[100,200]}` {
		t.Fatalf("config %s", b)
	}
}

// reentrantPlatform calls back into the engine from inside ApplyRoutedApps, as Kotlin does when
// it rebuilds the VPN and reads vpn_config / sets the platform state on the same thread.
type reentrantPlatform struct {
	*fakePlatform
	core *Core
}

func (p *reentrantPlatform) ApplyRoutedApps(apps string) {
	p.fakePlatform.ApplyRoutedApps(apps)
	p.core.Call(`{"op":"vpn_config"}`)
	p.core.Call(`{"op":"snapshot"}`)
	p.core.Call(`{"op":"set_settings","args":{"route_on_start":true}}`)
}

func TestPlatformCallbacksMayCallBackIn(t *testing.T) {
	e := newEnv(t)
	p := &reentrantPlatform{fakePlatform: e.plat, core: e.core}
	e.core.SetPlatform(p)
	e.nets(wifi("wlan0", "mist", 100))
	done := make(chan struct{})
	go func() {
		e.route("wlan0", "app", appUID)
		e.call("remove_route", map[string]any{"iface": "wlan0", "app": "app"})
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("deadlock: a platform callback that calls back in never returned")
	}
	eqList(t, "calls", e.plat.take(), []string{"apply []", "hold wifi true", `apply ["app"]`, "apply []", "hold wifi false"})
}

func TestSetDNSPutsAnsweringServersFirst(t *testing.T) {
	for _, c := range []struct {
		answers, want string
		warnings      int
	}{
		{"", "1.1.1.1 1.0.0.1 9.9.9.9", 1},
		{"1.1.1.1 1.0.0.1 9.9.9.9", "1.1.1.1 1.0.0.1 9.9.9.9", 0},
		{"9.9.9.9 1.0.0.1", "1.0.0.1 9.9.9.9 1.1.1.1", 0},
	} {
		e := newEnv(t)
		e.dns.answers = strings.Fields(c.answers)
		e.nets(wifi("wlan0", "mist", 100))
		res := e.call("set_dns", map[string]any{"iface": "wlan0", "dns": []string{"1.1.1.1", "1.0.0.1", "9.9.9.9"}}).(map[string]any)
		var got []string
		for _, s := range res["servers"].([]any) {
			got = append(got, s.(string))
		}
		if strings.Join(got, " ") != c.want || len(res["warnings"].([]any)) != c.warnings {
			t.Errorf("answers %q: servers %q, warnings %v", c.answers, got, res["warnings"])
		}
	}
}

func TestSnapshotGolden(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), simCell("rmnet0", "Jio", 200, 3, 1, "SIM 1 · Jio"), simLane(4, 2, "Airtel"),
		map[string]any{"iface": "eth0", "handle": 300, "transport": "ethernet", "addrs": []string{"10.0.0.9/24"}, "dns": []string{"10.0.0.1"}})
	e.route("rmnet0", "maps", 10300)
	e.route("sim4", "video", 10600)
	e.route("wlan0", "browser", 10400)
	e.route("eth0", "chat", 10500)
	e.call("set_route_options", map[string]any{"iface": "wlan0", "app": "browser", "running_choice": "adopt"})
	e.call("set_dns", map[string]any{"iface": "wlan0", "dns": []string{"1.1.1.1", "1.0.0.1"}})
	e.call("set_limit", map[string]any{"iface": "rmnet0", "down": 10, "up": 2})
	e.call("remove_route", map[string]any{"iface": "eth0", "app": "chat"})
	e.call("platform_state", map[string]any{"needs_setup": false, "other_vpn": false, "sim_details": "ok"})
	// Mobile data goes away for good: maps waits and a notice is posted.
	e.nets(wifi("wlan0", "mist", 100), simLane(4, 2, "Airtel"), map[string]any{"iface": "eth0", "handle": 300, "transport": "ethernet", "addrs": []string{"10.0.0.9/24"}})
	e.clk.fire(t)
	e.core.Snapshot() // the first snapshot only primes the rate tracker
	e.clk.advance(time.Second)

	got, _ := json.MarshalIndent(e.core.Snapshot(), "", "  ")
	path := filepath.Join("testdata", "snapshot.golden.json")
	if *update {
		_ = os.MkdirAll("testdata", 0o755)
		if err := os.WriteFile(path, append(got, '\n'), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	want, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("%v (run with -update to create it)", err)
	}
	// A Windows checkout may turn the golden file's line ends into CRLF.
	wantText := strings.ReplaceAll(string(want), "\r\n", "\n")
	if strings.TrimSpace(wantText) != strings.TrimSpace(string(got)) {
		t.Fatalf("snapshot differs from %s (run with -update after checking):\n%s", path, got)
	}
}

func TestVerifyThroughTheNetwork(t *testing.T) {
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		_ = http.Serve(ln, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { _, _ = w.Write([]byte("203.0.113.7\n")) }))
	}()

	dialer := &loopDialer{}
	e := &testEnv{t: t, dir: t.TempDir(), plat: newFakePlatform(), clk: newClock()}
	c, err := New(e.dir, e.plat, Options{Now: e.clk.Now, BootEpoch: func() int64 { return 1 }, Dialer: dialer,
		VerifyURL: "http://" + ln.Addr().String() + "/", AfterFunc: e.clk.AfterFunc})
	if err != nil {
		t.Fatal(err)
	}
	e.core = c
	e.nets(wifi("wlan0", "mist", 100))
	res := e.call("verify", map[string]any{"iface": "wlan0"}).(map[string]any)
	if res["public_ip"] != "203.0.113.7" || res["error"] != nil {
		t.Fatalf("verify %v", res)
	}
	wlan, _ := findNetwork(c.nets, "wlan0")
	if got := dialer.opened(); len(got) != 1 || got[0] != wlan.index {
		t.Fatalf("verify dialed %v", got)
	}
	if ok, _, code := e.try("verify", map[string]any{"iface": "nope"}); ok || code != "not_found" {
		t.Fatalf("unknown lane: %s", code)
	}
}

func TestHTTPBodyAndDNSParsing(t *testing.T) {
	for _, c := range []struct{ resp, body string }{
		{"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n1.2.3.4", "1.2.3.4"},
		{"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n1.2.\r\n3\r\n3.4\r\n0\r\n\r\n", "1.2.3.4"},
		{"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n5.6.7.8\n", "5.6.7.8\n"},
	} {
		got, err := readHTTPBody(bufio.NewReader(strings.NewReader(c.resp)))
		if err != nil || got != c.body {
			t.Fatalf("%q -> %q %v", c.resp, got, err)
		}
	}
	if _, err := readHTTPBody(bufio.NewReader(strings.NewReader("HTTP/1.1 503 Busy\r\n\r\n"))); err == nil {
		t.Fatal("503 accepted")
	}
	q, id, err := buildAQuery("api.ipify.org")
	if err != nil {
		t.Fatal(err)
	}
	// Answer: the question echoed, then one A record via a name pointer.
	reply := append([]byte(nil), q...)
	reply[2], reply[3], reply[7] = 0x81, 0x80, 1
	reply = append(reply, 0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 104, 26, 13, 205)
	addrs, err := parseAReply(reply, id)
	if err != nil || len(addrs) != 1 || addrs[0].String() != "104.26.13.205" {
		t.Fatalf("parsed %v %v", addrs, err)
	}
	if _, err := parseAReply(reply, id+1); err == nil {
		t.Fatal("wrong id accepted")
	}
}

func TestANewPlatformGetsTheFullState(t *testing.T) {
	e := newEnv(t)
	e.nets(cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.plat.take()
	e.core.syncPlatform()
	if got := e.plat.take(); len(got) != 0 {
		t.Fatalf("nothing changed, yet %q", got)
	}
	fresh := newFakePlatform()
	e.core.SetPlatform(fresh)
	e.core.syncPlatform()
	eqList(t, "new platform", fresh.take(), []string{"hold cellular true", `apply ["app"]`})
}
