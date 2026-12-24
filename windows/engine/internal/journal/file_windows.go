//go:build windows

package journal

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"unsafe"

	"golang.org/x/sys/windows"
)

// Protected DACLs granting Full Access only to SYSTEM (SY) and Builtin Administrators (BA). The
// folder's must be inheritable: without that the files below it (engine.log) end up with an empty
// DACL, which nobody can open.
const (
	journalSDDL    = "D:P(A;;FA;;;SY)(A;;FA;;;BA)"
	journalDirSDDL = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
)

func journalSecurityDescriptor(sddl string) (*windows.SECURITY_DESCRIPTOR, error) {
	sd, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		return nil, fmt.Errorf("journal SDDL invalid: %w", err)
	}
	return sd, nil
}

func ensureSecureDirPlatform(dir string) error {
	if dir == "" || dir == "." {
		return nil
	}
	sd, err := journalSecurityDescriptor(journalDirSDDL)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	dacl, _, err := sd.DACL()
	if err != nil || dacl == nil {
		return fmt.Errorf("journal directory DACL missing: %w", err)
	}
	if err := windows.SetNamedSecurityInfo(
		dir,
		windows.SE_FILE_OBJECT,
		windows.DACL_SECURITY_INFORMATION|windows.PROTECTED_DACL_SECURITY_INFORMATION,
		nil,
		nil,
		dacl,
		nil,
	); err != nil {
		return fmt.Errorf("SetNamedSecurityInfo(%s): %w", dir, err)
	}
	return nil
}

func writeAtomicPlatform(path string, data []byte) error {
	sd, err := journalSecurityDescriptor(journalSDDL)
	if err != nil {
		return err
	}
	sa := &windows.SecurityAttributes{
		Length:             uint32(unsafe.Sizeof(windows.SecurityAttributes{})),
		SecurityDescriptor: sd,
	}

	dir := filepath.Dir(path)
	base := filepath.Base(path)
	var tmpPath string
	var h windows.Handle
	for i := 0; i < 16; i++ {
		cand := filepath.Join(dir, fmt.Sprintf(".%s.%d.%d.tmp", base, os.Getpid(), i))
		p16, err := windows.UTF16PtrFromString(cand)
		if err != nil {
			return err
		}
		handle, err := windows.CreateFile(
			p16,
			windows.GENERIC_WRITE,
			0,
			sa,
			windows.CREATE_NEW,
			windows.FILE_ATTRIBUTE_NORMAL,
			0,
		)
		if err == nil {
			tmpPath = cand
			h = handle
			break
		}
		if err != windows.ERROR_FILE_EXISTS {
			return fmt.Errorf("CreateFile(%s): %w", cand, err)
		}
	}
	if h == 0 || h == windows.InvalidHandle {
		runtime.KeepAlive(sd)
		return fmt.Errorf("failed to allocate temp journal file in %s", dir)
	}
	runtime.KeepAlive(sd)

	cleanupTmp := true
	defer func() {
		if cleanupTmp && tmpPath != "" {
			_ = os.Remove(tmpPath)
		}
	}()

	written := 0
	for written < len(data) {
		var n uint32
		if err := windows.WriteFile(h, data[written:], &n, nil); err != nil {
			_ = windows.CloseHandle(h)
			return fmt.Errorf("WriteFile(%s): %w", tmpPath, err)
		}
		if n == 0 {
			_ = windows.CloseHandle(h)
			return fmt.Errorf("short WriteFile(%s)", tmpPath)
		}
		written += int(n)
	}
	if err := windows.FlushFileBuffers(h); err != nil {
		_ = windows.CloseHandle(h)
		return fmt.Errorf("FlushFileBuffers(%s): %w", tmpPath, err)
	}
	if err := windows.CloseHandle(h); err != nil {
		return fmt.Errorf("CloseHandle(%s): %w", tmpPath, err)
	}

	src16, err := windows.UTF16PtrFromString(tmpPath)
	if err != nil {
		return err
	}
	dst16, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return err
	}
	if err := windows.MoveFileEx(src16, dst16, windows.MOVEFILE_REPLACE_EXISTING|windows.MOVEFILE_WRITE_THROUGH); err != nil {
		return fmt.Errorf("MoveFileEx(%s -> %s): %w", tmpPath, path, err)
	}
	cleanupTmp = false
	return nil
}
