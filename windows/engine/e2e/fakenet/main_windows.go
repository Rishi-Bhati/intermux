// fakenet is a test network for the Windows end-to-end test. It creates one Wintun adapter and
// answers everything that leaves through it with the network's label, so a test can tell from a
// reply which network an app really used. It is never shipped.
//
//	fakenet serve <adapter name> <label> <ipv4>   runs until it is killed; prints "ready"
//	fakenet udp <host:port>                       sends a time request and prints the reply: a label, or
//	                                              "time" when a real NTP server answered
package main

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"os"
	"sync"
	"time"

	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wintun"
	"golang.zx2c4.com/wireguard/windows/tunnel/winipcfg"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

const mtu = 1420

func main() {
	var err error
	switch {
	case len(os.Args) == 5 && os.Args[1] == "serve":
		err = serve(os.Args[2], os.Args[3], os.Args[4])
	case len(os.Args) == 3 && os.Args[1] == "udp":
		err = probeUDP(os.Args[2])
	default:
		err = fmt.Errorf("usage: fakenet serve <adapter> <label> <ipv4> | fakenet udp <host:port>")
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "fakenet:", err)
		os.Exit(1)
	}
}

func probeUDP(target string) error {
	c, err := net.Dial("udp4", target)
	if err != nil {
		return err
	}
	defer c.Close()
	request := make([]byte, 48) // NTP version 3, client
	request[0] = 0x1b
	buf := make([]byte, 1500)
	// A datagram may be lost, so try a few times.
	for i := 0; i < 3; i++ {
		if _, err = c.Write(request); err != nil {
			return err
		}
		_ = c.SetReadDeadline(time.Now().Add(1500 * time.Millisecond))
		var n int
		if n, err = c.Read(buf); err == nil {
			if n == len(request) {
				fmt.Println("time")
			} else {
				fmt.Println(string(buf[:n]))
			}
			return nil
		}
	}
	return err
}

func serve(name, label, addr string) error {
	ip, err := netip.ParseAddr(addr)
	if err != nil {
		return err
	}
	adapter, err := wintun.CreateAdapter(name, "InterMuxE2E", nil)
	if err != nil {
		return fmt.Errorf("create adapter: %w", err)
	}
	defer adapter.Close()
	session, err := adapter.StartSession(0x400000)
	if err != nil {
		return fmt.Errorf("start session: %w", err)
	}
	luid := winipcfg.LUID(adapter.LUID())
	prefix := netip.PrefixFrom(ip, 24)
	for i := 0; ; i++ {
		if err = luid.SetIPAddressesForFamily(windows.AF_INET, []netip.Prefix{prefix}); err == nil {
			break
		}
		if i == 40 {
			return fmt.Errorf("set address: %w", err)
		}
		time.Sleep(50 * time.Millisecond)
	}
	if ipif, err := luid.IPInterface(windows.AF_INET); err == nil {
		ipif.NLMTU = mtu
		_ = ipif.Set()
	}

	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		return err
	}
	go func() { _ = http.Serve(ln, handler(label)) }()

	stk, err := netstack.New(netstack.Config{
		Device:   &device{name: name, session: session, wait: session.ReadWaitEvent(), luid: uint64(luid), addr: prefix, done: make(chan struct{})},
		Resolver: anyFlow{},
		Dialer:   dialer{label: label, http: ln.Addr().String()},
	})
	if err != nil {
		return err
	}
	defer stk.Close()
	fmt.Println("ready")
	select {}
}

func handler(label string) http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/", func(w http.ResponseWriter, _ *http.Request) { fmt.Fprintln(w, label) })
	// One line every 200 ms for a minute: an open connection for the live-move checks.
	mux.HandleFunc("/stream", func(w http.ResponseWriter, r *http.Request) {
		for i := 0; i < 300 && r.Context().Err() == nil; i++ {
			fmt.Fprintln(w, label)
			w.(http.Flusher).Flush()
			time.Sleep(200 * time.Millisecond)
		}
	})
	return mux
}

type anyFlow struct{}

func (anyFlow) Resolve(uint8, netip.AddrPort, netip.AddrPort) (netstack.Decision, error) {
	return netstack.Decision{IfaceName: "fakenet", IfIndex: 1}, nil
}

// dialer answers every TCP connection from the HTTP server and every datagram with the label.
type dialer struct{ label, http string }

func (d dialer) DialTCP(ctx context.Context, _ uint32, _, _ string) (net.Conn, error) {
	return (&net.Dialer{}).DialContext(ctx, "tcp4", d.http)
}

func (d dialer) ListenUDP(context.Context, uint32, string) (net.PacketConn, error) {
	return &echo{label: d.label, from: make(chan net.Addr, 16), done: make(chan struct{})}, nil
}

type echo struct {
	label string
	from  chan net.Addr
	done  chan struct{}
	once  sync.Once
}

func (e *echo) WriteTo(p []byte, to net.Addr) (int, error) {
	select {
	case e.from <- to:
	default:
	}
	return len(p), nil
}

func (e *echo) ReadFrom(p []byte) (int, net.Addr, error) {
	select {
	case a := <-e.from:
		return copy(p, e.label), a, nil
	case <-e.done:
		return 0, nil, net.ErrClosed
	}
}

func (e *echo) Close() error {
	e.once.Do(func() { close(e.done) })
	return nil
}
func (e *echo) LocalAddr() net.Addr              { return &net.UDPAddr{} }
func (e *echo) SetDeadline(time.Time) error      { return nil }
func (e *echo) SetReadDeadline(time.Time) error  { return nil }
func (e *echo) SetWriteDeadline(time.Time) error { return nil }

// device is a bare Wintun adapter: no routes, no filters.
type device struct {
	name    string
	session wintun.Session
	wait    windows.Handle
	luid    uint64
	addr    netip.Prefix
	done    chan struct{}
	once    sync.Once
}

func (d *device) Read(p []byte) (int, error) {
	for {
		select {
		case <-d.done:
			return 0, io.EOF
		default:
		}
		pkt, err := d.session.ReceivePacket()
		if err == nil {
			n := copy(p, pkt)
			d.session.ReleaseReceivePacket(pkt)
			return n, nil
		}
		if err != windows.ERROR_NO_MORE_ITEMS {
			return 0, err
		}
		_, _ = windows.WaitForSingleObject(d.wait, 500)
	}
}

func (d *device) Write(p []byte) (int, error) {
	pkt, err := d.session.AllocateSendPacket(len(p))
	if err != nil {
		return 0, err
	}
	copy(pkt, p)
	d.session.SendPacket(pkt)
	return len(p), nil
}

func (d *device) Close() error {
	d.once.Do(func() { close(d.done) })
	return nil
}
func (d *device) Name() string         { return d.name }
func (d *device) MTU() uint32          { return mtu }
func (d *device) LUID() uint64         { return d.luid }
func (d *device) IfIndex() uint32      { return 0 }
func (d *device) AddrV4() netip.Prefix { return d.addr }
func (d *device) AddrV6() netip.Prefix { return netip.Prefix{} }
func (d *device) Stats() tun.Stats     { return tun.Stats{} }
func (d *device) CleanupRoutes() error { return nil }

var _ tun.Device = (*device)(nil)
