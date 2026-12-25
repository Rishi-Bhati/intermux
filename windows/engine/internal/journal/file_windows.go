//go:build windows

package journal

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"

	"golang.org/x/sys/windows"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/safedir"
)

func writeAtomicPlatform(path string, data []byte) error {
	sa, err := safedir.SecurityAttributes(safedir.FileSDDL)
	if err != nil {
		return err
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
		runtime.KeepAlive(sa)
		return fmt.Errorf("failed to allocate temp journal file in %s", dir)
	}
	runtime.KeepAlive(sa)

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
