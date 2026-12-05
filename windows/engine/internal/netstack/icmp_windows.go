//go:build windows

package netstack

import (
	"encoding/binary"
	"net/netip"
	"runtime"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

var (
	iphlpapi            = syscall.NewLazyDLL("iphlpapi.dll")
	procIcmpCreateFile  = iphlpapi.NewProc("IcmpCreateFile")
	procIcmp6CreateFile = iphlpapi.NewProc("Icmp6CreateFile")
	procIcmpCloseHandle = iphlpapi.NewProc("IcmpCloseHandle")
	procIcmpSendEcho2Ex = iphlpapi.NewProc("IcmpSendEcho2Ex")
	procIcmp6SendEcho2  = iphlpapi.NewProc("Icmp6SendEcho2")
)

type ipOptionInformation struct {
	TTL         uint8
	TOS         uint8
	Flags       uint8
	OptionsSize uint8
	_           [4]byte
	OptionsData *byte
}

type icmpEchoReply struct {
	Address       uint32
	Status        uint32
	RoundTripTime uint32
	DataSize      uint16
	Reserved      uint16
	Data          uintptr
	Options       ipOptionInformation
}

type sockaddrIn6 struct {
	Family   uint16
	Port     uint16
	FlowInfo uint32
	Addr     [16]byte
	ScopeID  uint32
}

// icmpv6EchoReply mirrors ICMPV6_ECHO_REPLY_LH on 64-bit Windows:
// packed IPV6_ADDRESS_EX (26 bytes) followed by 2-byte alignment padding,
// then Status (offset 28) and RoundTripTime (offset 32).
type icmpv6EchoReply struct {
	Address       [26]byte
	_             [2]byte
	Status        uint32
	RoundTripTime uint32
}

// Compile-time Windows 64-bit ABI assertions for iphlpapi ICMP structures.
var (
	_ [16]byte = [unsafe.Sizeof(ipOptionInformation{})]byte{}
	_ [40]byte = [unsafe.Sizeof(icmpEchoReply{})]byte{}
	_ [28]byte = [unsafe.Sizeof(sockaddrIn6{})]byte{}
	_ [36]byte = [unsafe.Sizeof(icmpv6EchoReply{})]byte{}
	_ [28]byte = [unsafe.Offsetof(icmpv6EchoReply{}.Status)]byte{}
)

func sendICMPEchoV4(srcIP, dstIP netip.Addr, ttl uint8, timeoutMs uint32, payload []byte) (uint8, []byte, bool) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()
	if !srcIP.Is4() || !dstIP.Is4() {
		return 0, nil, false
	}
	if err := procIcmpCreateFile.Find(); err != nil {
		return 0, nil, false
	}
	h, _, _ := procIcmpCreateFile.Call()
	if h == 0 || h == uintptr(windows.InvalidHandle) {
		return 0, nil, false
	}
	defer procIcmpCloseHandle.Call(h)

	s4 := srcIP.As4()
	d4 := dstIP.As4()
	srcU32 := binary.LittleEndian.Uint32(s4[:])
	dstU32 := binary.LittleEndian.Uint32(d4[:])

	if ttl == 0 {
		ttl = 64
	}
	opts := ipOptionInformation{TTL: ttl}

	var reqPtr uintptr
	if len(payload) > 0 {
		reqPtr = uintptr(unsafe.Pointer(&payload[0]))
	}
	replySize := int(unsafe.Sizeof(icmpEchoReply{})) + len(payload) + 32
	if replySize < 64 {
		replySize = 64
	}
	replyBuf := make([]byte, replySize)

	cnt, _, _ := procIcmpSendEcho2Ex.Call(
		h,
		0,
		0,
		0,
		uintptr(srcU32),
		uintptr(dstU32),
		reqPtr,
		uintptr(len(payload)),
		uintptr(unsafe.Pointer(&opts)),
		uintptr(unsafe.Pointer(&replyBuf[0])),
		uintptr(len(replyBuf)),
		uintptr(timeoutMs),
	)
	runtime.KeepAlive(payload)
	runtime.KeepAlive(&opts)
	runtime.KeepAlive(replyBuf)
	if cnt == 0 {
		return 0, nil, false
	}
	rep := (*icmpEchoReply)(unsafe.Pointer(&replyBuf[0]))
	if rep.Status != 0 {
		return 0, nil, false
	}
	hdrSz := int(unsafe.Sizeof(icmpEchoReply{}))
	dataLen := int(rep.DataSize)
	base := uintptr(unsafe.Pointer(&replyBuf[0]))
	var outPayload []byte
	if dataLen > 0 {
		if rep.Data >= base && rep.Data+uintptr(dataLen) <= base+uintptr(len(replyBuf)) {
			off := int(rep.Data - base)
			outPayload = append([]byte(nil), replyBuf[off:off+dataLen]...)
		} else if hdrSz+dataLen <= len(replyBuf) {
			outPayload = append([]byte(nil), replyBuf[hdrSz:hdrSz+dataLen]...)
		} else if len(payload) > 0 {
			outPayload = append([]byte(nil), payload...)
		}
	}
	rTTL := rep.Options.TTL
	if rTTL == 0 {
		rTTL = 64
	}
	return rTTL, outPayload, true
}

func sendICMPEchoV6(srcIP, dstIP netip.Addr, hopLimit uint8, timeoutMs uint32, payload []byte) ([]byte, bool) {
	srcIP = srcIP.Unmap()
	dstIP = dstIP.Unmap()
	if !srcIP.Is6() || !dstIP.Is6() {
		return nil, false
	}
	if err := procIcmp6CreateFile.Find(); err != nil {
		return nil, false
	}
	h, _, _ := procIcmp6CreateFile.Call()
	if h == 0 || h == uintptr(windows.InvalidHandle) {
		return nil, false
	}
	defer procIcmpCloseHandle.Call(h)

	srcSA := sockaddrIn6{Family: windows.AF_INET6, Addr: srcIP.As16()}
	dstSA := sockaddrIn6{Family: windows.AF_INET6, Addr: dstIP.As16()}
	if hopLimit == 0 {
		hopLimit = 64
	}
	opts := ipOptionInformation{TTL: hopLimit}

	var reqPtr uintptr
	if len(payload) > 0 {
		reqPtr = uintptr(unsafe.Pointer(&payload[0]))
	}
	hdrSz := int(unsafe.Sizeof(icmpv6EchoReply{}))
	replySize := hdrSz + len(payload) + 64
	replyBuf := make([]byte, replySize)

	cnt, _, _ := procIcmp6SendEcho2.Call(
		h,
		0,
		0,
		0,
		uintptr(unsafe.Pointer(&srcSA)),
		uintptr(unsafe.Pointer(&dstSA)),
		reqPtr,
		uintptr(len(payload)),
		uintptr(unsafe.Pointer(&opts)),
		uintptr(unsafe.Pointer(&replyBuf[0])),
		uintptr(len(replyBuf)),
		uintptr(timeoutMs),
	)
	runtime.KeepAlive(payload)
	runtime.KeepAlive(&srcSA)
	runtime.KeepAlive(&dstSA)
	runtime.KeepAlive(&opts)
	runtime.KeepAlive(replyBuf)
	if cnt == 0 {
		return nil, false
	}
	rep := (*icmpv6EchoReply)(unsafe.Pointer(&replyBuf[0]))
	if rep.Status != 0 {
		return nil, false
	}
	outPayload := append([]byte(nil), payload...)
	if hdrSz+len(payload) <= len(replyBuf) {
		copy(outPayload, replyBuf[hdrSz:hdrSz+len(payload)])
	}
	return outPayload, true
}
