package tun

import (
	"net/netip"
	"sort"
)

const (
	FamilyIPv4 = 4
	FamilyIPv6 = 6

	winAFINET  = 2
	winAFINET6 = 23
)

// DefaultCaptureExclusionsV4 returns the IPv4 ranges excluded from Wintun capture
// (private, loopback, CGNAT, link-local, multicast, broadcast, unspecified, and the
// Wintun adapter's own /24 subnet).
func DefaultCaptureExclusionsV4(adapterPrefix netip.Prefix) []netip.Prefix {
	out := []netip.Prefix{
		netip.MustParsePrefix("0.0.0.0/8"),
		netip.MustParsePrefix("10.0.0.0/8"),
		netip.MustParsePrefix("100.64.0.0/10"),
		netip.MustParsePrefix("127.0.0.0/8"),
		netip.MustParsePrefix("169.254.0.0/16"),
		netip.MustParsePrefix("172.16.0.0/12"),
		netip.MustParsePrefix("192.168.0.0/16"),
		netip.MustParsePrefix("224.0.0.0/4"),
		netip.MustParsePrefix("255.255.255.255/32"),
	}
	if adapterPrefix.IsValid() && adapterPrefix.Addr().Is4() {
		bits := adapterPrefix.Bits()
		if bits > 24 {
			bits = 24
		}
		out = append(out, netip.PrefixFrom(adapterPrefix.Addr(), bits).Masked())
	}
	return out
}

// DefaultCaptureExclusionsV6 returns the IPv6 ranges excluded from Wintun capture
// (unspecified/loopback, ULA, link-local, multicast, and the adapter prefix).
func DefaultCaptureExclusionsV6(adapterPrefix netip.Prefix) []netip.Prefix {
	out := []netip.Prefix{
		netip.MustParsePrefix("::/8"),
		netip.MustParsePrefix("::1/128"),
		netip.MustParsePrefix("fc00::/7"),
		netip.MustParsePrefix("fe80::/10"),
		netip.MustParsePrefix("ff00::/8"),
	}
	if adapterPrefix.IsValid() && adapterPrefix.Addr().Is6() {
		out = append(out, adapterPrefix.Masked())
	}
	return out
}

// ComplementPrefixes returns the minimal CIDR cover of the IPv4 or IPv6 address
// space minus exclude. family accepts FamilyIPv4 (4) or FamilyIPv6 (6), as well as
// AF_INET (2) and AF_INET6 (23).
func ComplementPrefixes(exclude []netip.Prefix, family int) []netip.Prefix {
	var root netip.Prefix
	isV4 := false
	switch family {
	case FamilyIPv4, winAFINET:
		isV4 = true
		root = netip.MustParsePrefix("0.0.0.0/0")
	case FamilyIPv6, winAFINET6:
		isV4 = false
		root = netip.MustParsePrefix("::/0")
	default:
		return nil
	}

	filtered := make([]netip.Prefix, 0, len(exclude))
	for _, p := range exclude {
		if !p.IsValid() {
			continue
		}
		if isV4 && !p.Addr().Is4() {
			continue
		}
		if !isV4 && !p.Addr().Is6() {
			continue
		}
		filtered = append(filtered, p.Masked())
	}
	filtered = pruneSubsumed(filtered)

	res := subtractPrefix(root, filtered)
	sort.Slice(res, func(i, j int) bool {
		c := res[i].Addr().Compare(res[j].Addr())
		if c != 0 {
			return c < 0
		}
		return res[i].Bits() < res[j].Bits()
	})
	return res
}

func pruneSubsumed(prefixes []netip.Prefix) []netip.Prefix {
	if len(prefixes) <= 1 {
		return prefixes
	}
	sort.Slice(prefixes, func(i, j int) bool {
		if prefixes[i].Bits() != prefixes[j].Bits() {
			return prefixes[i].Bits() < prefixes[j].Bits()
		}
		return prefixes[i].Addr().Compare(prefixes[j].Addr()) < 0
	})
	out := make([]netip.Prefix, 0, len(prefixes))
	for _, p := range prefixes {
		covered := false
		for _, prev := range out {
			if prev.Contains(p.Addr()) && prev.Bits() <= p.Bits() {
				covered = true
				break
			}
		}
		if !covered {
			out = append(out, p)
		}
	}
	return out
}

func subtractPrefix(node netip.Prefix, excludes []netip.Prefix) []netip.Prefix {
	var rel []netip.Prefix
	for _, ex := range excludes {
		if !node.Overlaps(ex) {
			continue
		}
		if ex.Bits() <= node.Bits() {
			return nil
		}
		rel = append(rel, ex)
	}
	if len(rel) == 0 {
		return []netip.Prefix{node}
	}
	left, right := splitPrefix(node)
	out := subtractPrefix(left, rel)
	out = append(out, subtractPrefix(right, rel)...)
	return out
}

func splitPrefix(p netip.Prefix) (netip.Prefix, netip.Prefix) {
	bits := p.Bits()
	if p.Addr().Is4() {
		b := p.Addr().As4()
		left := netip.PrefixFrom(netip.AddrFrom4(b), bits+1)
		b[bits/8] |= 1 << (7 - (bits % 8))
		right := netip.PrefixFrom(netip.AddrFrom4(b), bits+1)
		return left, right
	}
	b := p.Addr().As16()
	left := netip.PrefixFrom(netip.AddrFrom16(b), bits+1)
	b[bits/8] |= 1 << (7 - (bits % 8))
	right := netip.PrefixFrom(netip.AddrFrom16(b), bits+1)
	return left, right
}
