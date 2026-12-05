//go:build windows && (amd64 || arm64)

package tun

import (
	"fmt"
	"runtime"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
)

const (
	wfpActionFlagTerminating = 0x00001000
	wfpActionPermit          = 0x00000002 | wfpActionFlagTerminating

	wfpMatchEqual = 0

	wfpTypeUint8  = 1
	wfpTypeUint16 = 2
	wfpTypeUint64 = 4

	wfpFilterFlagClearActionRight = 0x00000008

	wfpAuthnWinnt        = 10
	wfpErrAlreadyExists  = 0x80320009
	wfpErrFilterNotFound = 0x80320003
)

var (
	fwpuclnt                 = syscall.NewLazyDLL("fwpuclnt.dll")
	procFwpmEngineOpen0      = fwpuclnt.NewProc("FwpmEngineOpen0")
	procFwpmEngineClose0     = fwpuclnt.NewProc("FwpmEngineClose0")
	procFwpmProviderAdd0     = fwpuclnt.NewProc("FwpmProviderAdd0")
	procFwpmSubLayerAdd0     = fwpuclnt.NewProc("FwpmSubLayerAdd0")
	procFwpmFilterAdd0       = fwpuclnt.NewProc("FwpmFilterAdd0")
	procFwpmFilterDeleteById = fwpuclnt.NewProc("FwpmFilterDeleteById0")
	procFwpmTxnBegin0        = fwpuclnt.NewProc("FwpmTransactionBegin0")
	procFwpmTxnCommit0       = fwpuclnt.NewProc("FwpmTransactionCommit0")
	procFwpmTxnAbort0        = fwpuclnt.NewProc("FwpmTransactionAbort0")
)

// InterMux WFP provider and sublayer GUIDs.
var (
	intermuxWFPProviderKey = windows.GUID{
		Data1: 0x6a9d4e21,
		Data2: 0x7b3c,
		Data3: 0x4f91,
		Data4: [8]byte{0x9c, 0x11, 0x52, 0x49, 0x4d, 0x58, 0x00, 0x01},
	}
	intermuxWFPSublayerKey = windows.GUID{
		Data1: 0x6a9d4e21,
		Data2: 0x7b3c,
		Data3: 0x4f91,
		Data4: [8]byte{0x9c, 0x11, 0x52, 0x49, 0x4d, 0x58, 0x00, 0x02},
	}

	// Standard Windows WFP layer and condition GUIDs from fwpmu.h.
	layerInboundICMPErrorV4 = windows.GUID{
		Data1: 0x61499990, Data2: 0x3cb6, Data3: 0x4e84,
		Data4: [8]byte{0xb9, 0x50, 0x53, 0xb9, 0x4b, 0x69, 0x64, 0xf3},
	}
	layerInboundICMPErrorV6 = windows.GUID{
		Data1: 0x65f9bdff, Data2: 0x3b2d, Data3: 0x4e5d,
		Data4: [8]byte{0xb8, 0xc6, 0xc7, 0x20, 0x65, 0x1f, 0xe8, 0x98},
	}
	condIPLocalInterface = windows.GUID{
		Data1: 0x4cd62a49, Data2: 0x59c3, Data3: 0x4969,
		Data4: [8]byte{0xb7, 0xf3, 0xbd, 0xa5, 0xd3, 0x28, 0x90, 0xa4},
	}
	condICMPType = windows.GUID{
		Data1: 0x0c1ba1af, Data2: 0x5765, Data3: 0x453f,
		Data4: [8]byte{0xaf, 0x22, 0xa8, 0xf7, 0x91, 0xac, 0x77, 0x5b},
	}
)

type wfpDisplayData0 struct {
	name        *uint16
	description *uint16
}

type wfpByteBlob struct {
	size uint32
	_    uint32
	data *byte
}

type wfpValue0 struct {
	typ   uint32
	_     uint32
	value uintptr
}

type wfpCondition0 struct {
	fieldKey  windows.GUID
	matchType uint32
	_         uint32
	value     wfpValue0
}

type wfpAction0 struct {
	typ        uint32
	filterType windows.GUID
}

type wfpProvider0 struct {
	providerKey  windows.GUID
	displayData  wfpDisplayData0
	flags        uint32
	_            uint32
	providerData wfpByteBlob
	serviceName  *uint16
}

