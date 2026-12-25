package droid

import (
	"strings"
	"testing"
	"time"
)

func bindingStatus(t *testing.T, e *testEnv, app string) (status string, errText any) {
	t.Helper()
	snap := e.call("snapshot", nil).(map[string]any)
	for _, row := range snap["bindings"].([]any) {
		b := row.(map[string]any)
		if b["app"] == app {
			return b["status"].(string), b["error"]
		}
	}
	t.Fatalf("no binding for %s", app)
	return "", nil
}

func engineField(e *testEnv, key string) any {
	snap := e.call("snapshot", nil).(map[string]any)
	return snap["engine"].(map[string]any)[key]
}

func TestVPNDownIsNeverRouted(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.route("wlan0", "other", appUID+1)
	for _, app := range []string{"app", "other"} {
		if s, _ := bindingStatus(t, e, app); s != "routed" {
			t.Fatalf("%s before: %s", app, s)
		}
	}

	// Android could not start the service: nothing is routed, and the snapshot says why.
	e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": ReasonStartBlocked})
	for _, app := range []string{"app", "other"} {
		s, errText := bindingStatus(t, e, app)
		if s == "routed" {
			t.Fatalf("%s reports routed with the VPN down", app)
		}
		if s != "waiting" || errText != VPNOffMessage {
			t.Fatalf("%s: status %q error %v", app, s, errText)
		}
	}
	if engineField(e, "vpn_active") != false || engineField(e, "vpn_reason") != ReasonStartBlocked {
		t.Fatalf("engine: active %v reason %v", engineField(e, "vpn_active"), engineField(e, "vpn_reason"))
	}
	if msg, _ := engineField(e, "vpn_message").(string); !strings.Contains(msg, "VPN is off") {
		t.Fatalf("message %q", msg)
	}
	snap := e.call("snapshot", nil).(map[string]any)
	for _, row := range snap["interfaces"].([]any) {
		l := row.(map[string]any)
		if (l["name"] == "rmnet0" || l["name"] == "wlan0") && l["waiting"] != true {
			t.Fatalf("lane %v not waiting with the VPN down", l["name"])
		}
	}
	// The saved route itself is untouched (it comes back by itself).
	if r := e.savedRoute("rmnet0", "app"); !r.Active || r.Waiting || r.Error != nil {
		t.Fatalf("saved route changed: %+v", r)
	}

	// Another reason, another text.
	e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": ReasonNoConsent})
	if _, errText := bindingStatus(t, e, "app"); errText == VPNOffMessage || errText == nil {
		t.Fatalf("no-consent error %v", errText)
	}

	// The VPN comes back: routed again, no error.
	e.call("platform_state", map[string]any{"vpn_active": true})
	for _, app := range []string{"app", "other"} {
		if s, errText := bindingStatus(t, e, app); s != "routed" || errText != nil {
			t.Fatalf("%s after: %s %v", app, s, errText)
		}
	}
	if engineField(e, "vpn_reason") != nil || engineField(e, "vpn_message") != nil {
		t.Fatal("reason still set with the VPN up")
	}
}

// Disconnect in Android's settings is a revoke too: only a connected VPN of another app is named.
func TestVPNOffNamesAnotherVPNOnlyWhileItIsConnected(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100))
	e.route("wlan0", "app", appUID)
	for _, c := range []struct {
		reason string
		other  bool
		want   string
	}{
		{ReasonRevoked, false, VPNOffMessage},
		{ReasonRevoked, true, "Another VPN took over from InterMux's VPN. Open InterMux to turn it back on."},
		{ReasonOtherVPN, true, "Another VPN is on, so InterMux's VPN is off. Open InterMux to turn it back on."},
		{ReasonOtherVPN, false, VPNOffMessage},
		{ReasonNoConsent, true, "InterMux needs your permission to start its VPN. Open InterMux to allow it."},
	} {
		e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": c.reason, "other_vpn": c.other})
		if got := engineField(e, "vpn_message"); got != c.want {
			t.Errorf("%s, other %v: %v", c.reason, c.other, got)
		}
		if s, msg := bindingStatus(t, e, "app"); s != "waiting" || msg != c.want {
			t.Errorf("%s, other %v: the route says %s %v", c.reason, c.other, s, msg)
		}
	}
}

func TestVPNDownKeepsOtherReasonsOfWaiting(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": ReasonRevoked})
	// The network goes too: still waiting, and the VPN message goes away only with the VPN.
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.fire(t)
	if s, _ := bindingStatus(t, e, "app"); s != "waiting" {
		t.Fatalf("status %s", s)
	}
	e.call("platform_state", map[string]any{"vpn_active": true})
	if s, _ := bindingStatus(t, e, "app"); s != "waiting" {
		t.Fatalf("a route whose network is gone must keep waiting, got %s", s)
	}
}

