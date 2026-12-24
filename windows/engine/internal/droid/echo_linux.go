//go:build linux

package droid

import (
	"context"
	"encoding/binary"
	"net/netip"
	"os"
	"time"

	"golang.org/x/sys/unix"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

const (
	icmpHeaderLen   = 8
	icmpv4EchoReq   = 8
	icmpv4EchoReply = 0
	icmpv6EchoReq   = 128
	icmpv6EchoReply = 129
	defaultReplyTTL = 64 // when the kernel does not say
)

var _ netstack.EchoDialer = (*netDialer)(nil)

// EchoTarget sends one ping on the target's network through an unprivileged ICMP datagram socket,
// pinned like the TCP and UDP sockets. The kernel fills in the identifier and the checksum and
// delivers only replies to this socket's own requests.
func (d *netDialer) EchoTarget(ctx context.Context, target nics.PinnedTarget, dst netip.Addr, ttl uint8, payload []byte) (uint8, []byte, bool) {
	dst = dst.Unmap()
	ctl, err := d.control(target.IfIndex)
	if err != nil || !dst.IsValid() || ctx.Err() != nil {
		return 0, nil, false
	}
	domain, proto, reqType, wantType := unix.AF_INET, unix.IPPROTO_ICMP, byte(icmpv4EchoReq), byte(icmpv4EchoReply)
	var to unix.Sockaddr
	if dst.Is4() {
		to = &unix.SockaddrInet4{Addr: dst.As4()}
	} else {
		domain, proto, reqType, wantType = unix.AF_INET6, unix.IPPROTO_ICMPV6, icmpv6EchoReq, icmpv6EchoReply
		to = &unix.SockaddrInet6{Addr: dst.As16()}
	}
	fd, err := unix.Socket(domain, unix.SOCK_DGRAM|unix.SOCK_NONBLOCK|unix.SOCK_CLOEXEC, proto)
	if err != nil {
		return 0, nil, false
	}
	f := os.NewFile(uintptr(fd), "ping")
	defer f.Close()
	rc, err := f.SyscallConn()
	if err != nil {
		return 0, nil, false
	}
	// The pin comes before the connect: nothing is routed on another network.
	if err := ctl("icmp", dst.String(), rc); err != nil {
		return 0, nil, false
	}
	var cerr error
	if err := rc.Control(func(s uintptr) {
		setEchoOptions(int(s), dst.Is4(), ttl)
		cerr = unix.Connect(int(s), to)
	}); err != nil || cerr != nil {
		return 0, nil, false
	}

	if deadline, ok := ctx.Deadline(); ok {
		_ = f.SetDeadline(deadline)
	}
	stop := context.AfterFunc(ctx, func() { _ = f.SetDeadline(time.Unix(1, 0)) })
	defer stop()

	msg := make([]byte, icmpHeaderLen+len(payload))
	msg[0], msg[7] = reqType, 1 // type and sequence number 1
	copy(msg[icmpHeaderLen:], payload)
	if _, err := f.Write(msg); err != nil {
		return 0, nil, false
	}

	buf := make([]byte, len(msg)+1)
	oob := make([]byte, 128)
	for {
		var n, oobn, flags int
		var rerr error
		if err := rc.Read(func(s uintptr) bool {
			for {
				n, oobn, flags, _, rerr = unix.Recvmsg(int(s), buf, oob, 0)
				if rerr != unix.EINTR {
					return rerr != unix.EAGAIN
				}
			}
		}); err != nil || rerr != nil {
			return 0, nil, false
		}
		if n < icmpHeaderLen || flags&unix.MSG_TRUNC != 0 || buf[0] != wantType || buf[6] != msg[6] || buf[7] != msg[7] {
			continue
		}
		return replyTTL(oob[:oobn]), buf[icmpHeaderLen:n:n], true
	}
}

// setEchoOptions sets the app's TTL and asks for the reply's TTL. A failure is not fatal.
func setEchoOptions(fd int, v4 bool, ttl uint8) {
	if v4 {
		if ttl > 0 {
			_ = unix.SetsockoptInt(fd, unix.IPPROTO_IP, unix.IP_TTL, int(ttl))
		}
		_ = unix.SetsockoptInt(fd, unix.IPPROTO_IP, unix.IP_RECVTTL, 1)
		return
	}
	if ttl > 0 {
		_ = unix.SetsockoptInt(fd, unix.IPPROTO_IPV6, unix.IPV6_UNICAST_HOPS, int(ttl))
	}
	_ = unix.SetsockoptInt(fd, unix.IPPROTO_IPV6, unix.IPV6_RECVHOPLIMIT, 1)
}

func replyTTL(oob []byte) uint8 {
	msgs, err := unix.ParseSocketControlMessage(oob)
	if err != nil {
		return defaultReplyTTL
	}
	for _, m := range msgs {
		isTTL := m.Header.Level == unix.IPPROTO_IP && m.Header.Type == unix.IP_TTL ||
			m.Header.Level == unix.IPPROTO_IPV6 && m.Header.Type == unix.IPV6_HOPLIMIT
		if isTTL && len(m.Data) >= 4 {
			if v := binary.NativeEndian.Uint32(m.Data); v > 0 && v <= 255 {
				return uint8(v)
			}
		}
	}
	return defaultReplyTTL
}
