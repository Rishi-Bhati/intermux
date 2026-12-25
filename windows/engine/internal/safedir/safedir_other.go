//go:build !windows

package safedir

import (
	"fmt"
	"os"
	"path/filepath"
	"syscall"
)

// MachineDir is the engine's folder; outside Windows only tests ask for it.
func MachineDir() string { return filepath.Join(".", "InterMux") }

// system stands in for Windows' file system, so that the rest can be tested anywhere: this user and
// root take the place of the administrators.
type system struct{}

func (system) create(dir string) error { return os.Mkdir(dir, 0o700) }

func (system) look(path string) (Facts, error) {
	fi, err := os.Lstat(path)
	if err != nil {
		return Facts{}, err
	}
	return factsOf(fi), nil
}

func factsOf(fi os.FileInfo) Facts {
	f := Facts{Dir: fi.IsDir(), Link: !fi.IsDir() && !fi.Mode().IsRegular(), Names: 1, Owner: Administrators}
	if st, ok := fi.Sys().(*syscall.Stat_t); ok {
		f.Names = uint32(st.Nlink)
		if st.Uid != 0 && int(st.Uid) != os.Geteuid() {
			f.Owner = fmt.Sprintf("user %d", st.Uid)
		}
	}
	return f
}

func (system) lock(path string) error {
	fi, err := os.Lstat(path)
	if err != nil {
		return err
	}
	mode := os.FileMode(0o600)
	if fi.IsDir() {
		mode = 0o700
	}
	return os.Chmod(path, mode)
}

func (system) list(dir string) ([]string, error) { return listNames(dir) }

func (system) move(from, to string) error {
	if _, err := os.Lstat(to); err == nil {
		return os.ErrExist
	}
	return os.Rename(from, to)
}

func open(path string, flags int) (*os.File, error) {
	f, err := os.OpenFile(path, flags|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0o600)
	if err != nil {
		return nil, err
	}
	fi, err := f.Stat()
	if err != nil {
		return checked(f, Facts{}, err)
	}
	return checked(f, factsOf(fi), nil)
}

// Open opens a file of the engine's folder for reading.
func Open(path string) (*os.File, error) { return open(path, os.O_RDONLY) }

// OpenAppend opens a file of the engine's folder for writing at its end, and makes it if needed.
func OpenAppend(path string) (*os.File, error) {
	return open(path, os.O_CREATE|os.O_WRONLY|os.O_APPEND)
}
