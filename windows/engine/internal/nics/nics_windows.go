//go:build windows

package nics

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"sort"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wireguard/windows/tunnel/winipcfg"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
)

const (
	ipUnicastIF         = 31 // IPPROTO_IP (0) -> network byte order (htonl)
	ipv6UnicastIF       = 31 // IPPROTO_IPV6 (41) -> host byte order
	vpnDefaultMetric    = 4096
	defaultDialTimeout  = 10 * time.Second
)

// SystemProvider enumerates Windows adapters using IP Helper APIs.
type SystemProvider struct {
	ExcludeAdapterName string
}

func sockaddrToNetip(sa *syscall.RawSockaddrAny) (netip.Addr, bool) {
	if sa == nil {
		return netip.Addr{}, false
	}
	switch sa.Addr.Family {
	case windows.AF_INET:
		v4 := (*syscall.RawSockaddrInet4)(unsafe.Pointer(sa))
		return netip.AddrFrom4(v4.Addr), true
	case windows.AF_INET6:
		v6 := (*syscall.RawSockaddrInet6)(unsafe.Pointer(sa))
		return netip.AddrFrom16(v6.Addr), true
	default:
		return netip.Addr{}, false
	}
}

func readForwardAndIfaceTables() (
	v4Routes []ForwardRoute,
	v6Routes []ForwardRoute,
	v4IfaceMetrics map[winipcfg.LUID]uint32,
	v6IfaceMetrics map[winipcfg.LUID]uint32,
) {
	v4IfaceMetrics = make(map[winipcfg.LUID]uint32)
	v6IfaceMetrics = make(map[winipcfg.LUID]uint32)
	if rows, err := winipcfg.GetIPInterfaceTable(windows.AF_INET); err == nil {
		for _, r := range rows {
			v4IfaceMetrics[r.InterfaceLUID] = r.Metric
		}
	}
	if rows, err := winipcfg.GetIPInterfaceTable(windows.AF_INET6); err == nil {
		for _, r := range rows {
			v6IfaceMetrics[r.InterfaceLUID] = r.Metric
		}
	}
	if rows, err := winipcfg.GetIPForwardTable2(windows.AF_INET); err == nil {
		for _, r := range rows {
			v4Routes = append(v4Routes, ForwardRoute{
				IfIndex:     r.InterfaceIndex,
				LUID:        uint64(r.InterfaceLUID),
				Prefix:      r.DestinationPrefix.Prefix(),
				NextHop:     r.NextHop.Addr(),
				RouteMetric: r.Metric,
			})
		}
	}
	if rows, err := winipcfg.GetIPForwardTable2(windows.AF_INET6); err == nil {
		for _, r := range rows {
			v6Routes = append(v6Routes, ForwardRoute{
				IfIndex:     r.InterfaceIndex,
				LUID:        uint64(r.InterfaceLUID),
				Prefix:      r.DestinationPrefix.Prefix(),
				NextHop:     r.NextHop.Addr(),
				RouteMetric: r.Metric,
			})
		}
	}
	return v4Routes, v6Routes, v4IfaceMetrics, v6IfaceMetrics
}

func getAdaptersRaw() ([]byte, error) {
	bufLen := uint32(16384)
	for {
		buf := make([]byte, bufLen)
		err := windows.GetAdaptersAddresses(
			windows.AF_UNSPEC,
			windows.GAA_FLAG_INCLUDE_PREFIX|windows.GAA_FLAG_INCLUDE_GATEWAYS,
			0,
			(*windows.IpAdapterAddresses)(unsafe.Pointer(&buf[0])),
			&bufLen,
		)
		if err == nil {
			return buf, nil
		}
		if err != windows.ERROR_BUFFER_OVERFLOW {
			return nil, err
		}
	}
}

