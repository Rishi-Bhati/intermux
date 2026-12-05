//go:build !windows

package netstack

import "net/netip"

func sendICMPEchoV4(srcIP, dstIP netip.Addr, ttl uint8, timeoutMs uint32, payload []byte) (uint8, []byte, bool) {
	return 0, nil, false
}

func sendICMPEchoV6(srcIP, dstIP netip.Addr, hopLimit uint8, timeoutMs uint32, payload []byte) ([]byte, bool) {
	return nil, false
}
