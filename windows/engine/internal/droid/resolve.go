package droid

import (
	"errors"
	"net/netip"
	"sync"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
)

// Why a flow is refused. TCP gets a reset, UDP is dropped.
var (
	ErrUnattributed = errors.New("flow owner unknown")
	ErrUnrouted     = errors.New("flow owner has no route")
	ErrBlocked      = errors.New("route is waiting for its network")
	ErrNotUnicast   = errors.New("multicast or broadcast destination")
	ErrUnsupported  = errors.New("protocol not routed")
)

// DNS attribution values for the snapshot.
const (
	DNSPerApp    = "per_app"
	DNSFallback  = "fallback"
	dotPort      = 853
	dnsPort      = 53
	protoICMP    = 1
	protoTCP     = 6
	protoUDP     = 17
	protoICMPv6  = 58
	uidUnknown   = -1
	uidCacheTrim = 2
)

type uidKey struct {
	proto    uint8
	src, dst netip.AddrPort
}

type uidEntry struct {
	uid     int
	expires time.Time
}

// uidCache remembers the owner of a 5-tuple for a short while (a retried SYN or a second
// lookup for the same flow does not cross into Kotlin again).
type uidCache struct {
	mu  sync.Mutex
	ttl time.Duration
	max int
	m   map[uidKey]uidEntry
}

func newUIDCache(ttl time.Duration, max int) *uidCache {
	return &uidCache{ttl: ttl, max: max, m: map[uidKey]uidEntry{}}
}

func (u *uidCache) get(k uidKey, now time.Time) (int, bool) {
	u.mu.Lock()
	defer u.mu.Unlock()
	e, ok := u.m[k]
	if !ok || now.After(e.expires) {
		return 0, false
	}
	return e.uid, true
}

func (u *uidCache) put(k uidKey, uid int, now time.Time) {
	u.mu.Lock()
	defer u.mu.Unlock()
	if len(u.m) >= u.max {
		for key, e := range u.m {
			if now.After(e.expires) {
				delete(u.m, key)
			}
		}
		if len(u.m) >= u.max {
			u.m = make(map[uidKey]uidEntry, u.max/uidCacheTrim)
		}
	}
	u.m[k] = uidEntry{uid: uid, expires: now.Add(u.ttl)}
}

func (u *uidCache) clear() {
	u.mu.Lock()
	u.m = map[uidKey]uidEntry{}
	u.mu.Unlock()
}

func (u *uidCache) len() int {
	u.mu.Lock()
	defer u.mu.Unlock()
	return len(u.m)
}

// ownerUID asks Android who owns the flow (cached). -1 when unknown. It is called from the
// stack's per-flow goroutines, never from the packet loop.
func (c *Core) ownerUID(proto uint8, src, dst netip.AddrPort) int {
	now := c.opt.Now()
	k := uidKey{proto, src, dst}
	if uid, ok := c.uids.get(k, now); ok {
		return uid
	}
	p := c.platform()
	if p == nil {
		return uidUnknown
	}
	uid := uidUnknown
	func() {
		defer func() {
			if r := recover(); r != nil {
				uid = uidUnknown
			}
		}()
		uid = p.OwnerUID(int(proto), src.Addr().String(), int(src.Port()), dst.Addr().String(), int(dst.Port()))
	}()
	if uid >= 0 {
		c.uids.put(k, uid, now)
	} else {
		uid = uidUnknown
	}
	return uid
}

// routeForUIDLocked returns the active route of the app with this UID (apps sharing a UID are
// routed together; the newest active route wins).
func (c *Core) routeForUIDLocked(uid int) (SavedRoute, bool) {
	if uid < 0 {
		return SavedRoute{}, false
	}
	var best SavedRoute
	found := false
	for _, r := range c.store.Routes {
		if r.Active && r.UID == uid && (!found || r.SavedAt > best.SavedAt) {
			best, found = r, true
		}
	}
	return best, found
}