func (p *SystemProvider) listWithMeta(ctx context.Context, includeAll bool) ([]NICInfo, []InterfaceMeta, []ForwardRoute, []ForwardRoute, error) {
	buf, err := getAdaptersRaw()
	if err != nil {
		return nil, nil, nil, nil, err
	}
	v4Routes, v6Routes, v4IfaceMetrics, v6IfaceMetrics := readForwardAndIfaceTables()

	defaultRouteMin := make(map[uint64]uint32)
	for _, r := range v4Routes {
		if r.Prefix.IsValid() && r.Prefix.Bits() == 0 && r.Prefix.Addr().Is4() {
			if prev, ok := defaultRouteMin[r.LUID]; !ok || r.RouteMetric < prev {
				defaultRouteMin[r.LUID] = r.RouteMetric
			}
		}
	}

	var metas []InterfaceMeta
	var allNICs []NICInfo

	aa := (*windows.IpAdapterAddresses)(unsafe.Pointer(&buf[0]))
	for ; aa != nil; aa = aa.Next {
		name := windows.UTF16PtrToString(aa.FriendlyName)
		excluded := aa.IfType == ifTypeSoftwareLoopback ||
			(p.ExcludeAdapterName != "" && strings.EqualFold(name, p.ExcludeAdapterName))

		luid := winipcfg.LUID(aa.Luid)
		up := aa.OperStatus == windows.IfOperStatusUp
		v4Met := v4IfaceMetrics[luid]
		v6Met := v6IfaceMetrics[luid]
		if v4Met == 0 {
			if ipif, ierr := luid.IPInterface(windows.AF_INET); ierr == nil && ipif != nil {
				v4Met = ipif.Metric
			}
		}
		if v6Met == 0 {
			if ipif, ierr := luid.IPInterface(windows.AF_INET6); ierr == nil && ipif != nil {
				v6Met = ipif.Metric
			}
		}

		metas = append(metas, InterfaceMeta{
			IfIndex:       aa.IfIndex,
			IfIndex6:      aa.Ipv6IfIndex,
			LUID:          aa.Luid,
			Name:          name,
			Up:            up,
			IfaceMetricV4: v4Met,
			IfaceMetricV6: v6Met,
			Exclude:       excluded,
		})

		if excluded {
			continue
		}

		desc := windows.UTF16PtrToString(aa.Description)
		guid := windows.BytePtrToString(aa.AdapterName)
		kind := ClassifyKind(aa.IfType, name, desc)

		var v4CIDRs, v6CIDRs, gateways, dnsServers []string
		for ua := aa.FirstUnicastAddress; ua != nil; ua = ua.Next {
			addr, ok := sockaddrToNetip(ua.Address.Sockaddr)
			if !ok {
				continue
			}
			if addr.Is4() {
				if addr.IsLinkLocalUnicast() {
					continue
				}
				v4CIDRs = append(v4CIDRs, fmt.Sprintf("%s/%d", addr, ua.OnLinkPrefixLength))
			} else if addr.Is6() {
				if addr.IsLinkLocalUnicast() || addr.IsLoopback() || addr.IsUnspecified() {
					continue
				}
				v6CIDRs = append(v6CIDRs, fmt.Sprintf("%s/%d", addr, ua.OnLinkPrefixLength))
			}
		}
		for ga := aa.FirstGatewayAddress; ga != nil; ga = ga.Next {
			if addr, ok := sockaddrToNetip(ga.Address.Sockaddr); ok && !addr.IsUnspecified() {
				gateways = append(gateways, addr.String())
			}
		}
		for da := aa.FirstDnsServerAddress; da != nil; da = da.Next {
			if addr, ok := sockaddrToNetip(da.Address.Sockaddr); ok {
				if addr.IsLoopback() || strings.HasPrefix(addr.String(), "fec0:0:0:ffff::") {
					continue
				}
				dnsServers = append(dnsServers, addr.String())
			}
		}

		var mac string
		if aa.PhysicalAddressLength > 0 && int(aa.PhysicalAddressLength) <= len(aa.PhysicalAddress) {
			parts := make([]string, aa.PhysicalAddressLength)
			for i := uint32(0); i < aa.PhysicalAddressLength; i++ {
				parts[i] = fmt.Sprintf("%02x", aa.PhysicalAddress[i])
			}
			mac = strings.Join(parts, ":")
		}

		speedBps := uint64(0)
		if aa.TransmitLinkSpeed != ^uint64(0) && aa.TransmitLinkSpeed > speedBps {
			speedBps = aa.TransmitLinkSpeed
		}
		if aa.ReceiveLinkSpeed != ^uint64(0) && aa.ReceiveLinkSpeed > speedBps {
			speedBps = aa.ReceiveLinkSpeed
		}

		var rxBytes, txBytes uint64
		if row, ierr := luid.Interface(); ierr == nil && row != nil {
			rxBytes = row.InOctets
			txBytes = row.OutOctets
		}

		metric := v4Met
		routeMetric, hasDefault := defaultRouteMin[aa.Luid]
		if hasDefault {
			metric += routeMetric
		}

		bindable := IsBindable(kind, up, v4CIDRs, len(gateways) > 0)
		if !includeAll && !bindable && !up {
			continue
		}

		allNICs = append(allNICs, NICInfo{
			Name:          name,
			Description:   desc,
			GUID:          guid,
			IfIndex:       aa.IfIndex,
			IfIndex6:      aa.Ipv6IfIndex,
			LUID:          aa.Luid,
			Kind:          kind,
			Up:            up,
			Bindable:      bindable,
			IPv4CIDRs:     v4CIDRs,
			IPv6CIDRs:     v6CIDRs,
			Gateways:      gateways,
			DNSServers:    dnsServers,
			MAC:           mac,
			MTU:           aa.Mtu,
			Metric:        metric,
			LinkSpeedBps:  float64(speedBps) / 8.0,
			LinkSpeedMbps: float64(speedBps) / 1e6,
			RxBytes:       rxBytes,
			TxBytes:       txBytes,
			DefaultRoute:  hasDefault,
		})
	}

	ApplySSIDs(allNICs, currentSSIDs())

	bestV4, _, hasBestV4 := SelectDefaultRouteAdapter(v4Routes, metas, 4)

	sort.SliceStable(allNICs, func(i, j int) bool {
		if hasBestV4 {
			bi := allNICs[i].LUID == bestV4.LUID
			bj := allNICs[j].LUID == bestV4.LUID
			if bi != bj {
				return bi
			}
		}
		if allNICs[i].DefaultRoute != allNICs[j].DefaultRoute {
			return allNICs[i].DefaultRoute
		}
		if allNICs[i].Up != allNICs[j].Up {
			return allNICs[i].Up
		}
		return allNICs[i].Metric < allNICs[j].Metric
	})

	return allNICs, metas, v4Routes, v6Routes, nil
}

