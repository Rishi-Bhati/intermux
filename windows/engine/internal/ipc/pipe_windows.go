//go:build windows

package ipc

import (
	"errors"
	"fmt"
	"io"
	"os"
	"runtime"
	"sync"

	"golang.org/x/sys/windows"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

// overlappedPipe is an instance of a named pipe opened with FILE_FLAG_OVERLAPPED. One goroutine at
// a time uses it; only Abort may be called from others.
type overlappedPipe struct {
	h     windows.Handle
	done  windows.Handle // the event of the running operation
	abort windows.Handle // the event that Abort sets; it stays set
	ov    windows.Overlapped
	n     uint32 // Windows fills it in when an operation is over at once; not used

	mu     sync.Mutex // Abort may come when the handles are closed already
	closed bool
}

func newOverlappedPipe(h windows.Handle) (*overlappedPipe, error) {
	done, err := windows.CreateEvent(nil, 1, 0, nil)
	if err != nil {
		return nil, fmt.Errorf("CreateEvent: %w", err)
	}
	abort, err := windows.CreateEvent(nil, 1, 0, nil)
	if err != nil {
		_ = windows.CloseHandle(done)
		return nil, fmt.Errorf("CreateEvent: %w", err)
	}
	return &overlappedPipe{h: h, done: done, abort: abort}, nil
}

// run starts one operation and waits until it is over, or was ended by Abort. Windows writes to ov
// and to the operation's buffer until then, so it never returns earlier.
func (p *overlappedPipe) run(start func(*windows.Overlapped) error) (int, error) {
	if s, _ := windows.WaitForSingleObject(p.abort, 0); s == windows.WAIT_OBJECT_0 {
		return 0, os.ErrClosed
	}
	p.ov = windows.Overlapped{HEvent: p.done}
	if err := windows.ResetEvent(p.done); err != nil {
		return 0, err
	}
	err := start(&p.ov)
	aborted := false
	if errors.Is(err, windows.ERROR_IO_PENDING) {
		s, werr := windows.WaitForMultipleObjects([]windows.Handle{p.done, p.abort}, false, windows.INFINITE)
		if werr != nil || s != windows.WAIT_OBJECT_0 {
			aborted = true
			_ = windows.CancelIoEx(p.h, &p.ov)
		}
	} else if err != nil {
		return 0, err
	}
	var n uint32
	err = windows.GetOverlappedResult(p.h, &p.ov, &n, true)
	runtime.KeepAlive(p)
	if err != nil && aborted {
		err = os.ErrClosed
	}
	return int(n), err
}

func (p *overlappedPipe) Accept() error {
	_, err := p.run(func(ov *windows.Overlapped) error { return windows.ConnectNamedPipe(p.h, ov) })
	switch {
	case errors.Is(err, windows.ERROR_PIPE_CONNECTED): // it was faster than this call
		return nil
	case errors.Is(err, windows.ERROR_NO_DATA): // and it has already closed its end
		return errClientLeft
	}
	return err
}

func (p *overlappedPipe) Drop() { _ = windows.DisconnectNamedPipe(p.h) }

func (p *overlappedPipe) Read(buf []byte) (int, error) {
	if len(buf) == 0 {
		return 0, nil
	}
	n, err := p.run(func(ov *windows.Overlapped) error { return windows.ReadFile(p.h, buf, &p.n, ov) })
	runtime.KeepAlive(buf)
	if errors.Is(err, windows.ERROR_BROKEN_PIPE) || errors.Is(err, windows.ERROR_PIPE_NOT_CONNECTED) {
		return n, io.EOF
	}
	return n, err
}

func (p *overlappedPipe) Write(buf []byte) (int, error) {
	total := 0
	for total < len(buf) {
		n, err := p.run(func(ov *windows.Overlapped) error { return windows.WriteFile(p.h, buf[total:], &p.n, ov) })
		runtime.KeepAlive(buf)
		total += n
		if err != nil {
			return total, err
		}
		if n == 0 {
			return total, io.ErrShortWrite
		}
	}
	return total, nil
}

func (p *overlappedPipe) Caller() (engine.Caller, error) { return pipeCaller(p.h) }

func (p *overlappedPipe) Abort() {
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.closed {
		_ = windows.SetEvent(p.abort)
	}
}

func (p *overlappedPipe) Close() {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return
	}
	p.closed = true
	_ = windows.DisconnectNamedPipe(p.h)
	_ = windows.CloseHandle(p.h)
	_ = windows.CloseHandle(p.done)
	_ = windows.CloseHandle(p.abort)
}

var procImpersonateNamedPipeClient = advapi32.NewProc("ImpersonateNamedPipeClient")

// callerFromToken reads who a token belongs to and whether it has administrator rights. The token
// must be an impersonation token. A window that an administrator started normally has the
// Administrators group for denying only, which does not count.
func callerFromToken(tok windows.Token) (engine.Caller, error) {
	tu, err := tok.GetTokenUser()
	if err != nil {
		return engine.Caller{}, fmt.Errorf("GetTokenUser: %w", err)
	}
	if tu == nil || tu.User.Sid == nil {
		return engine.Caller{}, errors.New("the token has no user")
	}
	sid, err := ValidateSID(tu.User.Sid.String())
	if err != nil {
		return engine.Caller{}, err
	}
	admins, err := windows.CreateWellKnownSid(windows.WinBuiltinAdministratorsSid)
	if err != nil {
		return engine.Caller{}, fmt.Errorf("Administrators SID: %w", err)
	}
	admin, err := tok.IsMember(admins)
	if err != nil {
		return engine.Caller{}, fmt.Errorf("CheckTokenMembership: %w", err)
	}
	return engine.Caller{SID: sid, Admin: admin}, nil
}

// pipeCaller identifies the client of a pipe from the token it opened the pipe with. Windows answers
// only once something was read from the pipe.
func pipeCaller(pipeHandle windows.Handle) (engine.Caller, error) {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	if r1, _, e1 := procImpersonateNamedPipeClient.Call(uintptr(pipeHandle)); r1 == 0 {
		return engine.Caller{}, fmt.Errorf("ImpersonateNamedPipeClient: %w", e1)
	}
	var tok windows.Token
	err := windows.OpenThreadToken(windows.CurrentThread(), windows.TOKEN_QUERY, true, &tok)
	if rerr := windows.RevertToSelf(); rerr != nil {
		// This thread would go on as the client and serve other users.
		panic(fmt.Sprintf("RevertToSelf: %v", rerr))
	}
	if err != nil {
		return engine.Caller{}, fmt.Errorf("OpenThreadToken: %w", err)
	}
	defer tok.Close()
	return callerFromToken(tok)
}
