//go:build windows

package pidmap

import (
	"encoding/binary"
	"errors"
	"net/netip"
	"sync"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	afINET  = 2
	afINET6 = 23

	tcpTableOwnerPIDConnections = 4
	udpTableOwnerModule         = 2
)

var (
	iphlpapi                = syscall.NewLazyDLL("iphlpapi.dll")
	procGetExtendedTcpTable = iphlpapi.NewProc("GetExtendedTcpTable")
	procGetExtendedUdpTable = iphlpapi.NewProc("GetExtendedUdpTable")
)

type mibTCPRowOwnerPID struct {
	State      uint32
	LocalAddr  [4]byte
	LocalPort  uint32
	RemoteAddr [4]byte
	RemotePort uint32
	OwningPID  uint32
}

type mibTCP6RowOwnerPID struct {
	LocalAddr     [16]byte
	LocalScopeID  uint32
	LocalPort     uint32
	RemoteAddr    [16]byte
	RemoteScopeID uint32
	RemotePort    uint32
	State         uint32
	OwningPID     uint32
}

type mibUDPRowOwnerModule struct {
	LocalAddr        [4]byte
	LocalPort        uint32
	OwningPID        uint32
	_                uint32
	CreateTimestamp  int64
	Flags            uint32
	_                uint32
	OwningModuleInfo [16]uint64
}

type mibUDPTableOwnerModule struct {
	NumEntries uint32
	Table      [1]mibUDPRowOwnerModule
}

type mibUDP6RowOwnerModule struct {
	LocalAddr        [16]byte
	LocalScopeID     uint32
	LocalPort        uint32
	OwningPID        uint32
	_                uint32
	CreateTimestamp  int64
	Flags            uint32
	_                uint32
	OwningModuleInfo [16]uint64
}

type mibUDP6TableOwnerModule struct {
	NumEntries uint32
	Table      [1]mibUDP6RowOwnerModule
}

// Compile-time Windows ABI layout assertions matching udpmib.h on 64-bit Windows.
var (
	_ [160]byte = [unsafe.Sizeof(mibUDPRowOwnerModule{})]byte{}
	_ [16]byte  = [unsafe.Offsetof(mibUDPRowOwnerModule{}.CreateTimestamp)]byte{}
	_ [176]byte = [unsafe.Sizeof(mibUDP6RowOwnerModule{})]byte{}
	_ [32]byte  = [unsafe.Offsetof(mibUDP6RowOwnerModule{}.CreateTimestamp)]byte{}
)

func ntohsPort(raw uint32) uint16 {
	var b [4]byte
	binary.LittleEndian.PutUint32(b[:], raw)
	return binary.BigEndian.Uint16(b[:2])
}

type winTableSource struct {
	bufPool sync.Pool
}

func newWinTableSource() *winTableSource {
	return &winTableSource{
		bufPool: sync.Pool{
			New: func() any {
				b := make([]byte, 64*1024)
				return &b
			},
		},
	}
}

func (w *winTableSource) getTable(proc *syscall.LazyProc, family uint32, tableClass uint32) ([]byte, error) {
	bp := w.bufPool.Get().(*[]byte)
	buf := *bp
	defer func() {
		*bp = buf
		w.bufPool.Put(bp)
	}()

	size := uint32(len(buf))
	for attempt := 0; attempt < 4; attempt++ {
		r1, _, _ := proc.Call(
			uintptr(unsafe.Pointer(&buf[0])),
			uintptr(unsafe.Pointer(&size)),
			0, // bOrder = FALSE
			uintptr(family),
			uintptr(tableClass),
			0,
		)
		if r1 == 0 {
			out := make([]byte, size)
			copy(out, buf[:size])
			return out, nil
		}
		if syscall.Errno(r1) == windows.ERROR_INSUFFICIENT_BUFFER && size > uint32(len(buf)) {
			buf = make([]byte, size)
			continue
		}
		return nil, syscall.Errno(r1)
	}
	return nil, errors.New("IP Helper table buffer overflow")
}

