//go:build windows

package safedir

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"unsafe"

	"golang.org/x/sys/windows"
)

// These need an administrator, as GitHub's runner is.
func needsAdmin(t *testing.T) string {
	t.Helper()
	if !windows.GetCurrentProcessToken().IsElevated() {
		t.Skip("needs administrator rights")
	}
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		t.Fatal(err)
	}
	return user.User.Sid.String()
}

// give makes sid the owner of path itself, also when path is a link.
func give(t *testing.T, path, sid string) {
	t.Helper()
	sd, err := windows.SecurityDescriptorFromString("O:" + sid)
	if err != nil {
		t.Fatal(err)
	}
	h, err := openAny(path, windows.WRITE_OWNER)
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(h)
	if err := windows.SetKernelObjectSecurity(h, windows.OWNER_SECURITY_INFORMATION, sd); err != nil {
		t.Fatal(err)
	}
}

func sddlOf(t *testing.T, path string) string {
	t.Helper()
	sd, err := windows.GetNamedSecurityInfo(path, windows.SE_FILE_OBJECT, windows.OWNER_SECURITY_INFORMATION|windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		t.Fatal(err)
	}
	return sd.String()
}

// allow puts the access list in sddl on path itself, as it is and without the folder's.
func allow(t *testing.T, path, sddl string) {
	t.Helper()
	sd, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		t.Fatalf("%s: %v", sddl, err)
	}
	h, err := openAny(path, windows.WRITE_DAC)
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(h)
	if err := windows.SetKernelObjectSecurity(h, windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION, sd); err != nil {
		t.Fatalf("%s: %v", sddl, err)
	}
}

// engineFolder is a folder like the engine's, with nothing wrong in it.
func engineFolder(t *testing.T) string {
	t.Helper()
	dir := filepath.Join(t.TempDir(), "InterMux")
	if replaced, err := Secure(dir); err != nil || replaced != "" {
		t.Fatalf("%q %v", replaced, err)
	}
	write(t, filepath.Join(dir, "routes-state.json"), "routes")
	write(t, filepath.Join(dir, "logs", "engine.log"), "one ")
	if replaced, err := Secure(dir); err != nil || replaced != "" {
		t.Fatalf("the engine's own folder: %q %v", replaced, err)
	}
	return dir
}

func runCmd(args ...string) ([]byte, error) {
	return exec.Command("cmd.exe", append([]string{"/C"}, args...)...).CombinedOutput()
}

func junction(t *testing.T, link, target string) {
	t.Helper()
	if out, err := runCmd("mklink", "/J", link, target); err != nil {
		t.Fatalf("mklink: %v %s", err, out)
	}
}

func TestWindowsNewFolderIsLocked(t *testing.T) {
	needsAdmin(t)
	dir := filepath.Join(t.TempDir(), "InterMux")
	if _, err := Secure(dir); err != nil {
		t.Fatal(err)
	}
	f, err := system{}.look(dir)
	if err != nil || !f.Dir || f.Problem() != "" {
		t.Fatalf("%+v %v", f, err)
	}
	log := filepath.Join(dir, "engine.log")
	file, err := OpenAppend(log)
	if err != nil {
		t.Fatal(err)
	}
	_, _ = file.WriteString("one ")
	_ = file.Close()
	if err := os.WriteFile(filepath.Join(dir, "plain.txt"), nil, 0o644); err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{dir, log, filepath.Join(dir, "plain.txt")} {
		sddl := sddlOf(t, path)
		if !strings.HasPrefix(sddl, "O:BA") || strings.Contains(sddl, ";WD)") || strings.Contains(sddl, ";BU)") || strings.Contains(sddl, ";AU)") {
			t.Errorf("%s: %s", path, sddl)
		}
	}
	if err := os.RemoveAll(dir); err != nil {
		t.Fatal(err)
	}
}