func (p *SystemProvider) List(ctx context.Context, includeAll bool) ([]NICInfo, error) {
	list, _, _, _, err := p.listWithMeta(ctx, includeAll)
	return list, err
}

func (p *SystemProvider) GetByName(ctx context.Context, name string) (NICInfo, error) {
	list, err := p.List(ctx, true)
	if err != nil {
		return NICInfo{}, err
	}
	for _, n := range list {
		if strings.EqualFold(n.Name, name) {
			return n, nil
		}
	}
	return NICInfo{}, fmt.Errorf("interface %q not found", name)
}

// DefaultPhysical picks the lowest (route metric + interface metric) default route adapter
// from the IPv4 (or fallback IPv6) forward table, ignoring keyword classification.
func (p *SystemProvider) DefaultPhysical(ctx context.Context) (NICInfo, error) {
	list, metas, v4Routes, v6Routes, err := p.listWithMeta(ctx, true)
	if err != nil {
		return NICInfo{}, err
	}

	if best, _, ok := SelectDefaultRouteAdapter(v4Routes, metas, 4); ok {
		for _, n := range list {
			if n.LUID == best.LUID {
				return n, nil
			}
		}
	}
	if best, _, ok := SelectDefaultRouteAdapter(v6Routes, metas, 6); ok {
		for _, n := range list {
			if n.LUID == best.LUID {
				return n, nil
			}
		}
	}
	for _, n := range list {
		if n.Up && len(n.IPv4CIDRs) > 0 && n.IfIndex != 0 {
			return n, nil
		}
	}
	return NICInfo{}, errors.New("no active default interface available")
}

// SystemVPNRouter installs/removes synthetic metric-4096 default routes via winipcfg.
type SystemVPNRouter struct{}

