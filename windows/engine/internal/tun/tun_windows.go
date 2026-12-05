//go:build windows

package tun

import (
	"crypto/md5"
	"errors"
	"fmt"
	"io"
	"log"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
	"golang.zx2c4.com/wireguard/windows/tunnel/winipcfg"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
)

const (
	loadLibrarySearchDLLLoadDir  = 0x00000100
	loadLibrarySearchSystem32    = 0x00000800
	wtdUINone                    = 2
	wtdRevokeNone                = 0
	wtdChoiceFile                = 1
	wtdStateActionVerify         = 1
	wtdStateActionClose          = 2
	certQueryObjectFile          = 1
	certQueryContentFlagPKCS7Sig = 1 << 10
	certQueryFormatFlagAll       = 1<<1 | 1<<2 | 1<<3
	certNameSimpleDisplayType    = 4
)

var (
	kernel32                     = syscall.NewLazyDLL("kernel32.dll")
	procSetDefaultDllDirectories = kernel32.NewProc("SetDefaultDllDirectories")
	procLoadLibraryExW           = kernel32.NewProc("LoadLibraryExW")
	procRtlMoveMemory            = kernel32.NewProc("RtlMoveMemory")

	wintrust           = syscall.NewLazyDLL("wintrust.dll")
	procWinVerifyTrust = wintrust.NewProc("WinVerifyTrust")

	crypt32              = syscall.NewLazyDLL("crypt32.dll")
	procCryptQueryObject = crypt32.NewProc("CryptQueryObject")
	procCertGetNameStrW  = crypt32.NewProc("CertGetNameStringW")
	procCertFreeContext  = crypt32.NewProc("CertFreeCertificateContext")
	procCertCloseStore   = crypt32.NewProc("CertCloseStore")
)

var (
	wintunMu    sync.Mutex
	wintunMod   windows.Handle
	wintunProcs struct {
		createAdapter        uintptr
		openAdapter          uintptr
		closeAdapter         uintptr
		getAdapterLUID       uintptr
		startSession         uintptr
		endSession           uintptr
		getReadWaitEvent     uintptr
		receivePacket        uintptr
		releaseReceivePacket uintptr
		allocateSendPacket   uintptr
		sendPacket           uintptr
	}
)

func initDLLSearchPolicyPlatform() error {
	if err := procSetDefaultDllDirectories.Find(); err != nil {
		return err
	}
	r1, _, e1 := procSetDefaultDllDirectories.Call(uintptr(loadLibrarySearchSystem32))
	if r1 == 0 {
		return fmt.Errorf("SetDefaultDllDirectories failed: %w", e1)
	}
	return nil
}

type winTrustFileInfo struct {
	cbStruct       uint32
	pcwszFilePath  *uint16
	hFile          windows.Handle
	pgKnownSubject *windows.GUID
}

type winTrustData struct {
	cbStruct            uint32
	pPolicyCallbackData uintptr
	pSIPClientData      uintptr
	dwUIChoice          uint32
	fdwRevocationChecks uint32
	dwUnionChoice       uint32
	pFile               *winTrustFileInfo
	dwStateAction       uint32
	hWVTStateData       windows.Handle
	pwszURLReference    *uint16
	dwProvFlags         uint32
	dwUIContext         uint32
	pSignatureSettings  uintptr
}

var winTrustActionGenericVerifyV2 = windows.GUID{
	Data1: 0x00aac56b,
	Data2: 0xcd44,
	Data3: 0x11d0,
	Data4: [8]byte{0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee},
}

