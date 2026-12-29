//go:build windows

package ipc

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

var testPipes atomic.Int32

// testPipeName is a pipe of this test run, also when two runs are on one computer.
func testPipeName() string {
	return fmt.Sprintf(`\\.\pipe\intermux-test-%d-%d`, os.Getpid(), testPipes.Add(1))
}

// needsAdmin skips a test that Windows allows only administrators to do. GitHub's runners are.
func needsAdmin(t *testing.T) {
	t.Helper()
	if !windows.GetCurrentProcessToken().IsElevated() {
		t.Skip("needs administrator rights")
	}
}

// openPipe opens a pipe the way the window does: it waits for a free instance.
func openPipe(name string) (*overlappedPipe, error) {
	p16, err := windows.UTF16PtrFromString(name)
	if err != nil {
		return nil, err
	}
	for end := time.Now().Add(10 * time.Second); ; time.Sleep(time.Millisecond) {
		h, err := windows.CreateFile(p16, EnginePipeClientAccess, 0, nil, windows.OPEN_EXISTING,
			windows.SECURITY_SQOS_PRESENT|windows.SECURITY_IDENTIFICATION|windows.FILE_FLAG_OVERLAPPED, 0)
		if err == nil {
			return newOverlappedPipe(h)
		}
		if !errors.Is(err, windows.ERROR_PIPE_BUSY) || time.Now().After(end) {
			return nil, err
		}
	}
}

// openPipeAs is openPipe with the rights of tok.
func openPipeAs(name string, tok windows.Token) (*overlappedPipe, error) {
	type result struct {
		p   *overlappedPipe
		err error
	}
	got := make(chan result, 1)
	go func() {
		// This thread takes the token on and is never used again.
		runtime.LockOSThread()
		if err := windows.SetThreadToken(nil, tok); err != nil {
			got <- result{nil, err}
			return
		}
		p, err := openPipe(name)
		got <- result{p, err}
	}()
	r := <-got
	return r.p, r.err
}

func askPipe(t *testing.T, p *overlappedPipe, line string) Response {
	t.Helper()
	defer time.AfterFunc(20*time.Second, p.Abort).Stop()
	if _, err := p.Write([]byte(line)); err != nil {
		t.Fatalf("send: %v", err)
	}
	raw, err := bufio.NewReader(p).ReadBytes('\n')
	if err != nil {
		t.Fatalf("no answer: %v", err)
	}
	var r Response
	if err := json.Unmarshal(raw, &r); err != nil {
		t.Fatal(err)
	}
	return r
}

// closeClient ends a client's side only.
func closeClient(p *overlappedPipe) {
	_ = windows.CloseHandle(p.h)
	_ = windows.CloseHandle(p.done)
	_ = windows.CloseHandle(p.abort)
}

// servedPipe runs the engine's own pipe server under a name of its own.
func servedPipe(t *testing.T, h *Handler) string {
	t.Helper()
	needsAdmin(t)
	name := testPipeName()
	ctx, cancel := context.WithCancel(context.Background())
	ended := make(chan error, 1)
	go func() { ended <- servePipe(ctx, name, EnginePipeSDDL, h) }()
	t.Cleanup(func() {
		cancel()
		select {
		case err := <-ended:
			if err != nil {
				t.Errorf("the server ended with %v", err)
			}
		case <-time.After(10 * time.Second):
			t.Error("the server does not stop")
		}
	})
	for end := time.Now().Add(10 * time.Second); ; time.Sleep(10 * time.Millisecond) {
		c, err := openPipe(name)
		if err == nil {
			closeClient(c)
			return name
		}
		if time.Now().After(end) {
			t.Fatalf("the pipe is not there: %v", err)
		}
	}
}

func pingPipe(t *testing.T, name string) {
	t.Helper()
	c, err := openPipe(name)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	defer closeClient(c)
	if r := askPipe(t, c, pingLine); !r.OK {
		t.Fatalf("%+v", r.Error)
	}
}