func TestStartingIsNotOff(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100))
	e.route("wlan0", "app", appUID)
	e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": ReasonNotStarted})
	e.core.applying.Store(true) // the engine is asking Android to bring the VPN up right now
	s, errText := bindingStatus(t, e, "app")
	e.core.applying.Store(false)
	if s != "waiting" || errText != nil {
		t.Fatalf("while starting: %s %v", s, errText)
	}
}

func TestDetachMarksVPNDown(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100))
	e.route("wlan0", "app", appUID)
	e.core.DetachTun()
	if s, errText := bindingStatus(t, e, "app"); s != "waiting" || errText == nil {
		t.Fatalf("after DetachTun: %s %v", s, errText)
	}
	if engineField(e, "vpn_reason") != ReasonStopped {
		t.Fatalf("reason %v", engineField(e, "vpn_reason"))
	}
	// A reason Kotlin gave first is kept.
	e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": ReasonRevoked})
	e.core.DetachTun()
	if engineField(e, "vpn_reason") != ReasonRevoked {
		t.Fatalf("reason replaced: %v", engineField(e, "vpn_reason"))
	}
}

func waitFor(t *testing.T, what string, ok func() bool) {
	t.Helper()
	for end := time.Now().Add(3 * time.Second); time.Now().Before(end); time.Sleep(5 * time.Millisecond) {
		if ok() {
			return
		}
	}
	t.Fatalf("timed out waiting for %s", what)
}

func TestVPNRetryAppliesAgain(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100))
	if res := e.call("vpn_retry", nil).(map[string]any); res["retry"] != false {
		t.Fatalf("retry without routes: %v", res)
	}
	e.route("wlan0", "app", appUID)
	e.plat.take()
	e.call("platform_state", map[string]any{"vpn_active": false, "vpn_reason": ReasonStartBlocked})
	if got := e.plat.take(); len(got) != 0 {
		t.Fatalf("a report must not restart the VPN by itself: %v", got)
	}
	if res := e.call("vpn_retry", nil).(map[string]any); res["retry"] != true {
		t.Fatalf("retry: %v", res)
	}
	var got []string
	waitFor(t, "apply after vpn_retry", func() bool {
		got = append(got, e.plat.take()...)
		return len(got) > 0
	})
	eqList(t, "retry", got, []string{`apply ["app"]`})
}

// Right after the engine starts, Android reports its networks one by one. A route's network that
// has not been seen yet is not gone, and no notice may say so.
func TestNoLossNoticeBeforeNetworksAreSeen(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.route("wlan0", "other", appUID+1)
	e.core.Shutdown()
	e.plat = newFakePlatform()
	e.open() // the app process restarted: the saved routes load, no network is known

	// The first list is empty, then Wi-Fi alone, then mobile data 3 s later.
	e.nets()
	e.clk.advance(1 * time.Second)
	e.nets(wifi("wlan0", "mist", 100))
	e.clk.advance(2100 * time.Millisecond)
	e.nets(wifi("wlan0", "mist", 100)) // a refresh past the old 2 s grace
	if got := e.notices(); len(got) != 0 {
		t.Fatalf("notices before the networks were seen: %q", got)
	}
	e.clk.advance(100 * time.Millisecond)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 201))
	if got := e.notices(); len(got) != 0 {
		t.Fatalf("notices at start: %q", got)
	}
	for _, c := range e.plat.take() {
		if strings.HasPrefix(c, "notify ") {
			t.Fatalf("platform notice at start: %s", c)
		}
	}
	for _, app := range []string{"app", "other"} {
		if r := e.savedRoute(map[string]string{"app": "rmnet0", "other": "wlan0"}[app], app); r == nil || !r.Active || r.Waiting {
			t.Fatalf("%s route changed: %+v", app, r)
		}
	}
}

// A network that never shows up is still reported, once the startup grace and the loss grace are over.
func TestLossNoticeAfterStartupGrace(t *testing.T) {
	e := newEnv(t)
	e.nets(wifi("wlan0", "mist", 100), cell("rmnet0", "Jio", 200))
	e.route("rmnet0", "app", appUID)
	e.core.Shutdown()
	e.plat = newFakePlatform()
	e.open()

	e.nets(wifi("wlan0", "mist", 100))
	for i := 0; i < 4 && len(e.notices()) == 0; i++ {
		if !e.clk.scheduled() {
			t.Fatal("no watcher pass scheduled for the end of the startup grace")
		}
		e.clk.fire(t)
	}
	if r := e.savedRoute("rmnet0", "app"); !r.Waiting {
		t.Fatalf("route never started waiting: %+v", r)
	}
	if got := e.notices(); len(got) != 1 || got[0] != "Jio is gone. App paused until it returns." {
		t.Fatalf("notices %q", got)
	}
}