func (SystemVPNRouter) EnsureDefaultRoutes(ctx context.Context, nic NICInfo, j *journal.Journal) ([]VPNRouteHandle, error) {
	if nic.LUID == 0 {
		return nil, nil
	}
	luid := winipcfg.LUID(nic.LUID)
	v4Routes, v6Routes, _, _ := readForwardAndIfaceTables()

	var handles []VPNRouteHandle
	if !HasDefaultRoute(v4Routes, nic.LUID, nic.IfIndex, 4) {
		nextHop := netip.IPv4Unspecified()
		for _, gw := range nic.Gateways {
			if a, err := netip.ParseAddr(gw); err == nil && a.Is4() {
				nextHop = a
				break
			}
		}
		prefix := netip.MustParsePrefix("0.0.0.0/0")
		jid := fmt.Sprintf("vpnroute-v4-%d", nic.LUID)
		if j != nil {
			if err := j.Record(journal.Entry{
				ID:   jid,
				Kind: journal.KindVPNRoute,
				Data: map[string]string{
					"prefix":  prefix.String(),
					"ifindex": strconv.FormatUint(uint64(nic.IfIndex), 10),
					"luid":    strconv.FormatUint(nic.LUID, 10),
					"nexthop": nextHop.String(),
					"metric":  strconv.Itoa(vpnDefaultMetric),
				},
			}); err != nil {
				return nil, fmt.Errorf("journal vpn route v4: %w", err)
			}
		}
		if err := luid.AddRoute(prefix, nextHop, vpnDefaultMetric); err != nil && !errors.Is(err, windows.ERROR_OBJECT_ALREADY_EXISTS) {
			if j != nil {
				_ = j.Done(jid)
			}
			return nil, fmt.Errorf("add VPN default route 0.0.0.0/0 on %s: %w", nic.Name, err)
		}
		handles = append(handles, VPNRouteHandle{
			LUID:      nic.LUID,
			IfIndex:   nic.IfIndex,
			Prefix:    prefix,
			NextHop:   nextHop,
			Metric:    vpnDefaultMetric,
			JournalID: jid,
		})
	}

	if nic.HasGlobalIPv6() && !HasDefaultRoute(v6Routes, nic.LUID, nic.IfIndex6, 6) {
		nextHop := netip.IPv6Unspecified()
		for _, gw := range nic.Gateways {
			if a, err := netip.ParseAddr(gw); err == nil && a.Is6() {
				nextHop = a
				break
			}
		}
		prefix := netip.MustParsePrefix("::/0")
		jid := fmt.Sprintf("vpnroute-v6-%d", nic.LUID)
		if j != nil {
			if err := j.Record(journal.Entry{
				ID:   jid,
				Kind: journal.KindVPNRoute,
				Data: map[string]string{
					"prefix":  prefix.String(),
					"ifindex": strconv.FormatUint(uint64(nic.IfIndex6), 10),
					"luid":    strconv.FormatUint(nic.LUID, 10),
					"nexthop": nextHop.String(),
					"metric":  strconv.Itoa(vpnDefaultMetric),
				},
			}); err != nil {
				_ = (SystemVPNRouter{}).RemoveDefaultRoutes(handles, j)
				return nil, fmt.Errorf("journal vpn route v6: %w", err)
			}
		}
		if err := luid.AddRoute(prefix, nextHop, vpnDefaultMetric); err != nil && !errors.Is(err, windows.ERROR_OBJECT_ALREADY_EXISTS) {
			if j != nil {
				_ = j.Done(jid)
			}
			// Keep v4 route if v6 isn't supported on this tunnel.
		} else {
			handles = append(handles, VPNRouteHandle{
				LUID:      nic.LUID,
				IfIndex:   nic.IfIndex6,
				Prefix:    prefix,
				NextHop:   nextHop,
				Metric:    vpnDefaultMetric,
				JournalID: jid,
			})
		}
	}
	return handles, nil
}

func (SystemVPNRouter) RemoveDefaultRoutes(handles []VPNRouteHandle, j *journal.Journal) error {
	var errs []error
	for _, h := range handles {
		err := winipcfg.LUID(h.LUID).DeleteRoute(h.Prefix, h.NextHop)
		if err != nil && !errors.Is(err, windows.ERROR_NOT_FOUND) && !errors.Is(err, windows.ERROR_FILE_NOT_FOUND) {
			errs = append(errs, err)
			continue
		}
		if j != nil && h.JournalID != "" {
			_ = j.Done(h.JournalID)
		}
	}
	return errors.Join(errs...)
}

