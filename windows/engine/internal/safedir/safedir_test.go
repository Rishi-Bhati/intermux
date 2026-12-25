package safedir

import (
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

const another = "S-1-5-21-1-2-3-1001"

// testDisk is the real file system with made-up owners, and changes between two steps.
type testDisk struct {
	system
	owners map[string]string // path -> SID
	writer map[string]string // path -> who else may write it
	made   bool              // the next create says that it worked
	before map[string]func() // operation -> what happens just before it, once
	fails  map[string]error
	locked []string
}

func (d *testDisk) meanwhile(op string) error {
	if f := d.before[op]; f != nil {
		delete(d.before, op)
		f()
	}
	return d.fails[op]
}

func (d *testDisk) create(dir string) error {
	if err := d.meanwhile("create"); err != nil {
		return err
	}
	if d.made {
		d.made = false
		return nil
	}
	return d.system.create(dir)
}

func (d *testDisk) look(path string) (Facts, error) {
	if err := d.meanwhile("look"); err != nil {
		return Facts{}, err
	}
	f, err := d.system.look(path)
	// Whom a test's file really belongs to, and who may write it, depends on the computer.
	f.Owner, f.Writer = Administrators, d.writer[path]
	if owner := d.owners[path]; owner != "" {
		f.Owner = owner
	}
	return f, err
}

func (d *testDisk) lock(path string) error {
	d.locked = append(d.locked, path)
	return nil
}

func (d *testDisk) move(from, to string) error {
	if err := d.meanwhile("move"); err != nil {
		return err
	}
	return d.system.move(from, to)
}

func write(t *testing.T, path, text string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
}

// aside returns the folders that were moved away.
func aside(t *testing.T, dir string) []string {
	t.Helper()
	list, err := filepath.Glob(dir + ".replaced-*")
	if err != nil {
		t.Fatal(err)
	}
	return list
}

func TestOnesOwnFolderStaysAsItIs(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "InterMux")
	d := &testDisk{}
	if replaced, err := secure(d, dir); err != nil || replaced != "" {
		t.Fatalf("a new folder: %q %v", replaced, err)
	}
	write(t, filepath.Join(dir, "routes-state.json"), "routes")
	write(t, filepath.Join(dir, "logs", "engine.log"), "log")
	for i := 0; i < 2; i++ {
		if replaced, err := secure(d, dir); err != nil || replaced != "" {
			t.Fatalf("%q %v", replaced, err)
		}
	}
	if raw, _ := os.ReadFile(filepath.Join(dir, "routes-state.json")); string(raw) != "routes" || len(aside(t, dir)) != 0 {
		t.Fatalf("lost: %q %v", raw, aside(t, dir))
	}
	// The folder first, then the rest.
	if len(d.locked) < 4 || d.locked[0] != dir {
		t.Fatalf("locked %v", d.locked)
	}
}