// laneUsableLocked: the route's network is present, usable and still the route's network.
func (c *Core) laneUsableLocked(r SavedRoute) (Network, bool) {
	n, ok := findNetwork(c.nets, r.Iface)
	if !ok || !n.Usable() {
		return Network{}, false
	}
	if r.Network != nil {
		if id := n.Identity(); id != nil && *id != *r.Network {
			return Network{}, false
		}
	}
	return n, true
}

// Resolve implements netstack.FlowResolver for flows arriving from the VPN.
func (c *Core) Resolve(proto uint8, src, dst netip.AddrPort) (netstack.Decision, error) {
	if proto == protoICMP || proto == protoICMPv6 {
		return c.resolveEcho(dst.Addr().Unmap())
	}
	if proto != protoTCP && proto != protoUDP {
		c.stats.unsupported.Add(1)
		return netstack.Decision{}, ErrUnsupported
	}
	dstIP := dst.Addr().Unmap()
	c.mu.RLock()
	nets := c.nets
	c.mu.RUnlock()
	if isNotUnicast(dstIP, nets) {
		c.stats.droppedMulticast.Add(1)
		return netstack.Decision{}, ErrNotUnicast
	}

	uid := c.ownerUID(proto, src, dst)

	c.mu.RLock()
	defer c.mu.RUnlock()
	route, routed := c.routeForUIDLocked(uid)
	port := dst.Port()
	if !routed {
		if port == dnsPort || (proto == protoTCP && port == dotPort) {
			return c.dnsFallbackLocked(port == dnsPort)
		}
		if uid < 0 {
			c.stats.unattributed.Add(1)
			return netstack.Decision{}, ErrUnattributed
		}
		c.stats.unrouted.Add(1)
		return netstack.Decision{}, ErrUnrouted
	}
	if route.Waiting {
		c.stats.blocked.Add(1)
		return netstack.Decision{}, ErrBlocked
	}
	lane, ok := c.laneUsableLocked(route)
	if !ok {
		c.stats.blocked.Add(1)
		return netstack.Decision{}, ErrBlocked
	}
	c.markSeen(route.App, c.opt.Now())

	if port == dnsPort {
		c.stats.dnsPerApp.Add(1)
		c.stats.lastDNS.Store(DNSPerApp)
		pd := c.dnsMgr.ResolvePolicy(dns.PolicyInput{
			Bound: true, BoundIface: lane.Iface, BoundTarget: lane.Target(), BoundNICDNS: lane.DNS,
		})
		return c.decision(lane, route, uid, lane.HasGlobalIPv6(), pd.Servers), nil
	}

	out, lan := chooseEgress(lane, c.nets, dstIP)
	v6 := out.HasGlobalIPv6() || (lan && dstIP.Is6())
	return c.decision(out, route, uid, v6, nil), nil
}

// resolveEcho resolves a ping. Android names the owner of TCP and UDP flows only, so the app
// behind a ping is unknown. It can only be one of the apps in the VPN, which are the apps with an
// active route. The ping leaves when every one of them would send it through the same network.
// It gets no answer while one of them is waiting (the ping could be from that app) or when they
// use different networks (it could leave through the wrong one).
func (c *Core) resolveEcho(dst netip.Addr) (netstack.Decision, error) {
	c.mu.RLock()
	defer c.mu.RUnlock()
	if isNotUnicast(dst, c.nets) {
		c.stats.droppedMulticast.Add(1)
		return netstack.Decision{}, ErrNotUnicast
	}
	var out Network
	var lan bool
	var from SavedRoute
	uids := map[int]bool{}
	for _, r := range c.store.Routes {
		if !r.Active || uids[r.UID] {
			continue
		}
		route, ok := c.routeForUIDLocked(r.UID)
		if !ok {
			// An active route without a known UID: its app may be the sender.
			c.stats.unattributed.Add(1)
			return netstack.Decision{}, ErrUnattributed
		}
		lane, ok := c.laneUsableLocked(route)
		if route.Waiting || !ok {
			c.stats.blocked.Add(1)
			return netstack.Decision{}, ErrBlocked
		}
		egress, viaLAN := chooseEgress(lane, c.nets, dst)
		if len(uids) > 0 && egress.index != out.index {
			c.stats.unattributed.Add(1)
			return netstack.Decision{}, ErrUnattributed
		}
		uids[r.UID] = true
		out, lan, from = egress, viaLAN, route
	}
	if len(uids) == 0 {
		c.stats.unattributed.Add(1)
		return netstack.Decision{}, ErrUnattributed
	}
	v6 := out.HasGlobalIPv6() || (lan && dst.Is6())
	if len(uids) == 1 {
		c.markSeen(from.App, c.opt.Now())
		return c.decision(out, from, from.UID, v6, nil), nil
	}
	t := out.Target()
	return netstack.Decision{IfaceName: out.Iface, IfIndex: t.IfIndex, IfIndex6: t.IfIndex6,
		LocalV4: t.LocalV4, LocalV6: t.LocalV6, HasGlobalV6: v6}, nil
}

