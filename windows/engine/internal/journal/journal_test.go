package journal

import (
	"errors"
	"path/filepath"
	"reflect"
	"testing"
)

type fakeUndoer struct {
	ops       []string
	failOnID  string
	failError error
}

func (f *fakeUndoer) DeleteRoute(data map[string]string) error {
	if f.failOnID != "" && data["id"] == f.failOnID {
		return f.failError
	}
	f.ops = append(f.ops, "route:"+data["prefix"])
	return nil
}

func (f *fakeUndoer) DeleteVPNRoute(data map[string]string) error {
	if f.failOnID != "" && data["id"] == f.failOnID {
		return f.failError
	}
	f.ops = append(f.ops, "vpn:"+data["prefix"])
	return nil
}

func (f *fakeUndoer) DeleteWFPFilter(data map[string]string) error {
	if f.failOnID != "" && data["id"] == f.failOnID {
		return f.failError
	}
	f.ops = append(f.ops, "wfp:"+data["filter_id"])
	return nil
}

func (f *fakeUndoer) DeleteAdapter(data map[string]string) error {
	if f.failOnID != "" && data["id"] == f.failOnID {
		return f.failError
	}
	f.ops = append(f.ops, "adapter:"+data["name"])
	return nil
}

func TestJournalRecordDoneAndReverseRecover(t *testing.T) {
	path := filepath.Join(t.TempDir(), "nested", "journal.json")

	// Empty / missing journal recover is a safe no-op.
	if err := RecoverWith(path, &fakeUndoer{}); err != nil {
		t.Fatalf("RecoverWith missing file failed: %v", err)
	}

	j, err := Open(path)
	if err != nil {
		t.Fatalf("Open failed: %v", err)
	}
	if err := j.Record(Entry{ID: "adp-1", Kind: KindAdapter, Data: map[string]string{"name": "InterMux"}}); err != nil {
		t.Fatal(err)
	}
	if err := j.Record(Entry{ID: "rt-1", Kind: KindRoute, Data: map[string]string{"prefix": "1.0.0.0/8", "ifindex": "12"}}); err != nil {
		t.Fatal(err)
	}
	if err := j.Record(Entry{ID: "wfp-1", Kind: KindWFP, Data: map[string]string{"filter_id": "42"}}); err != nil {
		t.Fatal(err)
	}
	if err := j.Record(Entry{ID: "wfp-2", Kind: KindWFP, Data: map[string]string{"filter_id": "43"}}); err != nil {
		t.Fatal(err)
	}
	if err := j.Record(Entry{ID: "vpn-1", Kind: KindVPNRoute, Data: map[string]string{"prefix": "0.0.0.0/0", "ifindex": "9"}}); err != nil {
		t.Fatal(err)
	}
	if err := j.Done("wfp-1"); err != nil {
		t.Fatal(err)
	}

	// Re-open to verify persistence across process restarts.
	j2, err := Open(path)
	if err != nil {
		t.Fatalf("re-Open failed: %v", err)
	}
	if got := len(j2.Entries()); got != 4 {
		t.Fatalf("expected 4 remaining entries, got %d", got)
	}

	undo := &fakeUndoer{}
	if err := RecoverWith(path, undo); err != nil {
		t.Fatalf("RecoverWith failed: %v", err)
	}
	wantOps := []string{"vpn:0.0.0.0/0", "wfp:43", "route:1.0.0.0/8", "adapter:InterMux"}
	if !reflect.DeepEqual(undo.ops, wantOps) {
		t.Fatalf("unexpected reverse undo order: got %v want %v", undo.ops, wantOps)
	}

	// Journal must now be empty.
	j3, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	if got := len(j3.Entries()); got != 0 {
		t.Fatalf("expected empty journal after RecoverWith, got %d", got)
	}
}

func TestJournalRecoverPartialFailureRetainsFailedEntries(t *testing.T) {
	path := filepath.Join(t.TempDir(), "journal.json")
	j, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	_ = j.Record(Entry{ID: "a1", Kind: KindAdapter, Data: map[string]string{"id": "a1", "name": "InterMux"}})
	_ = j.Record(Entry{ID: "r1", Kind: KindRoute, Data: map[string]string{"id": "r1", "prefix": "1.0.0.0/8"}})

	undo := &fakeUndoer{failOnID: "r1", failError: errors.New("busy")}
	if err := RecoverWith(path, undo); err == nil {
		t.Fatal("expected RecoverWith error on failed undo")
	}

	// Adapter succeeded so only failed route entry should remain.
	j2, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	entries := j2.Entries()
	if len(entries) != 1 || entries[0].ID != "r1" {
		t.Fatalf("expected only r1 to remain, got %+v", entries)
	}
}