// SystemDialer binds outbound TCP/UDP sockets to the adapter's unicast IP and
// pins them with IP_UNICAST_IF / IPV6_UNICAST_IF.
type SystemDialer struct {
	Timeout time.Duration
}

func NewSystemDialer() *SystemDialer {
	return &SystemDialer{Timeout: defaultDialTimeout}
}

func lookupAdapterTarget(ifIndex uint32, isV6 bool) (PinnedTarget, error) {
	if ifIndex == 0 {
		return PinnedTarget{}, errors.New("invalid interface index 0")
	}
	buf, err := getAdaptersRaw()
	if err != nil {
		return PinnedTarget{}, err
	}
	aa := (*windows.IpAdapterAddresses)(unsafe.Pointer(&buf[0]))
	for ; aa != nil; aa = aa.Next {
		if isV6 {
			if aa.Ipv6IfIndex != ifIndex && aa.IfIndex != ifIndex {
				continue
			}
		} else if aa.IfIndex != ifIndex {
			continue
		}
		var nic NICInfo
		nic.IfIndex = aa.IfIndex
		nic.IfIndex6 = aa.Ipv6IfIndex
		for ua := aa.FirstUnicastAddress; ua != nil; ua = ua.Next {
			addr, ok := sockaddrToNetip(ua.Address.Sockaddr)
			if !ok {
				continue
			}
			if addr.Is4() && !addr.IsLinkLocalUnicast() {
				nic.IPv4CIDRs = append(nic.IPv4CIDRs, fmt.Sprintf("%s/%d", addr, ua.OnLinkPrefixLength))
			} else if addr.Is6() && !addr.IsLinkLocalUnicast() && !addr.IsLoopback() {
				nic.IPv6CIDRs = append(nic.IPv6CIDRs, fmt.Sprintf("%s/%d", addr, ua.OnLinkPrefixLength))
			}
		}
		t := nic.Target()
		if !isV6 && !t.LocalV4.IsValid() {
			return PinnedTarget{}, fmt.Errorf("adapter ifIndex=%d has no usable IPv4 unicast address", ifIndex)
		}
		if isV6 && !t.LocalV6.IsValid() {
			return PinnedTarget{}, fmt.Errorf("adapter ifIndex=%d has no global IPv6 unicast address", ifIndex)
		}
		return t, nil
	}
	return PinnedTarget{}, fmt.Errorf("adapter ifIndex=%d not found", ifIndex)
}

func pinSocketV4(fd windows.Handle, ifIndex uint32) error {
	if ifIndex == 0 {
		return errors.New("invalid IPv4 interface index 0")
	}
	var b [4]byte
	binary.BigEndian.PutUint32(b[:], ifIndex)
	netOrder := binary.LittleEndian.Uint32(b[:])
	return windows.SetsockoptInt(fd, windows.IPPROTO_IP, ipUnicastIF, int(netOrder))
}

func pinSocketV6(fd windows.Handle, ifIndex6 uint32) error {
	if ifIndex6 == 0 {
		return errors.New("invalid IPv6 interface index 0")
	}
	return windows.SetsockoptInt(fd, windows.IPPROTO_IPV6, ipv6UnicastIF, int(ifIndex6))
}

func disableUDPConnReset(fd windows.Handle) error {
	var newBehavior uint32
	var bytesReturned uint32
	return windows.WSAIoctl(
		fd,
		windows.SIO_UDP_CONNRESET,
		(*byte)(unsafe.Pointer(&newBehavior)),
		uint32(unsafe.Sizeof(newBehavior)),
		nil,
		0,
		&bytesReturned,
		nil,
		0,
	)
}

