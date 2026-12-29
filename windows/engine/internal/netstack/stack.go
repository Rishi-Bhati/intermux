package netstack

import (
	"context"
	"errors"
	"io"
	"net"
	"net/netip"
	"strconv"
	"sync"
	"time"

	"gvisor.dev/gvisor/pkg/buffer"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/adapters/gonet"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv4"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv6"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/icmp"
	"gvisor.dev/gvisor/pkg/tcpip/transport/tcp"
	"gvisor.dev/gvisor/pkg/tcpip/transport/udp"
	"gvisor.dev/gvisor/pkg/waiter"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

const (
	defaultMaxTCPInFlight  = 1024
	defaultMaxTCPDials     = 512
	defaultTCPDialTimeout  = 10 * time.Second
	defaultMaxDNSInFlight  = 256
	defaultMaxICMPInFlight = 64
	natReapInterval        = 10 * time.Second
)

// Decision describes how a flow arriving on Wintun should be routed and accounted.
type Decision struct {
	PID         uint32
	Exe         string
	UserSID     string
	IfaceName   string
	IfIndex     uint32
	IfIndex6    uint32
	LocalV4     netip.Addr
	LocalV6     netip.Addr
	HasGlobalV6 bool
	BindingID   string
	IsBound     bool
	LimitKey    string // whose speed limits hold for the flow; "" for those of IfaceName
	IsDNS       bool
	DNSServers  []string
}

// Target returns a PinnedTarget for socket binding and interface pinning.
func (d Decision) Target() nics.PinnedTarget {
	idx6 := d.IfIndex6
	if idx6 == 0 {
		idx6 = d.IfIndex
	}
	return nics.PinnedTarget{
		IfIndex:  d.IfIndex,
		IfIndex6: idx6,
		LocalV4:  d.LocalV4,
		LocalV6:  d.LocalV6,
	}
}

// FlowResolver resolves an arriving Wintun flow to an egress Decision.
type FlowResolver interface {
	Resolve(proto uint8, src, dst netip.AddrPort) (Decision, error)
}

// Config configures a userspace gVisor network stack attached to a Wintun device.
type Config struct {
	Device         tun.Device
	RecreateTUN    func(context.Context) (tun.Device, error)
	OnTUNError     func(error)
	Resolver       FlowResolver
	Dialer         nics.OutboundDialer
	DNS            *dns.Manager
	Counters       *counters.Registry
	Shaping        *shaping.Manager
	UDPIdleTimeout time.Duration
	MaxTCPInFlight int
	MaxTCPDials    int
	TCPDialTimeout time.Duration
	// TrackFlows keeps a list of live flows so ResetFlows can end them (Android moves an app's
	// flows to a new network that way). Off on Windows.
	TrackFlows bool
}

// Stack wraps the gVisor TCP/IP stack, link endpoint, TCP/UDP/ICMP handlers, and NAT table.
type Stack struct {
	cfg       Config
	ctx       context.Context
	cancel    context.CancelFunc
	stk       *stack.Stack
	ep        *tunLinkEndpoint
	nat       *NATTable
	dialSem   chan struct{}
	dnsSem    chan struct{}
	icmpSem   chan struct{}
	closeMu   sync.Once
	reapWg    sync.WaitGroup
	flows     flowRegistry
	closedUDP closedUDPSet
}

// New initializes and starts the gVisor userspace network stack on cfg.Device.
func New(cfg Config) (*Stack, error) {
	if cfg.Device == nil {
		return nil, errors.New("netstack: Device is required")
	}
	if cfg.Resolver == nil {
		return nil, errors.New("netstack: Resolver is required")
	}
	if cfg.Dialer == nil {
		return nil, errors.New("netstack: Dialer is required")
	}
	if cfg.MaxTCPInFlight <= 0 {
		cfg.MaxTCPInFlight = defaultMaxTCPInFlight
	}
	if cfg.MaxTCPDials <= 0 {
		cfg.MaxTCPDials = defaultMaxTCPDials
	}
	if cfg.TCPDialTimeout <= 0 {
		cfg.TCPDialTimeout = defaultTCPDialTimeout
	}
	if cfg.UDPIdleTimeout <= 0 {
		cfg.UDPIdleTimeout = DefaultUDPIdleTimeout
	}

	ctx, cancel := context.WithCancel(context.Background())

	s := stack.New(stack.Options{
		NetworkProtocols: []stack.NetworkProtocolFactory{
			ipv4.NewProtocol,
			ipv6.NewProtocol,
		},
		TransportProtocols: []stack.TransportProtocolFactory{
			tcp.NewProtocol,
			udp.NewProtocol,
			icmp.NewProtocol4,
			icmp.NewProtocol6,
		},
	})

	sackOpt := tcpip.TCPSACKEnabled(true)
	_ = s.SetTransportProtocolOption(tcp.ProtocolNumber, &sackOpt)
	modOpt := tcpip.TCPModerateReceiveBufferOption(true)
	_ = s.SetTransportProtocolOption(tcp.ProtocolNumber, &modOpt)

	ns := &Stack{
		cfg:     cfg,
		ctx:     ctx,
		cancel:  cancel,
		stk:     s,
		nat:     NewNATTable(NATConfig{IdleTimeout: cfg.UDPIdleTimeout}),
		dialSem: make(chan struct{}, cfg.MaxTCPDials),
		dnsSem:  make(chan struct{}, defaultMaxDNSInFlight),
		icmpSem: make(chan struct{}, defaultMaxICMPInFlight),
	}

	tcpFwd := tcp.NewForwarder(s, 0, cfg.MaxTCPInFlight, ns.handleTCPRequest)
	s.SetTransportProtocolHandler(tcp.ProtocolNumber, tcpFwd.HandlePacket)
	s.SetTransportProtocolHandler(udp.ProtocolNumber, ns.handleUDP)
	s.SetTransportProtocolHandler(icmp.ProtocolNumber4, ns.handleICMPv4)
	s.SetTransportProtocolHandler(icmp.ProtocolNumber6, ns.handleICMPv6)

	ep := newTUNLinkEndpoint(ctx, cfg.Device, cfg.RecreateTUN, cfg.OnTUNError)
	ns.ep = ep

	const nicID = tcpip.NICID(1)
	if terr := s.CreateNIC(nicID, ep); terr != nil {
		cancel()
		s.Close()
		return nil, errors.New(terr.String())
	}
	if terr := s.SetPromiscuousMode(nicID, true); terr != nil {
		cancel()
		s.Close()
		return nil, errors.New(terr.String())
	}
	if terr := s.SetSpoofing(nicID, true); terr != nil {
		cancel()
		s.Close()
		return nil, errors.New(terr.String())
	}

	s.SetRouteTable([]tcpip.Route{
		{Destination: header.IPv4EmptySubnet, NIC: nicID},
		{Destination: header.IPv6EmptySubnet, NIC: nicID},
	})

	ns.reapWg.Add(1)
	go ns.natReapLoop()

	return ns, nil
}

// NAT returns the underlying UDP NAT table for inspection/diagnostics.
func (s *Stack) NAT() *NATTable {
	return s.nat
}

// Close tears down active NAT sessions, the link endpoint, and the gVisor stack.
func (s *Stack) Close() error {
	s.closeMu.Do(func() {
		s.cancel()
		for _, e := range s.nat.CloseAll() {
			e.Close()
		}
		if s.ep != nil {
			s.ep.Close()
		}
		if s.stk != nil {
			s.stk.Close()
		}
		s.reapWg.Wait()
	})
	return nil
}

func (s *Stack) natReapLoop() {
	defer s.reapWg.Done()
	ticker := time.NewTicker(natReapInterval)
	defer ticker.Stop()
	for {
		select {
		case <-s.ctx.Done():
			return
		case <-ticker.C:
			for _, e := range s.nat.SweepExpired() {
				e.Close()
			}
			s.closedUDP.sweep(s.nat.now())
		}
	}
}

func (s *Stack) dialTCP(ctx context.Context, dec Decision, network, addr string) (net.Conn, error) {
	if td, ok := s.cfg.Dialer.(nics.TargetDialer); ok {
		return td.DialTCPTarget(ctx, dec.Target(), network, addr)
	}
	idx := dec.IfIndex
	if network == "tcp6" && dec.IfIndex6 != 0 {
		idx = dec.IfIndex6
	}
	return s.cfg.Dialer.DialTCP(ctx, idx, network, addr)
}

func (s *Stack) listenUDP(ctx context.Context, dec Decision, network string) (net.PacketConn, error) {
	if td, ok := s.cfg.Dialer.(nics.TargetDialer); ok {
		return td.ListenUDPTarget(ctx, dec.Target(), network)
	}
	idx := dec.IfIndex
	if network == "udp6" && dec.IfIndex6 != 0 {
		idx = dec.IfIndex6
	}
	return s.cfg.Dialer.ListenUDP(ctx, idx, network)
}

func (s *Stack) handleTCPRequest(req *tcp.ForwarderRequest) {
	completed := false
	complete := func(sendReset bool) {
		if !completed {
			completed = true
			req.Complete(sendReset)
		}
	}
	defer complete(true)

	// Cap concurrent outbound dials so a SYN flood cannot exhaust goroutines/sockets,
	// releasing the dial slot once handshake/connect finishes.
	waitTimer := time.NewTimer(250 * time.Millisecond)
	select {
	case s.dialSem <- struct{}{}:
		waitTimer.Stop()
	case <-waitTimer.C:
		return
	case <-s.ctx.Done():
		waitTimer.Stop()
		return
	}
	dialHeld := true
	releaseDial := func() {
		if dialHeld {
			dialHeld = false
			<-s.dialSem
		}
	}
	defer releaseDial()

	id := req.ID()
	srcIP := netipAddrFromTCPIP(id.RemoteAddress)
	dstIP := netipAddrFromTCPIP(id.LocalAddress)
	if !srcIP.IsValid() || !dstIP.IsValid() {
		return
	}
	src := netip.AddrPortFrom(srcIP, id.RemotePort)
	dst := netip.AddrPortFrom(dstIP, id.LocalPort)

	dec, err := s.cfg.Resolver.Resolve(6, src, dst)
	if err != nil {
		return
	}

	// Port 53 TCP goes to the DNS forwarder (section 5.1).
	if dec.IsDNS || dst.Port() == 53 {
		if s.cfg.DNS == nil {
			return
		}
		dialCtx, cancel := context.WithTimeout(s.ctx, s.cfg.TCPDialTimeout)
		upConn, derr := s.cfg.DNS.DialTCPTarget(dialCtx, dec.Target(), dec.DNSServers)
		cancel()
		if derr != nil {
			return
		}
		var wq waiter.Queue
		ep, terr := req.CreateEndpoint(&wq)
		if terr != nil {
			_ = upConn.Close()
			return
		}
		complete(false)
		releaseDial()

		configureTCPEndpoint(ep)
		client := gonet.NewTCPConn(&wq, ep)
		defer client.Close()
		defer s.trackFlow(dec, func() { ep.Abort(); _ = upConn.Close() })()

		var flow *counters.FlowTracker
		if s.cfg.Counters != nil {
			flow = s.cfg.Counters.FlowStart(dec.IfaceName, dec.BindingID, dec.PID)
			defer flow.Close()
		}
		_ = relayTCPWithAccounting(s.ctx, client, upConn, nil, nil, flow)
		return
	}

	// Refuse IPv6 TCP SYN immediately with RST if chosen adapter has no global IPv6.
	if dstIP.Is6() && !dec.HasGlobalV6 {
		return
	}

	netName := "tcp4"
	if dstIP.Is6() {
		netName = "tcp6"
	}
	targetAddr := net.JoinHostPort(dstIP.String(), strconv.Itoa(int(dst.Port())))
	dialCtx, cancel := context.WithTimeout(s.ctx, s.cfg.TCPDialTimeout)
	remote, err := s.dialTCP(dialCtx, dec, netName, targetAddr)
	cancel()
	if err != nil {
		return
	}
	defer remote.Close()

	if tc, ok := remote.(*net.TCPConn); ok {
		_ = tc.SetNoDelay(true)
		_ = tc.SetKeepAlive(true)
		_ = tc.SetKeepAlivePeriod(30 * time.Second)
	}

	var wq waiter.Queue
	ep, terr := req.CreateEndpoint(&wq)
	if terr != nil {
		return
	}
	complete(false)
	releaseDial()

	configureTCPEndpoint(ep)
	client := gonet.NewTCPConn(&wq, ep)
	defer client.Close()
	defer s.trackFlow(dec, func() { ep.Abort(); _ = remote.Close() })()

	var flow *counters.FlowTracker
	if s.cfg.Counters != nil {
		flow = s.cfg.Counters.FlowStart(dec.IfaceName, dec.BindingID, dec.PID)
		defer flow.Close()
	}

	downLim, upLim := s.limits(dec)

	_ = relayTCPWithAccounting(s.ctx, client, remote, downLim, upLim, flow)
}

// limits are the speed limits of a flow, nil without any.
func (s *Stack) limits(dec Decision) (down, up *shaping.DynamicLimiter) {
	if !dec.IsBound || s.cfg.Shaping == nil {
		return nil, nil
	}
	key := dec.LimitKey
	if key == "" {
		key = dec.IfaceName
	}
	grp := s.cfg.Shaping.GetOrCreate(key)
	return grp.Down, grp.Up
}

func configureTCPEndpoint(ep tcpip.Endpoint) {
	ep.SocketOptions().SetKeepAlive(true)
	ep.SocketOptions().SetDelayOption(false) // TCP_NODELAY
	idle := tcpip.KeepaliveIdleOption(30 * time.Second)
	_ = ep.SetSockOpt(&idle)
	intvl := tcpip.KeepaliveIntervalOption(10 * time.Second)
	_ = ep.SetSockOpt(&intvl)
	_ = ep.SetSockOptInt(tcpip.KeepaliveCountOption, 5)
}

func relayTCPWithAccounting(
	ctx context.Context,
	client *gonet.TCPConn,
	remote net.Conn,
	downLim, upLim *shaping.DynamicLimiter,
	flow *counters.FlowTracker,
) error {
	type closeWriter interface {
		CloseWrite() error
	}
	var addRX, addTX func(int64)
	if flow != nil {
		addRX = flow.AddRX
		addTX = flow.AddTX
	}

	done := make(chan error, 2)
	go func() {
		r := shaping.WrapReader(ctx, remote, downLim, addRX)
		_, err := io.Copy(client, r)
		if err != nil {
			_ = client.Close()
			_ = remote.Close()
		} else {
			_ = client.CloseWrite()
		}
		done <- err
	}()
	go func() {
		w := shaping.WrapWriter(ctx, remote, upLim, addTX)
		_, err := io.Copy(w, client)
		if err != nil {
			_ = client.Close()
			_ = remote.Close()
		} else if cw, ok := remote.(closeWriter); ok {
			_ = cw.CloseWrite()
		}
		done <- err
	}()

	var firstErr error
	for i := 0; i < 2; i++ {
		select {
		case err := <-done:
			if firstErr == nil && err != nil {
				firstErr = err
			}
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	return firstErr
}

func (s *Stack) handleUDP(id stack.TransportEndpointID, pkt *stack.PacketBuffer) bool {
	srcIP := netipAddrFromTCPIP(id.RemoteAddress)
	dstIP := netipAddrFromTCPIP(id.LocalAddress)
	if !srcIP.IsValid() || !dstIP.IsValid() {
		return false
	}
	src := netip.AddrPortFrom(srcIP, id.RemotePort)
	dst := netip.AddrPortFrom(dstIP, id.LocalPort)
	payload := pkt.Data().AsRange().ToSlice()

	// Port 53 UDP goes to the DNS forwarder.
	if dst.Port() == 53 {
		if s.cfg.DNS == nil {
			return false
		}
		select {
		case s.dnsSem <- struct{}{}:
			go func() {
				defer func() { <-s.dnsSem }()
				s.handleUDPDNS(src, dst, payload)
			}()
		default:
			s.nat.RecordDrop()
		}
		return true
	}

	invoking := func() []byte {
		netSlice := pkt.NetworkHeader().Slice()
		transSlice := pkt.TransportHeader().Slice()
		b := make([]byte, len(netSlice)+len(transSlice)+len(payload))
		n := copy(b, netSlice)
		n += copy(b[n:], transSlice)
		copy(b[n:], payload)
		return b
	}

	key := NATKey{Src: src, Dst: dst}

	// A session ResetFlows ended: tell the app its connection is gone (see closedUDPSet).
	if s.closedUDP.take(key, s.nat.now()) {
		if dstIP.Is6() {
			s.writeICMPv6DstUnreachable(dstIP, srcIP, header.ICMPv6PortUnreachable, invoking())
		} else {
			s.writeICMPv4DstUnreachable(dstIP, srcIP, header.ICMPv4PortUnreachable, invoking())
		}
		return true
	}

	// Capture invoking raw IPv6 packet if needed for ICMPv6 unreachable.
	var invokingV6 []byte
	if dstIP.Is6() {
		invokingV6 = invoking()
	}

	entry, isNew, evicted := s.nat.LookupOrCreate(key)
	if evicted != nil {
		evicted.Close()
	}

	queued, sendCh, doneCh, dropped := entry.EnqueueOrSend(payload, s.nat.now())
	if dropped {
		s.nat.RecordDrop()
	} else if !queued && sendCh != nil {
		select {
		case sendCh <- payload:
		case <-doneCh:
		default:
			s.nat.RecordDrop()
		}
	}

	if isNew {
		go s.initUDPSession(key, entry, invokingV6)
	}
	return true
}

func (s *Stack) handleUDPDNS(src, dst netip.AddrPort, payload []byte) {
	dec, err := s.cfg.Resolver.Resolve(17, src, dst)
	if err != nil {
		return
	}
	reply, err := s.cfg.DNS.ForwardUDPTarget(s.ctx, payload, dec.Target(), dec.DNSServers)
	if err != nil {
		return
	}
	if s.cfg.Counters != nil {
		flow := s.cfg.Counters.FlowStart(dec.IfaceName, dec.BindingID, dec.PID)
		flow.AddTX(int64(len(payload)))
		flow.AddRX(int64(len(reply)))
		flow.Close()
	}
	s.writeUDPReply(dst, src, reply)
}

func (s *Stack) initUDPSession(key NATKey, entry *NATEntry, invokingV6 []byte) {
	dec, err := s.cfg.Resolver.Resolve(17, key.Src, key.Dst)
	if err != nil {
		s.nat.RemoveIfSame(key, entry)
		return
	}

	// If chosen adapter lacks global IPv6, drop IPv6 UDP and reply with ICMPv6 Destination Unreachable.
	if key.Dst.Addr().Is6() && !dec.HasGlobalV6 {
		s.nat.RemoveIfSame(key, entry)
		if len(invokingV6) > 0 {
			s.writeICMPv6DstUnreachable(key.Dst.Addr(), key.Src.Addr(), header.ICMPv6NetworkUnreachable, invokingV6)
		}
		return
	}

	netName := "udp4"
	if key.Dst.Addr().Is6() {
		netName = "udp6"
	}
	remote, err := s.listenUDP(s.ctx, dec, netName)
	if err != nil {
		s.nat.RemoveIfSame(key, entry)
		return
	}

	sessCtx, sessCancel := context.WithCancel(s.ctx)
	var flow *counters.FlowTracker
	if s.cfg.Counters != nil {
		flow = s.cfg.Counters.FlowStart(dec.IfaceName, dec.BindingID, dec.PID)
	}

	queued, sendCh, ok := entry.Activate(remote, flow, sessCancel, s.nat.now(), DefaultSendQueueSize)
	if !ok {
		sessCancel()
		_ = remote.Close()
		if flow != nil {
			flow.Close()
		}
		return
	}

	downLim, upLim := s.limits(dec)

	dstAddr := &net.UDPAddr{IP: key.Dst.Addr().AsSlice(), Port: int(key.Dst.Port())}

	untrack := s.trackFlow(dec, func() {
		s.closedUDP.add(key, s.nat.now())
		s.nat.RemoveIfSame(key, entry)
	})

	// TX goroutine: drains queued pending packets in order, then reads sendCh.
	go func() {
		defer untrack()
		defer s.nat.RemoveIfSame(key, entry)
		sendOne := func(pkt []byte) bool {
			if upLim != nil {
				if err := upLim.WaitDatagram(sessCtx, len(pkt)); err != nil {
					return false
				}
			}
			if _, werr := remote.WriteTo(pkt, dstAddr); werr != nil {
				return false
			}
			entry.Touch(s.nat.now())
			if flow != nil {
				flow.AddTX(int64(len(pkt)))
			}
			return true
		}

		for _, pkt := range queued {
			if !sendOne(pkt) {
				return
			}
		}
		for {
			select {
			case <-sessCtx.Done():
				return
			case pkt := <-sendCh:
				if !sendOne(pkt) {
					return
				}
			}
		}
	}()

	// RX goroutine: reads remote replies and injects them back into Wintun via gVisor.
	go func() {
		defer s.nat.RemoveIfSame(key, entry)
		buf := make([]byte, 65535)
		for {
			n, _, rerr := remote.ReadFrom(buf)
			if rerr != nil {
				return
			}
			if downLim != nil {
				if err := downLim.WaitDatagram(sessCtx, n); err != nil {
					return
				}
			}
			entry.Touch(s.nat.now())
			s.writeUDPReply(key.Dst, key.Src, buf[:n])
			if flow != nil {
				flow.AddRX(int64(n))
			}
		}
	}()
}

func (s *Stack) writeUDPReply(from, to netip.AddrPort, payload []byte) {
	raw, netProto, err := BuildUDPPacket(from, to, payload)
	if err != nil {
		return
	}
	_ = s.stk.WriteRawPacket(1, netProto, buffer.MakeWithData(raw))
}

func (s *Stack) writeICMPv6DstUnreachable(srcIP, dstIP netip.Addr, code header.ICMPv6Code, invoking []byte) {
	raw, err := BuildICMPv6DstUnreachable(srcIP, dstIP, code, invoking)
	if err != nil {
		return
	}
	_ = s.stk.WriteRawPacket(1, header.IPv6ProtocolNumber, buffer.MakeWithData(raw))
}

func (s *Stack) writeICMPv4DstUnreachable(srcIP, dstIP netip.Addr, code header.ICMPv4Code, invoking []byte) {
	raw, err := BuildICMPv4DstUnreachable(srcIP, dstIP, code, invoking)
	if err != nil {
		return
	}
	_ = s.stk.WriteRawPacket(1, header.IPv4ProtocolNumber, buffer.MakeWithData(raw))
}

func (s *Stack) isLocalTUNAddr(addr netip.Addr) bool {
	d := s.ep.Device()
	if d == nil {
		return false
	}
	addr = addr.Unmap()
	if addr.Is4() {
		v4 := d.AddrV4()
		if v4.IsValid() && v4.Addr().Is4() {
			if addr == v4.Addr() {
				return true
			}
			b := v4.Addr().As4()
			b[3] = 2
			if addr == netip.AddrFrom4(b) {
				return true
			}
		}
		return false
	}
	if addr.Is6() {
		v6 := d.AddrV6()
		if v6.IsValid() && v6.Addr().Is6() {
			if addr == v6.Addr() {
				return true
			}
			b := v6.Addr().As16()
			b[15] = 2
			if addr == netip.AddrFrom16(b) {
				return true
			}
		}
	}
	return false
}

func (s *Stack) handleICMPv4(id stack.TransportEndpointID, pkt *stack.PacketBuffer) bool {
	h := header.ICMPv4(pkt.TransportHeader().Slice())
	if len(h) < header.ICMPv4MinimumSize || h.Type() != header.ICMPv4Echo {
		return false
	}
	srcIP := netipAddrFromTCPIP(id.RemoteAddress)
	dstIP := netipAddrFromTCPIP(id.LocalAddress)
	if !srcIP.Is4() || !dstIP.Is4() {
		return false
	}
	ident := h.Ident()
	seq := h.Sequence()
	ttl := header.IPv4(pkt.NetworkHeader().Slice()).TTL()
	payload := pkt.Data().AsRange().ToSlice()

	// Reply locally when pinging the Wintun adapter or its gateway address.
	if s.isLocalTUNAddr(dstIP) {
		raw, err := BuildICMPv4EchoReply(dstIP, srcIP, 64, ident, seq, payload)
		if err == nil {
			_ = s.stk.WriteRawPacket(1, header.IPv4ProtocolNumber, buffer.MakeWithData(raw))
		}
		return true
	}

	select {
	case s.icmpSem <- struct{}{}:
		go func() {
			defer func() { <-s.icmpSem }()
			dec, err := s.cfg.Resolver.Resolve(1, netip.AddrPortFrom(srcIP, 0), netip.AddrPortFrom(dstIP, 0))
			if err != nil {
				return
			}
			rTTL, rPayload, ok := s.echoV4(dec, dstIP, ttl, payload)
			if !ok {
				return
			}
			raw, rerr := BuildICMPv4EchoReply(dstIP, srcIP, rTTL, ident, seq, rPayload)
			if rerr != nil {
				return
			}
			_ = s.stk.WriteRawPacket(1, header.IPv4ProtocolNumber, buffer.MakeWithData(raw))
		}()
	default:
	}
	return true
}

func (s *Stack) handleICMPv6(id stack.TransportEndpointID, pkt *stack.PacketBuffer) bool {
	h := header.ICMPv6(pkt.TransportHeader().Slice())
	if len(h) < header.ICMPv6EchoMinimumSize || h.Type() != header.ICMPv6EchoRequest {
		return false
	}
	srcIP := netipAddrFromTCPIP(id.RemoteAddress)
	dstIP := netipAddrFromTCPIP(id.LocalAddress)
	if !srcIP.Is6() || !dstIP.Is6() {
		return false
	}
	ident := h.Ident()
	seq := h.Sequence()
	hopLimit := header.IPv6(pkt.NetworkHeader().Slice()).HopLimit()
	payload := pkt.Data().AsRange().ToSlice()

	if s.isLocalTUNAddr(dstIP) {
		raw, err := BuildICMPv6EchoReply(dstIP, srcIP, 64, ident, seq, payload)
		if err == nil {
			_ = s.stk.WriteRawPacket(1, header.IPv6ProtocolNumber, buffer.MakeWithData(raw))
		}
		return true
	}

	netSlice := pkt.NetworkHeader().Slice()
	transSlice := pkt.TransportHeader().Slice()
	invoking := make([]byte, len(netSlice)+len(transSlice)+len(payload))
	n := copy(invoking, netSlice)
	n += copy(invoking[n:], transSlice)
	copy(invoking[n:], payload)

	select {
	case s.icmpSem <- struct{}{}:
		go func() {
			defer func() { <-s.icmpSem }()
			dec, err := s.cfg.Resolver.Resolve(58, netip.AddrPortFrom(srcIP, 0), netip.AddrPortFrom(dstIP, 0))
			if err != nil {
				return
			}
			if !dec.HasGlobalV6 || !s.canEchoV6(dec) {
				s.writeICMPv6DstUnreachable(dstIP, srcIP, header.ICMPv6NetworkUnreachable, invoking)
				return
			}
			rHops, rPayload, ok := s.echoV6(dec, dstIP, hopLimit, payload)
			if !ok {
				return
			}
			raw, rerr := BuildICMPv6EchoReply(dstIP, srcIP, rHops, ident, seq, rPayload)
			if rerr != nil {
				return
			}
			_ = s.stk.WriteRawPacket(1, header.IPv6ProtocolNumber, buffer.MakeWithData(raw))
		}()
	default:
	}
	return true
}