func TestAFolderThatIsNotOursIsMovedAside(t *testing.T) {
	for name, change := range map[string]func(t *testing.T, dir string, d *testDisk){
		"another owner": func(t *testing.T, dir string, d *testDisk) { d.owners[dir] = another },
		"a link": func(t *testing.T, dir string, _ *testDisk) {
			elsewhere := t.TempDir()
			write(t, filepath.Join(elsewhere, "routes-state.json"), "other")
			if err := os.RemoveAll(dir); err != nil {
				t.Fatal(err)
			}
			if err := os.Symlink(elsewhere, dir); err != nil {
				t.Fatal(err)
			}
		},
		"a file": func(t *testing.T, dir string, _ *testDisk) {
			if err := os.RemoveAll(dir); err != nil {
				t.Fatal(err)
			}
			write(t, dir, "")
		},
		"a folder that others may write": func(t *testing.T, dir string, d *testDisk) { d.writer[dir] = another },
		"a file that others may write": func(t *testing.T, dir string, d *testDisk) {
			d.writer[filepath.Join(dir, "routes-state.json")] = another
		},
		"a folder in it that others may write": func(t *testing.T, dir string, d *testDisk) {
			d.writer[filepath.Join(dir, "logs")] = another
		},
		"somebody's file in it": func(t *testing.T, dir string, d *testDisk) {
			d.owners[filepath.Join(dir, "routes-state.json")] = another
		},
		"somebody's file further down": func(t *testing.T, dir string, d *testDisk) {
			d.owners[filepath.Join(dir, "logs", "engine.log")] = another
		},
		"somebody's folder in it": func(t *testing.T, dir string, d *testDisk) {
			d.owners[filepath.Join(dir, "logs")] = another
		},
		"a linked folder in it": func(t *testing.T, dir string, _ *testDisk) {
			if err := os.Symlink(t.TempDir(), filepath.Join(dir, "more")); err != nil {
				t.Fatal(err)
			}
		},
		"a linked file in it": func(t *testing.T, dir string, _ *testDisk) {
			if err := os.Symlink("/etc/hostname", filepath.Join(dir, "logs", "engine.log.1")); err != nil {
				t.Fatal(err)
			}
		},
		"a second name of another file": func(t *testing.T, dir string, _ *testDisk) {
			other := filepath.Join(filepath.Dir(dir), "other")
			write(t, other, "secret")
			if err := os.Link(other, filepath.Join(dir, "setup.log")); err != nil {
				t.Fatal(err)
			}
		},
	} {
		t.Run(name, func(t *testing.T) {
			dir := filepath.Join(t.TempDir(), "InterMux")
			write(t, filepath.Join(dir, "routes-state.json"), "other")
			write(t, filepath.Join(dir, "logs", "engine.log"), "other")
			d := &testDisk{owners: map[string]string{}, writer: map[string]string{}}
			change(t, dir, d)
			// After the move the made-up owner is not at this path any more.
			d.before = map[string]func(){"move": func() {
				d.owners, d.writer = nil, nil
				// Its access list is read before it is locked.
				if strings.HasPrefix(name, "a folder that") && len(d.locked) != 0 {
					t.Errorf("locked %v", d.locked)
				}
			}}
			replaced, err := secure(d, dir)
			if err != nil || replaced == "" {
				t.Fatalf("%q %v", replaced, err)
			}
			if list, err := os.ReadDir(dir); err != nil || len(list) != 0 {
				t.Fatalf("not empty: %v %v", list, err)
			}
			if fi, err := os.Lstat(dir); err != nil || !fi.IsDir() {
				t.Fatalf("%v %v", fi, err)
			}
			if moved := aside(t, dir); len(moved) != 1 || !strings.Contains(replaced, moved[0]) {
				t.Fatalf("%v, %q", moved, replaced)
			}
		})
	}
}

// There is a new folder in the place of the one that was moved away, or it cannot be moved.
func TestTheFolderIsMadeAgainMeanwhile(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "InterMux")
	write(t, filepath.Join(dir, "x"), "")
	d := &testDisk{owners: map[string]string{dir: another}}
	d.before = map[string]func(){"move": func() {
		d.before["create"] = func() { write(t, filepath.Join(dir, "y"), "") }
		d.before["move"] = func() { d.owners = nil }
	}}
	if replaced, err := secure(d, dir); err != nil || replaced == "" || len(aside(t, dir)) != 2 {
		t.Fatalf("%q %v %v", replaced, err, aside(t, dir))
	}

	dir = filepath.Join(t.TempDir(), "InterMux")
	write(t, filepath.Join(dir, "x"), "")
	d = &testDisk{owners: map[string]string{dir: another}}
	d.fails = map[string]error{"move": errors.New("in use")}
	if _, err := secure(d, dir); err == nil || !strings.Contains(err.Error(), "in use") || !strings.Contains(err.Error(), another) {
		t.Fatalf("%v", err)
	}

	d.fails = map[string]error{"look": errors.New("no answer")}
	if _, err := secure(d, dir); err == nil || len(aside(t, dir)) != 0 {
		t.Fatalf("what cannot be looked at was taken: %v", err)
	}
}

