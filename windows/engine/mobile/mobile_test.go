package mobile

import (
	"strings"
	"testing"
)

type nopPlatform struct{ applied []string }

func (p *nopPlatform) OwnerUID(int, string, int, string, int) int { return -1 }
func (p *nopPlatform) ApplyRoutedApps(s string)                   { p.applied = append(p.applied, s) }
func (p *nopPlatform) HoldNetwork(string, bool)                   {}
func (p *nopPlatform) Notify(string)                              {}
func (p *nopPlatform) Log(int, string)                            {}

func TestLifecycle(t *testing.T) {
	if got := Call(`{"op":"snapshot"}`); !strings.Contains(got, `"code":"engine_unavailable"`) {
		t.Fatalf("before Init: %s", got)
	}
	if err := AttachTun(3, 1500); err == nil {
		t.Fatal("AttachTun before Init")
	}
	dir := t.TempDir()
	p := &nopPlatform{}
	if err := Init(dir, p); err != nil {
		t.Fatal(err)
	}
	if err := Init(dir, p); err != nil {
		t.Fatal("second Init should only replace the platform")
	}
	UpdateNetworks(`[{"iface":"wlan0","handle":5,"transport":"wifi","ssid":"mist","addrs":["192.168.1.5/24"]}]`)
	got := Call(`{"op":"batch","args":{"ops":[{"op":"bind","iface":"wlan0","app":"org.example","uid":10111}]}}`)
	if !strings.Contains(got, `"ok":true`) || strings.Contains(got, `"ok":false`) {
		t.Fatalf("batch: %s", got)
	}
	if snap := Call(`{"op":"snapshot"}`); !strings.Contains(snap, `"platform":"android"`) || !strings.Contains(snap, `"app":"org.example"`) {
		t.Fatalf("snapshot: %s", snap)
	}
	if Version() == "" {
		t.Fatal("no version")
	}
	DetachTun()
	Shutdown()
	if got := Call(`{"op":"snapshot"}`); !strings.Contains(got, "engine_unavailable") {
		t.Fatal("Call after Shutdown")
	}
	// The route was saved: a new Init in the same boot has it.
	if err := Init(dir, p); err != nil {
		t.Fatal(err)
	}
	defer Shutdown()
	if snap := Call(`{"op":"snapshot"}`); !strings.Contains(snap, `"app":"org.example"`) {
		t.Fatalf("after re-Init: %s", snap)
	}
}
