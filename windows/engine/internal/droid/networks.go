package droid

import (
	"encoding/json"
	"fmt"
	"net/netip"
	"sort"
	"strconv"
	"strings"
	"sync"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

// Transports Kotlin reports.
const (
	TransportWiFi     = "wifi"
	TransportCellular = "cellular"
	TransportEthernet = "ethernet"
	TransportUSB      = "usb"
	TransportOther    = "other"
)

// StateUnavailable marks a lane Kotlin lists without a network behind it (a SIM that is not
// the default data SIM). It has no handle, so nothing can be pinned to it.
const StateUnavailable = "unavailable"

// SimPrefix starts the identity of a SIM ("sim:<subId>"); SimLanePrefix starts the interface
// name Kotlin gives a SIM lane that has no network ("sim<subId>").
const (
	SimPrefix     = "sim:"
	SimLanePrefix = "sim"
)

func isSimIdentity(s string) bool { return strings.HasPrefix(s, SimPrefix) }

// handleValue is Network.getNetworkHandle(): a 64-bit number, sent as a JSON number or a
// decimal string.
type handleValue uint64

func (h *handleValue) UnmarshalJSON(b []byte) error {
	s := strings.Trim(strings.TrimSpace(string(b)), `"`)
	if s == "" || s == "null" {
		*h = 0
		return nil
	}
	v, err := strconv.ParseUint(s, 10, 64)
	if err != nil {
		return fmt.Errorf("bad network handle %q", s)
	}
	*h = handleValue(v)
	return nil
}

// Network is one Android network with INTERNET, as Kotlin pushes it (UpdateNetworks).
type Network struct {
	ID        string      `json:"id"`
	Handle    handleValue `json:"handle"`
	Transport string      `json:"transport"`
	Iface     string      `json:"iface"`
	SSID      *string     `json:"ssid"`
	Carrier   *string     `json:"carrier"`
	Title     string      `json:"title"`
	Addrs     []string    `json:"addrs"`
	DNS       []string    `json:"dns"`
	Gateway   *string     `json:"gateway"`
	Metered   bool        `json:"metered"`
	Validated bool        `json:"validated"`
	Default   bool        `json:"default"`
	// Mobile data per SIM (all optional). SubID is the Android subscription id, SimSlot is
	// 1-based. State is "unavailable" for a SIM lane without a network, with Reason saying why.
	SubID   *int   `json:"sub_id"`
	SimSlot *int   `json:"sim_slot"`
	State   string `json:"state"`
	Reason  string `json:"reason"`

	index    uint32         // dialer index, stable per handle
	prefixes []netip.Prefix // parsed Addrs
}

// ParseNetworks reads the networks JSON. Entries without an interface name, and VPN networks,
// are skipped; a repeated interface keeps its first entry.
func ParseNetworks(text string) ([]Network, error) {
	var raw []Network
	if err := json.Unmarshal([]byte(text), &raw); err != nil {
		return nil, fmt.Errorf("networks JSON: %w", err)
	}
	out := make([]Network, 0, len(raw))
	seen := map[string]bool{}
	for _, n := range raw {
		n.Iface = strings.TrimSpace(n.Iface)
		if n.Iface == "" || n.Transport == "vpn" || seen[n.Iface] {
			continue
		}
		seen[n.Iface] = true
		switch n.Transport {
		case TransportWiFi, TransportCellular, TransportEthernet, TransportUSB:
		default:
			n.Transport = TransportOther
		}
		if n.State != StateUnavailable {
			n.State, n.Reason = "", ""
		} else {
			n.Handle = 0 // nothing to pin to
		}
		if n.SubID != nil && *n.SubID < 0 {
			n.SubID = nil
		}
		if n.SimSlot != nil && *n.SimSlot < 1 {
			n.SimSlot = nil
		}
		if n.Transport != TransportCellular {
			n.SubID, n.SimSlot = nil, nil
		}
		if n.SSID != nil && strings.TrimSpace(*n.SSID) == "" {
			n.SSID = nil
		}
		if n.Carrier != nil && strings.TrimSpace(*n.Carrier) == "" {
			n.Carrier = nil
		}
		for _, a := range n.Addrs {
			if p, err := netip.ParsePrefix(strings.TrimSpace(a)); err == nil {
				n.prefixes = append(n.prefixes, netip.PrefixFrom(p.Addr().Unmap(), p.Bits()))
			} else if ad, err := netip.ParseAddr(strings.TrimSpace(a)); err == nil {
				ad = ad.Unmap()
				n.prefixes = append(n.prefixes, netip.PrefixFrom(ad, ad.BitLen()))
			}
		}
		out = append(out, n)
	}
	return out, nil
}

// Identity is what makes a network "the same one" when it comes back: the SSID for Wi-Fi, the
// SIM ("sim:<subId>", stable even when both SIMs have one carrier) for mobile data, or the
// carrier when Android did not give the SIM. Ethernet and other networks, and a Wi-Fi whose name
// Android does not give (no location permission), have none: their routes are tied to the
// interface.
func (n Network) Identity() *string {
	switch n.Transport {
	case TransportWiFi:
		return n.SSID
	case TransportCellular:
		if n.SubID != nil {
			id := SimPrefix + strconv.Itoa(*n.SubID)
			return &id
		}
		return n.Carrier
	}
	return nil
}

// Unavailable reports a lane without a network behind it (a SIM that is not the default data SIM).
func (n Network) Unavailable() bool { return n.State == StateUnavailable }

// Kind is the lane kind the UI knows (same words as the desktop editions).
func (n Network) Kind() string { return kindOf(n.Transport) }

func kindOf(transport string) string {
	switch transport {
	case TransportWiFi:
		return "wifi"
	case TransportCellular:
		return "mobile"
	case TransportEthernet:
		return "ethernet"
	case TransportUSB:
		return "usb"
	}
	return "other"
}

// transportOfKind is the reverse of kindOf (for lanes known only from the memo).
func transportOfKind(kind string) string {
	switch kind {
	case "wifi":
		return TransportWiFi
	case "mobile":
		return TransportCellular
	case "ethernet":
		return TransportEthernet
	case "usb":
		return TransportUSB
	}
	return TransportOther
}

// LaneTitle is what the lane is called: Kotlin's title, else the SSID or carrier, else the interface.
func (n Network) LaneTitle() string {
	if t := strings.TrimSpace(n.Title); t != "" {
		return t
	}
	if id := n.Identity(); id != nil {
		return *id
	}
	return n.Iface
}

// Usable reports whether sockets can be pinned to this network.
func (n Network) Usable() bool { return n.Handle != 0 && n.Iface != "" }

// IPv4CIDRs lists the IPv4 addresses with their prefix length.
func (n Network) IPv4CIDRs() []string {
	out := []string{}
	for _, p := range n.prefixes {
		if p.Addr().Is4() {
			out = append(out, p.String())
		}
	}
	return out
}

func (n Network) firstV4() netip.Addr {
	for _, p := range n.prefixes {
		a := p.Addr()
		if a.Is4() && !a.IsLinkLocalUnicast() && !a.IsLoopback() {
			return a
		}
	}
	return netip.Addr{}
}

func (n Network) globalV6() netip.Addr {
	for _, p := range n.prefixes {
		a := p.Addr()
		if a.Is6() && a.IsGlobalUnicast() && !a.IsPrivate() && !a.IsLinkLocalUnicast() {
			return a
		}
	}
	return netip.Addr{}
}

// HasGlobalIPv6 reports whether the network has a global IPv6 address (else the engine refuses
// IPv6 so apps fall back to IPv4).
func (n Network) HasGlobalIPv6() bool { return n.globalV6().IsValid() }

// Target is what the dialer needs: the network's dialer index (it maps to the handle). The
// addresses are informational: sockets leave with an unspecified source and the pin picks it.
func (n Network) Target() nics.PinnedTarget {
	return nics.PinnedTarget{IfIndex: n.index, IfIndex6: n.index, LocalV4: n.firstV4(), LocalV6: n.globalV6()}
}

// subnetMatch returns the prefix length of the network's own subnet that holds dst, or -1.
// Host routes (/32, /128) and empty prefixes are not subnets.
func (n Network) subnetMatch(dst netip.Addr) int {
	best := -1
	for _, p := range n.prefixes {
		if p.Bits() == 0 || p.Bits() >= p.Addr().BitLen() {
			continue
		}
		if p.Masked().Contains(dst) && p.Bits() > best {
			best = p.Bits()
		}
	}
	return best
}

// isBroadcastV4 reports whether dst is the directed broadcast address of one of the network's subnets.
func (n Network) isBroadcastV4(dst netip.Addr) bool {
	if !dst.Is4() {
		return false
	}
	for _, p := range n.prefixes {
		if !p.Addr().Is4() || p.Bits() == 0 || p.Bits() >= 31 {
			continue
		}
		m := p.Masked()
		if !m.Contains(dst) {
			continue
		}
		b := m.Addr().As4()
		host := uint32(1)<<(32-p.Bits()) - 1
		v := (uint32(b[0])<<24 | uint32(b[1])<<16 | uint32(b[2])<<8 | uint32(b[3])) | host
		if netip.AddrFrom4([4]byte{byte(v >> 24), byte(v >> 16), byte(v >> 8), byte(v)}) == dst {
			return true
		}
	}
	return false
}

// isNotUnicast reports multicast and broadcast destinations (dropped: they never leave the VPN).
func isNotUnicast(dst netip.Addr, list []Network) bool {
	if dst.IsMulticast() || dst == netip.AddrFrom4([4]byte{255, 255, 255, 255}) || dst.IsUnspecified() {
		return true
	}
	for _, n := range list {
		if n.isBroadcastV4(dst) {
			return true
		}
	}
	return false
}

// chooseEgress picks the network a routed flow leaves through: a destination inside a known
// network's own subnet (a LAN printer on the Wi-Fi while the app is routed to mobile data)
// leaves through that network; everything else through the route's network. lan is true when
// the subnet rule picked it.
func chooseEgress(route Network, list []Network, dst netip.Addr) (Network, bool) {
	dst = dst.Unmap()
	if route.subnetMatch(dst) >= 0 {
		return route, true
	}
	best, bestBits := Network{}, -1
	for _, n := range list {
		if n.Iface == route.Iface || !n.Usable() {
			continue
		}
		if bits := n.subnetMatch(dst); bits > bestBits {
			best, bestBits = n, bits
		}
	}
	if bestBits >= 0 {
		return best, true
	}
	return route, false
}

// netRegistry holds the current networks and gives each network handle a stable dialer index.
// The dialer finds a handle only for networks that are present now: a stale index fails the dial.
type netRegistry struct {
	mu      sync.RWMutex
	list    []Network
	byIndex map[uint32]uint64
	indexOf map[uint64]uint32
	next    uint32
}

func newNetRegistry() *netRegistry {
	return &netRegistry{byIndex: map[uint32]uint64{}, indexOf: map[uint64]uint32{}}
}

// set replaces the list, assigning indices, and returns the stored copy.
func (r *netRegistry) set(list []Network) []Network {
	r.mu.Lock()
	defer r.mu.Unlock()
	byIndex := make(map[uint32]uint64, len(list))
	out := make([]Network, len(list))
	for i, n := range list {
		if n.Handle != 0 {
			idx, ok := r.indexOf[uint64(n.Handle)]
			if !ok {
				r.next++
				idx = r.next
				r.indexOf[uint64(n.Handle)] = idx
			}
			n.index = idx
			byIndex[idx] = uint64(n.Handle)
		}
		out[i] = n
	}
	r.byIndex = byIndex
	r.list = out
	return append([]Network(nil), out...)
}

func (r *netRegistry) networks() []Network {
	r.mu.RLock()
	defer r.mu.RUnlock()
	return append([]Network(nil), r.list...)
}

func (r *netRegistry) handle(index uint32) (uint64, bool) {
	r.mu.RLock()
	defer r.mu.RUnlock()
	h, ok := r.byIndex[index]
	return h, ok && h != 0
}

func findNetwork(list []Network, iface string) (Network, bool) {
	for _, n := range list {
		if n.Iface == iface {
			return n, true
		}
	}
	return Network{}, false
}

func defaultNetwork(list []Network) (Network, bool) {
	for _, n := range list {
		if n.Default && n.Usable() {
			return n, true
		}
	}
	// No default flagged: the first validated, then the first usable network.
	sorted := append([]Network(nil), list...)
	sort.SliceStable(sorted, func(i, j int) bool { return sorted[i].Validated && !sorted[j].Validated })
	for _, n := range sorted {
		if n.Usable() {
			return n, true
		}
	}
	return Network{}, false
}