func verifyWintunAuthenticodePlatform(dllPath string) error {
	pathPtr, err := windows.UTF16PtrFromString(dllPath)
	if err != nil {
		return err
	}
	fileInfo := winTrustFileInfo{
		cbStruct:      uint32(unsafe.Sizeof(winTrustFileInfo{})),
		pcwszFilePath: pathPtr,
	}
	data := winTrustData{
		cbStruct:            uint32(unsafe.Sizeof(winTrustData{})),
		dwUIChoice:          wtdUINone,
		fdwRevocationChecks: wtdRevokeNone,
		dwUnionChoice:       wtdChoiceFile,
		pFile:               &fileInfo,
		dwStateAction:       wtdStateActionVerify,
	}
	status, _, _ := procWinVerifyTrust.Call(
		0,
		uintptr(unsafe.Pointer(&winTrustActionGenericVerifyV2)),
		uintptr(unsafe.Pointer(&data)),
	)
	data.dwStateAction = wtdStateActionClose
	_, _, _ = procWinVerifyTrust.Call(
		0,
		uintptr(unsafe.Pointer(&winTrustActionGenericVerifyV2)),
		uintptr(unsafe.Pointer(&data)),
	)
	if status != 0 {
		return fmt.Errorf("WinVerifyTrust failed for %s (0x%x)", dllPath, uint32(status))
	}

	if err := procCryptQueryObject.Find(); err == nil {
		var encoding, contentType, formatType uint32
		var store, msg, ctxPtr uintptr
		r1, _, _ := procCryptQueryObject.Call(
			certQueryObjectFile,
			uintptr(unsafe.Pointer(pathPtr)),
			certQueryContentFlagPKCS7Sig,
			certQueryFormatFlagAll,
			0,
			uintptr(unsafe.Pointer(&encoding)),
			uintptr(unsafe.Pointer(&contentType)),
			uintptr(unsafe.Pointer(&formatType)),
			uintptr(unsafe.Pointer(&store)),
			uintptr(unsafe.Pointer(&msg)),
			uintptr(unsafe.Pointer(&ctxPtr)),
		)
		if r1 != 0 && store != 0 {
			defer procCertCloseStore.Call(store, 0)
			if ctxPtr != 0 {
				defer procCertFreeContext.Call(ctxPtr)
			}
			procCertEnum := crypt32.NewProc("CertEnumCertificatesInStore")
			if procCertEnum.Find() == nil {
				var cur uintptr
				matched := false
				for {
					cur, _, _ = procCertEnum.Call(store, cur)
					if cur == 0 {
						break
					}
					buf := make([]uint16, 256)
					n, _, _ := procCertGetNameStrW.Call(cur, certNameSimpleDisplayType, 0, 0, uintptr(unsafe.Pointer(&buf[0])), uintptr(len(buf)))
					if n > 0 && strings.Contains(windows.UTF16ToString(buf[:n]), "WireGuard LLC") {
						matched = true
						procCertFreeContext.Call(cur)
						break
					}
				}
				if !matched {
					return fmt.Errorf("wintun.dll Authenticode signer is not WireGuard LLC")
				}
			}
		}
	}
	return nil
}