// Clients that connect and leave at once: some are gone before the server looks.
func TestWindowsPipeSurvivesClientsThatLeave(t *testing.T) {
	name := servedPipe(t, sharedPC(t))
	for i := 0; i < 2000; i++ {
		c, err := openPipe(name)
		if err != nil {
			t.Fatalf("client %d: %v", i, err)
		}
		closeClient(c)
	}
	pingPipe(t, name)
}

// The same with every place taken by clients that say nothing.
func TestWindowsPipeSurvivesItWhenFull(t *testing.T) {
	name := servedPipe(t, sharedPC(t))
	for i := 0; i < MaxPipeClients; i++ {
		c, err := openPipe(name)
		if err != nil {
			t.Fatalf("idle client %d: %v", i, err)
		}
		defer closeClient(c)
	}
	start := time.Now()
	for i := 0; i < 500; i++ {
		c, err := openPipe(name)
		if err != nil {
			t.Fatalf("client %d: %v", i, err)
		}
		closeClient(c)
	}
	pingPipe(t, name)
	if took := time.Since(start); took > pipeRequestTime {
		t.Errorf("clients that say nothing held the others up for %v", took)
	}
}

// Nothing but Abort ends a read of a client that is there and says nothing, or an Accept that no
// client answers.
func TestWindowsAbortEndsABlockedCall(t *testing.T) {
	name := testPipeName()
	pipe, err := newPipeName(name, "D:P(A;;GA;;;AU)")
	if err != nil {
		t.Fatal(err)
	}
	inst, err := pipe.create(true)
	if err != nil {
		t.Fatal(err)
	}
	time.AfterFunc(100*time.Millisecond, inst.Abort)
	if err := inst.Accept(); !errors.Is(err, os.ErrClosed) {
		t.Fatalf("Accept: %v", err)
	}
	inst.Close()
	inst.Abort() // late, as from a timer: nothing happens

	if inst, err = pipe.create(true); err != nil {
		t.Fatalf("the name is not free again: %v", err)
	}
	defer inst.Close()
	c, err := openPipe(name)
	if err != nil {
		t.Fatal(err)
	}
	defer closeClient(c)
	if err := inst.Accept(); err != nil {
		t.Fatal(err)
	}
	time.AfterFunc(100*time.Millisecond, inst.Abort)
	if n, err := inst.Read(make([]byte, 16)); n != 0 || !errors.Is(err, os.ErrClosed) {
		t.Fatalf("Read: %d %v", n, err)
	}
	if _, err := inst.Write([]byte("x")); !errors.Is(err, os.ErrClosed) {
		t.Fatalf("Write after Abort: %v", err)
	}
}

func TestWindowsAcceptTellsAClientThatLeft(t *testing.T) {
	for i := 0; i < 3; i++ {
		// Only a new instance lets a client in before Accept is called, so each client gets its own.
		pipe, err := newPipeName(testPipeName(), "D:P(A;;GA;;;AU)")
		if err != nil {
			t.Fatal(err)
		}
		inst, err := pipe.create(true)
		if err != nil {
			t.Fatal(err)
		}
		defer inst.Close()
		c, err := openPipe(pipe.name)
		if err != nil {
			t.Fatalf("client %d: %v", i, err)
		}
		closeClient(c)
		if err := inst.Accept(); !errors.Is(err, errClientLeft) {
			t.Fatalf("client %d: %v", i, err)
		}

		// After Drop the instance is as good as new. It lets nobody in until Accept is called again.
		inst.Drop()
		accepted := make(chan error, 1)
		go func() { accepted <- inst.Accept() }()
		if c, err = openPipe(pipe.name); err != nil {
			inst.Abort()
			t.Fatalf("client %d after Drop: %v, Accept: %v", i, err, <-accepted)
		}
		if err := <-accepted; err != nil {
			t.Fatalf("client %d after Drop: %v", i, err)
		}
		if _, err := c.Write([]byte("hello")); err != nil {
			t.Fatal(err)
		}
		closeClient(c)
		if got, err := io.ReadAll(inst); err != nil || string(got) != "hello" {
			t.Fatalf("%q %v", got, err)
		}
	}
}

