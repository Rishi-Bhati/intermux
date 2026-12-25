package dns

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"path"
	"strings"
	"sync"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
)

const (
	MaxServers = 4
	Auto       = "auto"
	Keep       = "keep"
	ProbeQID   = 0x494D
)

var (
	PublicFallback = []string{"1.1.1.1", "9.9.9.9"}
	Presets        = map[string][]string{
		"cloudflare": {"1.1.1.1", "1.0.0.1"},
		"google":     {"8.8.8.8", "8.8.4.4"},
		"quad9":      {"9.9.9.9", "149.112.112.112"},
	}
)

// Dialer abstracts pinned outbound TCP/UDP creation for DNS forwarding and probing.
type Dialer interface {
	DialTCP(ctx context.Context, ifIndex uint32, network, addr string) (net.Conn, error)
	ListenUDP(ctx context.Context, ifIndex uint32, network string) (net.PacketConn, error)
}

// Flush invalidates the Windows system DNS resolver cache (DnsFlushResolverCache).
func Flush() {
	FlushSystemCache()
}

// IsDNSClientService reports whether exePath is the Windows DNS Client service (svchost.exe).
func IsDNSClientService(exePath string) bool {
	fwd := strings.ToLower(strings.ReplaceAll(strings.TrimSpace(exePath), `\`, "/"))
	if fwd == "" {
		return false
	}
	fwd = path.Clean(fwd)
	return fwd == "c:/windows/system32/svchost.exe" || strings.HasSuffix(fwd, "/windows/system32/svchost.exe")
}

// PolicyInput holds the inputs needed to decide upstream DNS servers and egress adapter.
type PolicyInput struct {
	Bound         bool
	BoundIface    string
	BoundPolicy   string // the name the servers were stored under; "" for BoundIface
	BoundTarget   nics.PinnedTarget
	BoundNICDNS   []string
	DefaultIface  string
	DefaultTarget nics.PinnedTarget
	DefaultNICDNS []string
	ExePath       string
}

// PolicyDecision is the resolved egress target and upstream DNS server list for a port-53 query.
type PolicyDecision struct {
	Iface     string
	Target    nics.PinnedTarget
	Servers   []string
	IsDefault bool
	IsSvchost bool
}

// ValidateServer validates a single upstream IPv4 DNS server address.
func ValidateServer(raw string) (string, error) {
	addr, err := netip.ParseAddr(strings.TrimSpace(raw))
	if err != nil || !addr.Is4() {
		return "", fmt.Errorf("DNS server %q must be a valid IPv4 address", raw)
	}
	if addr.IsLoopback() || addr.IsLinkLocalUnicast() || addr.IsLinkLocalMulticast() ||
		addr.IsMulticast() || addr.IsUnspecified() || addr.String() == "255.255.255.255" {
		return "", fmt.Errorf("DNS server %q is not a valid unicast upstream address", raw)
	}
	b := addr.As4()
	if b[0] >= 240 {
		return "", fmt.Errorf("DNS server %q is in reserved IPv4 range", raw)
	}
	return addr.String(), nil
}

// ValidateServers validates 1..4 unique IPv4 DNS server strings.
func ValidateServers(servers []string) ([]string, error) {
	if len(servers) == 0 || len(servers) > MaxServers {
		return nil, fmt.Errorf("provide 1 to %d DNS servers", MaxServers)
	}
	seen := make(map[string]struct{}, len(servers))
	out := make([]string, 0, len(servers))
	for _, s := range servers {
		norm, err := ValidateServer(s)
		if err != nil {
			return nil, err
		}
		if _, dup := seen[norm]; dup {
			continue
		}
		seen[norm] = struct{}{}
		out = append(out, norm)
	}
	return out, nil
}

func validateAdapterUpstream(raw string, allowV6 bool) (string, bool) {
	addr, err := netip.ParseAddr(strings.TrimSpace(raw))
	if err != nil {
		return "", false
	}
	if addr.Is4() {
		norm, verr := ValidateServer(raw)
		return norm, verr == nil
	}
	if !allowV6 || !addr.Is6() {
		return "", false
	}
	if addr.IsLoopback() || addr.IsLinkLocalUnicast() || addr.IsLinkLocalMulticast() ||
		addr.IsMulticast() || addr.IsUnspecified() || addr.IsPrivate() {
		return "", false
	}
	return addr.String(), true
}

func dedupUpstreams(allowV6 bool, lists ...[]string) []string {
	seen := make(map[string]struct{})
	var out []string
	for _, list := range lists {
		for _, s := range list {
			norm, ok := validateAdapterUpstream(s, allowV6)
			if !ok {
				continue
			}
			if _, exists := seen[norm]; exists {
				continue
			}
			seen[norm] = struct{}{}
			out = append(out, norm)
		}
	}
	return out
}

// BuildProbeQuery builds the 17-byte root-NS DNS query (QID=0x494D).
func BuildProbeQuery() []byte {
	return []byte{
		0x49, 0x4D, // ID = 0x494D ("IM")
		0x01, 0x00, // Flags: RD=1
		0x00, 0x01, // QDCOUNT = 1
		0x00, 0x00, // ANCOUNT = 0
		0x00, 0x00, // NSCOUNT = 0
		0x00, 0x00, // ARCOUNT = 0
		0x00,       // QNAME = "."
		0x00, 0x02, // QTYPE = NS (2)
		0x00, 0x01, // QCLASS = IN (1)
	}
}

// IsValidProbeReply returns true if reply is a valid DNS response for BuildProbeQuery (NOERROR or NXDOMAIN).
func IsValidProbeReply(reply []byte) bool {
	if len(reply) < 12 {
		return false
	}
	qid := binary.BigEndian.Uint16(reply[0:2])
	flags := binary.BigEndian.Uint16(reply[2:4])
	if qid != ProbeQID {
		return false
	}
	if flags&0x8000 == 0 {
		return false
	}
	rcode := flags & 0x000F
	return rcode == 0 || rcode == 3
}

// OrderServers returns answering servers first (preserving order), followed by non-answering servers.
func OrderServers(candidates, answering []string) []string {
	ansSet := make(map[string]struct{}, len(answering))
	for _, a := range answering {
		ansSet[a] = struct{}{}
	}
	first := make([]string, 0, len(candidates))
	rest := make([]string, 0, len(candidates))
	for _, c := range candidates {
		if _, ok := ansSet[c]; ok {
			first = append(first, c)
		} else {
			rest = append(rest, c)
		}
	}
	return append(first, rest...)
}

// BindingConfig stores resolved upstream servers for an interface.
type BindingConfig struct {
	Servers   []string
	Automatic bool
}

// Manager manages per-interface DNS policies, probing, and port-53 forwarding.
type Manager struct {
	mu      sync.RWMutex
	dialer  Dialer
	configs map[string]BindingConfig
}

// NewManager initializes a DNS Manager.
func NewManager(dialer Dialer) *Manager {
	return &Manager{
		dialer:  dialer,
		configs: make(map[string]BindingConfig),
	}
}

// SetPolicy stores DNS configuration for iface and flushes the system's DNS cache.
func (m *Manager) SetPolicy(iface string, servers []string, automatic bool) {
	cp := append([]string(nil), servers...)
	m.mu.Lock()
	m.configs[iface] = BindingConfig{Servers: cp, Automatic: automatic}
	m.mu.Unlock()
	FlushSystemCache()
}

// ClearPolicy removes per-interface DNS configuration.
func (m *Manager) ClearPolicy(iface string) {
	m.mu.Lock()
	delete(m.configs, iface)
	m.mu.Unlock()
}

// HasPolicy reports whether iface has an explicit DNS override stored.
func (m *Manager) HasPolicy(iface string) ([]string, bool) {
	m.mu.RLock()
	cfg, ok := m.configs[iface]
	m.mu.RUnlock()
	if !ok || len(cfg.Servers) == 0 {
		return nil, false
	}
	return append([]string(nil), cfg.Servers...), true
}

// ServersFor returns configured servers for iface, falling back to fallbackServers or PublicFallback.
func (m *Manager) ServersFor(iface string, fallbackServers []string) []string {
	if configured, ok := m.HasPolicy(iface); ok {
		return configured
	}
	if len(fallbackServers) > 0 {
		return append([]string(nil), fallbackServers...)
	}
	return append([]string(nil), PublicFallback...)
}

// ResolvePolicy determines which adapter and upstream DNS servers should serve a DNS query:
//   - Unbound processes and svchost.exe (DNS Client) use the default adapter's DNS servers,
//     falling back to 1.1.1.1 / 9.9.9.9, pinned to the default adapter.
//   - Bound processes use the binding's configured DNS setting (or that adapter's own DNS servers
//     when automatic/unconfigured), pinned to the bound adapter.
func (m *Manager) ResolvePolicy(in PolicyInput) PolicyDecision {
	svchost := IsDNSClientService(in.ExePath)
	if !in.Bound || svchost {
		allowV6 := in.DefaultTarget.LocalV6.IsValid()
		servers := dedupUpstreams(allowV6, in.DefaultNICDNS, PublicFallback)
		if len(servers) == 0 {
			servers = append([]string(nil), PublicFallback...)
		}
		return PolicyDecision{
			Iface:     in.DefaultIface,
			Target:    in.DefaultTarget,
			Servers:   servers,
			IsDefault: true,
			IsSvchost: svchost,
		}
	}

	policy := in.BoundPolicy
	if policy == "" {
		policy = in.BoundIface
	}
	if configured, ok := m.HasPolicy(policy); ok {
		return PolicyDecision{
			Iface:   in.BoundIface,
			Target:  in.BoundTarget,
			Servers: configured,
		}
	}

	allowV6 := in.BoundTarget.LocalV6.IsValid()
	servers := dedupUpstreams(allowV6, in.BoundNICDNS, PublicFallback)
	if len(servers) == 0 {
		servers = append([]string(nil), PublicFallback...)
	}
	return PolicyDecision{
		Iface:   in.BoundIface,
		Target:  in.BoundTarget,
		Servers: servers,
	}
}

// Snapshot returns current DNS server lists per interface.
func (m *Manager) Snapshot() map[string][]string {
	m.mu.RLock()
	defer m.mu.RUnlock()
	out := make(map[string][]string, len(m.configs))
	for k, v := range m.configs {
		out[k] = append([]string(nil), v.Servers...)
	}
	return out
}

// ProbeServers sends root-NS UDP queries pinned to ifIndex and returns answering servers.
func (m *Manager) ProbeServers(ctx context.Context, ifIndex uint32, servers []string, timeout time.Duration) []string {
	if m.dialer == nil || len(servers) == 0 {
		return nil
	}
	if timeout <= 0 {
		timeout = 1500 * time.Millisecond
	}
	query := BuildProbeQuery()
	var mu sync.Mutex
	ansSet := make(map[string]bool, len(servers))
	var wg sync.WaitGroup

	for _, srv := range servers {
		srv := srv
		wg.Add(1)
		go func() {
			defer wg.Done()
			udpNet := "udp4"
			if addr, err := netip.ParseAddr(srv); err == nil && addr.Is6() {
				udpNet = "udp6"
			}
			pc, err := m.dialer.ListenUDP(ctx, ifIndex, udpNet)
			if err != nil {
				return
			}
			defer pc.Close()
			_ = pc.SetDeadline(time.Now().Add(timeout))
			dst, err := net.ResolveUDPAddr(udpNet, net.JoinHostPort(srv, "53"))
			if err != nil {
				return
			}
			if _, err := pc.WriteTo(query, dst); err != nil {
				return
			}
			buf := make([]byte, 512)
			n, _, err := pc.ReadFrom(buf)
			if err != nil {
				return
			}
			if IsValidProbeReply(buf[:n]) {
				mu.Lock()
				ansSet[srv] = true
				mu.Unlock()
			}
		}()
	}
	wg.Wait()

	answering := make([]string, 0, len(ansSet))
	for _, s := range servers {
		if ansSet[s] {
			answering = append(answering, s)
		}
	}
	return answering
}

func (m *Manager) listenUDP(ctx context.Context, target nics.PinnedTarget, network string) (net.PacketConn, error) {
	if td, ok := m.dialer.(nics.TargetDialer); ok {
		return td.ListenUDPTarget(ctx, target, network)
	}
	idx := target.IfIndex
	if network == "udp6" && target.IfIndex6 != 0 {
		idx = target.IfIndex6
	}
	return m.dialer.ListenUDP(ctx, idx, network)
}

func (m *Manager) dialTCP(ctx context.Context, target nics.PinnedTarget, network, addr string) (net.Conn, error) {
	if td, ok := m.dialer.(nics.TargetDialer); ok {
		return td.DialTCPTarget(ctx, target, network, addr)
	}
	idx := target.IfIndex
	if network == "tcp6" && target.IfIndex6 != 0 {
		idx = target.IfIndex6
	}
	return m.dialer.DialTCP(ctx, idx, network, addr)
}

// ForwardUDP forwards a raw port-53 DNS datagram to the first responsive upstream server over ifIndex.
func (m *Manager) ForwardUDP(ctx context.Context, payload []byte, ifIndex uint32, upstreams []string) ([]byte, error) {
	return m.ForwardUDPTarget(ctx, payload, nics.PinnedTarget{IfIndex: ifIndex}, upstreams)
}

// ForwardUDPTarget forwards a raw port-53 DNS datagram using a bound/pinned TargetDialer socket.
func (m *Manager) ForwardUDPTarget(ctx context.Context, payload []byte, target nics.PinnedTarget, upstreams []string) ([]byte, error) {
	if m.dialer == nil {
		return nil, errors.New("dns dialer unavailable")
	}
	if len(payload) < 2 {
		return nil, errors.New("truncated DNS query")
	}
	if len(upstreams) == 0 {
		upstreams = PublicFallback
	}
	txID := binary.BigEndian.Uint16(payload[:2])
	var lastErr error
	for _, srv := range upstreams {
		udpNet := "udp4"
		if addr, err := netip.ParseAddr(srv); err == nil && addr.Is6() {
			udpNet = "udp6"
		}
		pc, err := m.listenUDP(ctx, target, udpNet)
		if err != nil {
			lastErr = err
			continue
		}
		_ = pc.SetDeadline(time.Now().Add(2500 * time.Millisecond))
		dst, err := net.ResolveUDPAddr(udpNet, net.JoinHostPort(srv, "53"))
		if err != nil {
			_ = pc.Close()
			lastErr = err
			continue
		}
		if _, err := pc.WriteTo(payload, dst); err != nil {
			_ = pc.Close()
			lastErr = err
			continue
		}
		buf := make([]byte, 4096)
		n, _, err := pc.ReadFrom(buf)
		_ = pc.Close()
		if err != nil {
			lastErr = err
			continue
		}
		if n < 12 || binary.BigEndian.Uint16(buf[:2]) != txID {
			lastErr = errors.New("DNS response transaction ID mismatch")
			continue
		}
		return append([]byte(nil), buf[:n]...), nil
	}
	if lastErr == nil {
		lastErr = errors.New("all upstream DNS servers failed")
	}
	return nil, lastErr
}

// DialTCPTarget opens a pinned TCP connection to the first reachable upstream port-53 server.
func (m *Manager) DialTCPTarget(ctx context.Context, target nics.PinnedTarget, upstreams []string) (net.Conn, error) {
	if m.dialer == nil {
		return nil, errors.New("dns dialer unavailable")
	}
	if len(upstreams) == 0 {
		upstreams = PublicFallback
	}
	var lastErr error
	for _, srv := range upstreams {
		tcpNet := "tcp4"
		if addr, err := netip.ParseAddr(srv); err == nil && addr.Is6() {
			tcpNet = "tcp6"
		}
		c, err := m.dialTCP(ctx, target, tcpNet, net.JoinHostPort(srv, "53"))
		if err != nil {
			lastErr = err
			continue
		}
		return c, nil
	}
	if lastErr == nil {
		lastErr = errors.New("no upstream DNS server reachable over TCP")
	}
	return nil, lastErr
}

// RelayTCP copies framed RFC 1035 TCP DNS streams between clientConn and upConn with half-close support.
func RelayTCP(ctx context.Context, clientConn, upConn net.Conn) error {
	defer upConn.Close()
	type closeWriter interface {
		CloseWrite() error
	}
	errCh := make(chan error, 2)
	go func() {
		_, err := io.Copy(upConn, clientConn)
		if cw, ok := upConn.(closeWriter); ok {
			_ = cw.CloseWrite()
		}
		errCh <- err
	}()
	go func() {
		_, err := io.Copy(clientConn, upConn)
		if cw, ok := clientConn.(closeWriter); ok {
			_ = cw.CloseWrite()
		}
		errCh <- err
	}()

	var firstErr error
	for i := 0; i < 2; i++ {
		select {
		case err := <-errCh:
			if firstErr == nil && err != nil {
				firstErr = err
			}
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	return firstErr
}

// ForwardTCP relays framed RFC 1035 TCP port-53 messages between clientConn and an upstream DNS server.
func (m *Manager) ForwardTCP(ctx context.Context, clientConn net.Conn, ifIndex uint32, upstreams []string) error {
	upConn, err := m.DialTCPTarget(ctx, nics.PinnedTarget{IfIndex: ifIndex}, upstreams)
	if err != nil {
		return err
	}
	return RelayTCP(ctx, clientConn, upConn)
}
