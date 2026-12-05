//go:build windows

package journal

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wireguard/windows/tunnel/winipcfg"
)

const (
	fwpErrFilterNotFound         = 0x80320003
	rpcCAuthnWinnt               = 10
	loadLibrarySearchDLLLoadDir  = 0x00000100
	loadLibrarySearchSystem32    = 0x00000800
)

var (
	fwpuclnt                 = syscall.NewLazyDLL("fwpuclnt.dll")
	procFwpmEngineOpen0      = fwpuclnt.NewProc("FwpmEngineOpen0")
	procFwpmEngineClose0     = fwpuclnt.NewProc("FwpmEngineClose0")
	procFwpmFilterDeleteById = fwpuclnt.NewProc("FwpmFilterDeleteById0")

	kernel32            = syscall.NewLazyDLL("kernel32.dll")
	procLoadLibraryExW  = kernel32.NewProc("LoadLibraryExW")
)

var pinnedWintunHashes = map[string]string{
	"amd64": "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce",
	"arm64": "f7ba89005544be9d85231a9e0d5f23b2d15b3311667e2dad0debd344918a3f80",
	"386":   "d694fa46ab4cfebcb2632d094c7aa97278eef2f8052438621766d863ae98a931",
}

type winUndoer struct{}

func newPlatformUndoer() Undoer { return winUndoer{} }

func (winUndoer) DeleteRoute(data map[string]string) error {
	return deleteRouteByData(data)
}

func (winUndoer) DeleteVPNRoute(data map[string]string) error {
	return deleteRouteByData(data)
}

func deleteRouteByData(data map[string]string) error {
	prefixStr := data["prefix"]
	if prefixStr == "" {
		return nil
	}
	prefix, err := netip.ParsePrefix(prefixStr)
	if err != nil {
		return err
	}
	prefix = prefix.Masked()

	var ifIdx uint64
	if s := data["ifindex"]; s != "" {
		ifIdx, _ = strconv.ParseUint(s, 10, 32)
	}
	var luidVal uint64
	if s := data["luid"]; s != "" {
		luidVal, _ = strconv.ParseUint(s, 10, 64)
	}
	var nextHop netip.Addr
	if s := data["nexthop"]; s != "" {
		nextHop, _ = netip.ParseAddr(s)
	}

	family := winipcfg.AddressFamily(windows.AF_INET)
	if prefix.Addr().Is6() {
		family = windows.AF_INET6
	}

	if luidVal != 0 && nextHop.IsValid() {
		err := winipcfg.LUID(luidVal).DeleteRoute(prefix, nextHop)
		if err == nil || errors.Is(err, windows.ERROR_NOT_FOUND) || errors.Is(err, windows.ERROR_FILE_NOT_FOUND) {
			return nil
		}
	}

	routes, err := winipcfg.GetIPForwardTable2(family)
	if err != nil {
		if errors.Is(err, windows.ERROR_NOT_FOUND) {
			return nil
		}
		return err
	}
	var errs []error
	for i := range routes {
		r := &routes[i]
		if r.DestinationPrefix.Prefix().Masked() != prefix {
			continue
		}
		if luidVal != 0 && uint64(r.InterfaceLUID) != luidVal {
			continue
		}
		if luidVal == 0 && ifIdx != 0 && r.InterfaceIndex != uint32(ifIdx) {
			continue
		}
		if nextHop.IsValid() && r.NextHop.Addr() != nextHop {
			continue
		}
		if derr := r.Delete(); derr != nil && !errors.Is(derr, windows.ERROR_NOT_FOUND) {
			errs = append(errs, derr)
		}
	}
	return errors.Join(errs...)
}

func (winUndoer) DeleteWFPFilter(data map[string]string) error {
	s := data["filter_id"]
	if s == "" {
		return nil
	}
	id, err := strconv.ParseUint(s, 10, 64)
	if err != nil || id == 0 {
		return err
	}
	if err := procFwpmEngineOpen0.Find(); err != nil {
		return nil
	}
	var engineHandle uintptr
	r1, _, _ := procFwpmEngineOpen0.Call(
		0,
		uintptr(rpcCAuthnWinnt),
		0,
		0,
		uintptr(unsafe.Pointer(&engineHandle)),
	)
	if r1 != 0 {
		return fmt.Errorf("FwpmEngineOpen0 failed: 0x%x", uint32(r1))
	}
	defer procFwpmEngineClose0.Call(engineHandle)

	r2, _, _ := procFwpmFilterDeleteById.Call(engineHandle, uintptr(id))
	if r2 != 0 && uint32(r2) != fwpErrFilterNotFound {
		return fmt.Errorf("FwpmFilterDeleteById0(%d) failed: 0x%x", id, uint32(r2))
	}
	return nil
}

func (winUndoer) DeleteAdapter(data map[string]string) error {
	name := data["name"]
	if name == "" {
		name = "InterMux"
	}
	exe, err := os.Executable()
	if err != nil {
		return nil
	}
	dllPath := filepath.Join(filepath.Dir(exe), "wintun.dll")
	if _, statErr := os.Stat(dllPath); errors.Is(statErr, os.ErrNotExist) {
		return nil
	}
	if err := verifyPinnedDLLHash(dllPath); err != nil {
		return err
	}
	p16, err := windows.UTF16PtrFromString(dllPath)
	if err != nil {
		return err
	}
	modHandle, _, e1 := procLoadLibraryExW.Call(
		uintptr(unsafe.Pointer(p16)),
		0,
		uintptr(loadLibrarySearchDLLLoadDir|loadLibrarySearchSystem32),
	)
	if modHandle == 0 {
		return fmt.Errorf("LoadLibraryExW(%s): %w", dllPath, e1)
	}
	mod := windows.Handle(modHandle)
	defer windows.FreeLibrary(mod)

	openProc, err := windows.GetProcAddress(mod, "WintunOpenAdapter")
	if err != nil {
		return err
	}
	closeProc, err := windows.GetProcAddress(mod, "WintunCloseAdapter")
	if err != nil {
		return err
	}
	namePtr, err := windows.UTF16PtrFromString(name)
	if err != nil {
		return err
	}
	h, _, openErr := syscall.SyscallN(openProc, uintptr(unsafe.Pointer(namePtr)))
	if h == 0 {
		if openErr == windows.ERROR_FILE_NOT_FOUND || openErr == windows.ERROR_NOT_FOUND || openErr == windows.ERROR_PATH_NOT_FOUND {
			return nil
		}
		return nil
	}
	_, _, _ = syscall.SyscallN(closeProc, h)
	return nil
}

func verifyPinnedDLLHash(dllPath string) error {
	want, ok := pinnedWintunHashes[strings.ToLower(runtime.GOARCH)]
	if !ok {
		return fmt.Errorf("unsupported arch %s for wintun.dll", runtime.GOARCH)
	}
	f, err := os.Open(dllPath)
	if err != nil {
		return err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return err
	}
	got := hex.EncodeToString(h.Sum(nil))
	if !strings.EqualFold(got, want) {
		return fmt.Errorf("wintun.dll hash mismatch: got %s want %s", got, want)
	}
	return nil
}
