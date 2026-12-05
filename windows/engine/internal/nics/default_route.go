package nics

import (
	"context"
	"net/netip"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
)

// ForwardRoute represents one entry from the OS IP forward table.
type ForwardRoute struct {
	IfIndex     uint32
	LUID        uint64
	Prefix      netip.Prefix
	NextHop     netip.Addr
	RouteMetric uint32
}

// InterfaceMeta represents operational state and per-family metrics of an interface.
type InterfaceMeta struct {
	IfIndex       uint32
	IfIndex6      uint32
	LUID          uint64
	Name          string
	Up            bool
	IfaceMetricV4 uint32
	IfaceMetricV6 uint32
	Exclude       bool
}

// SelectDefaultRouteAdapter picks the lowest (route metric + interface metric) default route
// (0.0.0.0/0 for family 4, ::/0 for family 6) on an operationally up, non-excluded interface.
func SelectDefaultRouteAdapter(routes []ForwardRoute, ifaces []InterfaceMeta, family int) (InterfaceMeta, uint64, bool) {
	byLUID := make(map[uint64]InterfaceMeta, len(ifaces))
	byIdx := make(map[uint32]InterfaceMeta, len(ifaces))
	for _, iface := range ifaces {
		if iface.LUID != 0 {
			byLUID[iface.LUID] = iface
		}
		if iface.IfIndex != 0 {
			byIdx[iface.IfIndex] = iface
		}
		if family == 6 && iface.IfIndex6 != 0 {
			byIdx[iface.IfIndex6] = iface
		}
	}

	var best InterfaceMeta
	var bestMetric uint64
	found := false

	for _, r := range routes {
		if !r.Prefix.IsValid() || r.Prefix.Bits() != 0 {
			continue
		}
		if family == 4 && !r.Prefix.Addr().Is4() {
			continue
		}
		if family == 6 && !r.Prefix.Addr().Is6() {
			continue
		}

		var meta InterfaceMeta
		var ok bool
		if r.LUID != 0 {
			meta, ok = byLUID[r.LUID]
		}
		if !ok && r.IfIndex != 0 {
			meta, ok = byIdx[r.IfIndex]
		}
		if !ok || meta.Exclude || !meta.Up {
			continue
		}

		ifMetric := meta.IfaceMetricV4
		if family == 6 {
			ifMetric = meta.IfaceMetricV6
		}
		total := uint64(r.RouteMetric) + uint64(ifMetric)

		if !found || total < bestMetric || (total == bestMetric && meta.IfIndex < best.IfIndex) {
			best = meta
			bestMetric = total
			found = true
		}
	}
	return best, bestMetric, found
}

// HasDefaultRoute reports whether the interface identified by luid or ifIndex
// currently owns a default route (0.0.0.0/0 for family 4, ::/0 for family 6).
func HasDefaultRoute(routes []ForwardRoute, luid uint64, ifIndex uint32, family int) bool {
	for _, r := range routes {
		if !r.Prefix.IsValid() || r.Prefix.Bits() != 0 {
			continue
		}
		if family == 4 && !r.Prefix.Addr().Is4() {
			continue
		}
		if family == 6 && !r.Prefix.Addr().Is6() {
			continue
		}
		if luid != 0 && r.LUID != 0 {
			if r.LUID == luid {
				return true
			}
			continue
		}
		if ifIndex != 0 && r.IfIndex == ifIndex {
			return true
		}
	}
	return false
}

// VPNRouteHandle records one synthetic default route installed for a bound adapter without a /0 route.
type VPNRouteHandle struct {
	LUID      uint64
	IfIndex   uint32
	Prefix    netip.Prefix
	NextHop   netip.Addr
	Metric    uint32
	JournalID string
}

// VPNRouter manages synthetic metric-4096 default routes on VPN adapters that lack one.
type VPNRouter interface {
	EnsureDefaultRoutes(ctx context.Context, nic NICInfo, j *journal.Journal) ([]VPNRouteHandle, error)
	RemoveDefaultRoutes(handles []VPNRouteHandle, j *journal.Journal) error
}
