// Package journal records every change the engine makes to Windows
// networking (adapter, routes, VPN default routes, firewall filters) before
// it makes it, so a crashed engine can be undone by `intermux-net recover`
// or by the next service start.
//
// The API below is fixed. W1 (engine) implements it; W2 (service/CLI) calls
// Recover and DefaultPath.
package journal

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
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

// ErrNotImplemented is kept for API compatibility.
var ErrNotImplemented = errors.New("journal: not implemented")

// Undoer executes crash-recovery rollbacks for each recorded Entry kind.
type Undoer interface {
	DeleteRoute(data map[string]string) error
	DeleteVPNRoute(data map[string]string) error
	DeleteWFPFilter(data map[string]string) error
	DeleteAdapter(data map[string]string) error
}

type diskJournal struct {
	Version int     `json:"version"`
	Entries []Entry `json:"entries"`
}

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
	mu      sync.Mutex
	path    string
	entries []Entry
}

// Open loads (or creates) the journal at path.
func Open(path string) (*Journal, error) {
	if path == "" {
		path = DefaultPath()
	}
	if err := ensureSecureDirPlatform(filepath.Dir(path)); err != nil {
		return nil, err
	}
	entries, err := readJournalEntries(path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	j := &Journal{
		path:    path,
		entries: entries,
	}
	if errors.Is(err, os.ErrNotExist) {
		if werr := j.persistLocked(); werr != nil {
			return nil, werr
		}
	}
	return j, nil
}

// Record persists e before the caller applies the change.
func (j *Journal) Record(e Entry) error {
	if j == nil {
		return errors.New("journal: nil journal")
	}
	if e.ID == "" {
		return errors.New("journal: entry id is required")
	}
	if e.Kind == "" {
		return errors.New("journal: entry kind is required")
	}

	cp := Entry{
		ID:   e.ID,
		Kind: e.Kind,
		Data: copyMap(e.Data),
	}

	j.mu.Lock()
	defer j.mu.Unlock()

	replaced := false
	for i := range j.entries {
		if j.entries[i].ID == cp.ID {
			j.entries[i] = cp
			replaced = true
			break
		}
	}
	if !replaced {
		j.entries = append(j.entries, cp)
	}
	return j.persistLocked()
}

// Done removes the entry once the change has been undone normally.
func (j *Journal) Done(id string) error {
	if j == nil {
		return nil
	}
	if id == "" {
		return nil
	}

	j.mu.Lock()
	defer j.mu.Unlock()

	idx := -1
	for i := range j.entries {
		if j.entries[i].ID == id {
			idx = i
			break
		}
	}
	if idx < 0 {
		return nil
	}
	j.entries = append(j.entries[:idx], j.entries[idx+1:]...)
	return j.persistLocked()
}

// Entries returns a defensive copy of currently recorded entries.
func (j *Journal) Entries() []Entry {
	if j == nil {
		return nil
	}
	j.mu.Lock()
	defer j.mu.Unlock()
	out := make([]Entry, len(j.entries))
	for i, e := range j.entries {
		out[i] = Entry{
			ID:   e.ID,
			Kind: e.Kind,
			Data: copyMap(e.Data),
		}
	}
	return out
}

func (j *Journal) persistLocked() error {
	return writeJournalEntries(j.path, j.entries)
}

// Recover undoes every entry still in the journal at path, in reverse order,
// and empties the journal. It is safe to call when nothing is recorded.
func Recover(path string) error {
	return RecoverWith(path, newPlatformUndoer())
}

// RecoverWith undoes every entry still in the journal at path in reverse order
// using undo, then truncates (empties) the journal if all entries succeed.
func RecoverWith(path string, undo Undoer) error {
	if path == "" {
		path = DefaultPath()
	}
	entries, err := readJournalEntries(path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return nil
		}
		return err
	}
	if len(entries) == 0 {
		return nil
	}
	if undo == nil {
		return errors.New("journal: nil undoer")
	}

	var failed []Entry
	var errs []error
	for i := len(entries) - 1; i >= 0; i-- {
		e := entries[i]
		var uerr error
		switch e.Kind {
		case KindRoute:
			uerr = undo.DeleteRoute(copyMap(e.Data))
		case KindVPNRoute:
			uerr = undo.DeleteVPNRoute(copyMap(e.Data))
		case KindWFP:
			uerr = undo.DeleteWFPFilter(copyMap(e.Data))
		case KindAdapter:
			uerr = undo.DeleteAdapter(copyMap(e.Data))
		default:
			uerr = nil
		}
		if uerr != nil {
			errs = append(errs, fmt.Errorf("undo %s (%s): %w", e.Kind, e.ID, uerr))
			failed = append(failed, e)
		}
	}

	if len(failed) == 0 {
		if werr := writeJournalEntries(path, nil); werr != nil {
			return werr
		}
		return nil
	}

	// Preserve original order for entries that failed to undo.
	for l, r := 0, len(failed)-1; l < r; l, r = l+1, r-1 {
		failed[l], failed[r] = failed[r], failed[l]
	}
	if werr := writeJournalEntries(path, failed); werr != nil {
		errs = append(errs, werr)
	}
	return errors.Join(errs...)
}

func readJournalEntries(path string) ([]Entry, error) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	if len(raw) == 0 {
		return nil, nil
	}
	var disk diskJournal
	if err := json.Unmarshal(raw, &disk); err == nil {
		return disk.Entries, nil
	}
	var bare []Entry
	if err := json.Unmarshal(raw, &bare); err == nil {
		return bare, nil
	}
	return nil, fmt.Errorf("journal: corrupt journal file %s", path)
}

func writeJournalEntries(path string, entries []Entry) error {
	if err := ensureSecureDirPlatform(filepath.Dir(path)); err != nil {
		return err
	}
	if entries == nil {
		entries = []Entry{}
	}
	raw, err := json.MarshalIndent(diskJournal{
		Version: 1,
		Entries: entries,
	}, "", "  ")
	if err != nil {
		return err
	}
	raw = append(raw, '\n')
	return writeAtomicPlatform(path, raw)
}

func copyMap(m map[string]string) map[string]string {
	if len(m) == 0 {
		return nil
	}
	cp := make(map[string]string, len(m))
	for k, v := range m {
		cp[k] = v
	}
	return cp
}

// SecureDir creates dir if needed and protects it like the journal's folder.
func SecureDir(dir string) error { return ensureSecureDirPlatform(dir) }

// WriteProtectedFile writes data to path atomically with the same protection as the journal:
// the directory and file get a protected DACL (SYSTEM and Administrators only) on Windows,
// mode 0600 elsewhere. Used for other engine state kept beside the journal.
func WriteProtectedFile(path string, data []byte) error {
	if err := ensureSecureDirPlatform(filepath.Dir(path)); err != nil {
		return err
	}
	return writeAtomicPlatform(path, data)
}
