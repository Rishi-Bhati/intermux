package droid

import (
	"context"
	"errors"
	"fmt"
	"net"
	"syscall"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

// SendBufferBytes is the send buffer set on every pinned socket. While a VPN is the default
// network Android gives sockets the VPN's small buffer limits, which caps uploads.
const SendBufferBytes = 4 << 20

// ErrNoNetwork is returned when a dial names a network that is not present (never a fallback
// to the default network).
var ErrNoNetwork = errors.New("network is not available")

// pinFunc pins socket fd to the Android network with this handle.
type pinFunc func(handle uint64, fd uintptr) error

// netDialer opens outbound sockets pinned to one Android network. It implements
// nics.OutboundDialer and nics.TargetDialer; the "interface index" is the network's dialer
// index from netRegistry.
type netDialer struct {
	reg     *netRegistry
	pin     pinFunc
	timeout time.Duration
}

var (
	_ nics.OutboundDialer = (*netDialer)(nil)
	_ nics.TargetDialer   = (*netDialer)(nil)
)

func (d *netDialer) control(index uint32) (func(string, string, syscall.RawConn) error, error) {
	handle, ok := d.reg.handle(index)
	if !ok {
		return nil, ErrNoNetwork
	}
	return func(network, address string, c syscall.RawConn) error {
		var perr error
		if err := c.Control(func(fd uintptr) {
			if perr = d.pin(handle, fd); perr == nil {
				setSendBuffer(fd, SendBufferBytes)
			}
		}); err != nil {
			return err
		}
		if perr != nil {
			return fmt.Errorf("pin socket to network: %w", perr)
		}
		return nil
	}, nil
}

func (d *netDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	ctl, err := d.control(ifIndex)
	if err != nil {
		return nil, err
	}
	nd := net.Dialer{Timeout: d.timeout, Control: ctl}
	return nd.DialContext(ctx, network, addr)
}

func (d *netDialer) DialTCPTarget(ctx context.Context, target nics.PinnedTarget, network, addr string) (net.Conn, error) {
	return d.DialTCP(ctx, target.IfIndex, network, addr)
}

// ListenUDP opens an unconnected UDP socket with an unspecified source address on the network.
func (d *netDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	ctl, err := d.control(ifIndex)
	if err != nil {
		return nil, err
	}
	lc := net.ListenConfig{Control: ctl}
	return lc.ListenPacket(ctx, network, ":0")
}

func (d *netDialer) ListenUDPTarget(ctx context.Context, target nics.PinnedTarget, network string) (net.PacketConn, error) {
	return d.ListenUDP(ctx, target.IfIndex, network)
}
