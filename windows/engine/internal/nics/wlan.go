package nics

import (
	"encoding/binary"
	"errors"
	"fmt"
	"strings"
	"unicode/utf16"
)

// Native Wifi structure layouts (wlanapi.h). All fields are little-endian; the layouts are the
// same on 386, amd64 and arm64 because every member is 4-byte aligned.
const (
	wlanIfaceListHeader   = 8                   // dwNumberOfItems, dwIndex
	wlanIfaceInfoSize     = 16 + 256*2 + 4      // GUID, WCHAR[256] description, state
	wlanConnSSIDLenOffset = 4 + 4 + 256*2       // isState, wlanConnectionMode, strProfileName
	wlanConnSSIDOffset    = wlanConnSSIDLenOffset + 4
	wlanConnMinSize       = wlanConnSSIDOffset + 32
	wlanStateConnected    = 1 // wlan_interface_state_connected
	wlanMaxInterfaces     = 64
)

// WlanInterface is one entry of a WLAN_INTERFACE_INFO_LIST.
type WlanInterface struct {
	GUID        string // "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}", upper case, as GetAdaptersAddresses names it
	Description string
	State       uint32
}

// Connected reports whether the interface is associated with a network.
func (w WlanInterface) Connected() bool { return w.State == wlanStateConnected }

// FormatGUID renders a 16-byte Windows GUID (Data1..3 little-endian) in registry form.
func FormatGUID(b []byte) string {
	if len(b) < 16 {
		return ""
	}
	return fmt.Sprintf("{%08X-%04X-%04X-%02X%02X-%02X%02X%02X%02X%02X%02X}",
		binary.LittleEndian.Uint32(b[0:4]),
		binary.LittleEndian.Uint16(b[4:6]),
		binary.LittleEndian.Uint16(b[6:8]),
		b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15])
}

// ParseWlanInterfaceList decodes a WLAN_INTERFACE_INFO_LIST buffer.
func ParseWlanInterfaceList(buf []byte) ([]WlanInterface, error) {
	if len(buf) < wlanIfaceListHeader {
		return nil, errors.New("wlan interface list: short header")
	}
	n := binary.LittleEndian.Uint32(buf[0:4])
	if n > wlanMaxInterfaces {
		return nil, fmt.Errorf("wlan interface list: implausible count %d", n)
	}
	need := wlanIfaceListHeader + int(n)*wlanIfaceInfoSize
	if len(buf) < need {
		return nil, fmt.Errorf("wlan interface list: %d bytes, need %d", len(buf), need)
	}
	out := make([]WlanInterface, 0, n)
	for i := 0; i < int(n); i++ {
		off := wlanIfaceListHeader + i*wlanIfaceInfoSize
		rec := buf[off : off+wlanIfaceInfoSize]
		out = append(out, WlanInterface{
			GUID:        FormatGUID(rec[0:16]),
			Description: utf16zString(rec[16 : 16+512]),
			State:       binary.LittleEndian.Uint32(rec[16+512:]),
		})
	}
	return out, nil
}

// ParseWlanConnectionSSID returns the SSID from a WLAN_CONNECTION_ATTRIBUTES buffer, or "" when
// the interface is not connected or the SSID is empty.
func ParseWlanConnectionSSID(buf []byte) (string, error) {
	if len(buf) < wlanConnMinSize {
		return "", fmt.Errorf("wlan connection attributes: %d bytes, need %d", len(buf), wlanConnMinSize)
	}
	if binary.LittleEndian.Uint32(buf[0:4]) != wlanStateConnected {
		return "", nil
	}
	n := binary.LittleEndian.Uint32(buf[wlanConnSSIDLenOffset:])
	if n > 32 {
		return "", fmt.Errorf("wlan connection attributes: SSID length %d", n)
	}
	return SanitizeSSID(buf[wlanConnSSIDOffset : wlanConnSSIDOffset+int(n)]), nil
}

// SanitizeSSID turns raw SSID bytes into display text: invalid UTF-8 and control characters
// become U+FFFD so the value is safe for JSON and the UI.
func SanitizeSSID(raw []byte) string {
	s := strings.ToValidUTF8(string(raw), "�")
	return strings.Map(func(r rune) rune {
		if r < 0x20 || r == 0x7f {
			return '�'
		}
		return r
	}, s)
}

func utf16zString(b []byte) string {
	u := make([]uint16, 0, len(b)/2)
	for i := 0; i+1 < len(b); i += 2 {
		c := binary.LittleEndian.Uint16(b[i:])
		if c == 0 {
			break
		}
		u = append(u, c)
	}
	return string(utf16.Decode(u))
}

// ApplySSIDs sets NICInfo.SSID for Wi-Fi adapters from a GUID -> SSID map (case-insensitive GUIDs).
func ApplySSIDs(list []NICInfo, byGUID map[string]string) {
	if len(byGUID) == 0 {
		return
	}
	norm := make(map[string]string, len(byGUID))
	for g, s := range byGUID {
		norm[strings.ToUpper(strings.TrimSpace(g))] = s
	}
	for i := range list {
		if s, ok := norm[strings.ToUpper(strings.TrimSpace(list[i].GUID))]; ok && s != "" {
			v := s
			list[i].SSID = &v
		}
	}
}