// A folder of the administrators is kept with everything in it, and a log with an empty access list
// can be opened.
func TestWindowsFolderWithAnEmptyListIsKept(t *testing.T) {
	needsAdmin(t)
	dir := engineFolder(t)
	log, state := filepath.Join(dir, "logs", "engine.log"), filepath.Join(dir, "routes-state.json")
	setupLog := filepath.Join(dir, "setup.log")
	write(t, setupLog, "setup")
	for _, path := range []string{log, filepath.Dir(log), setupLog} {
		allow(t, path, "D:")
	}
	allow(t, state, "D:P(A;;FA;;;SY)(A;;FA;;;BA)")
	allow(t, dir, "D:P(A;;FA;;;SY)(A;;FA;;;BA)")
	if _, err := os.ReadFile(log); err == nil {
		t.Log("the log can be read although its access list is empty")
	}

	if replaced, err := Secure(dir); err != nil || replaced != "" {
		t.Fatalf("%q %v", replaced, err)
	}
	for _, path := range []string{log, filepath.Dir(log), setupLog} {
		if sddl := sddlOf(t, path); !strings.Contains(sddl, ";FA;;;SY)") || !strings.Contains(sddl, ";FA;;;BA)") {
			t.Errorf("the access list of %s is %s", path, sddl)
		}
	}
	if raw, err := ReadFile(state); err != nil || string(raw) != "routes" {
		t.Fatalf("%q %v", raw, err)
	}
	f, err := OpenAppend(log)
	if err != nil {
		t.Fatal(err)
	}
	_, _ = f.WriteString("two")
	_ = f.Close()
	if raw, err := os.ReadFile(log); err != nil || string(raw) != "one two" {
		t.Fatalf("%q %v", raw, err)
	}
	if raw, err := os.ReadFile(setupLog); err != nil || string(raw) != "setup" {
		t.Fatalf("%q %v", raw, err)
	}
}

// The folder is locked, but not yet what is in it. Some of it belongs to SYSTEM, whose files
// administrators do not own.
func TestWindowsHalfLockedFolderIsKept(t *testing.T) {
	needsAdmin(t)
	dir := engineFolder(t)
	log := filepath.Join(dir, "logs", "engine.log")
	for _, path := range []string{log, filepath.Dir(log)} {
		if out, err := runCmd("icacls", path, "/setowner", "*S-1-5-18"); err != nil {
			t.Fatalf("icacls: %v %s", err, out)
		}
		allow(t, path, "D:")
	}
	if replaced, err := Secure(dir); err != nil || replaced != "" {
		t.Fatalf("%q %v", replaced, err)
	}
	if raw, err := os.ReadFile(log); err != nil || string(raw) != "one " {
		t.Fatalf("%q %v", raw, err)
	}
}

