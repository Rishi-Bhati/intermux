package netstack

import (
	"errors"
	"net/netip"

	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/checksum"
	"gvisor.dev/gvisor/pkg/tcpip/header"
)

func tcpipAddrFromNetip(a netip.Addr) tcpip.Address {
	a = a.Unmap()
	if a.Is4() {
		raw := a.As4()
		return tcpip.AddrFrom4(raw)
	}
	if a.Is6() {
		raw := a.As16()
		return tcpip.AddrFrom16(raw)
	}
	return tcpip.Address{}
}

func netipAddrFromTCPIP(a tcpip.Address) netip.Addr {
	if a.Len() == 4 {
		return netip.AddrFrom4(a.As4())
	}
	if a.Len() == 16 {
		return netip.AddrFrom16(a.As16()).Unmap()
	}
	return netip.Addr{}
}

// BuildUDPPacket encodes a complete IPv4 or IPv6 UDP packet with valid network and transport checksums.
func BuildUDPPacket(src, dst netip.AddrPort, payload []byte) ([]byte, tcpip.NetworkProtocolNumber, error) {
	srcAddr := src.Addr().Unmap()
	dstAddr := dst.Addr().Unmap()

	if srcAddr.Is4() && dstAddr.Is4() {
		udpLen := header.UDPMinimumSize + len(payload)
		totalLen := header.IPv4MinimumSize + udpLen
		if totalLen > 65535 {
			return nil, 0, errors.New("UDP IPv4 packet exceeds 65535 bytes")
		}
		buf := make([]byte, totalLen)
		s4 := tcpipAddrFromNetip(srcAddr)
		d4 := tcpipAddrFromNetip(dstAddr)

		ipHdr := header.IPv4(buf[:header.IPv4MinimumSize])
		ipHdr.Encode(&header.IPv4Fields{
			TotalLength: uint16(totalLen),
			TTL:         64,
			Protocol:    uint8(header.UDPProtocolNumber),
			SrcAddr:     s4,
			DstAddr:     d4,
		})
		ipHdr.SetChecksum(^ipHdr.CalculateChecksum())

		copy(buf[header.IPv4MinimumSize+header.UDPMinimumSize:], payload)
		udpHdr := header.UDP(buf[header.IPv4MinimumSize : header.IPv4MinimumSize+header.UDPMinimumSize])
		udpHdr.Encode(&header.UDPFields{
			SrcPort: src.Port(),
			DstPort: dst.Port(),
			Length:  uint16(udpLen),
		})
		xsum := header.PseudoHeaderChecksum(header.UDPProtocolNumber, s4, d4, uint16(udpLen))
		xsum = checksum.Combine(xsum, checksum.Checksum(payload, 0))
		sum := ^udpHdr.CalculateChecksum(xsum)
		if sum == 0 {
			sum = 0xffff
		}
		udpHdr.SetChecksum(sum)
		return buf, header.IPv4ProtocolNumber, nil
	}

	if srcAddr.Is6() && dstAddr.Is6() {
		udpLen := header.UDPMinimumSize + len(payload)
		totalLen := header.IPv6MinimumSize + udpLen
		if udpLen > 65535 {
			return nil, 0, errors.New("UDP IPv6 payload exceeds 65535 bytes")
		}
		buf := make([]byte, totalLen)
		s6 := tcpipAddrFromNetip(srcAddr)
		d6 := tcpipAddrFromNetip(dstAddr)

		ipHdr := header.IPv6(buf[:header.IPv6MinimumSize])
		ipHdr.Encode(&header.IPv6Fields{
			PayloadLength:     uint16(udpLen),
			TransportProtocol: header.UDPProtocolNumber,
			HopLimit:          64,
			SrcAddr:           s6,
			DstAddr:           d6,
		})

		copy(buf[header.IPv6MinimumSize+header.UDPMinimumSize:], payload)
		udpHdr := header.UDP(buf[header.IPv6MinimumSize : header.IPv6MinimumSize+header.UDPMinimumSize])
		udpHdr.Encode(&header.UDPFields{
			SrcPort: src.Port(),
			DstPort: dst.Port(),
			Length:  uint16(udpLen),
		})
		xsum := header.PseudoHeaderChecksum(header.UDPProtocolNumber, s6, d6, uint16(udpLen))
		xsum = checksum.Combine(xsum, checksum.Checksum(payload, 0))
		sum := ^udpHdr.CalculateChecksum(xsum)
		if sum == 0 {
			sum = 0xffff
		}
		udpHdr.SetChecksum(sum)
		return buf, header.IPv6ProtocolNumber, nil
	}

	return nil, 0, errors.New("mismatched or invalid IP address family for UDP packet")
}

