//go:build windows

package journal

import (
	"os"
	"path/filepath"
	"testing"

	"golang.org/x/sys/windows"
)

// engine.log lives below the protected folder. Administrators must be able to read it and the
// engine must be able to open it again at its next start.
func TestFilesBelowTheProtectedFolderStayAccessible(t *testing.T) {
	if !windows.GetCurrentProcessToken().IsElevated() {
		t.Skip("needs an administrator")
	}
	dir := filepath.Join(t.TempDir(), "InterMux")
	logFile := filepath.Join(dir, "logs", "engine.log")
	if err := os.MkdirAll(filepath.Dir(logFile), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(logFile, []byte("one"), 0o644); err != nil {
		t.Fatal(err)
	}

	// What engines up to 3.0.0-beta.2.1 did to the folder.
	sd, err := journalSecurityDescriptor(journalSDDL)
	if err != nil {
		t.Fatal(err)
	}
	dacl, _, err := sd.DACL()
	if err != nil {
		t.Fatal(err)
	}
	if err := windows.SetNamedSecurityInfo(dir, windows.SE_FILE_OBJECT,
		windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION, nil, nil, dacl, nil); err != nil {
		t.Fatal(err)
	}
	if _, err := os.ReadFile(logFile); err == nil {
		t.Fatal("the old folder protection should lock the log; this test checks nothing")
	}

	if err := WriteProtectedFile(filepath.Join(dir, "state.json"), []byte("{}")); err != nil {
		t.Fatal(err)
	}
	f, err := os.OpenFile(logFile, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o644)
	if err != nil {
		t.Fatalf("open the log again: %v", err)
	}
	_, _ = f.WriteString(" two")
	_ = f.Close()
	if raw, err := os.ReadFile(logFile); err != nil || string(raw) != "one two" {
		t.Fatalf("log = %q, %v", raw, err)
	}
}