func (w *winTableSource) ReadTCP(isV6 bool) ([]TCPRow, error) {
	if !isV6 {
		raw, err := w.getTable(procGetExtendedTcpTable, afINET, tcpTableOwnerPIDConnections)
		if err != nil || len(raw) < 4 {
			return nil, err
		}
		count := binary.LittleEndian.Uint32(raw[:4])
		rowSize := unsafe.Sizeof(mibTCPRowOwnerPID{})
		if uintptr(len(raw)) < 4+uintptr(count)*rowSize {
			return nil, errors.New("truncated IPv4 TCP table")
		}
		out := make([]TCPRow, 0, count)
		for i := uint32(0); i < count; i++ {
			row := (*mibTCPRowOwnerPID)(unsafe.Pointer(&raw[4+uintptr(i)*rowSize]))
			out = append(out, TCPRow{
				LocalAddr:  netip.AddrFrom4(row.LocalAddr),
				LocalPort:  ntohsPort(row.LocalPort),
				RemoteAddr: netip.AddrFrom4(row.RemoteAddr),
				RemotePort: ntohsPort(row.RemotePort),
				State:      row.State,
				PID:        row.OwningPID,
			})
		}
		return out, nil
	}

	raw, err := w.getTable(procGetExtendedTcpTable, afINET6, tcpTableOwnerPIDConnections)
	if err != nil || len(raw) < 4 {
		return nil, err
	}
	count := binary.LittleEndian.Uint32(raw[:4])
	rowSize := unsafe.Sizeof(mibTCP6RowOwnerPID{})
	if uintptr(len(raw)) < 4+uintptr(count)*rowSize {
		return nil, errors.New("truncated IPv6 TCP table")
	}
	out := make([]TCPRow, 0, count)
	for i := uint32(0); i < count; i++ {
		row := (*mibTCP6RowOwnerPID)(unsafe.Pointer(&raw[4+uintptr(i)*rowSize]))
		out = append(out, TCPRow{
			LocalAddr:  netip.AddrFrom16(row.LocalAddr),
			LocalPort:  ntohsPort(row.LocalPort),
			RemoteAddr: netip.AddrFrom16(row.RemoteAddr),
			RemotePort: ntohsPort(row.RemotePort),
			State:      row.State,
			PID:        row.OwningPID,
		})
	}
	return out, nil
}

func (w *winTableSource) ReadUDP(isV6 bool) ([]UDPRow, error) {
	if !isV6 {
		raw, err := w.getTable(procGetExtendedUdpTable, afINET, udpTableOwnerModule)
		if err != nil || len(raw) < 4 {
			return nil, err
		}
		count := binary.LittleEndian.Uint32(raw[:4])
		tableOffset := unsafe.Offsetof(mibUDPTableOwnerModule{}.Table)
		rowSize := unsafe.Sizeof(mibUDPRowOwnerModule{})
		if uintptr(len(raw)) < tableOffset+uintptr(count)*rowSize {
			return nil, errors.New("truncated IPv4 UDP module table")
		}
		out := make([]UDPRow, 0, count)
		for i := uint32(0); i < count; i++ {
			row := (*mibUDPRowOwnerModule)(unsafe.Pointer(&raw[tableOffset+uintptr(i)*rowSize]))
			out = append(out, UDPRow{
				LocalAddr:       netip.AddrFrom4(row.LocalAddr),
				LocalPort:       ntohsPort(row.LocalPort),
				PID:             row.OwningPID,
				CreateTimestamp: row.CreateTimestamp,
			})
		}
		return out, nil
	}

	raw, err := w.getTable(procGetExtendedUdpTable, afINET6, udpTableOwnerModule)
	if err != nil || len(raw) < 4 {
		return nil, err
	}
	count := binary.LittleEndian.Uint32(raw[:4])
	tableOffset := unsafe.Offsetof(mibUDP6TableOwnerModule{}.Table)
	rowSize := unsafe.Sizeof(mibUDP6RowOwnerModule{})
	if uintptr(len(raw)) < tableOffset+uintptr(count)*rowSize {
		return nil, errors.New("truncated IPv6 UDP module table")
	}
	out := make([]UDPRow, 0, count)
	for i := uint32(0); i < count; i++ {
		row := (*mibUDP6RowOwnerModule)(unsafe.Pointer(&raw[tableOffset+uintptr(i)*rowSize]))
		out = append(out, UDPRow{
			LocalAddr:       netip.AddrFrom16(row.LocalAddr),
			LocalPort:       ntohsPort(row.LocalPort),
			PID:             row.OwningPID,
			CreateTimestamp: row.CreateTimestamp,
		})
	}
	return out, nil
}

// SystemLookup implements Windows IP Helper socket attribution and process SID inspection.
type SystemLookup struct {
	procCache *ProcCache
	table     *TableLookup
}

// NewSystemLookup initializes a Windows SystemLookup.
func NewSystemLookup() *SystemLookup {
	s := &SystemLookup{
		procCache: NewProcCache(),
	}
	s.table = NewTableLookup(newWinTableSource(), s, WaitConfig{})
	return s
}

