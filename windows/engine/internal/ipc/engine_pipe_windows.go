//go:build windows

package ipc

import (
	"context"
	"fmt"
	"unsafe"

	"golang.org/x/sys/windows"
)

// pipeModeFlags: other computers cannot connect.
const pipeModeFlags uint32 = windows.PIPE_TYPE_BYTE | windows.PIPE_READMODE_BYTE | windows.PIPE_WAIT | windows.PIPE_REJECT_REMOTE_CLIENTS

// pipeName makes instances of one named pipe.
type pipeName struct {
	name string
	sa   *windows.SecurityAttributes
}

func newPipeName(name, sddl string) (*pipeName, error) {
	sd, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		return nil, fmt.Errorf("pipe SDDL: %w", err)
	}
	return &pipeName{name: name, sa: &windows.SecurityAttributes{
		Length:             uint32(unsafe.Sizeof(windows.SecurityAttributes{})),
		SecurityDescriptor: sd,
	}}, nil
}

// create makes the first instance of the pipe or a further one. The first fails when anyone else
// already has the name.
func (p *pipeName) create(first bool) (pipeInstance, error) {
	name, err := windows.UTF16PtrFromString(p.name)
	if err != nil {
		return nil, err
	}
	// Overlapped, so that a client which does nothing never blocks a call for good.
	mode := uint32(windows.PIPE_ACCESS_DUPLEX | windows.FILE_FLAG_OVERLAPPED)
	if first {
		mode |= windows.FILE_FLAG_FIRST_PIPE_INSTANCE
	}
	h, err := windows.CreateNamedPipe(name, mode, pipeModeFlags, windows.PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, p.sa)
	if err != nil {
		return nil, fmt.Errorf("CreateNamedPipe(%s): %w", p.name, err)
	}
	inst, err := newOverlappedPipe(h)
	if err != nil {
		_ = windows.CloseHandle(h)
		return nil, err
	}
	return inst, nil
}

// ServeEnginePipe serves the engine pipe for all signed-in users until ctx ends.
func ServeEnginePipe(ctx context.Context, handler *Handler) error {
	return servePipe(ctx, EnginePipeName, EnginePipeSDDL, handler)
}

func servePipe(ctx context.Context, name, sddl string, handler *Handler) error {
	pipe, err := newPipeName(name, sddl)
	if err != nil {
		return err
	}
	server := newPipeServer(func() (pipeInstance, error) { return pipe.create(false) }, handler)
	if first := server.first(ctx, func() (pipeInstance, error) { return pipe.create(true) }); first != nil {
		server.serve(ctx, first)
	}
	return nil
}