func (c *Core) decision(n Network, r SavedRoute, uid int, v6 bool, servers []string) netstack.Decision {
	t := n.Target()
	return netstack.Decision{
		PID:         uint32(uid),
		Exe:         r.App,
		IfaceName:   n.Iface,
		IfIndex:     t.IfIndex,
		IfIndex6:    t.IfIndex6,
		LocalV4:     t.LocalV4,
		LocalV6:     t.LocalV6,
		HasGlobalV6: v6,
		BindingID:   r.App,
		IsBound:     true,
		IsDNS:       servers != nil,
		DNSServers:  servers,
	}
}

// dnsFallbackLocked routes a DNS query Android could not attribute to an app (the system
// resolver asks on the app's behalf): through the one network all active routes share, with
// that network's DNS setting, else through the default network and its resolvers. Private DNS
// (TCP 853) takes the same way to its own server.
func (c *Core) dnsFallbackLocked(plainDNS bool) (netstack.Decision, error) {
	var shared *Network
	sharedOK := true
	for _, r := range c.store.Routes {
		if !r.Active || r.Waiting {
			continue
		}
		n, ok := c.laneUsableLocked(r)
		if !ok {
			continue
		}
		if shared == nil {
			nn := n
			shared = &nn
		} else if shared.Iface != n.Iface {
			sharedOK = false
		}
	}
	var pd dns.PolicyDecision
	var chosen Network
	if shared != nil && sharedOK {
		chosen = *shared
		pd = c.dnsMgr.ResolvePolicy(dns.PolicyInput{
			Bound: true, BoundIface: chosen.Iface, BoundTarget: chosen.Target(), BoundNICDNS: chosen.DNS,
		})
	} else {
		def, ok := defaultNetwork(c.nets)
		if !ok {
			c.stats.blocked.Add(1)
			return netstack.Decision{}, ErrBlocked
		}
		chosen = def
		pd = c.dnsMgr.ResolvePolicy(dns.PolicyInput{
			DefaultIface: def.Iface, DefaultTarget: def.Target(), DefaultNICDNS: def.DNS,
		})
	}
	c.stats.dnsFallback.Add(1)
	c.stats.lastDNS.Store(DNSFallback)
	t := chosen.Target()
	d := netstack.Decision{
		IfaceName:   chosen.Iface,
		IfIndex:     t.IfIndex,
		IfIndex6:    t.IfIndex6,
		LocalV4:     t.LocalV4,
		LocalV6:     t.LocalV6,
		HasGlobalV6: chosen.HasGlobalIPv6(),
	}
	if plainDNS {
		d.IsDNS = true
		d.DNSServers = pd.Servers
	}
	return d, nil
}

// dnsAttribution is the snapshot's dns_attribution: how the last DNS query was routed.
func (c *Core) dnsAttribution() any {
	if v, ok := c.stats.lastDNS.Load().(string); ok {
		return v
	}
	return nil
}

var _ netstack.FlowResolver = (*Core)(nil)
