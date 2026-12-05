// Package journal records every change the engine makes to Windows
// networking (adapter, routes, VPN default routes, firewall filters) before
// it makes it, so a crashed engine can be undone by `intermux-net recover`
// or by the next service start.
//
// The API below is fixed. W1 (engine) implements it; W2 (service/CLI) calls
// Recover and DefaultPath.
package journal

import (
	"errors"
	"os"
	"path/filepath"
)

// Entry kinds.
const (
	KindAdapter  = "adapter"   // Wintun adapter; Data: {"name","guid"}
	KindRoute    = "route"     // capture route; Data: {"prefix","ifindex","metric"}
	KindVPNRoute = "vpn_route" // synthetic default route on a VPN adapter
	KindWFP      = "wfp"       // firewall filter; Data: {"filter_id"}
)

// Entry is one recorded change.
type Entry struct {
	ID   string            `json:"id"`
	Kind string            `json:"kind"`
	Data map[string]string `json:"data"`
}

// ErrNotImplemented is returned until W1 lands the implementation.
var ErrNotImplemented = errors.New("journal: not implemented")

// DefaultPath is %ProgramData%\InterMux\journal.json (falls back to the
// current directory when ProgramData is unset, which only happens in tests).
func DefaultPath() string {
	base := os.Getenv("ProgramData")
	if base == "" {
		base = "."
	}
	return filepath.Join(base, "InterMux", "journal.json")
}

// Journal is an append/remove log persisted to a JSON file.
type Journal struct {
	path string
}

// Open loads (or creates) the journal at path.
func Open(path string) (*Journal, error) { return &Journal{path: path}, nil }

// Record persists e before the caller applies the change.
func (j *Journal) Record(e Entry) error { return ErrNotImplemented }

// Done removes the entry once the change has been undone normally.
func (j *Journal) Done(id string) error { return ErrNotImplemented }

// Recover undoes every entry still in the journal at path, in reverse order,
// and empties the journal. It is safe to call when nothing is recorded.
func Recover(path string) error { return nil }