func TestEnsureTakesOnlyOnesOwn(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "a", "InterMux")
	if err := ensure(&testDisk{}, dir); err != nil {
		t.Fatal(err)
	}
	if err := ensure(&testDisk{}, dir); err != nil {
		t.Fatal(err)
	}
	if err := ensure(&testDisk{owners: map[string]string{dir: another}}, dir); err == nil {
		t.Fatal("somebody else's folder")
	}
	link := filepath.Join(t.TempDir(), "link")
	if err := os.Symlink(dir, link); err != nil {
		t.Fatal(err)
	}
	if err := Ensure(link); err == nil {
		t.Fatal("a link")
	}
}

func TestFilesAreOpenedWithoutLinks(t *testing.T) {
	dir := t.TempDir()
	secret, second := filepath.Join(dir, "secret"), filepath.Join(dir, "second")
	write(t, secret, "secret")
	if raw, err := ReadFile(secret); err != nil || string(raw) != "secret" {
		t.Fatalf("%q %v", raw, err)
	}
	link := filepath.Join(dir, "engine.log")
	if err := os.Symlink(secret, link); err != nil {
		t.Fatal(err)
	}
	refused := func(path string) {
		t.Helper()
		if f, err := Open(path); err == nil {
			f.Close()
			t.Errorf("%s was opened for reading", path)
		}
		if f, err := OpenAppend(path); err == nil {
			f.Close()
			t.Errorf("%s was opened for writing", path)
		}
	}
	refused(link)
	refused(dir)
	if err := os.Link(secret, second); err != nil {
		t.Fatal(err)
	}
	refused(second)

	path := filepath.Join(dir, "new.log")
	for _, text := range []string{"one ", "two"} {
		f, err := OpenAppend(path)
		if err != nil {
			t.Fatal(err)
		}
		_, _ = f.WriteString(text)
		_ = f.Close()
	}
	if raw, _ := ReadFile(path); string(raw) != "one two" {
		t.Fatalf("%q", raw)
	}
}

// listCase is one of tests/data/folder_access.json.
type listCase struct {
	Name    string
	Folder  bool
	SDDL    string
	Entries *[]entry
	Writer  string
}

func listCases(t *testing.T) []listCase {
	t.Helper()
	raw, err := os.ReadFile(filepath.Join("..", "..", "..", "..", "tests", "data", "folder_access.json"))
	if err != nil {
		t.Fatal(err)
	}
	var file struct{ Cases []listCase }
	if err := json.Unmarshal(raw, &file); err != nil || len(file.Cases) < 30 {
		t.Fatalf("%d cases, %v", len(file.Cases), err)
	}
	return file.Cases
}

func TestWhoMayWrite(t *testing.T) {
	for _, c := range listCases(t) {
		var list []entry
		if c.Entries != nil {
			list = *c.Entries
		}
		if got := writer(c.Folder, c.Entries == nil, list); got != c.Writer {
			t.Errorf("%s: %q, want %q", c.Name, got, c.Writer)
		}
	}
}

func TestWhichAccessListsStay(t *testing.T) {
	admins := []entry{{Mask: fullAccess, SID: System}, {Mask: fullAccess, SID: Administrators}}
	reader := append(slices.Clone(admins), entry{Mask: 0x120089, SID: another})
	for _, c := range []struct {
		name      string
		protected bool
		list      []entry
		stays     bool
	}{
		{"the engine's own", true, admins, true},
		{"setup's result, which its user may read", true, reader, true},
		{"one that takes over the folder's", false, admins, false},
		{"an empty one", true, nil, false},
		{"one without SYSTEM", true, admins[1:], false},
		{"one that lets the engine read", true, []entry{{Mask: 0x120089, SID: System}}, false},
		{"one that denies", true, []entry{{Type: 1, Mask: fullAccess, SID: System}}, false},
		{"one that only passes on", true, []entry{{Flags: inheritOnly, Mask: fullAccess, SID: System}}, false},
	} {
		if mayStay(c.protected, c.list) != c.stays {
			t.Errorf("%s: want %v", c.name, c.stays)
		}
	}
}

