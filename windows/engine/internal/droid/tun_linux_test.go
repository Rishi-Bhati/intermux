//go:build linux

package droid

import (
	"fmt"
	"io"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"testing"
	"time"
	"unsafe"

	"golang.org/x/sys/unix"
)

// openTun creates a real tun interface with the VPN's address and a route to 198.51.100.0/24.
func openTun(t *testing.T) int {
	t.Helper()
	if os.Geteuid() != 0 {
		t.Skip("needs root (or: unshare -rn)")
	}
	fd, err := unix.Open("/dev/net/tun", unix.O_RDWR|unix.O_CLOEXEC, 0)
	if err != nil {
		t.Skipf("no tun device: %v", err)
	}
	var req struct {
		name  [unix.IFNAMSIZ]byte
		flags uint16
		_     [22]byte
	}
	copy(req.name[:], "imtest0")
	req.flags = unix.IFF_TUN | unix.IFF_NO_PI
	if _, _, e := unix.Syscall(unix.SYS_IOCTL, uintptr(fd), unix.TUNSETIFF, uintptr(unsafe.Pointer(&req))); e != 0 {
		_ = unix.Close(fd)
		t.Fatalf("TUNSETIFF: %v", e)
	}
	for _, args := range [][]string{
		{"link", "set", "lo", "up"},
		{"addr", "add", "10.111.0.2/32", "dev", "imtest0"},
		{"link", "set", "imtest0", "up", "mtu", "1500"},
		{"route", "add", "198.51.100.0/24", "dev", "imtest0", "src", "10.111.0.2"},
	} {
		if out, err := exec.Command("ip", args...).CombinedOutput(); err != nil {
			t.Fatalf("ip %v: %v %s", args, err, out)
		}
	}
	return fd
}

// A real kernel TCP client downloads through the engine. Every byte has to arrive, also when the
// client says early that it will send no more (a half-closed connection).
func TestRealTunDeliversWholeDownloads(t *testing.T) {
	fd := openTun(t)
	const size = 5_000_000
	srv, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer srv.Close()
	go func() {
		for {
			conn, err := srv.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				_, _ = conn.Read(make([]byte, 1024))
				_, _ = conn.Write(make([]byte, size))
			}()
		}
	}()

	e := &testEnv{t: t, dir: t.TempDir(), plat: newFakePlatform(), clk: newClock(), boot: 1}
	c, err := New(e.dir, e.plat, Options{Now: time.Now, BootEpoch: func() int64 { return 1 }, Dialer: &loopDialer{},
		AfterFunc: e.clk.AfterFunc})
	if err != nil {
		t.Fatal(err)
	}
	e.core = c
	defer c.Shutdown()
	e.nets(wifi("wlan0", "mist", 100))
	e.route("wlan0", "app", appUID)
	if err := c.AttachTun(fd, 1500); err != nil {
		t.Fatal(err)
	}

	port := srv.Addr().(*net.TCPAddr).Port
	target := &net.TCPAddr{IP: net.IP{198, 51, 100, 7}, Port: port}
	short := 0
	for i := 0; i < 60; i++ {
		local := netip.AddrPortFrom(netip.MustParseAddr("10.111.0.2"), uint16(20000+i))
		e.plat.own(6, local.String(), appUID)
		conn, err := net.DialTCP("tcp4", net.TCPAddrFromAddrPort(local), target)
		if err != nil {
			t.Fatal(err)
		}
		halfClosed := i%2 == 0
		fmt.Fprint(conn, "GET / HTTP/1.0\r\n\r\n")
		if halfClosed {
			_ = conn.CloseWrite()
		}
		_ = conn.SetReadDeadline(time.Now().Add(20 * time.Second))
		n, err := io.Copy(io.Discard, conn)
		_ = conn.Close()
		if n != size || err != nil {
			short++
			t.Errorf("download %d (half-closed %v): %d of %d bytes, %v", i, halfClosed, n, size, err)
		}
	}
	t.Logf("%d of 60 downloads cut short", short)
}