// LookupTCP maps an arriving TUN TCP 4-tuple to (pid, exe, userSID, ok).
func (s *SystemLookup) LookupTCP(srcIP netip.Addr, srcPort uint16, dstIP netip.Addr, dstPort uint16) (uint32, string, string, bool) {
	return s.table.LookupTCP(srcIP, srcPort, dstIP, dstPort)
}

// LookupUDP maps an arriving TUN UDP endpoint to (pid, exe, userSID, ok), matching 0.0.0.0/:: wildcards.
func (s *SystemLookup) LookupUDP(srcIP netip.Addr, srcPort uint16) (uint32, string, string, bool) {
	return s.table.LookupUDP(srcIP, srcPort)
}

// InspectPID reads executable path, process creation time, and token user SID for pid,
// caching by (pid, creationTime) to prevent PID reuse bugs.
func (s *SystemLookup) InspectPID(pid uint32) (ProcInfo, bool) {
	info := ProcInfo{PID: pid}
	if IsSystemPID(pid) {
		return info, false
	}
	h, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
	if err != nil {
		return info, false
	}
	defer windows.CloseHandle(h)

	var creation, exit, kernel, user windows.Filetime
	if err := windows.GetProcessTimes(h, &creation, &exit, &kernel, &user); err == nil {
		info.StartTime = (uint64(creation.HighDateTime) << 32) | uint64(creation.LowDateTime)
	}
	if cached, ok := s.procCache.Get(pid, info.StartTime); ok {
		return cached, true
	}

	buf := make([]uint16, 1024)
	size := uint32(len(buf))
	if err := windows.QueryFullProcessImageName(h, 0, &buf[0], &size); err == nil {
		info.Exe = NormalizeExe(windows.UTF16ToString(buf[:size]))
	}

	var tok windows.Token
	if err := windows.OpenProcessToken(h, windows.TOKEN_QUERY, &tok); err == nil {
		defer tok.Close()
		if tu, err := tok.GetTokenUser(); err == nil && tu != nil && tu.User.Sid != nil {
			info.UserSID = tu.User.Sid.String()
		}
	}
	s.procCache.Put(info)
	return info, true
}

// SnapshotProcs captures all running Windows processes with their PPIDs, exes, and user SIDs.
func (s *SystemLookup) SnapshotProcs() []ProcInfo {
	snap, err := windows.CreateToolhelp32Snapshot(windows.TH32CS_SNAPPROCESS, 0)
	if err != nil {
		return nil
	}
	defer windows.CloseHandle(snap)

	var pe windows.ProcessEntry32
	pe.Size = uint32(unsafe.Sizeof(pe))
	if err := windows.Process32First(snap, &pe); err != nil {
		return nil
	}
	out := make([]ProcInfo, 0, 256)
	for {
		if !IsSystemPID(pe.ProcessID) {
			p := ProcInfo{
				PID:  pe.ProcessID,
				PPID: pe.ParentProcessID,
			}
			if details, ok := s.InspectPID(pe.ProcessID); ok {
				p.Exe = details.Exe
				p.UserSID = details.UserSID
				p.StartTime = details.StartTime
			}
			out = append(out, p)
		}
		if err := windows.Process32Next(snap, &pe); err != nil {
			break
		}
	}
	return out
}

// LivePIDs returns the subset of pids that currently exist.
func (s *SystemLookup) LivePIDs(pids []uint32) []uint32 {
	live := make([]uint32, 0, len(pids))
	for _, pid := range pids {
		if IsSystemPID(pid) {
			continue
		}
		h, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
		if err != nil {
			continue
		}
		var code uint32
		err = windows.GetExitCodeProcess(h, &code)
		windows.CloseHandle(h)
		if err == nil && code == 259 { // STILL_ACTIVE
			live = append(live, pid)
		}
	}
	return live
}

// TerminatePIDs stops processes belonging strictly to expectedSID.
func (s *SystemLookup) TerminatePIDs(pids []uint32, expectedSID string, force bool) ([]uint32, []uint32) {
	var stopped, still []uint32
	for _, pid := range pids {
		info, ok := s.InspectPID(pid)
		if !ok {
			continue
		}
		if expectedSID != "" && info.UserSID != expectedSID {
			still = append(still, pid)
			continue
		}
		h, err := windows.OpenProcess(windows.PROCESS_TERMINATE|windows.PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
		if err != nil {
			still = append(still, pid)
			continue
		}
		err = windows.TerminateProcess(h, 1)
		windows.CloseHandle(h)
		if err == nil {
			stopped = append(stopped, pid)
		} else {
			still = append(still, pid)
		}
	}
	return stopped, still
}
