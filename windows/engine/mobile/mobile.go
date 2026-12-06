// Package mobile is the InterMux engine as the Android app sees it (built with gomobile bind;
// Java package "mobile"). Kotlin implements Platform and calls the functions below; all the
// engine work lives in internal/droid.
//
// Ownership: AttachTun takes ownership of the descriptor (use ParcelFileDescriptor.detachFd()
// and never close it from Kotlin). Platform methods may be called from any thread, including
// while a call into this package is running; they must not block for long.
package mobile

import (
	"errors"
	"sync"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/droid"
)

// Platform is implemented in Kotlin and called by the engine.
type Platform interface {
	// OwnerUID returns the UID owning a flow (getConnectionOwnerUid), or -1 when unknown.
	OwnerUID(proto int, srcIP string, srcPort int, dstIP string, dstPort int) int
	// ApplyRoutedApps (re)establishes the VPN with exactly these allowed apps (a JSON array of
	// package names) and calls AttachTun with the new descriptor. An empty list means stop the
	// VPN (an empty allowed list would capture every app).
	ApplyRoutedApps(packagesJSON string)
	// HoldNetwork requests ("cellular", "ethernet", "wifi") a network to stay up, or releases it.
	HoldNetwork(transport string, hold bool)
	// Notify passes a notice ({"id","text","undo"}) for the system notification.
	Notify(json string)
	// Log writes a line to the app log (level: android.util.Log priority).
	Log(level int, msg string)
}

var (
	mu   sync.Mutex
	core *droid.Core
)

var errNotInit = errors.New("engine is not initialised")

// Init loads the saved routes and settings from dataDir. No tun yet. Calling it again while
// running only replaces the platform.
func Init(dataDir string, p Platform) error {
	mu.Lock()
	defer mu.Unlock()
	if core != nil {
		core.SetPlatform(p)
		core.Start()
		return nil
	}
	c, err := droid.New(dataDir, p, droid.Options{})
	if err != nil {
		return err
	}
	core = c
	c.Start()
	return nil
}

func current() *droid.Core {
	mu.Lock()
	defer mu.Unlock()
	return core
}

// AttachTun starts the stack on the VPN descriptor, or swaps a new descriptor under the running
// stack without dropping other apps' connections.
func AttachTun(fd int, mtu int) error {
	c := current()
	if c == nil {
		return errNotInit
	}
	return c.AttachTun(fd, mtu)
}

// DetachTun tells the engine the VPN went down.
func DetachTun() {
	if c := current(); c != nil {
		c.DetachTun()
	}
}

// UpdateNetworks takes the full list of networks (JSON array; see android-common.md).
func UpdateNetworks(networksJSON string) {
	if c := current(); c != nil {
		_ = c.UpdateNetworks(networksJSON)
	}
}

// Call runs one op: {"op":..,"args":{..}} -> {"ok":true,"result":..} or
// {"ok":false,"error":"..","code":".."}.
func Call(requestJSON string) string {
	c := current()
	if c == nil {
		return `{"ok":false,"error":"The engine is not running.","code":"engine_unavailable"}`
	}
	return c.Call(requestJSON)
}

// Version is the engine version.
func Version() string { return droid.Version }

// Shutdown stops the engine and saves its state. Init starts it again.
func Shutdown() {
	mu.Lock()
	c := core
	core = nil
	mu.Unlock()
	if c != nil {
		c.Shutdown()
	}
}
