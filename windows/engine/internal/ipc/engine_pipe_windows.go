//go:build windows

package ipc

import (
	"context"
	"errors"
	"fmt"
	"unsafe"

	"golang.org/x/sys/windows"
)

func createEnginePipeInstance(sa *windows.SecurityAttributes, first bool) (windows.Handle, error) {
	p16, err := windows.UTF16PtrFromString(EnginePipeName)
	if err != nil {
		return windows.InvalidHandle, err
	}
	openMode := uint32(windows.PIPE_ACCESS_DUPLEX)
	if first {
		// Fail if anyone else already owns the name (pipe squatting).
		openMode |= windows.FILE_FLAG_FIRST_PIPE_INSTANCE
	}
	h, err := windows.CreateNamedPipe(p16, openMode, PipeModeFlags,
		windows.PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, sa)
	if err != nil {
		return windows.InvalidHandle, fmt.Errorf("CreateNamedPipe(%s): %w", EnginePipeName, err)
	}
	return h, nil
}

// ServeEnginePipe serves the engine pipe for all signed-in users until ctx
// ends. Each connection is handled on its own goroutine, up to
// MaxEnginePipeClients at once; the caller SID comes from the client's token.
func ServeEnginePipe(ctx context.Context, handler *Handler) error {
	sd, err := windows.SecurityDescriptorFromString(EnginePipeSDDL)
	if err != nil {
		return fmt.Errorf("engine pipe SDDL: %w", err)
	}
	sa := &windows.SecurityAttributes{
		Length:             uint32(unsafe.Sizeof(windows.SecurityAttributes{})),
		SecurityDescriptor: sd,
	}

	cur, err := createEnginePipeInstance(sa, true)
	if err != nil {
		return err
	}
	go func() {
		<-ctx.Done()
		// Wake the blocked ConnectNamedPipe by connecting once ourselves.
		if p16, perr := windows.UTF16PtrFromString(EnginePipeName); perr == nil {
			if wh, werr := windows.CreateFile(p16, EnginePipeClientAccess, 0, nil,
				windows.OPEN_EXISTING, 0, 0); werr == nil {
				_ = windows.CloseHandle(wh)
			}
		}
	}()

	slots := make(chan struct{}, MaxEnginePipeClients)
	for {
		err := windows.ConnectNamedPipe(cur, nil)
		if ctx.Err() != nil {
			_ = windows.DisconnectNamedPipe(cur)
			_ = windows.CloseHandle(cur)
			return nil
		}
		if err != nil && !errors.Is(err, windows.ERROR_PIPE_CONNECTED) {
			_ = windows.CloseHandle(cur)
			return fmt.Errorf("ConnectNamedPipe: %w", err)
		}

		// Open the next listening instance before serving this client, so
		// the name is never free for someone else to take.
		next, nerr := createEnginePipeInstance(sa, false)
		slots <- struct{}{}
		go func(conn windows.Handle) {
			defer func() { <-slots }()
			defer windows.CloseHandle(conn)
			defer windows.DisconnectNamedPipe(conn)
			sid, sidErr := pipeClientSID(conn)
			if sidErr != nil {
				return
			}
			if _, verr := ValidateSID(sid); verr != nil {
				return
			}
			servePipeFile(&pipeReadWriter{h: conn}, sid, handler)
			_ = windows.FlushFileBuffers(conn)
		}(cur)
		if nerr != nil {
			return nerr
		}
		cur = next
	}
}
