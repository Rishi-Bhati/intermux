//go:build windows

package safedir

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"unsafe"

	"golang.org/x/sys/windows"
)

// The owner is written out: which one Windows takes by itself depends on a setting. The folder's
// list goes on to what is made in it.
const (
	FileSDDL = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)"
	DirSDDL  = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
)

const (
	shareAll = windows.FILE_SHARE_READ | windows.FILE_SHARE_WRITE | windows.FILE_SHARE_DELETE
	// noFollow opens a link itself, and folders too.
	noFollow = windows.FILE_FLAG_OPEN_REPARSE_POINT | windows.FILE_FLAG_BACKUP_SEMANTICS
	toLook   = windows.READ_CONTROL | windows.FILE_READ_ATTRIBUTES
)

// MachineDir is %ProgramData%\InterMux, or "" when Windows does not say where that is. It
// comes from Windows, not from the environment.
func MachineDir() string {
	base, err := windows.KnownFolderPath(windows.FOLDERID_ProgramData, 0)
	if err != nil || base == "" {
		return ""
	}
	return filepath.Join(base, "InterMux")
}

// SecurityAttributes are those of a new file or folder with the permissions in sddl.
func SecurityAttributes(sddl string) (*windows.SecurityAttributes, error) {
	sd, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		return nil, fmt.Errorf("SDDL %q: %w", sddl, err)
	}
	return &windows.SecurityAttributes{
		Length:             uint32(unsafe.Sizeof(windows.SecurityAttributes{})),
		SecurityDescriptor: sd,
	}, nil
}

type system struct{}

// asAdministrator runs do, and once more with the rights to back up and to restore files when access
// was denied, so that a file with an empty access list can be opened too. Without administrator
// rights the second try is denied like the first.
func asAdministrator(do func() error) error {
	err := do()
	if !errors.Is(err, windows.ERROR_ACCESS_DENIED) {
		return err
	}
	privileges.Lock()
	defer privileges.Unlock()
	var token windows.Token
	if windows.OpenProcessToken(windows.CurrentProcess(), windows.TOKEN_ADJUST_PRIVILEGES|windows.TOKEN_QUERY, &token) != nil {
		return err
	}
	defer token.Close()
	for _, name := range []string{"SeBackupPrivilege", "SeRestorePrivilege"} {
		n16, nameErr := windows.UTF16PtrFromString(name)
		if nameErr != nil {
			return err
		}
		want := windows.Tokenprivileges{PrivilegeCount: 1}
		want.Privileges[0].Attributes = windows.SE_PRIVILEGE_ENABLED
		if windows.LookupPrivilegeValue(nil, n16, &want.Privileges[0].Luid) != nil {
			return err
		}
		var before windows.Tokenprivileges // none, when it was on already
		var size uint32
		if windows.AdjustTokenPrivileges(token, false, &want, uint32(unsafe.Sizeof(before)), &before, &size) != nil {
			return err
		}
		defer func() { _ = windows.AdjustTokenPrivileges(token, false, &before, 0, nil, nil) }()
	}
	return do()
}

// privileges belong to the whole process, so only one asAdministrator changes them at a time.
var privileges sync.Mutex

func openPath(path string, access, how, flags uint32, sa *windows.SecurityAttributes) (windows.Handle, error) {
	p16, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return 0, err
	}
	h, err := windows.CreateFile(p16, access, shareAll, sa, how, noFollow|flags, 0)
	runtime.KeepAlive(sa)
	if err != nil {
		return 0, &os.PathError{Op: "open", Path: path, Err: err}
	}
	return h, nil
}

// openAny is openPath for something that is there, also when its access list is empty.
func openAny(path string, access uint32) (h windows.Handle, err error) {
	err = asAdministrator(func() error {
		h, err = openPath(path, access, windows.OPEN_EXISTING, 0, nil)
		return err
	})
	return h, err
}

func factsOf(h windows.Handle) (Facts, error) {
	var info windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(h, &info); err != nil {
		return Facts{}, fmt.Errorf("GetFileInformationByHandle: %w", err)
	}
	sd, err := windows.GetSecurityInfo(h, windows.SE_FILE_OBJECT, windows.OWNER_SECURITY_INFORMATION)
	if err != nil {
		return Facts{}, fmt.Errorf("GetSecurityInfo: %w", err)
	}
	f := Facts{
		Dir:   info.FileAttributes&windows.FILE_ATTRIBUTE_DIRECTORY != 0,
		Link:  info.FileAttributes&windows.FILE_ATTRIBUTE_REPARSE_POINT != 0,
		Names: info.NumberOfLinks,
		Owner: "nobody",
	}
	if owner, _, err := sd.Owner(); err == nil && owner != nil {
		f.Owner = owner.String()
	}
	return f, nil
}