// One thing is wrong each time, and the reason must name it.
func TestWindowsFolderOfAUserIsMovedAside(t *testing.T) {
	sid := needsAdmin(t)
	elsewhere := t.TempDir()
	outside := filepath.Join(elsewhere, "outside.txt")
	write(t, outside, "secret")
	before := sddlOf(t, elsewhere)
	const own = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
	const users = "S-1-5-32-545"
	remove := func(path string) {
		t.Helper()
		if err := os.RemoveAll(path); err != nil {
			t.Fatal(err)
		}
	}
	for name, c := range map[string]struct {
		change func(t *testing.T, dir string)
		reason string
	}{
		"the folder": {func(t *testing.T, dir string) { give(t, dir, sid) }, "InterMux belongs to " + sid},
		"a folder with an empty list": {func(t *testing.T, dir string) {
			give(t, dir, sid)
			allow(t, dir, "D:")
			t.Cleanup(func() { // so that it can be deleted
				aside, _ := filepath.Glob(dir + ".replaced-*")
				for _, path := range aside {
					allow(t, path, own)
				}
			})
		}, "InterMux belongs to " + sid},
		"a junction": {func(t *testing.T, dir string) { remove(dir); junction(t, dir, elsewhere) }, "InterMux is a link"},
		"a junction of BA": {func(t *testing.T, dir string) {
			remove(dir)
			junction(t, dir, elsewhere)
			give(t, dir, "BA")
		}, "InterMux is a link"},
		"a junction to nothing": {func(t *testing.T, dir string) {
			remove(dir)
			gone := filepath.Join(t.TempDir(), "gone")
			if err := os.Mkdir(gone, 0o755); err != nil {
				t.Fatal(err)
			}
			junction(t, dir, gone)
			remove(gone)
		}, "InterMux is a link"},
		"a junction to nowhere": {func(t *testing.T, dir string) {
			remove(dir)
			base := filepath.Join(t.TempDir(), "gone")
			gone := filepath.Join(base, "too")
			if err := os.MkdirAll(gone, 0o755); err != nil {
				t.Fatal(err)
			}
			junction(t, dir, gone)
			remove(base)
		}, "InterMux is a link"},
		"a symbolic link to nothing": {func(t *testing.T, dir string) {
			remove(dir)
			if out, err := runCmd("mklink", "/D", dir, filepath.Join(t.TempDir(), "gone")); err != nil {
				t.Fatalf("mklink: %v %s", err, out)
			}
		}, "InterMux is a link"},
		"a file in it": {func(t *testing.T, dir string) { give(t, filepath.Join(dir, "routes-state.json"), sid) }, "routes-state.json belongs to " + sid},
		"a junction in it": {func(t *testing.T, dir string) {
			remove(filepath.Join(dir, "logs"))
			junction(t, filepath.Join(dir, "logs"), elsewhere)
		}, "logs is a link"},
		"a hard link in it": {func(t *testing.T, dir string) {
			if err := os.Link(outside, filepath.Join(dir, "setup.log")); err != nil {
				t.Fatal(err)
			}
		}, "setup.log has a second name"},
		"a symbolic link in it": {func(t *testing.T, dir string) {
			if err := os.Symlink(outside, filepath.Join(dir, "setup.log")); err != nil {
				t.Fatal(err)
			}
		}, "setup.log is a link"},
		"a folder that users may write":  {func(t *testing.T, dir string) { allow(t, dir, own+"(A;;0x2;;;BU)") }, "InterMux can be changed by " + users},
		"a folder that passes on rights": {func(t *testing.T, dir string) { allow(t, dir, own+"(A;OICIIO;FA;;;BU)") }, "InterMux can be changed by " + users},
		"a folder without a list":        {func(t *testing.T, dir string) { allow(t, dir, "D:NO_ACCESS_CONTROL") }, "InterMux can be changed by S-1-1-0"},
		"a file that a user may write": {func(t *testing.T, dir string) {
			allow(t, filepath.Join(dir, "routes-state.json"), own+"(A;;0x4;;;"+sid+")")
		}, "routes-state.json can be changed by " + sid},
		"a folder in it that users may delete": {func(t *testing.T, dir string) {
			allow(t, filepath.Join(dir, "logs"), own+"(A;;SD;;;BU)")
		}, "logs can be changed by " + users},
	} {
		t.Run(name, func(t *testing.T) {
			dir := engineFolder(t)
			c.change(t, dir)
			replaced, err := Secure(dir)
			if err != nil || !strings.Contains(replaced, c.reason) {
				t.Fatalf("%q does not say %q, %v", replaced, c.reason, err)
			}
			if list, err := os.ReadDir(dir); err != nil || len(list) != 0 {
				t.Fatalf("%v %v", list, err)
			}
			f, err := system{}.look(dir)
			if err != nil || f.exposed() != "" {
				t.Fatalf("%+v %v", f, err)
			}
			if raw, err := os.ReadFile(outside); err != nil || string(raw) != "secret" {
				t.Fatalf("the file elsewhere: %q %v", raw, err)
			}
			if after := sddlOf(t, elsewhere); after != before {
				t.Fatalf("the folder elsewhere got other permissions:\n%s\n%s", before, after)
			}
		})
	}
}

// What Windows makes of every list in the shared cases, read back from a real file or folder.
func TestWindowsWhoMayWrite(t *testing.T) {
	needsAdmin(t)
	base := t.TempDir()
	for i, c := range listCases(t) {
		if c.SDDL == "" {
			continue
		}
		t.Run(c.Name, func(t *testing.T) {
			path := filepath.Join(base, fmt.Sprint(i))
			if c.Folder {
				if err := os.Mkdir(path, 0o755); err != nil {
					t.Fatal(err)
				}
			} else {
				write(t, path, "")
			}
			allow(t, path, c.SDDL)
			f, err := system{}.look(path)
			if err != nil {
				t.Errorf("%v", err)
			} else if (f.Writer == "") != (c.Writer == "") {
				t.Errorf("%q, want %q; the list is %s", f.Writer, c.Writer, sddlOf(t, path))
			}
			allow(t, path, "D:P(A;;FA;;;SY)(A;;FA;;;BA)") // so that it can be deleted
		})
	}
}

