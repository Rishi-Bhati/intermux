//go:build linux

package droid

import (
	"bytes"
	"errors"
	"os"
	"sync/atomic"
	"testing"
	"time"

	"golang.org/x/sys/unix"
)

// pair returns a packet socketpair: the device end (an fd the device takes) and the peer, which
// plays Android's side of the tun.
func pair(t *testing.T) (int, *os.File) {
	t.Helper()
	fds, err := unix.Socketpair(unix.AF_UNIX, unix.SOCK_SEQPACKET|unix.SOCK_CLOEXEC, 0)
	if err != nil {
		t.Fatal(err)
	}
	if err := unix.SetNonblock(fds[1], true); err != nil { // so read deadlines work on peer
		t.Fatal(err)
	}
	peer := os.NewFile(uintptr(fds[1]), "peer")
	t.Cleanup(func() { _ = peer.Close() })
	return fds[0], peer
}

type readResult struct {
	data []byte
	err  error
}

func readAsync(d *FDDevice) chan readResult {
	ch := make(chan readResult, 1)
	go func() {
		buf := make([]byte, 2048)
		n, err := d.Read(buf)
		ch <- readResult{append([]byte(nil), buf[:n]...), err}
	}()
	return ch
}

func expectRead(t *testing.T, ch chan readResult, want []byte) {
	t.Helper()
	select {
	case r := <-ch:
		if r.err != nil || !bytes.Equal(r.data, want) {
			t.Fatalf("read %q, %v; want %q", r.data, r.err, want)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("read did not return")
	}
}

func expectBlocked(t *testing.T, ch chan readResult) {
	t.Helper()
	select {
	case r := <-ch:
		t.Fatalf("read returned %q, %v; want it to wait", r.data, r.err)
	case <-time.After(100 * time.Millisecond):
	}
}

func TestFDDeviceReadWriteSwapDetachClose(t *testing.T) {
	var lost atomic.Int32
	d := NewFDDevice(0, func(error) { lost.Add(1) })
	if d.MTU() != DefaultMTU || d.Attached() {
		t.Fatalf("new device: mtu %d attached %v", d.MTU(), d.Attached())
	}
	// No descriptor yet: writes drop, reads wait.
	if _, err := d.Write([]byte("x")); err == nil {
		t.Fatal("write without a descriptor should fail")
	}
	pending := readAsync(d)
	expectBlocked(t, pending)

	fd1, peer1 := pair(t)
	if err := d.Attach(fd1, 1400); err != nil {
		t.Fatal(err)
	}
	if d.MTU() != 1400 {
		t.Fatalf("mtu %d", d.MTU())
	}
	if _, err := peer1.Write([]byte("packet one")); err != nil {
		t.Fatal(err)
	}
	expectRead(t, pending, []byte("packet one"))

	if n, err := d.Write([]byte("reply one")); err != nil || n != 9 {
		t.Fatalf("write: %d %v", n, err)
	}
	buf := make([]byte, 64)
	n, err := peer1.Read(buf)
	if err != nil || string(buf[:n]) != "reply one" {
		t.Fatalf("peer read %q %v", buf[:n], err)
	}

	// Swap while a read is blocked: the read moves to the new descriptor, the old one is closed.
	pending = readAsync(d)
	expectBlocked(t, pending)
	fd2, peer2 := pair(t)
	if err := d.Attach(fd2, 0); err != nil {
		t.Fatal(err)
	}
	if _, err := peer2.Write([]byte("packet two")); err != nil {
		t.Fatal(err)
	}
	expectRead(t, pending, []byte("packet two"))
	if _, err := peer1.Write([]byte("to the old tun")); err == nil {
		// The old end is closed by the device: the peer sees EPIPE/ECONNRESET.
		t.Fatal("old descriptor should be closed after the swap")
	}
	if _, err := d.Write([]byte("reply two")); err != nil {
		t.Fatal(err)
	}
	n, _ = peer2.Read(buf)
	if string(buf[:n]) != "reply two" {
		t.Fatalf("reply went to %q", buf[:n])
	}
	if lost.Load() != 0 {
		t.Fatal("a swap is not a lost descriptor")
	}
	if d.stats.swaps.Load() != 1 {
		t.Fatalf("swaps %d", d.stats.swaps.Load())
	}

	// The descriptor dies on its own (Android closed the VPN): onLost, then the read waits.
	pending = readAsync(d)
	_ = peer2.Close()
	expectBlocked(t, pending)
	deadline := time.Now().Add(2 * time.Second)
	for lost.Load() == 0 && time.Now().Before(deadline) {
		time.Sleep(10 * time.Millisecond)
	}
	if lost.Load() != 1 || d.Attached() {
		t.Fatalf("lost %d attached %v", lost.Load(), d.Attached())
	}
	fd3, peer3 := pair(t)
	if err := d.Attach(fd3, 0); err != nil {
		t.Fatal(err)
	}
	_, _ = peer3.Write([]byte("packet three"))
	expectRead(t, pending, []byte("packet three"))

	// Detach: reads wait again; Close ends them with os.ErrClosed.
	d.Detach()
	pending = readAsync(d)
	expectBlocked(t, pending)
	_ = d.Close()
	select {
	case r := <-pending:
		if !errors.Is(r.err, os.ErrClosed) {
			t.Fatalf("read after close: %v", r.err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("close did not end the read")
	}
	fd4, _ := pair(t)
	if err := d.Attach(fd4, 0); !errors.Is(err, os.ErrClosed) {
		t.Fatalf("attach after close: %v", err)
	}
}

func TestFDDeviceRejectsBadDescriptor(t *testing.T) {
	d := NewFDDevice(0, nil)
	defer d.Close()
	if err := d.Attach(-1, 0); err == nil {
		t.Fatal("negative fd accepted")
	}
}