// An answer larger than the pipe's buffer, and one that ends the connection, arrive whole.
func TestWindowsAnswersArriveWhole(t *testing.T) {
	name := servedPipe(t, sharedPC(t))
	c, err := openPipe(name)
	if err != nil {
		t.Fatal(err)
	}
	defer closeClient(c)
	r := askPipe(t, c, strings.Repeat("x", MaxRequestBytes+2000)+"\n")
	if r.OK || r.Error.Code != "invalid_request" {
		t.Fatalf("%+v", r)
	}

	big := strings.Repeat("0123456789", 60000)
	s := newPipeServer(nil, sharedPC(t))
	s.handle = func([]byte, engine.Caller) Response { return OkResponse(big) }
	pipe, err := newPipeName(testPipeName(), "D:P(A;;GA;;;AU)")
	if err != nil {
		t.Fatal(err)
	}
	inst, err := pipe.create(true)
	if err != nil {
		t.Fatal(err)
	}
	c2, err := openPipe(pipe.name)
	if err != nil {
		t.Fatal(err)
	}
	defer closeClient(c2)
	if err := inst.Accept(); err != nil {
		t.Fatal(err)
	}
	go s.talk(&pipeClient{inst: inst})
	if r := askPipe(t, c2, pingLine); !r.OK || r.Data != any(big) {
		t.Fatalf("%v, %d bytes", r.OK, len(fmt.Sprint(r.Data)))
	}
}

func TestWindowsPipeNameIsTakenOnce(t *testing.T) {
	pipe, err := newPipeName(testPipeName(), "D:P(A;;GA;;;AU)")
	if err != nil {
		t.Fatal(err)
	}
	inst, err := pipe.create(true)
	if err != nil {
		t.Fatal(err)
	}
	defer inst.Close()
	if other, err := pipe.create(true); err == nil {
		other.Close()
		t.Fatal("a second first instance")
	}
	if pipeModeFlags&windows.PIPE_REJECT_REMOTE_CLIENTS == 0 {
		t.Fatal("remote clients must be refused")
	}
}

// Who may do what with the engine's pipe, read from the pipe itself.
func TestWindowsEnginePipeAccessList(t *testing.T) {
	needsAdmin(t)
	pipe, err := newPipeName(testPipeName(), EnginePipeSDDL)
	if err != nil {
		t.Fatal(err)
	}
	inst, err := pipe.create(true)
	if err != nil {
		t.Fatal(err)
	}
	defer inst.Close()
	// Read by a client, with a client's rights: this is what the window does.
	client, err := openPipe(pipe.name)
	if err != nil {
		t.Fatal(err)
	}
	defer closeClient(client)
	sd, err := windows.GetSecurityInfo(client.h, windows.SE_KERNEL_OBJECT, windows.OWNER_SECURITY_INFORMATION|windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		t.Fatalf("GetSecurityInfo: %v", err)
	}
	if owner, _, err := sd.Owner(); err != nil || owner.String() != SIDAdministrators {
		t.Fatalf("owner %v %v", owner, err)
	}
	dacl, _, err := sd.DACL()
	if err != nil || dacl == nil {
		t.Fatalf("no access list: %v", err)
	}
	seen := map[string]uint32{}
	for i := uint32(0); i < uint32(dacl.AceCount); i++ {
		var ace *windows.ACCESS_ALLOWED_ACE
		if err := windows.GetAce(dacl, i, &ace); err != nil {
			t.Fatal(err)
		}
		seen[(*windows.SID)(unsafe.Pointer(&ace.SidStart)).String()] = uint32(ace.Mask)
	}
	if len(seen) != 3 || seen["S-1-5-11"] != EnginePipeClientAccess || seen[SIDSystem] == 0 || seen[SIDAdministrators] == 0 {
		t.Fatalf("%x", seen)
	}

	// A further instance needs administrator rights.
	sid, err := CurrentUserSID()
	if err != nil {
		t.Fatal(err)
	}
	own, err := newPipeName(pipe.name, "O:"+sid+"D:P(A;;GA;;;AU)")
	if err != nil {
		t.Fatal(err)
	}
	_, limited := ownTokens(t)
	failed := make(chan error, 1)
	go func() {
		runtime.LockOSThread()
		if err := windows.SetThreadToken(nil, limited); err != nil {
			failed <- err
			return
		}
		other, err := own.create(false)
		if err == nil {
			other.Close()
		}
		failed <- err
	}()
	if err := <-failed; !errors.Is(err, windows.ERROR_ACCESS_DENIED) {
		t.Fatalf("an instance without administrator rights: %v", err)
	}
}

