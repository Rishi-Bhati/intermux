package pidmap

import (
	"fmt"
	"testing"
)

func TestExeRulesArePerUserAndPinsRankLast(t *testing.T) {
	rt := NewRuleTable()
	exe := `C:\Apps\Firefox\firefox.exe`
	rt.RegisterExe(exe, RouteRule{BindingID: "pin-a", Iface: "Wi-Fi", OwnerSID: "S-A", IsPin: true})
	rt.RegisterExe(exe, RouteRule{BindingID: "pin-b", Iface: "Ethernet", OwnerSID: "S-B", IsPin: true})

	if r, ok := rt.ResolvePID(10, exe, "S-A", nil); !ok || r.BindingID != "pin-a" {
		t.Fatalf("user A: got %+v ok=%v", r, ok)
	}
	if r, ok := rt.ResolvePID(11, exe, "S-B", nil); !ok || r.BindingID != "pin-b" {
		t.Fatalf("user B: got %+v ok=%v", r, ok)
	}
	if _, ok := rt.ResolvePID(12, exe, "S-C", nil); ok {
		t.Fatal("user C has no rule")
	}

	// A binding for the same exe and user wins over the pin, and the pin returns after it goes.
	rt.RegisterExe(exe, RouteRule{BindingID: "b1", Iface: "Wi-Fi 2", OwnerSID: "S-A"})
	if r, _ := rt.ResolvePID(13, exe, "S-A", nil); r.BindingID != "b1" {
		t.Fatalf("binding should win, got %+v", r)
	}
	rt.UnregisterBinding("b1")
	if r, _ := rt.ResolvePID(14, exe, "S-A", nil); r.BindingID != "pin-a" {
		t.Fatalf("pin should be back, got %+v", r)
	}

	// Re-registering a pin replaces it instead of adding a duplicate.
	rt.RegisterExe(exe, RouteRule{BindingID: "pin-a", Iface: "Wi-Fi 3", OwnerSID: "S-A", IsPin: true})
	if r, _ := rt.ResolvePID(15, exe, "S-A", nil); r.Iface != "Wi-Fi 3" {
		t.Fatalf("pin not replaced: %+v", r)
	}
	if n := len(rt.exeRules[NormalizeExe(exe)]); n != 2 {
		t.Fatalf("want 2 exe rules, got %d", n)
	}
}

func TestRetargetBindingMovesEveryRule(t *testing.T) {
	rt := NewRuleTable()
	rule := RouteRule{BindingID: "b1", Iface: "Wi-Fi", AppPath: `C:\a.exe`, OwnerSID: "S-1"}
	if err := rt.RegisterPID(100, "S-1", rule, true); err != nil {
		t.Fatal(err)
	}
	rt.RegisterExe(rule.AppPath, rule)
	rt.UpdateSnapshot([]ProcInfo{
		{PID: 100, PPID: 1, Exe: `C:\a.exe`, UserSID: "S-1"},
		{PID: 101, PPID: 100, Exe: `C:\child.exe`, UserSID: "S-1"},
	})
	rt.RetargetBinding("b1", "Wi-Fi 2")
	for _, pid := range []uint32{100, 101} {
		if r, ok := rt.ResolvePID(pid, "", "S-1", nil); !ok || r.Iface != "Wi-Fi 2" {
			t.Fatalf("pid %d: %+v ok=%v", pid, r, ok)
		}
	}
	if r, ok := rt.ResolvePID(200, `C:\a.exe`, "S-1", nil); !ok || r.Iface != "Wi-Fi 2" {
		t.Fatalf("exe rule: %+v ok=%v", r, ok)
	}
}

// A route that is registered again for another program has a rule for the new one only.
func TestARouteHasOneExecutable(t *testing.T) {
	rt := NewRuleTable()
	rt.RegisterExe(`C:\Apps\a.exe`, RouteRule{BindingID: "other", Iface: "Wi-Fi", OwnerSID: "S-A"})
	for i := 0; i < 1000; i++ {
		rt.RegisterExe(fmt.Sprintf(`C:\Apps\%d.exe`, i), RouteRule{BindingID: "b1", Iface: "Wi-Fi", OwnerSID: "S-A"})
	}
	if n := len(rt.exeRules); n != 2 {
		t.Fatalf("%d executables", n)
	}
	for exe, want := range map[string]string{`C:\Apps\a.exe`: "other", `C:\Apps\999.exe`: "b1", `C:\Apps\998.exe`: ""} {
		if r, _ := rt.ResolvePID(10, exe, "S-A", nil); r.BindingID != want {
			t.Errorf("%s: %q, want %q", exe, r.BindingID, want)
		}
	}
}
