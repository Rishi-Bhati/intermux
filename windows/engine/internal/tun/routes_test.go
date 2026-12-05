package tun

import (
	"net/netip"
	"testing"
)

func hasPrefix(list []netip.Prefix, addr netip.Addr) bool {
	for _, p := range list {
		if p.Contains(addr) {
			return true
		}
	}
	return false
}

func canMergeSiblings(a, b netip.Prefix) bool {
	if a.Bits() != b.Bits() || a.Bits() == 0 {
		return false
	}
	parentBits := a.Bits() - 1
	pa := netip.PrefixFrom(a.Addr(), parentBits).Masked()
	pb := netip.PrefixFrom(b.Addr(), parentBits).Masked()
	return pa == pb && a.Addr() != b.Addr()
}

func TestComplementPrefixesV4(t *testing.T) {
	adapter := netip.MustParsePrefix("198.19.0.1/24")
	ex := DefaultCaptureExclusionsV4(adapter)
	got := ComplementPrefixes(ex, FamilyIPv4)

	if len(got) == 0 {
		t.Fatal("expected non-empty IPv4 complement prefixes")
	}
	if len(got) > 128 {
		t.Fatalf("unexpectedly fragmented IPv4 complement count: %d", len(got))
	}

	// Verify zero overlap with any exclusion and no pair-wise overlap or mergeable siblings.
	for i, p := range got {
		for _, e := range ex {
			if p.Overlaps(e) {
				t.Fatalf("complement prefix %s overlaps exclusion %s", p, e)
			}
		}
		for j := i + 1; j < len(got); j++ {
			if p.Overlaps(got[j]) {
				t.Fatalf("complement prefixes overlap: %s and %s", p, got[j])
			}
			if canMergeSiblings(p, got[j]) {
				t.Fatalf("non-minimal complement: siblings %s and %s can merge", p, got[j])
			}
		}
	}

	// Public internet addresses must be covered.
	for _, pub := range []string{"1.1.1.1", "8.8.8.8", "203.0.113.5", "198.19.1.5"} {
		ip := netip.MustParseAddr(pub)
		if !hasPrefix(got, ip) {
			t.Fatalf("expected public IP %s to be covered", pub)
		}
	}

	// Excluded ranges must NOT be covered.
	for _, priv := range []string{
		"192.168.1.1", "10.1.2.3", "224.0.0.251", "172.16.5.4",
		"169.254.1.1", "100.64.0.1", "127.0.0.1", "0.0.0.1",
		"255.255.255.255", "198.19.0.1", "198.19.0.2",
	} {
		ip := netip.MustParseAddr(priv)
		if hasPrefix(got, ip) {
			t.Fatalf("expected excluded IP %s to NOT be covered", priv)
		}
	}

	// Verify minimal count when excluding broad prefixes without /32 broadcast.
	small := ComplementPrefixes([]netip.Prefix{
		netip.MustParsePrefix("10.0.0.0/8"),
		netip.MustParsePrefix("192.168.0.0/16"),
		netip.MustParsePrefix("172.16.0.0/12"),
	}, FamilyIPv4)
	if len(small) >= 40 {
		t.Fatalf("expected compact count (<40) for basic private exclusions, got %d", len(small))
	}
}

func TestComplementPrefixesV6(t *testing.T) {
	adapter := netip.MustParsePrefix("fd00:696d:7800::1/64")
	ex := DefaultCaptureExclusionsV6(adapter)
	got := ComplementPrefixes(ex, FamilyIPv6)
	if len(got) == 0 || len(got) >= 40 {
		t.Fatalf("unexpected IPv6 complement count: %d", len(got))
	}
	for i, p := range got {
		for _, e := range ex {
			if p.Overlaps(e) {
				t.Fatalf("IPv6 complement %s overlaps exclusion %s", p, e)
			}
		}
		for j := i + 1; j < len(got); j++ {
			if p.Overlaps(got[j]) {
				t.Fatalf("IPv6 complement overlap: %s and %s", p, got[j])
			}
			if canMergeSiblings(p, got[j]) {
				t.Fatalf("non-minimal IPv6 complement: %s and %s", p, got[j])
			}
		}
	}

	for _, pub := range []string{"2001:4860:4860::8888", "2606:4700:4700::1111"} {
		if !hasPrefix(got, netip.MustParseAddr(pub)) {
			t.Fatalf("expected public IPv6 %s to be covered", pub)
		}
	}
	for _, excl := range []string{"::1", "fe80::1", "fc00::1", "fd00:696d:7800::2", "ff02::1"} {
		if hasPrefix(got, netip.MustParseAddr(excl)) {
			t.Fatalf("expected excluded IPv6 %s to NOT be covered", excl)
		}
	}
}
