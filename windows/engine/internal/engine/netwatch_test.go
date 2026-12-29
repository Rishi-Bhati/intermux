package engine

import (
	"reflect"
	"testing"
)

func sp(s string) *string { return &s }

func TestDecideNetwork(t *testing.T) {
	wifiMist := WatchNIC{Name: "Wi-Fi", Usable: true, SSID: sp("mist")}
	cases := []struct {
		name  string
		route WatchRoute
		nics  []WatchNIC
		want  []WatchAction
	}{
		{"healthy route needs nothing",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true},
			[]WatchNIC{wifiMist}, nil},
		{"adapter gone, restore on: wait",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true},
			[]WatchNIC{{Name: "Ethernet", Usable: true}},
			[]WatchAction{{ID: "r", Kind: ActWait}}},
		{"already waiting: no duplicate",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true, Waiting: true},
			[]WatchNIC{{Name: "Wi-Fi", Usable: false}}, nil},
		{"adapter down, restore off: remove",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: false},
			[]WatchNIC{{Name: "Wi-Fi", Usable: false}},
			[]WatchAction{{ID: "r", Kind: ActRemove}}},
		{"same adapter back on same SSID: resume",
			WatchRoute{ID: "r", Iface: "wi-fi", Network: "mist", Restore: true, Waiting: true},
			[]WatchNIC{wifiMist}, []WatchAction{{ID: "r", Kind: ActResume}}},
		{"same adapter back on another SSID: keep waiting",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true, Waiting: true},
			[]WatchNIC{{Name: "Wi-Fi", Usable: true, SSID: sp("cafe")}}, nil},
		{"adapter joined another SSID: wait",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true},
			[]WatchNIC{{Name: "Wi-Fi", Usable: true, SSID: sp("cafe")}},
			[]WatchAction{{ID: "r", Kind: ActWait}}},
		{"adapter gone, another adapter on the same SSID: move",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true, Waiting: true},
			[]WatchNIC{{Name: "Ethernet", Usable: true}, {Name: "Wi-Fi 2", Usable: true, SSID: sp("mist")}},
			[]WatchAction{{ID: "r", Kind: ActMove, Iface: "Wi-Fi 2"}}},
		{"other adapter on the SSID but unusable: wait",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true},
			[]WatchNIC{{Name: "Wi-Fi 2", Usable: false, SSID: sp("mist")}},
			[]WatchAction{{ID: "r", Kind: ActWait}}},
		{"no network: only the adapter matters",
			WatchRoute{ID: "r", Iface: "Ethernet", Restore: true, Waiting: true},
			[]WatchNIC{{Name: "Ethernet", Usable: true}}, []WatchAction{{ID: "r", Kind: ActResume}}},
		{"no network, adapter gone: never moves",
			WatchRoute{ID: "r", Iface: "Ethernet", Restore: true},
			[]WatchNIC{{Name: "Ethernet 2", Usable: true}}, []WatchAction{{ID: "r", Kind: ActWait}}},
		{"unknown SSID is trusted",
			WatchRoute{ID: "r", Iface: "Wi-Fi", Network: "mist", Restore: true, Waiting: true},
			[]WatchNIC{{Name: "Wi-Fi", Usable: true}}, []WatchAction{{ID: "r", Kind: ActResume}}},
	}
	for _, c := range cases {
		got := DecideNetwork([]WatchRoute{c.route}, c.nics)
		if !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s: got %+v, want %+v", c.name, got, c.want)
		}
	}
}

func TestEventRing(t *testing.T) {
	r := NewEventRing(3)
	if r.LastID() != 0 {
		t.Fatal("empty ring LastID should be 0")
	}
	for i := 0; i < 5; i++ {
		sid := "S-A"
		if i%2 == 1 {
			sid = "S-B"
		}
		if id := r.Add(Event{Kind: "waiting", OwnerSID: sid}); id != uint64(i+1) {
			t.Fatalf("id %d, want %d", id, i+1)
		}
	}
	all := r.Since(0, "")
	if len(all) != 3 || all[0].ID != 3 || all[2].ID != 5 {
		t.Fatalf("ring should keep the newest 3: %+v", all)
	}
	if got := r.Since(3, ""); len(got) != 2 || got[0].ID != 4 {
		t.Fatalf("since 3: %+v", got)
	}
	a := r.Since(0, "s-a")
	if len(a) != 2 || a[0].ID != 3 || a[1].ID != 5 {
		t.Fatalf("owner filter: %+v", a)
	}
	if r.LastID() != 5 {
		t.Fatalf("LastID %d", r.LastID())
	}
	// That the engine's folder was replaced is for everyone.
	r.Add(Event{Kind: folderReplaced, Folder: "old"})
	for _, sid := range []string{"s-a", "s-b", "s-c"} {
		if got := r.Since(5, sid); len(got) != 1 || got[0].Folder != "old" {
			t.Fatalf("%s: %+v", sid, got)
		}
	}
}