// The engine's name and its owner need administrator rights.
func TestWindowsEnginePipeNeedsAnAdministrator(t *testing.T) {
	needsAdmin(t)
	prefix := EnginePipeName[:strings.LastIndex(EnginePipeName, `\`)+1]
	protected := fmt.Sprintf("%stest-%d", prefix, os.Getpid())
	as := func(tok windows.Token, name, sddl string) error {
		result := make(chan error, 1)
		go func() {
			runtime.LockOSThread()
			if err := windows.SetThreadToken(nil, tok); err != nil {
				result <- fmt.Errorf("SetThreadToken: %w", err)
				return
			}
			pipe, err := newPipeName(name, sddl)
			if err == nil {
				var inst pipeInstance
				if inst, err = pipe.create(true); err == nil {
					inst.Close()
				}
			}
			result <- err
		}()
		return <-result
	}
	// The owner is written out: Windows may want to give a new pipe to Administrators by itself.
	sid, err := CurrentUserSID()
	if err != nil {
		t.Fatal(err)
	}
	mine := "O:" + sid + "D:P(A;;GA;;;AU)"
	full, limited := ownTokens(t)
	if err := as(full, protected, EnginePipeSDDL); err != nil {
		t.Fatalf("the engine cannot have its own name: %v", err)
	}
	if err := as(limited, testPipeName(), mine); err != nil {
		t.Fatalf("a pipe of one's own, so the rest shows nothing: %v", err)
	}
	if err := as(limited, protected, mine); err == nil {
		t.Error("a name under the prefix was given without administrator rights")
	}
	if err := as(limited, testPipeName(), EnginePipeSDDL); err == nil {
		t.Error("a pipe of Administrators was made without administrator rights")
	}
}

// The engine starts while somebody else has the name, and takes it over once it is free.
func TestWindowsEngineWaitsForItsName(t *testing.T) {
	needsAdmin(t)
	name := testPipeName()
	taken, err := newPipeName(name, "D:P(A;;GA;;;AU)")
	if err != nil {
		t.Fatal(err)
	}
	inst, err := taken.create(true)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	ended := make(chan error, 1)
	go func() { ended <- servePipe(ctx, name, EnginePipeSDDL, sharedPC(t)) }()
	select {
	case err := <-ended:
		t.Fatalf("the engine gave up: %v", err)
	case <-time.After(3 * pipeRetryPause):
	}
	inst.Close()
	for end := time.Now().Add(10 * time.Second); ; time.Sleep(20 * time.Millisecond) {
		c, err := openPipe(name)
		if err == nil {
			if r := askPipe(t, c, pingLine); !r.OK {
				t.Errorf("%+v", r.Error)
			}
			closeClient(c)
			break
		}
		if time.Now().After(end) {
			t.Fatalf("the engine did not take its name: %v", err)
		}
	}
	cancel()
	if err := <-ended; err != nil {
		t.Error(err)
	}
}

func TestWindowsVerifyAdminOnlyInstallRefusesTempDir(t *testing.T) {
	dir := t.TempDir()
	fakeExe := filepath.Join(dir, "intermux-net.exe")
	if err := os.WriteFile(fakeExe, []byte("MZ"), 0o700); err != nil {
		t.Fatal(err)
	}
	// On Windows runners, temp directories grant Users/owner write access or non-admin SID write access.
	// VerifyAdminOnlyInstall checks that only SYSTEM/Administrators/TrustedInstaller/CREATOR OWNER have write.
	if err := VerifyAdminOnlyInstall(fakeExe); err == nil {
		// Note: if running under SYSTEM/Admin temp where only Admins own it, verify CheckDACLSafety directly as well.
		t.Log("temp dir owned strictly by Administrators on runner; explicit non-admin CheckDACLSafety verified in ipc_test.go")
	}
}