func loadVerifiedWintun() error {
	wintunMu.Lock()
	defer wintunMu.Unlock()
	if wintunMod != 0 {
		return nil
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	absDll := filepath.Join(filepath.Dir(exe), "wintun.dll")
	if err := VerifyWintunDLL(absDll); err != nil {
		return err
	}
	ptr, err := windows.UTF16PtrFromString(absDll)
	if err != nil {
		return err
	}
	h, _, e1 := procLoadLibraryExW.Call(
		uintptr(unsafe.Pointer(ptr)),
		0,
		uintptr(loadLibrarySearchDLLLoadDir|loadLibrarySearchSystem32),
	)
	if h == 0 {
		return fmt.Errorf("LoadLibraryExW(%s) failed: %w", absDll, e1)
	}
	mod := windows.Handle(h)
	resolve := func(name string) (uintptr, error) {
		p, err := windows.GetProcAddress(mod, name)
		if err != nil {
			return 0, fmt.Errorf("missing Wintun export %s: %w", name, err)
		}
		return p, nil
	}
	var errProc error
	if wintunProcs.createAdapter, errProc = resolve("WintunCreateAdapter"); errProc != nil {
		return errProc
	}
	if wintunProcs.openAdapter, errProc = resolve("WintunOpenAdapter"); errProc != nil {
		return errProc
	}
	if wintunProcs.closeAdapter, errProc = resolve("WintunCloseAdapter"); errProc != nil {
		return errProc
	}
	if wintunProcs.getAdapterLUID, errProc = resolve("WintunGetAdapterLUID"); errProc != nil {
		return errProc
	}
	if wintunProcs.startSession, errProc = resolve("WintunStartSession"); errProc != nil {
		return errProc
	}
	if wintunProcs.endSession, errProc = resolve("WintunEndSession"); errProc != nil {
		return errProc
	}
	if wintunProcs.getReadWaitEvent, errProc = resolve("WintunGetReadWaitEvent"); errProc != nil {
		return errProc
	}
	if wintunProcs.receivePacket, errProc = resolve("WintunReceivePacket"); errProc != nil {
		return errProc
	}
	if wintunProcs.releaseReceivePacket, errProc = resolve("WintunReleaseReceivePacket"); errProc != nil {
		return errProc
	}
	if wintunProcs.allocateSendPacket, errProc = resolve("WintunAllocateSendPacket"); errProc != nil {
		return errProc
	}
	if wintunProcs.sendPacket, errProc = resolve("WintunSendPacket"); errProc != nil {
		return errProc
	}
	if err := procRtlMoveMemory.Find(); err != nil {
		return err
	}
	wintunMod = mod
	return nil
}

func retryWinIP(fn func() error) error {
	var err error
	for i := 0; i < 20; i++ {
		err = fn()
		if err == nil {
			return nil
		}
		if !errors.Is(err, windows.ERROR_NOT_FOUND) {
			return err
		}
		time.Sleep(50 * time.Millisecond)
	}
	return err
}

func deterministicGUID(name string) windows.GUID {
	sum := md5.Sum([]byte("InterMux-Wintun-Adapter-v1:" + name))
	var g windows.GUID
	g.Data1 = uint32(sum[0])<<24 | uint32(sum[1])<<16 | uint32(sum[2])<<8 | uint32(sum[3])
	g.Data2 = uint16(sum[4])<<8 | uint16(sum[5])
	g.Data3 = (uint16(sum[6])<<8 | uint16(sum[7]))&0x0fff | 0x4000
	copy(g.Data4[:], sum[8:16])
	g.Data4[0] = (g.Data4[0] & 0x3f) | 0x80
	return g
}

type journaledRoute struct {
	data      winipcfg.RouteData
	journalID string
}

type winDevice struct {
	name           string
	mtu            uint32
	luid           winipcfg.LUID
	ifIndex        uint32
	addrV4         netip.Prefix
	addrV6         netip.Prefix
	enableIPv6     bool
	adapter        uintptr
	session        uintptr
	readEvent      windows.Handle
	closeEvent     windows.Handle
	closeOnce      sync.Once
	routesV4       []journaledRoute
	routesV6       []journaledRoute
	journal        *journal.Journal
	adapterEntryID string
	wfp            *wfpHandle

	oversizedDrops atomic.Uint64
	txRingDrops    atomic.Uint64
	readErrors     atomic.Uint64
}

func sweepStalePlatform(adapterName string) error {
	if adapterName == "" {
		adapterName = DefaultAdapterName
	}
	for _, fam := range []winipcfg.AddressFamily{windows.AF_INET, windows.AF_INET6} {
		routes, err := winipcfg.GetIPForwardTable2(fam)
		if err != nil {
			continue
		}
		for i := range routes {
			r := &routes[i]
			row, ierr := r.InterfaceLUID.Interface()
			if ierr == nil && row != nil && strings.EqualFold(row.Alias(), adapterName) {
				_ = r.Delete()
			}
		}
	}
	if err := loadVerifiedWintun(); err == nil {
		namePtr, _ := windows.UTF16PtrFromString(adapterName)
		if h, _, _ := syscall.SyscallN(wintunProcs.openAdapter, uintptr(unsafe.Pointer(namePtr))); h != 0 {
			_, _, _ = syscall.SyscallN(wintunProcs.closeAdapter, h)
		}
	}
	return nil
}

func configureAdapterDNSAndDisableRegistration(luid winipcfg.LUID, v4Gateway, v6Gateway netip.Addr, enableIPv6 bool) {
	guid, err := luid.GUID()
	if err != nil || guid == nil {
		return
	}

	applyFamily := func(family winipcfg.AddressFamily, server netip.Addr) {
		if !server.IsValid() {
			return
		}
		srv16, _ := windows.UTF16PtrFromString(server.String())
		empty16, _ := windows.UTF16PtrFromString("")
		flags := uint64(
			winipcfg.DnsInterfaceSettingsFlagNameserver |
				winipcfg.DnsInterfaceSettingsFlagSearchList |
				winipcfg.DnsInterfaceSettingsFlagRegistrationEnabled |
				winipcfg.DnsInterfaceSettingsFlagRegisterAdapterName |
				winipcfg.DnsInterfaceSettingsFlagEnableLLMNR,
		)
		if family == windows.AF_INET6 {
			flags |= winipcfg.DnsInterfaceSettingsFlagIPv6
		}
		settings := &winipcfg.DnsInterfaceSettings{
			Version:             winipcfg.DnsInterfaceSettingsVersion1,
			Flags:               flags,
			NameServer:          srv16,
			SearchList:          empty16,
			RegistrationEnabled: 0,
			RegisterAdapterName: 0,
			EnableLLMNR:         0,
		}
		if serr := winipcfg.SetInterfaceDnsSettings(*guid, settings); serr != nil {
			_ = luid.SetDNS(family, []netip.Addr{server}, nil)
		}

		subkey := "Tcpip"
		if family == windows.AF_INET6 {
			subkey = "Tcpip6"
		}
		regPath := fmt.Sprintf(`SYSTEM\CurrentControlSet\Services\%s\Parameters\Interfaces\%v`, subkey, guid)
		if k, _, kerr := registry.CreateKey(registry.LOCAL_MACHINE, regPath, registry.SET_VALUE); kerr == nil {
			_ = k.SetDWordValue("RegistrationEnabled", 0)
			_ = k.SetDWordValue("RegisterAdapterName", 0)
			_ = k.Close()
		}
	}

	applyFamily(windows.AF_INET, v4Gateway)
	if enableIPv6 && v6Gateway.IsValid() {
		applyFamily(windows.AF_INET6, v6Gateway)
	}
}

func openPlatform(cfg Config) (Device, error) {
	if err := loadVerifiedWintun(); err != nil {
		return nil, err
	}
	name := cfg.AdapterName
	if name == "" {
		name = DefaultAdapterName
	}
	mtu := cfg.MTU
	if mtu == 0 {
		mtu = DefaultMTU
	}
	ringCap := cfg.RingCap
	if ringCap == 0 {
		ringCap = DefaultRingCap
	}
	_ = sweepStalePlatform(name)

	v4Prefix, v6Prefix, err := PickSubnets(cfg.ExcludeV4, cfg.ExcludeV6)
	if err != nil {
		return nil, err
	}

	namePtr, err := windows.UTF16PtrFromString(name)
	if err != nil {
		return nil, err
	}
	typePtr, err := windows.UTF16PtrFromString(DefaultTunnelType)
	if err != nil {
		return nil, err
	}
	guid := deterministicGUID(name)
	adapterEntryID := "adapter-" + name

	if cfg.Journal != nil {
		if jerr := cfg.Journal.Record(journal.Entry{
			ID:   adapterEntryID,
			Kind: journal.KindAdapter,
			Data: map[string]string{
				"name": name,
				"guid": guid.String(),
			},
		}); jerr != nil {
			return nil, fmt.Errorf("journal adapter record failed: %w", jerr)
		}
	}

	adapter, _, e1 := syscall.SyscallN(
		wintunProcs.createAdapter,
		uintptr(unsafe.Pointer(namePtr)),
		uintptr(unsafe.Pointer(typePtr)),
		uintptr(unsafe.Pointer(&guid)),
	)
	if adapter == 0 {
		if cfg.Journal != nil {
			_ = cfg.Journal.Done(adapterEntryID)
		}
		return nil, fmt.Errorf("WintunCreateAdapter failed: %w", e1)
	}

	var rawLUID uint64
	_, _, _ = syscall.SyscallN(wintunProcs.getAdapterLUID, adapter, uintptr(unsafe.Pointer(&rawLUID)))
	luid := winipcfg.LUID(rawLUID)

	// Start the Wintun session before configuring routes so Windows transitions
	// the virtual adapter media state to connected and binds Tcpip/NDIS cleanly.
	session, _, e2 := syscall.SyscallN(wintunProcs.startSession, adapter, uintptr(ringCap))
	if session == 0 {
		_, _, _ = syscall.SyscallN(wintunProcs.closeAdapter, adapter)
		if cfg.Journal != nil {
			_ = cfg.Journal.Done(adapterEntryID)
		}
		return nil, fmt.Errorf("WintunStartSession failed: %w", e2)
	}

	var routesV4 []journaledRoute
	var routesV6 []journaledRoute
	var wfp *wfpHandle

	rollback := func() {
		for _, jr := range routesV6 {
			_ = luid.DeleteRoute(jr.data.Destination, jr.data.NextHop)
			if cfg.Journal != nil {
				_ = cfg.Journal.Done(jr.journalID)
			}
		}
		for _, jr := range routesV4 {
			_ = luid.DeleteRoute(jr.data.Destination, jr.data.NextHop)
			if cfg.Journal != nil {
				_ = cfg.Journal.Done(jr.journalID)
			}
		}
		if wfp != nil {
			wfp.Close(cfg.Journal)
		}
		_, _, _ = syscall.SyscallN(wintunProcs.endSession, session)
		_, _, _ = syscall.SyscallN(wintunProcs.closeAdapter, adapter)
		if cfg.Journal != nil {
			_ = cfg.Journal.Done(adapterEntryID)
		}
	}

	if err := retryWinIP(func() error {
		return luid.SetIPAddressesForFamily(windows.AF_INET, []netip.Prefix{v4Prefix})
	}); err != nil {
		rollback()
		return nil, fmt.Errorf("SetIPAddressesForFamily v4 failed: %w", err)
	}
	if ipif4, err := luid.IPInterface(windows.AF_INET); err == nil && ipif4 != nil {
		ipif4.NLMTU = mtu
		ipif4.UseAutomaticMetric = false
		ipif4.Metric = 5
		ipif4.RouterDiscoveryBehavior = winipcfg.RouterDiscoveryDisabled
		ipif4.AdvertisingEnabled = false
		_ = ipif4.Set()
	}

	var ifIdx uint32
	if row, err := luid.Interface(); err == nil && row != nil {
		ifIdx = row.InterfaceIndex
	}

	v4CIDRs := ComplementPrefixes(DefaultCaptureExclusionsV4(v4Prefix), FamilyIPv4)
	for _, dstPrefix := range v4CIDRs {
		jid := "route-v4-" + dstPrefix.String()
		if cfg.Journal != nil {
			if jerr := cfg.Journal.Record(journal.Entry{
				ID:   jid,
				Kind: journal.KindRoute,
				Data: map[string]string{
					"prefix":  dstPrefix.String(),
					"ifindex": fmt.Sprintf("%d", ifIdx),
					"luid":    fmt.Sprintf("%d", uint64(luid)),
					"nexthop": "0.0.0.0",
					"metric":  "0",
				},
			}); jerr != nil {
				rollback()
				return nil, fmt.Errorf("journal route %s failed: %w", dstPrefix, jerr)
			}
		}
		rd := winipcfg.RouteData{
			Destination: dstPrefix,
			NextHop:     netip.IPv4Unspecified(),
			Metric:      0,
		}
		if err := retryWinIP(func() error {
			aerr := luid.AddRoute(rd.Destination, rd.NextHop, rd.Metric)
			if errors.Is(aerr, windows.ERROR_OBJECT_ALREADY_EXISTS) {
				return nil
			}
			return aerr
		}); err != nil {
			if cfg.Journal != nil {
				_ = cfg.Journal.Done(jid)
			}
			rollback()
			return nil, fmt.Errorf("AddRoute %s failed: %w", rd.Destination, err)
		}
		routesV4 = append(routesV4, journaledRoute{data: rd, journalID: jid})
	}

	var v6Gateway netip.Addr
	if cfg.EnableIPv6 {
		if err := luid.SetIPAddressesForFamily(windows.AF_INET6, []netip.Prefix{v6Prefix}); err == nil {
			if ipif6, err := luid.IPInterface(windows.AF_INET6); err == nil && ipif6 != nil {
				ipif6.NLMTU = mtu
				ipif6.UseAutomaticMetric = false
				ipif6.Metric = 5
				ipif6.RouterDiscoveryBehavior = winipcfg.RouterDiscoveryDisabled
				ipif6.AdvertisingEnabled = false
				ipif6.ManagedAddressConfigurationSupported = false
				ipif6.OtherStatefulConfigurationSupported = false
				_ = ipif6.Set()
			}
			v6CIDRs := ComplementPrefixes(DefaultCaptureExclusionsV6(v6Prefix), FamilyIPv6)
			for _, dstPrefix := range v6CIDRs {
				jid := "route-v6-" + dstPrefix.String()
				if cfg.Journal != nil {
					if jerr := cfg.Journal.Record(journal.Entry{
						ID:   jid,
						Kind: journal.KindRoute,
						Data: map[string]string{
							"prefix":  dstPrefix.String(),
							"ifindex": fmt.Sprintf("%d", ifIdx),
							"luid":    fmt.Sprintf("%d", uint64(luid)),
							"nexthop": "::",
							"metric":  "0",
						},
					}); jerr != nil {
						break
					}
				}
				rd := winipcfg.RouteData{
					Destination: dstPrefix,
					NextHop:     netip.IPv6Unspecified(),
					Metric:      0,
				}
				aerr := luid.AddRoute(rd.Destination, rd.NextHop, rd.Metric)
				if aerr != nil && !errors.Is(aerr, windows.ERROR_OBJECT_ALREADY_EXISTS) {
					if cfg.Journal != nil {
						_ = cfg.Journal.Done(jid)
					}
					continue
				}
				routesV6 = append(routesV6, journaledRoute{data: rd, journalID: jid})
			}
			if v6Prefix.Addr().Is6() {
				b := v6Prefix.Addr().As16()
				b[15] = 2
				v6Gateway = netip.AddrFrom16(b)
			}
		}
	}

	var v4Gateway netip.Addr
	if v4Prefix.Addr().Is4() {
		b := v4Prefix.Addr().As4()
		b[3] = 2
		v4Gateway = netip.AddrFrom4(b)
	}
	configureAdapterDNSAndDisableRegistration(luid, v4Gateway, v6Gateway, cfg.EnableIPv6)

	if wh, werr := addWintunICMPFilters(uint64(luid), cfg.Journal); werr == nil {
		wfp = wh
	} else {
		log.Printf("tun: failed to install WFP ICMP error filters (continuing): %v", werr)
	}

	readEvt, _, _ := syscall.SyscallN(wintunProcs.getReadWaitEvent, session)
	closeEvt, err := windows.CreateEvent(nil, 1, 0, nil)
	if err != nil {
		rollback()
		return nil, err
	}

	return &winDevice{
		name:           name,
		mtu:            mtu,
		luid:           luid,
		ifIndex:        ifIdx,
		addrV4:         v4Prefix,
		addrV6:         v6Prefix,
		enableIPv6:     cfg.EnableIPv6,
		adapter:        adapter,
		session:        session,
		readEvent:      windows.Handle(readEvt),
		closeEvent:     closeEvt,
		routesV4:       routesV4,
		routesV6:       routesV6,
		journal:        cfg.Journal,
		adapterEntryID: adapterEntryID,
		wfp:            wfp,
	}, nil
}

func (d *winDevice) Name() string        { return d.name }
func (d *winDevice) MTU() uint32         { return d.mtu }
func (d *winDevice) LUID() uint64        { return uint64(d.luid) }
func (d *winDevice) IfIndex() uint32     { return d.ifIndex }
func (d *winDevice) AddrV4() netip.Prefix { return d.addrV4 }
func (d *winDevice) AddrV6() netip.Prefix { return d.addrV6 }

func (d *winDevice) Stats() Stats {
	return Stats{
		OversizedDrops: d.oversizedDrops.Load(),
		TxRingDrops:    d.txRingDrops.Load(),
		ReadErrors:     d.readErrors.Load(),
	}
}

func (d *winDevice) Read(p []byte) (int, error) {
	for {
		var pktSize uint32
		ptr, _, e1 := syscall.SyscallN(wintunProcs.receivePacket, d.session, uintptr(unsafe.Pointer(&pktSize)))
		if ptr != 0 {
			n := int(pktSize)
			if n > len(p) {
				_, _, _ = syscall.SyscallN(wintunProcs.releaseReceivePacket, d.session, ptr)
				d.oversizedDrops.Add(1)
				return 0, io.ErrShortBuffer
			}
			if n > 0 {
				_, _, _ = syscall.SyscallN(procRtlMoveMemory.Addr(), uintptr(unsafe.Pointer(&p[0])), ptr, uintptr(n))
			}
			_, _, _ = syscall.SyscallN(wintunProcs.releaseReceivePacket, d.session, ptr)
			runtime.KeepAlive(p)
			return n, nil
		}
		if e1 != windows.ERROR_NO_MORE_ITEMS {
			d.readErrors.Add(1)
			return 0, fmt.Errorf("WintunReceivePacket failed: %w", e1)
		}
		handles := []windows.Handle{d.readEvent, d.closeEvent}
		event, err := windows.WaitForMultipleObjects(handles, false, windows.INFINITE)
		if err != nil {
			d.readErrors.Add(1)
			return 0, fmt.Errorf("WaitForMultipleObjects failed: %w", err)
		}
		if event == windows.WAIT_OBJECT_0+1 {
			return 0, os.ErrClosed
		}
	}
}

func (d *winDevice) Write(p []byte) (int, error) {
	if len(p) == 0 {
		return 0, nil
	}
	ptr, _, e1 := syscall.SyscallN(wintunProcs.allocateSendPacket, d.session, uintptr(len(p)))
	if ptr == 0 {
		if e1 == windows.ERROR_BUFFER_OVERFLOW {
			d.txRingDrops.Add(1)
			return 0, ErrRingFull
		}
		return 0, fmt.Errorf("WintunAllocateSendPacket failed: %w", e1)
	}
	_, _, _ = syscall.SyscallN(procRtlMoveMemory.Addr(), ptr, uintptr(unsafe.Pointer(&p[0])), uintptr(len(p)))
	_, _, _ = syscall.SyscallN(wintunProcs.sendPacket, d.session, ptr)
	runtime.KeepAlive(p)
	return len(p), nil
}

func (d *winDevice) CleanupRoutes() error {
	var errs []error
	for _, jr := range d.routesV4 {
		if err := d.luid.DeleteRoute(jr.data.Destination, jr.data.NextHop); err != nil && !errors.Is(err, windows.ERROR_NOT_FOUND) {
			errs = append(errs, err)
			continue
		}
		if d.journal != nil {
			_ = d.journal.Done(jr.journalID)
		}
	}
	for _, jr := range d.routesV6 {
		if err := d.luid.DeleteRoute(jr.data.Destination, jr.data.NextHop); err != nil && !errors.Is(err, windows.ERROR_NOT_FOUND) {
			errs = append(errs, err)
			continue
		}
		if d.journal != nil {
			_ = d.journal.Done(jr.journalID)
		}
	}
	return errors.Join(errs...)
}

func (d *winDevice) Close() error {
	d.closeOnce.Do(func() {
		_ = windows.SetEvent(d.closeEvent)
		_ = d.CleanupRoutes()
		if d.wfp != nil {
			d.wfp.Close(d.journal)
		}
		_, _, _ = syscall.SyscallN(wintunProcs.endSession, d.session)
		_, _, _ = syscall.SyscallN(wintunProcs.closeAdapter, d.adapter)
		if d.journal != nil {
			_ = d.journal.Done(d.adapterEntryID)
		}
		_ = windows.CloseHandle(d.closeEvent)
	})
	return nil
}

func isFatalReadErrorPlatform(err error) bool {
	if err == nil {
		return false
	}
	for _, code := range []syscall.Errno{
		windows.ERROR_HANDLE_EOF,
		windows.ERROR_INVALID_HANDLE,
		windows.ERROR_BAD_COMMAND,
		windows.ERROR_DEVICE_NOT_CONNECTED,
		windows.ERROR_NO_SUCH_DEVICE,
		windows.ERROR_FILE_NOT_FOUND,
		windows.ERROR_NOT_FOUND,
		windows.ERROR_GEN_FAILURE,
	} {
		if errors.Is(err, code) {
			return true
		}
	}
	return false
}
