package nics

import (
	"encoding/binary"
	"testing"
	"unicode/utf16"
)

func guidBytes() []byte {
	// {3F2504E0-4F89-11D3-9A0C-0305E82C3301}
	b := make([]byte, 16)
	binary.LittleEndian.PutUint32(b[0:], 0x3F2504E0)
	binary.LittleEndian.PutUint16(b[4:], 0x4F89)
	binary.LittleEndian.PutUint16(b[6:], 0x11D3)
	copy(b[8:], []byte{0x9A, 0x0C, 0x03, 0x05, 0xE8, 0x2C, 0x33, 0x01})
	return b
}

func ifaceListFixture(states ...uint32) []byte {
	buf := make([]byte, wlanIfaceListHeader+len(states)*wlanIfaceInfoSize)
	binary.LittleEndian.PutUint32(buf[0:], uint32(len(states)))
	for i, st := range states {
		off := wlanIfaceListHeader + i*wlanIfaceInfoSize
		g := guidBytes()
		g[15] = byte(i + 1)
		copy(buf[off:], g)
		for j, c := range utf16.Encode([]rune("Intel Wi-Fi 6")) {
			binary.LittleEndian.PutUint16(buf[off+16+2*j:], c)
		}
		binary.LittleEndian.PutUint32(buf[off+16+512:], st)
	}
	return buf
}

func TestFormatGUID(t *testing.T) {
	if got := FormatGUID(guidBytes()); got != "{3F2504E0-4F89-11D3-9A0C-0305E82C3301}" {
		t.Fatalf("got %s", got)
	}
	if FormatGUID([]byte{1, 2}) != "" {
		t.Fatal("short GUID should be empty")
	}
}

func TestParseWlanInterfaceList(t *testing.T) {
	list, err := ParseWlanInterfaceList(ifaceListFixture(1, 0))
	if err != nil {
		t.Fatal(err)
	}
	if len(list) != 2 {
		t.Fatalf("want 2, got %d", len(list))
	}
	if list[0].GUID != "{3F2504E0-4F89-11D3-9A0C-0305E82C3301}" || !list[0].Connected() {
		t.Fatalf("first: %+v", list[0])
	}
	if list[1].GUID != "{3F2504E0-4F89-11D3-9A0C-0305E82C3302}" || list[1].Connected() {
		t.Fatalf("second: %+v", list[1])
	}
	if list[0].Description != "Intel Wi-Fi 6" {
		t.Fatalf("description %q", list[0].Description)
	}
	// Truncated and absurd buffers are errors, not panics.
	if _, err := ParseWlanInterfaceList(ifaceListFixture(1)[:100]); err == nil {
		t.Fatal("truncated list accepted")
	}
	bad := make([]byte, 8)
	binary.LittleEndian.PutUint32(bad, 1000)
	if _, err := ParseWlanInterfaceList(bad); err == nil {
		t.Fatal("implausible count accepted")
	}
	if _, err := ParseWlanInterfaceList(nil); err == nil {
		t.Fatal("empty buffer accepted")
	}
}

func connFixture(state uint32, ssid []byte) []byte {
	buf := make([]byte, wlanConnMinSize+40) // trailing association/security fields
	binary.LittleEndian.PutUint32(buf[0:], state)
	binary.LittleEndian.PutUint32(buf[4:], 0)
	binary.LittleEndian.PutUint32(buf[wlanConnSSIDLenOffset:], uint32(len(ssid)))
	copy(buf[wlanConnSSIDOffset:], ssid)
	return buf
}

func TestParseWlanConnectionSSID(t *testing.T) {
	if s, err := ParseWlanConnectionSSID(connFixture(1, []byte("mist"))); err != nil || s != "mist" {
		t.Fatalf("got %q %v", s, err)
	}
	if s, _ := ParseWlanConnectionSSID(connFixture(0, []byte("mist"))); s != "" {
		t.Fatalf("disconnected interface returned %q", s)
	}
	if s, _ := ParseWlanConnectionSSID(connFixture(1, []byte{0xff, 'a', 0x01})); s != "�a�" {
		t.Fatalf("sanitize: %q", s)
	}
	b := connFixture(1, nil)
	binary.LittleEndian.PutUint32(b[wlanConnSSIDLenOffset:], 33)
	if _, err := ParseWlanConnectionSSID(b); err == nil {
		t.Fatal("SSID length 33 accepted")
	}
	if _, err := ParseWlanConnectionSSID(make([]byte, 10)); err == nil {
		t.Fatal("short buffer accepted")
	}
	max := []byte("0123456789abcdef0123456789abcdef")
	if s, _ := ParseWlanConnectionSSID(connFixture(1, max)); s != string(max) {
		t.Fatalf("32-byte SSID: %q", s)
	}
}

func TestApplySSIDs(t *testing.T) {
	list := []NICInfo{
		{Name: "Wi-Fi", GUID: "{3f2504e0-4f89-11d3-9a0c-0305e82c3301}"},
		{Name: "Ethernet", GUID: "{00000000-0000-0000-0000-000000000001}"},
	}
	ApplySSIDs(list, map[string]string{"{3F2504E0-4F89-11D3-9A0C-0305E82C3301}": "mist"})
	if list[0].SSIDString() != "mist" || list[1].SSID != nil {
		t.Fatalf("got %+v", list)
	}
}