// BuildICMPv4EchoReply encodes an IPv4 ICMP Echo Reply packet.
func BuildICMPv4EchoReply(srcIP, dstIP netip.Addr, ttl uint8, ident, seq uint16, payload []byte) ([]byte, error) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()
	if !srcIP.Is4() || !dstIP.Is4() {
		return nil, errors.New("BuildICMPv4EchoReply requires IPv4 addresses")
	}
	if ttl == 0 {
		ttl = 64
	}
	icmpLen := header.ICMPv4MinimumSize + len(payload)
	totalLen := header.IPv4MinimumSize + icmpLen
	if totalLen > 65535 {
		return nil, errors.New("ICMPv4 reply too large")
	}
	buf := make([]byte, totalLen)
	s4 := tcpipAddrFromNetip(srcIP)
	d4 := tcpipAddrFromNetip(dstIP)

	ipHdr := header.IPv4(buf[:header.IPv4MinimumSize])
	ipHdr.Encode(&header.IPv4Fields{
		TotalLength: uint16(totalLen),
		TTL:         ttl,
		Protocol:    uint8(header.ICMPv4ProtocolNumber),
		SrcAddr:     s4,
		DstAddr:     d4,
	})
	ipHdr.SetChecksum(^ipHdr.CalculateChecksum())

	icmpHdr := header.ICMPv4(buf[header.IPv4MinimumSize:])
	icmpHdr.SetType(header.ICMPv4EchoReply)
	icmpHdr.SetCode(header.ICMPv4UnusedCode)
	icmpHdr.SetIdent(ident)
	icmpHdr.SetSequence(seq)
	copy(buf[header.IPv4MinimumSize+header.ICMPv4MinimumSize:], payload)
	icmpHdr.SetChecksum(0)
	icmpHdr.SetChecksum(^checksum.Checksum(buf[header.IPv4MinimumSize:], 0))
	return buf, nil
}

// BuildICMPv6EchoReply encodes an IPv6 ICMPv6 Echo Reply packet.
func BuildICMPv6EchoReply(srcIP, dstIP netip.Addr, hopLimit uint8, ident, seq uint16, payload []byte) ([]byte, error) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()
	if !srcIP.Is6() || !dstIP.Is6() {
		return nil, errors.New("BuildICMPv6EchoReply requires IPv6 addresses")
	}
	if hopLimit == 0 {
		hopLimit = 64
	}
	icmpLen := header.ICMPv6EchoMinimumSize + len(payload)
	totalLen := header.IPv6MinimumSize + icmpLen
	if icmpLen > 65535 {
		return nil, errors.New("ICMPv6 reply too large")
	}
	buf := make([]byte, totalLen)
	s6 := tcpipAddrFromNetip(srcIP)
	d6 := tcpipAddrFromNetip(dstIP)

	ipHdr := header.IPv6(buf[:header.IPv6MinimumSize])
	ipHdr.Encode(&header.IPv6Fields{
		PayloadLength:     uint16(icmpLen),
		TransportProtocol: header.ICMPv6ProtocolNumber,
		HopLimit:          hopLimit,
		SrcAddr:           s6,
		DstAddr:           d6,
	})

	icmpHdr := header.ICMPv6(buf[header.IPv6MinimumSize:])
	icmpHdr.SetType(header.ICMPv6EchoReply)
	icmpHdr.SetCode(header.ICMPv6UnusedCode)
	icmpHdr.SetIdent(ident)
	icmpHdr.SetSequence(seq)
	copy(buf[header.IPv6MinimumSize+header.ICMPv6EchoMinimumSize:], payload)
	icmpHdr.SetChecksum(0)
	icmpHdr.SetChecksum(header.ICMPv6Checksum(header.ICMPv6ChecksumParams{
		Header: icmpHdr,
		Src:    s6,
		Dst:    d6,
	}))
	return buf, nil
}

