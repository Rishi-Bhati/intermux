//go:build windows

package ipc

import (
	"testing"
	"unsafe"

	"golang.org/x/sys/windows"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

var procCreateRestrictedToken = advapi32.NewProc("CreateRestrictedToken")

// luaToken asks for the token Windows gives an administrator's normal windows: the same user
// without administrator rights.
const luaToken = 0x4

func impersonationToken(t *testing.T, from windows.Token) windows.Token {
	t.Helper()
	var tok windows.Token
	if err := windows.DuplicateTokenEx(from, windows.TOKEN_ALL_ACCESS, nil, windows.SecurityImpersonation, windows.TokenImpersonation, &tok); err != nil {
		t.Fatalf("DuplicateTokenEx: %v", err)
	}
	t.Cleanup(func() { _ = tok.Close() })
	return tok
}

// ownTokens returns this process's token, and the same without administrator rights.
func ownTokens(t *testing.T) (full, limited windows.Token) {
	t.Helper()
	var proc windows.Token
	if err := windows.OpenProcessToken(windows.CurrentProcess(), windows.TOKEN_ALL_ACCESS, &proc); err != nil {
		t.Fatalf("OpenProcessToken: %v", err)
	}
	t.Cleanup(func() { _ = proc.Close() })
	var h windows.Handle
	if r1, _, err := procCreateRestrictedToken.Call(uintptr(proc), luaToken, 0, 0, 0, 0, 0, 0, uintptr(unsafe.Pointer(&h))); r1 == 0 {
		t.Fatalf("CreateRestrictedToken: %v", err)
	}
	t.Cleanup(func() { _ = windows.CloseHandle(h) })
	return impersonationToken(t, proc), impersonationToken(t, windows.Token(h))
}

func TestCallerFromTokenNeedsRealAdministratorRights(t *testing.T) {
	sid, err := CurrentUserSID()
	if err != nil {
		t.Fatal(err)
	}
	full, limited := ownTokens(t)
	c, err := callerFromToken(full)
	if err != nil || c.SID != sid || c.Admin != windows.GetCurrentProcessToken().IsElevated() {
		t.Fatalf("own token: %+v %v (elevated: %v)", c, err, windows.GetCurrentProcessToken().IsElevated())
	}
	c, err = callerFromToken(limited)
	if err != nil || c.SID != sid || c.Admin {
		t.Fatalf("token without administrator rights: %+v %v", c, err)
	}
}

// A client opens a real pipe, once with this process's token and once without administrator
// rights, and allows the server only to identify it, as the window and the tray do.
func TestPipeCallerOnARealPipe(t *testing.T) {
	sid, err := CurrentUserSID()
	if err != nil {
		t.Fatal(err)
	}
	full, limited := ownTokens(t)
	elevated := windows.GetCurrentProcessToken().IsElevated()
	for i, c := range []struct {
		tok   windows.Token
		admin bool
	}{{full, elevated}, {limited, false}} {
		pipe, err := newPipeName(testPipeName(), "D:P(A;;GA;;;AU)")
		if err != nil {
			t.Fatal(err)
		}
		inst, err := pipe.create(true)
		if err != nil {
			t.Fatal(err)
		}
		client, err := openPipeAs(pipe.name, c.tok)
		if err != nil {
			t.Fatal(err)
		}
		if err := inst.Accept(); err != nil {
			t.Fatal(err)
		}
		got := make(chan engine.Caller, 4)
		done := make(chan struct{})
		s := newPipeServer(nil, sharedPC(t))
		handle := s.handle
		s.handle = func(line []byte, caller engine.Caller) Response { got <- caller; return handle(line, caller) }
		go func() { defer close(done); s.talk(&pipeClient{inst: inst}) }()
		if r := askPipe(t, client, string(request("status", `{}`))+"\n"); !r.OK {
			t.Fatalf("%+v", r.Error)
		}
		if caller := <-got; caller.SID != sid || caller.Admin != c.admin {
			t.Fatalf("client %d is %+v, want %s, administrator %v", i, caller, sid, c.admin)
		}
		closeClient(client)
		<-done
	}

	// The server's threads are themselves again.
	var tok windows.Token
	if err := windows.OpenThreadToken(windows.CurrentThread(), windows.TOKEN_QUERY, true, &tok); err == nil {
		_ = tok.Close()
		t.Fatal("this thread still acts as a client")
	}
}