// Windows makes the missing target of a link and says that it made the folder.
func TestALinkToNothingIsNotTheFolder(t *testing.T) {
	for name, use := range map[string]func(d disk, dir string) (string, error){
		"secure": secure,
		"ensure": func(d disk, dir string) (string, error) { return "", ensure(d, dir) },
	} {
		base := t.TempDir()
		dir, target := filepath.Join(base, "InterMux"), filepath.Join(base, "elsewhere")
		if err := os.Symlink(target, dir); err != nil {
			t.Fatal(err)
		}
		d := &testDisk{fails: map[string]error{"look": fs.ErrNotExist}}
		if name == "secure" {
			d.fails = nil
		}
		d.before = map[string]func(){"create": func() {
			d.fails = nil
			if err := os.Mkdir(target, 0o700); err != nil {
				t.Error(err)
			}
			d.made = true
		}}
		replaced, err := use(d, dir)
		if name == "ensure" {
			if err == nil || !strings.Contains(err.Error(), "is a link") {
				t.Errorf("ensure takes it: %v", err)
			}
			continue
		}
		if err != nil || !strings.Contains(replaced, "is a link") {
			t.Fatalf("%q %v", replaced, err)
		}
		if fi, err := os.Lstat(dir); err != nil || !fi.IsDir() {
			t.Fatalf("%v %v", fi, err)
		}
	}
}

// When the folder above the missing target is gone too, Windows cannot make the target.
func TestALinkToNowhereIsMovedAside(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "InterMux")
	if err := os.Symlink(filepath.Join(filepath.Dir(dir), "no", "nothing"), dir); err != nil {
		t.Fatal(err)
	}
	d := &testDisk{fails: map[string]error{"create": fs.ErrNotExist}}
	d.before = map[string]func(){"move": func() { d.fails = nil }}
	if replaced, err := secure(d, dir); err != nil || !strings.Contains(replaced, "is a link") {
		t.Fatalf("%q %v", replaced, err)
	}
	if fi, err := os.Lstat(dir); err != nil || !fi.IsDir() {
		t.Fatalf("%v %v", fi, err)
	}

	// Nothing is in its place: the first error counts.
	failed := errors.New("cannot be made")
	d = &testDisk{fails: map[string]error{"create": failed}}
	if _, err := secure(d, filepath.Join(t.TempDir(), "InterMux")); !errors.Is(err, failed) {
		t.Fatalf("%v", err)
	}
}

func TestOldFolder(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "InterMux")
	write(t, filepath.Join(dir, "x"+nowAt+"y"), "")
	d := &testDisk{owners: map[string]string{filepath.Join(dir, "x"+nowAt+"y"): another}}
	replaced, err := secure(d, dir)
	if moved := aside(t, dir); err != nil || len(moved) != 1 || OldFolder(dir, replaced) != moved[0] {
		t.Fatalf("%q %v %v", replaced, moved, err)
	}

	// Setup's note counts once, and only when it can be true.
	note := filepath.Join(dir, noteName)
	for text, want := range map[string]string{dir + ".replaced-7": dir + ".replaced-7", "/elsewhere": "", "": ""} {
		write(t, note, text)
		if got := OldFolder(dir, ""); got != want {
			t.Errorf("%q: %q", text, got)
		}
		if got := OldFolder(dir, ""); got != "" {
			t.Errorf("%q again: %q", text, got)
		}
	}
}