// BuildICMPv6DstUnreachable encodes an RFC 4443 ICMPv6 Destination Unreachable packet.
func BuildICMPv6DstUnreachable(srcIP, dstIP netip.Addr, code header.ICMPv6Code, invokingPacket []byte) ([]byte, error) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()
	if !srcIP.Is6() || !dstIP.Is6() {
		return nil, errors.New("BuildICMPv6DstUnreachable requires IPv6 addresses")
	}
	const maxInvoking = header.IPv6MinimumMTU - header.IPv6MinimumSize - header.ICMPv6DstUnreachableMinimumSize
	if len(invokingPacket) > maxInvoking {
		invokingPacket = invokingPacket[:maxInvoking]
	}
	icmpLen := header.ICMPv6DstUnreachableMinimumSize + len(invokingPacket)
	buf := make([]byte, header.IPv6MinimumSize+icmpLen)
	s6 := tcpipAddrFromNetip(srcIP)
	d6 := tcpipAddrFromNetip(dstIP)

	ipHdr := header.IPv6(buf[:header.IPv6MinimumSize])
	ipHdr.Encode(&header.IPv6Fields{
		PayloadLength:     uint16(icmpLen),
		TransportProtocol: header.ICMPv6ProtocolNumber,
		HopLimit:          64,
		SrcAddr:           s6,
		DstAddr:           d6,
	})

	icmpHdr := header.ICMPv6(buf[header.IPv6MinimumSize:])
	icmpHdr.SetType(header.ICMPv6DstUnreachable)
	icmpHdr.SetCode(code)
	icmpHdr.SetTypeSpecific(0)
	copy(buf[header.IPv6MinimumSize+header.ICMPv6DstUnreachableMinimumSize:], invokingPacket)
	icmpHdr.SetChecksum(0)
	icmpHdr.SetChecksum(header.ICMPv6Checksum(header.ICMPv6ChecksumParams{
		Header: icmpHdr,
		Src:    s6,
		Dst:    d6,
	}))
	return buf, nil
}

// BuildICMPv4DstUnreachable encodes an RFC 792 ICMP Destination Unreachable packet. invokingPacket
// is the offending IPv4 packet; it is cut to fit a 576-byte reply (RFC 1812 4.3.2.3).
func BuildICMPv4DstUnreachable(srcIP, dstIP netip.Addr, code header.ICMPv4Code, invokingPacket []byte) ([]byte, error) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()
	if !srcIP.Is4() || !dstIP.Is4() {
		return nil, errors.New("BuildICMPv4DstUnreachable requires IPv4 addresses")
	}
	const maxInvoking = 576 - header.IPv4MinimumSize - header.ICMPv4MinimumSize
	if len(invokingPacket) > maxInvoking {
		invokingPacket = invokingPacket[:maxInvoking]
	}
	icmpLen := header.ICMPv4MinimumSize + len(invokingPacket)
	totalLen := header.IPv4MinimumSize + icmpLen
	buf := make([]byte, totalLen)

	ipHdr := header.IPv4(buf[:header.IPv4MinimumSize])
	ipHdr.Encode(&header.IPv4Fields{
		TotalLength: uint16(totalLen),
		TTL:         64,
		Protocol:    uint8(header.ICMPv4ProtocolNumber),
		SrcAddr:     tcpipAddrFromNetip(srcIP),
		DstAddr:     tcpipAddrFromNetip(dstIP),
	})
	ipHdr.SetChecksum(^ipHdr.CalculateChecksum())

	icmpHdr := header.ICMPv4(buf[header.IPv4MinimumSize:])
	icmpHdr.SetType(header.ICMPv4DstUnreachable)
	icmpHdr.SetCode(code)
	copy(buf[header.IPv4MinimumSize+header.ICMPv4MinimumSize:], invokingPacket)
	icmpHdr.SetChecksum(0)
	icmpHdr.SetChecksum(^checksum.Checksum(buf[header.IPv4MinimumSize:], 0))
	return buf, nil
}