type wfpSublayer0 struct {
	subLayerKey  windows.GUID
	displayData  wfpDisplayData0
	flags        uint32
	_            uint32
	providerKey  *windows.GUID
	providerData wfpByteBlob
	weight       uint16
	_            [6]byte
}

type wfpFilter0 struct {
	filterKey           windows.GUID
	displayData         wfpDisplayData0
	flags               uint32
	_                   uint32
	providerKey         *windows.GUID
	providerData        wfpByteBlob
	layerKey            windows.GUID
	subLayerKey         windows.GUID
	weight              wfpValue0
	numFilterConditions uint32
	_                   uint32
	filterCondition     *wfpCondition0
	action              wfpAction0
	_                   [4]byte
	providerContextKey  windows.GUID
	reserved            *windows.GUID
	filterID            uint64
	effectiveWeight     wfpValue0
}

// Compile-time Windows 64-bit ABI layout assertions matching fwpmtypes.h.
var (
	_ [64]byte  = [unsafe.Sizeof(wfpProvider0{})]byte{}
	_ [72]byte  = [unsafe.Sizeof(wfpSublayer0{})]byte{}
	_ [200]byte = [unsafe.Sizeof(wfpFilter0{})]byte{}
	_ [40]byte  = [unsafe.Sizeof(wfpCondition0{})]byte{}
	_ [152]byte = [unsafe.Offsetof(wfpFilter0{}.providerContextKey)]byte{}
	_ [176]byte = [unsafe.Offsetof(wfpFilter0{}.filterID)]byte{}
)

type wfpHandle struct {
	filterIDs  []uint64
	journalIDs []string
}

