// Package safedir looks after the engine's folder (%ProgramData%\InterMux) and the files in it. A
// folder that is there already is looked at before it is used: its owner must be an administrator,
// and its access list must let only administrators and SYSTEM change it. Setup does the same
// (rust/intermux-ui/src/wincore/trust.rs); tests/data/folder_access.json has cases for both.
package safedir

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

const (
	System         = "S-1-5-18"
	Administrators = "S-1-5-32-544"

	// WriteAccess are the rights with which a file or folder can be changed.
	WriteAccess uint32 = 0x0002 | // FILE_WRITE_DATA / FILE_ADD_FILE
		0x0004 | // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
		0x0010 | // FILE_WRITE_EA
		0x0040 | // FILE_DELETE_CHILD
		0x0100 | // FILE_WRITE_ATTRIBUTES
		0x00010000 | // DELETE
		0x00040000 | // WRITE_DAC
		0x00080000 | // WRITE_OWNER
		0x10000000 | // GENERIC_ALL
		0x40000000 // GENERIC_WRITE
)

// Facts is what is known about a file or folder itself, never about what a link points to.
type Facts struct {
	Dir   bool
	Link  bool   // a junction or symbolic link
	Names uint32 // how many names a file has; more than one is a hard link
	Owner string
	// Writer is somebody else who may change it, or "". Files that are only opened are not
	// asked for it.
	Writer string
}

// Problem says why this is not InterMux's own, or "". It is the quick look before every use;
// Secure asks for exposed.
func (f Facts) Problem() string {
	switch {
	case f.Link:
		return "is a link"
	case !f.Dir && f.Names > 1:
		return "has a second name"
	case !strings.EqualFold(f.Owner, System) && !strings.EqualFold(f.Owner, Administrators):
		return "belongs to " + f.Owner
	}
	return ""
}

// exposed says why this is not InterMux's own or can be changed by others, or "".
func (f Facts) exposed() string {
	if p := f.Problem(); p != "" {
		return p
	}
	if f.Writer != "" {
		return "can be changed by " + f.Writer
	}
	return ""
}

const (
	everyone    = "S-1-1-0"
	ownerRights = "S-1-3-4" // the owner, who is looked at before the list

	inheritOnly = 0x08
	fullAccess  = 0x1f01ff
)

// entry is one entry of an access list, as Windows has it.
type entry struct {
	Type  uint8
	Flags uint8
	Mask  uint32
	SID   string
}

// allows reports whether e is an entry that gives rights, plain or under a condition.
func (e entry) allows() bool { return e.Type == 0 || e.Type == 9 }

// writer is the first besides SYSTEM and administrators whom an access list lets change the file or
// folder, or "". Without a list everyone may do everything. A denial is no reason to trust a right:
// whom it covers depends on groups. An entry that is only passed on says nothing about the thing
// itself, but a folder passes it on to every new file.
func writer(folder, noList bool, list []entry) string {
	if noList {
		return everyone
	}
	for _, e := range list {
		switch {
		case e.Type == 1 || e.Type == 6 || e.Type == 10 || e.Type == 12: // denials
		case !e.allows():
			return fmt.Sprintf("an entry of type %d", e.Type)
		case e.Flags&inheritOnly != 0 && !folder:
		case e.Mask&WriteAccess == 0:
		case strings.EqualFold(e.SID, System), strings.EqualFold(e.SID, Administrators), strings.EqualFold(e.SID, ownerRights):
		default:
			return e.SID
		}
	}
	return ""
}

// mayStay reports whether a file that nobody else can change keeps its own access list: when it
// takes nothing over from the folder and lets SYSTEM in.
func mayStay(protected bool, list []entry) bool {
	return protected && slices.ContainsFunc(list, func(e entry) bool {
		return e.Type == 0 && e.Flags&inheritOnly == 0 && e.Mask&fullAccess == fullAccess && strings.EqualFold(e.SID, System)
	})
}

// disk is the file system. Nothing in it follows a link.
type disk interface {
	// create makes a folder with its owner and access list in one step.
	create(dir string) error
	look(path string) (Facts, error)
	// lock gives a file or folder that is not exposed the access list of the engine's folder.
	lock(path string) error
	list(dir string) ([]string, error)
	move(from, to string) error
}

// foreign is an error about a file or folder that is not InterMux's own.
type foreign struct{ path, problem string }

func (f foreign) Error() string { return f.path + " " + f.problem }

// Secure makes sure that dir exists and that it and everything in it belongs to administrators and
// can be changed only by them. A folder that is somebody else's or that others can change, or has
// such a file or a link in it, is moved aside and dir starts empty; replaced says so, with the
// reason.
func Secure(dir string) (replaced string, err error) { return secure(system{}, dir) }

