package droid

import (
	"net/netip"
	"sync/atomic"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

// fdStats are the counters of an FDDevice.
type fdStats struct {
	readErrors atomic.Uint64
	txDrops    atomic.Uint64
	swaps      atomic.Uint64
	lost       atomic.Uint64
}

// Shared tun.Device methods of FDDevice (both builds).

func (d *FDDevice) Name() string    { return "tun" }
func (d *FDDevice) MTU() uint32     { return d.mtu.Load() }
func (d *FDDevice) LUID() uint64    { return 0 }
func (d *FDDevice) IfIndex() uint32 { return 0 }

// AddrV4 is the engine's own address on the VPN. The stack answers pings to it and to the
// address with last byte 2 (the tun address), like the Windows gateway pair.
func (d *FDDevice) AddrV4() netip.Prefix { return netip.PrefixFrom(DNSAddrV4, 32) }
func (d *FDDevice) AddrV6() netip.Prefix { return netip.PrefixFrom(DNSAddrV6, 128) }

func (d *FDDevice) Stats() tun.Stats {
	return tun.Stats{TxRingDrops: d.stats.txDrops.Load(), ReadErrors: d.stats.readErrors.Load()}
}

func (d *FDDevice) CleanupRoutes() error { return nil }

var _ tun.Device = (*FDDevice)(nil)