func addWintunICMPFilters(luid uint64, j *journal.Journal) (*wfpHandle, error) {
	if err := procFwpmEngineOpen0.Find(); err != nil {
		return nil, err
	}
	var eng uintptr
	if r1, _, _ := procFwpmEngineOpen0.Call(0, uintptr(wfpAuthnWinnt), 0, 0, uintptr(unsafe.Pointer(&eng))); r1 != 0 {
		return nil, fmt.Errorf("FwpmEngineOpen0 failed: 0x%x", uint32(r1))
	}
	defer procFwpmEngineClose0.Call(eng)

	if r1, _, _ := procFwpmTxnBegin0.Call(eng, 0); r1 != 0 {
		return nil, fmt.Errorf("FwpmTransactionBegin0 failed: 0x%x", uint32(r1))
	}
	committed := false
	defer func() {
		if !committed {
			procFwpmTxnAbort0.Call(eng)
		}
	}()

	provName, _ := windows.UTF16PtrFromString("InterMux")
	provDesc, _ := windows.UTF16PtrFromString("InterMux Network Binding Engine")
	prov := wfpProvider0{
		providerKey: intermuxWFPProviderKey,
		displayData: wfpDisplayData0{name: provName, description: provDesc},
	}
	if r1, _, _ := procFwpmProviderAdd0.Call(eng, uintptr(unsafe.Pointer(&prov)), 0); r1 != 0 && uint32(r1) != wfpErrAlreadyExists {
		runtime.KeepAlive(provName)
		runtime.KeepAlive(provDesc)
		return nil, fmt.Errorf("FwpmProviderAdd0 failed: 0x%x", uint32(r1))
	}
	runtime.KeepAlive(provName)
	runtime.KeepAlive(provDesc)

	subName, _ := windows.UTF16PtrFromString("InterMux ICMP Error Permit")
	sub := wfpSublayer0{
		subLayerKey: intermuxWFPSublayerKey,
		displayData: wfpDisplayData0{name: subName, description: subName},
		providerKey: &intermuxWFPProviderKey,
		weight:      0x8000,
	}
	if r1, _, _ := procFwpmSubLayerAdd0.Call(eng, uintptr(unsafe.Pointer(&sub)), 0); r1 != 0 && uint32(r1) != wfpErrAlreadyExists {
		runtime.KeepAlive(subName)
		return nil, fmt.Errorf("FwpmSubLayerAdd0 failed: 0x%x", uint32(r1))
	}
	runtime.KeepAlive(subName)

	luidVal := luid
	handle := &wfpHandle{}

	addPermit := func(name string, layer windows.GUID, icmpTypes []uint16) error {
		conds := make([]wfpCondition0, 0, 1+len(icmpTypes))
		conds = append(conds,
			wfpCondition0{
				fieldKey:  condIPLocalInterface,
				matchType: wfpMatchEqual,
				value:     wfpValue0{typ: wfpTypeUint64, value: uintptr(unsafe.Pointer(&luidVal))},
			},
		)
		for _, typ := range icmpTypes {
			conds = append(conds, wfpCondition0{
				fieldKey:  condICMPType,
				matchType: wfpMatchEqual,
				value:     wfpValue0{typ: wfpTypeUint16, value: uintptr(typ)},
			})
		}
		nm, _ := windows.UTF16PtrFromString(name)
		filter := wfpFilter0{
			displayData:         wfpDisplayData0{name: nm, description: nm},
			flags:               wfpFilterFlagClearActionRight,
			providerKey:         &intermuxWFPProviderKey,
			layerKey:            layer,
			subLayerKey:         intermuxWFPSublayerKey,
			weight:              wfpValue0{typ: wfpTypeUint8, value: 15},
			numFilterConditions: uint32(len(conds)),
			filterCondition:     &conds[0],
			action:              wfpAction0{typ: wfpActionPermit},
		}
		var fid uint64
		r1, _, _ := procFwpmFilterAdd0.Call(eng, uintptr(unsafe.Pointer(&filter)), 0, uintptr(unsafe.Pointer(&fid)))
		runtime.KeepAlive(luidVal)
		runtime.KeepAlive(conds)
		runtime.KeepAlive(nm)
		runtime.KeepAlive(&filter)
		if r1 != 0 {
			return fmt.Errorf("FwpmFilterAdd0(%s) failed: 0x%x", name, uint32(r1))
		}
		jid := fmt.Sprintf("wfp-%d", fid)
		if j != nil {
			if jerr := j.Record(journal.Entry{
				ID:   jid,
				Kind: journal.KindWFP,
				Data: map[string]string{"filter_id": fmt.Sprintf("%d", fid)},
			}); jerr != nil {
				return jerr
			}
		}
		handle.filterIDs = append(handle.filterIDs, fid)
		handle.journalIDs = append(handle.journalIDs, jid)
		return nil
	}

	if err := addPermit("InterMux permit inbound ICMPv4 errors", layerInboundICMPErrorV4, []uint16{3, 11}); err != nil {
		if j != nil {
			for _, jid := range handle.journalIDs {
				_ = j.Done(jid)
			}
		}
		return nil, err
	}
	if err := addPermit("InterMux permit inbound ICMPv6 errors", layerInboundICMPErrorV6, []uint16{1, 2, 3}); err != nil {
		if j != nil {
			for _, jid := range handle.journalIDs {
				_ = j.Done(jid)
			}
		}
		return nil, err
	}

	if r1, _, _ := procFwpmTxnCommit0.Call(eng); r1 != 0 {
		if j != nil {
			for _, jid := range handle.journalIDs {
				_ = j.Done(jid)
			}
		}
		return nil, fmt.Errorf("FwpmTransactionCommit0 failed: 0x%x", uint32(r1))
	}
	committed = true
	return handle, nil
}

func (h *wfpHandle) Close(j *journal.Journal) {
	if h == nil || len(h.filterIDs) == 0 {
		return
	}
	var eng uintptr
	if procFwpmEngineOpen0.Find() == nil {
		if r1, _, _ := procFwpmEngineOpen0.Call(0, uintptr(wfpAuthnWinnt), 0, 0, uintptr(unsafe.Pointer(&eng))); r1 == 0 {
			defer procFwpmEngineClose0.Call(eng)
		} else {
			eng = 0
		}
	}
	for i, fid := range h.filterIDs {
		if eng != 0 {
			r1, _, _ := procFwpmFilterDeleteById.Call(eng, uintptr(fid))
			if r1 != 0 && uint32(r1) != wfpErrFilterNotFound {
				continue
			}
		}
		if j != nil && i < len(h.journalIDs) {
			_ = j.Done(h.journalIDs[i])
		}
	}
}