func controlPin(ifIndex uint32, isV6 bool, isUDP bool) func(network, address string, c syscall.RawConn) error {
	return func(network, address string, c syscall.RawConn) error {
		var sockErr error
		if err := c.Control(func(fd uintptr) {
			h := windows.Handle(fd)
			if isV6 {
				sockErr = pinSocketV6(h, ifIndex)
			} else {
				sockErr = pinSocketV4(h, ifIndex)
			}
			if sockErr != nil {
				return
			}
			if isUDP {
				sockErr = disableUDPConnReset(h)
			}
		}); err != nil {
			return err
		}
		return sockErr
	}
}

func resolveTCPNetwork(network, addr string) string {
	if network == "tcp4" || network == "tcp6" {
		return network
	}
	if host, _, err := net.SplitHostPort(addr); err == nil {
		if ip, perr := netip.ParseAddr(host); perr == nil && ip.Is6() {
			return "tcp6"
		}
	}
	return "tcp4"
}

func (d *SystemDialer) DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error) {
	network = resolveTCPNetwork(network, addr)
	isV6 := network == "tcp6"
	target, err := lookupAdapterTarget(ifIndex, isV6)
	if err != nil {
		return nil, err
	}
	return d.DialTCPTarget(ctx, target, network, addr)
}

func (d *SystemDialer) DialTCPTarget(ctx context.Context, target PinnedTarget, network, addr string) (net.Conn, error) {
	network = resolveTCPNetwork(network, addr)
	isV6 := network == "tcp6"

	var ifIdx uint32
	var localIP netip.Addr
	if isV6 {
		ifIdx = target.IfIndex6
		if ifIdx == 0 {
			ifIdx = target.IfIndex
		}
		localIP = target.LocalV6
		if !localIP.IsValid() || !localIP.Is6() {
			return nil, errors.New("cannot dial tcp6: chosen adapter has no global IPv6 address")
		}
	} else {
		ifIdx = target.IfIndex
		localIP = target.LocalV4
		if !localIP.IsValid() || !localIP.Is4() {
			return nil, errors.New("cannot dial tcp4: chosen adapter has no IPv4 unicast address")
		}
	}
	if ifIdx == 0 {
		return nil, errors.New("cannot dial: invalid interface index 0")
	}

	timeout := d.Timeout
	if timeout <= 0 {
		timeout = defaultDialTimeout
	}
	dialer := &net.Dialer{
		Timeout:   timeout,
		LocalAddr: &net.TCPAddr{IP: localIP.AsSlice(), Port: 0},
		Control:   controlPin(ifIdx, isV6, false),
	}
	conn, err := dialer.DialContext(ctx, network, addr)
	if err != nil {
		return nil, err
	}
	if tc, ok := conn.(*net.TCPConn); ok {
		_ = tc.SetNoDelay(true)
		_ = tc.SetKeepAlive(true)
		_ = tc.SetKeepAlivePeriod(30 * time.Second)
	}
	return conn, nil
}

func (d *SystemDialer) ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error) {
	isV6 := network == "udp6"
	if !isV6 {
		network = "udp4"
	}
	target, err := lookupAdapterTarget(ifIndex, isV6)
	if err != nil {
		return nil, err
	}
	return d.ListenUDPTarget(ctx, target, network)
}

func (d *SystemDialer) ListenUDPTarget(ctx context.Context, target PinnedTarget, network string) (net.PacketConn, error) {
	isV6 := network == "udp6"
	var ifIdx uint32
	var localIP netip.Addr
	if isV6 {
		network = "udp6"
		ifIdx = target.IfIndex6
		if ifIdx == 0 {
			ifIdx = target.IfIndex
		}
		localIP = target.LocalV6
		if !localIP.IsValid() || !localIP.Is6() {
			return nil, errors.New("cannot listen udp6: chosen adapter has no global IPv6 address")
		}
	} else {
		network = "udp4"
		ifIdx = target.IfIndex
		localIP = target.LocalV4
		if !localIP.IsValid() || !localIP.Is4() {
			return nil, errors.New("cannot listen udp4: chosen adapter has no IPv4 unicast address")
		}
	}
	if ifIdx == 0 {
		return nil, errors.New("cannot listen udp: invalid interface index 0")
	}

	laddr := net.JoinHostPort(localIP.String(), "0")
	lc := &net.ListenConfig{
		Control: controlPin(ifIdx, isV6, true),
	}
	return lc.ListenPacket(ctx, network, laddr)
}
