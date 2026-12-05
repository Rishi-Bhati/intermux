//go:build windows

package nics

import (
	"sync"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

var (
	modWlanAPI             = windows.NewLazySystemDLL("wlanapi.dll")
	procWlanOpenHandle     = modWlanAPI.NewProc("WlanOpenHandle")
	procWlanCloseHandle    = modWlanAPI.NewProc("WlanCloseHandle")
	procWlanEnumInterfaces = modWlanAPI.NewProc("WlanEnumInterfaces")
	procWlanQueryInterface = modWlanAPI.NewProc("WlanQueryInterface")
	procWlanFreeMemory     = modWlanAPI.NewProc("WlanFreeMemory")
)

const (
	wlanClientVersion         = 2
	wlanIntfOpcodeCurrentConn = 7 // wlan_intf_opcode_current_connection
	ssidCacheTTL              = 1500 * time.Millisecond
)

var ssidCache struct {
	mu   sync.Mutex
	at   time.Time
	data map[string]string
}

// currentSSIDs returns GUID -> SSID for connected Wi-Fi interfaces, cached briefly because the
// flow path asks for adapters often. A missing wlanapi.dll or a stopped WLAN service gives nil.
func currentSSIDs() map[string]string {
	ssidCache.mu.Lock()
	defer ssidCache.mu.Unlock()
	if !ssidCache.at.IsZero() && time.Since(ssidCache.at) < ssidCacheTTL {
		return ssidCache.data
	}
	ssidCache.data = querySSIDs()
	ssidCache.at = time.Now()
	return ssidCache.data
}

func querySSIDs() map[string]string {
	if modWlanAPI.Load() != nil {
		return nil
	}
	for _, p := range []*windows.LazyProc{procWlanOpenHandle, procWlanCloseHandle, procWlanEnumInterfaces, procWlanQueryInterface, procWlanFreeMemory} {
		if p.Find() != nil {
			return nil
		}
	}
	var negotiated uint32
	var client windows.Handle
	if r, _, _ := procWlanOpenHandle.Call(wlanClientVersion, 0, uintptr(unsafe.Pointer(&negotiated)), uintptr(unsafe.Pointer(&client))); r != 0 {
		return nil // ERROR_SERVICE_NOT_ACTIVE when WLAN AutoConfig is stopped
	}
	defer procWlanCloseHandle.Call(uintptr(client), 0)

	var listPtr unsafe.Pointer
	if r, _, _ := procWlanEnumInterfaces.Call(uintptr(client), 0, uintptr(unsafe.Pointer(&listPtr))); r != 0 || listPtr == nil {
		return nil
	}
	defer procWlanFreeMemory.Call(uintptr(listPtr))

	count := *(*uint32)(listPtr)
	if count > wlanMaxInterfaces {
		return nil
	}
	size := wlanIfaceListHeader + int(count)*wlanIfaceInfoSize
	ifaces, err := ParseWlanInterfaceList(unsafe.Slice((*byte)(listPtr), size))
	if err != nil {
		return nil
	}

	out := make(map[string]string)
	for i, w := range ifaces {
		if !w.Connected() {
			continue
		}
		guidPtr := unsafe.Add(listPtr, wlanIfaceListHeader+i*wlanIfaceInfoSize)
		var dataSize uint32
		var dataPtr unsafe.Pointer
		r, _, _ := procWlanQueryInterface.Call(uintptr(client), uintptr(guidPtr), wlanIntfOpcodeCurrentConn, 0,
			uintptr(unsafe.Pointer(&dataSize)), uintptr(unsafe.Pointer(&dataPtr)), 0)
		if r != 0 || dataPtr == nil {
			continue
		}
		if int(dataSize) >= wlanConnMinSize {
			if ssid, perr := ParseWlanConnectionSSID(unsafe.Slice((*byte)(dataPtr), dataSize)); perr == nil && ssid != "" {
				out[w.GUID] = ssid
			}
		}
		procWlanFreeMemory.Call(uintptr(dataPtr))
	}
	return out
}
