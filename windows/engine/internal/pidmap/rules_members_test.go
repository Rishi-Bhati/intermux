package pidmap

import "testing"

// A launcher that exits right after starting the real process (Firefox does this) must not make
// the binding look stopped: the child running the same executable is still a member.
func TestMembersByBindingFollowsExeAndChildrenAfterLauncherExits(t *testing.T) {
	rt := NewRuleTable()
	rule := RouteRule{BindingID: "b1", Iface: "Wi-Fi 2", AppPath: `C:\Firefox\firefox.exe`, OwnerSID: "S-1"}
	if err := rt.RegisterPID(100, "S-1", rule, true); err != nil {
		t.Fatal(err)
	}
	rt.RegisterExe(rule.AppPath, rule)
	rt.UpdateSnapshot([]ProcInfo{
		{PID: 200, PPID: 100, Exe: `C:\Firefox\firefox.exe`, UserSID: "S-1"},
		{PID: 201, PPID: 200, Exe: `C:\Firefox\firefox.exe`, UserSID: "S-1"},
		{PID: 300, PPID: 1, Exe: `C:\Other\other.exe`, UserSID: "S-1"},
		{PID: 400, PPID: 1, Exe: `C:\Firefox\firefox.exe`, UserSID: "S-2"},
	})
	got := rt.MembersByBinding()["b1"]
	if len(got) != 2 || got[0] != 200 || got[1] != 201 {
		t.Fatalf("members = %v, want [200 201]", got)
	}
}