func TestWindowsFilesAreOpenedWithoutLinks(t *testing.T) {
	sid := needsAdmin(t)
	dir := t.TempDir()
	mine, theirs := filepath.Join(dir, "mine"), filepath.Join(dir, "theirs")
	write(t, mine, "text")
	give(t, mine, "BA")
	write(t, theirs, "text")
	give(t, theirs, sid)
	link := filepath.Join(dir, "link")
	if err := os.Symlink(mine, link); err != nil {
		t.Fatal(err)
	}
	if raw, err := ReadFile(mine); err != nil || string(raw) != "text" {
		t.Fatalf("%q %v", raw, err)
	}
	for _, path := range []string{theirs, link, dir} {
		if f, err := Open(path); err == nil {
			f.Close()
			t.Errorf("%s was opened", path)
		}
		if f, err := OpenAppend(path); err == nil {
			f.Close()
			t.Errorf("%s was opened for writing", path)
		}
	}
}

// The user who started setup may read why it failed; a start of the engine does not change that.
func TestWindowsResultOfSetupStaysReadable(t *testing.T) {
	sid := needsAdmin(t)
	dir := filepath.Join(t.TempDir(), "InterMux")
	if _, err := Secure(dir); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "setup-result.txt")
	sa, err := SecurityAttributes("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;" + sid + ")")
	if err != nil {
		t.Fatal(err)
	}
	h, err := openPath(path, windows.GENERIC_WRITE, windows.CREATE_NEW, 0, sa)
	if err != nil {
		t.Fatal(err)
	}
	_ = windows.CloseHandle(h)
	before := sddlOf(t, path)
	if replaced, err := Secure(dir); err != nil || replaced != "" {
		t.Fatalf("%q %v", replaced, err)
	}
	if after := sddlOf(t, path); after != before {
		t.Fatalf("%s\n%s", before, after)
	}
}

// A folder made without administrator rights is not the engine's.
func TestWindowsFolderNeedsAnAdministrator(t *testing.T) {
	sid := needsAdmin(t)
	dir := t.TempDir()
	give(t, dir, "BA")
	if out, err := runCmd("icacls", dir, "/grant", "*S-1-5-11:(OI)(CI)F"); err != nil {
		t.Fatalf("%v %s", err, out)
	}
	var process windows.Token
	if err := windows.OpenProcessToken(windows.CurrentProcess(), windows.TOKEN_ALL_ACCESS, &process); err != nil {
		t.Fatal(err)
	}
	defer process.Close()
	var limited windows.Token
	create := windows.NewLazySystemDLL("advapi32.dll").NewProc("CreateRestrictedToken")
	const luaToken = 0x4
	if ok, _, err := create.Call(uintptr(process), luaToken, 0, 0, 0, 0, 0, 0, uintptr(unsafe.Pointer(&limited))); ok == 0 {
		t.Fatal(err)
	}
	defer limited.Close()
	var acting windows.Token
	if err := windows.DuplicateTokenEx(limited, windows.TOKEN_ALL_ACCESS, nil, windows.SecurityImpersonation, windows.TokenImpersonation, &acting); err != nil {
		t.Fatal(err)
	}
	defer acting.Close()
	// The owner is written out: Windows may want to give a new folder to Administrators by itself.
	mine, err := SecurityAttributes("O:" + sid + "D:P" + "(A;OICI;FA;;;AU)")
	if err != nil {
		t.Fatal(err)
	}
	plain, err := windows.UTF16PtrFromString(filepath.Join(dir, "b"))
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan [2]error, 1)
	go func() {
		runtime.LockOSThread() // never used again
		if err := windows.SetThreadToken(nil, acting); err != nil {
			done <- [2]error{nil, err}
			return
		}
		done <- [2]error{system{}.create(filepath.Join(dir, "a")), windows.CreateDirectory(plain, mine)}
	}()
	got := <-done
	if got[0] == nil {
		t.Error("a folder owned by Administrators was made without their rights")
	}
	if got[1] != nil {
		t.Fatalf("a plain folder: %v", got[1])
	}
	if f, err := (system{}).look(filepath.Join(dir, "b")); err != nil || f.Problem() == "" {
		t.Fatalf("a user's folder passes as the engine's: %+v %v", f, err)
	}
}
