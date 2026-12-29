package engine

import (
	"path/filepath"
	"testing"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

// Saved routes come back with their owner. One without an owner is dropped.
func TestSavedRoutesOfNobodyAreDropped(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, StateFileName)
	saved := `{"version": 1, "settings": {"reconnect_on_move": false}, "routes": [
		{"kind": "pin", "id": "mine", "iface": "Wi-Fi", "app": "C:\\Apps\\mine.exe", "owner_sid": "` + sidA + `", "vpn_down": "keep"},
		{"kind": "pin", "id": "nobody", "iface": "Wi-Fi", "app": "C:\\Apps\\nobody.exe"}]}`
	if err := journal.WriteProtectedFile(path, []byte(saved)); err != nil {
		t.Fatal(err)
	}
	dev := newPipeTUNDev()
	eng := New(Config{
		Mode: "wintun", EnforceSID: true, NICProvider: &fakeNICProvider{list: []nics.NICInfo{
			{Name: "Wi-Fi", IfIndex: 20, Kind: nics.KindWifi, Up: true, Bindable: true, DefaultRoute: true, IPv4CIDRs: []string{"192.168.1.2/24"}, Gateways: []string{"192.168.1.1"}},
		}},
		PIDLookup: &fakePIDResolver{}, Dialer: &taggedLoopDialer{},
		JournalPath: filepath.Join(dir, "journal.json"), StatePath: path,
		TUNOpener: func(tun.Config) (tun.Device, error) { return dev, nil },
	})
	t.Cleanup(func() { _ = eng.Close() })
	if err := eng.StartWintun(1500); err != nil {
		t.Fatal(err)
	}
	eng.mu.RLock()
	defer eng.mu.RUnlock()
	if eng.pins["mine"] == nil || eng.pins["mine"].OwnerSID != sidA || eng.reconnectOnMove {
		t.Errorf("the user's own route or setting is gone: %+v", eng.pins)
	}
	if eng.pins["nobody"] != nil {
		t.Error("a route without an owner came back")
	}
}