func (system) create(dir string) error {
	sa, err := SecurityAttributes(DirSDDL)
	if err != nil {
		return err
	}
	p16, err := windows.UTF16PtrFromString(dir)
	if err != nil {
		return err
	}
	err = windows.CreateDirectory(p16, sa)
	runtime.KeepAlive(sa)
	if err != nil {
		return &os.PathError{Op: "mkdir", Path: dir, Err: err}
	}
	return nil
}

func (system) look(path string) (Facts, error) {
	h, err := openAny(path, toLook)
	if err != nil {
		return Facts{}, err
	}
	defer windows.CloseHandle(h)
	f, _, _, err := listOf(h)
	return f, err
}

func (system) lock(path string) error {
	h, err := openAny(path, toLook|windows.WRITE_DAC)
	if err != nil {
		return err
	}
	defer windows.CloseHandle(h)
	// Once more, from the file or folder that is changed now.
	f, protected, list, err := listOf(h)
	if err != nil {
		return err
	}
	if p := f.exposed(); p != "" {
		return foreign{path, p}
	}
	sddl := DirSDDL
	if !f.Dir {
		// setup-result.txt has a list of its own: the user who started setup may read it.
		if mayStay(protected, list) {
			return nil
		}
		sddl = FileSDDL
	}
	sd, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		return err
	}
	// This call changes the open object only. SetNamedSecurityInfo would walk through the folder
	// and change what is in it before it was looked at.
	if err := windows.SetKernelObjectSecurity(h, windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION, sd); err != nil {
		return fmt.Errorf("SetKernelObjectSecurity(%s): %w", path, err)
	}
	return nil
}

// listOf is factsOf with the access list, also whether it is protected from the folder's.
func listOf(h windows.Handle) (f Facts, protected bool, list []entry, err error) {
	if f, err = factsOf(h); err != nil {
		return Facts{}, false, nil, err
	}
	sd, err := windows.GetSecurityInfo(h, windows.SE_FILE_OBJECT, windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		return Facts{}, false, nil, fmt.Errorf("GetSecurityInfo: %w", err)
	}
	control, _, err := sd.Control()
	if err != nil {
		return Facts{}, false, nil, fmt.Errorf("GetSecurityDescriptorControl: %w", err)
	}
	dacl, _, err := sd.DACL()
	noList := errors.Is(err, windows.ERROR_OBJECT_NOT_FOUND) || (err == nil && dacl == nil)
	if err != nil && !noList {
		return Facts{}, false, nil, fmt.Errorf("GetSecurityDescriptorDacl: %w", err)
	}
	if !noList {
		for i := uint32(0); i < uint32(dacl.AceCount); i++ {
			var ace *windows.ACCESS_ALLOWED_ACE
			if err := windows.GetAce(dacl, i, &ace); err != nil {
				return Facts{}, false, nil, fmt.Errorf("GetAce: %w", err)
			}
			e := entry{Type: ace.Header.AceType, Flags: ace.Header.AceFlags, Mask: uint32(ace.Mask)}
			if e.allows() { // only these are sure to have the SID there
				e.SID = (*windows.SID)(unsafe.Pointer(&ace.SidStart)).String()
			}
			list = append(list, e)
		}
	}
	f.Writer = writer(f.Dir, noList, list)
	runtime.KeepAlive(sd)
	return f, control&windows.SE_DACL_PROTECTED != 0, list, nil
}

func (system) list(dir string) ([]string, error) { return listNames(dir) }

func (system) move(from, to string) error {
	f16, err := windows.UTF16PtrFromString(from)
	if err != nil {
		return err
	}
	t16, err := windows.UTF16PtrFromString(to)
	if err != nil {
		return err
	}
	if err := asAdministrator(func() error { return windows.MoveFileEx(f16, t16, 0) }); err != nil {
		return &os.LinkError{Op: "rename", Old: from, New: to, Err: err}
	}
	return nil
}

func open(path string, access, how, flags uint32, sa *windows.SecurityAttributes) (*os.File, error) {
	h, err := openPath(path, access, how, flags, sa)
	if err != nil {
		return nil, err
	}
	facts, err := factsOf(h)
	return checked(os.NewFile(uintptr(h), path), facts, err)
}

// Open opens a file of the engine's folder for reading.
func Open(path string) (*os.File, error) {
	return open(path, windows.GENERIC_READ, windows.OPEN_EXISTING, 0, nil)
}

// OpenAppend opens a file of the engine's folder for writing at its end, and makes it if needed.
func OpenAppend(path string) (*os.File, error) {
	sa, err := SecurityAttributes(FileSDDL)
	if err != nil {
		return nil, err
	}
	return open(path, windows.FILE_APPEND_DATA|windows.SYNCHRONIZE|toLook, windows.OPEN_ALWAYS, windows.FILE_ATTRIBUTE_NORMAL, sa)
}