func secure(d disk, dir string) (replaced string, err error) {
	now := time.Now().Unix()
	misses := 0
	for try := int64(0); try < 10; try++ {
		// A new folder is looked at too: Windows also makes the missing target of a link.
		if err := d.create(dir); err != nil && !errors.Is(err, fs.ErrExist) {
			// A link whose target cannot be made fails in other ways, and is moved aside too.
			if _, missing := d.look(dir); missing != nil {
				return replaced, err
			}
		}
		err := adopt(d, dir)
		var other foreign
		if err == nil {
			return replaced, nil
		} else if errors.Is(err, fs.ErrNotExist) {
			continue // it went away in the meantime
		} else if !errors.As(err, &other) {
			// The engine may be replacing one of its files at this moment.
			if misses++; misses == 3 {
				return replaced, err
			}
			time.Sleep(100 * time.Millisecond)
			continue
		}
		aside := fmt.Sprintf("%s.replaced-%d", dir, now+try)
		if err := d.move(dir, aside); errors.Is(err, fs.ErrExist) || errors.Is(err, fs.ErrNotExist) {
			continue
		} else if err != nil {
			return replaced, fmt.Errorf("%w, and it could not be moved away: %v", other, err)
		}
		replaced = fmt.Sprintf("%v%s%s", other, nowAt, aside)
	}
	return replaced, fmt.Errorf("%s is made again and again by another program", dir)
}

const (
	nowAt = ", so the folder is now " // between the reason and the new place
	// noteName is the file in which setup leaves the new place of a folder that it moved aside.
	noteName = "replaced.txt"
)

// OldFolder is where the folder that was at dir is now, or "" when nothing was moved aside. replaced
// is the answer of Secure. When it was setup that moved the folder, its note says so, once.
func OldFolder(dir, replaced string) string {
	if i := strings.LastIndex(replaced, nowAt); i >= 0 {
		return replaced[i+len(nowAt):]
	}
	note := filepath.Join(dir, noteName)
	raw, err := ReadFile(note)
	if err != nil {
		return ""
	}
	_ = os.Remove(note)
	if old := string(raw); strings.HasPrefix(old, dir+".replaced-") {
		return old
	}
	return ""
}

// adopt locks dir and looks at everything in it. The folder comes first, then what is in it.
func adopt(d disk, dir string) error {
	if f, err := d.look(dir); err != nil {
		return err
	} else if !f.Dir && !f.Link {
		return foreign{dir, "is a file"}
	} else if p := f.exposed(); p != "" {
		return foreign{dir, p}
	}
	if err := d.lock(dir); err != nil {
		return err
	}
	names, err := d.list(dir)
	if err != nil {
		return err
	}
	for _, name := range names {
		path := filepath.Join(dir, name)
		f, err := d.look(path)
		if errors.Is(err, fs.ErrNotExist) {
			continue // a temporary file of the engine
		} else if err != nil {
			return err
		}
		if p := f.exposed(); p != "" {
			return foreign{path, p}
		}
		if f.Dir {
			err = adopt(d, path)
		} else {
			err = d.lock(path)
		}
		if err != nil && !errors.Is(err, fs.ErrNotExist) {
			return err
		}
	}
	return nil
}

// Ensure makes dir if it is missing, and fails when it is not InterMux's own. It is the quick check
// before every write; Secure has done the work when the engine started.
func Ensure(dir string) error { return ensure(system{}, dir) }

func ensure(d disk, dir string) error {
	f, err := d.look(dir)
	if errors.Is(err, fs.ErrNotExist) {
		if err := os.MkdirAll(filepath.Dir(dir), 0o755); err != nil {
			return err
		}
		if err := d.create(dir); err != nil && !errors.Is(err, fs.ErrExist) {
			return err
		}
		f, err = d.look(dir)
	}
	if err != nil {
		return err
	}
	if !f.Dir && !f.Link {
		return foreign{dir, "is a file"}
	}
	if p := f.Problem(); p != "" {
		return foreign{dir, p}
	}
	return nil
}

// checked closes f again when it is not a file of InterMux's own. Everything is read from the open
// file, so that the check and the use are of the same file.
func checked(f *os.File, facts Facts, err error) (*os.File, error) {
	if err == nil {
		if facts.Dir {
			err = foreign{f.Name(), "is a folder"}
		} else if p := facts.Problem(); p != "" {
			err = foreign{f.Name(), p}
		}
	}
	if err != nil {
		_ = f.Close()
		return nil, err
	}
	return f, nil
}

// ReadFile reads a file of the engine's folder.
func ReadFile(path string) ([]byte, error) {
	f, err := Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	return io.ReadAll(f)
}

func listNames(dir string) ([]string, error) {
	f, err := os.Open(dir)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	return f.Readdirnames(-1)
}
