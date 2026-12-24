package droid

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"sort"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
)

// Version is the engine version (the same as the Windows engine's; a test keeps them equal).
const Version = "3.0.0-beta.2.1"

// Log levels passed to Platform.Log (android.util.Log priorities).
const (
	LogDebug = 3
	LogInfo  = 4
	LogWarn  = 5
	LogError = 6
)

// Platform is what the engine needs from Android (implemented in Kotlin; see mobile.Platform).
type Platform interface {
	OwnerUID(proto int, srcIP string, srcPort int, dstIP string, dstPort int) int
	ApplyRoutedApps(packagesJSON string)
	HoldNetwork(transport string, hold bool)
	Notify(json string)
	Log(level int, msg string)
}

// Options are test seams; the zero value is production behaviour.
type Options struct {
	Now       func() time.Time
	Pin       pinFunc
	BootEpoch func() int64 // Unix seconds when the device booted
	VerifyURL string
	// AfterFunc schedules the next watcher pass while a lost network is in its grace time.
	AfterFunc func(d time.Duration, f func()) func() bool
	// Dialer replaces the pinned dialer (tests send traffic to local servers with it).
	Dialer nics.OutboundDialer
}

// Core is one running Android engine.
type Core struct {
	dataDir string
	opt     Options
	plat    atomic.Pointer[platformBox]

	mu           sync.RWMutex
	store        *Store
	nets         []Network
	netsKnown    bool
	missingSince map[string]time.Time
	needsSetup   bool
	otherVPN     bool
	simDetails   string // "ok" | "needs_permission" | "unsupported" | "" (not reported yet)
	graceStop    func() bool
	rates        rateTracker
	firstNetsAt  time.Time       // the first UpdateNetworks since Init
	seenUp       map[string]bool // lanes seen usable since Init

	vpnMu     sync.Mutex
	vpnDown   bool   // Android reported the VPN down, or the tun was detached
	vpnReason string // why (see vpn.go)
	applying  atomic.Bool
	reapply   atomic.Bool // send the allowed apps again even if they did not change

	reg      *netRegistry
	dialer   *netDialer
	out      nics.OutboundDialer // what the stack, DNS and verify dial with (dialer in production)
	dnsMgr   *dns.Manager
	counters *counters.Registry
	shaping  *shaping.Manager
	uids     *uidCache

	tunMu sync.Mutex
	dev   *FDDevice
	stk   atomic.Pointer[netstack.Stack]

	seenMu sync.Mutex
	seen   map[string]time.Time // app -> last time it had traffic

	stats engineStats

	syncMu    sync.Mutex
	syncing   bool
	syncDirty bool
	applied   []string // nil until the first ApplyRoutedApps
	held      map[string]bool
	resync    atomic.Bool // a new platform: send everything again
}

type platformBox struct{ p Platform }

type engineStats struct {
	unattributed     atomic.Uint64 // OwnerUID gave -1, or a ping while the routed apps use different networks
	unrouted         atomic.Uint64 // a UID without a route reached the VPN
	blocked          atomic.Uint64 // a route waits or its network is gone
	droppedMulticast atomic.Uint64
	unsupported      atomic.Uint64 // neither TCP, UDP nor a ping
	dnsPerApp        atomic.Uint64
	dnsFallback      atomic.Uint64
	lastDNS          atomic.Value // "per_app" | "fallback"
}

// New loads the saved state from dataDir. No tun is attached yet.
func New(dataDir string, p Platform, opt Options) (*Core, error) {
	if dataDir == "" {
		return nil, errors.New("data directory is required")
	}
	if opt.Now == nil {
		opt.Now = time.Now
	}
	if opt.Pin == nil {
		opt.Pin = platformPin
	}
	if opt.BootEpoch == nil {
		opt.BootEpoch = bootEpoch
	}
	if opt.VerifyURL == "" {
		opt.VerifyURL = DefaultVerifyURL
	}
	if opt.AfterFunc == nil {
		opt.AfterFunc = func(d time.Duration, f func()) func() bool { return time.AfterFunc(d, f).Stop }
	}
	c := &Core{
		dataDir:      dataDir,
		opt:          opt,
		missingSince: map[string]time.Time{},
		seenUp:       map[string]bool{},
		reg:          newNetRegistry(),
		counters:     counters.NewRegistry(),
		shaping:      shaping.NewManager(),
		uids:         newUIDCache(30*time.Second, 4096),
		seen:         map[string]time.Time{},
		held:         map[string]bool{},
	}
	c.plat.Store(&platformBox{p})
	c.dialer = &netDialer{reg: c.reg, pin: opt.Pin, timeout: 10 * time.Second}
	c.out = c.dialer
	if opt.Dialer != nil {
		c.out = opt.Dialer
	}
	c.dnsMgr = dns.NewManager(c.out)

	store, how := LoadStore(c.storePath())
	if how == "corrupt" {
		c.logf(LogWarn, "routes.json was unreadable; kept it as routes.json.bad and started empty")
	}
	// After a reboot, routes come back on their own only with route_on_start (as pins do on
	// Windows); an engine restart within the same boot keeps them.
	boot := opt.BootEpoch()
	if boot > 0 {
		rebooted := store.BootEpoch != 0 && absDiff(store.BootEpoch, boot) > bootTolerateSeconds
		if rebooted && !store.Settings.RouteOnStart {
			for i := range store.Routes {
				store.Routes[i].Active, store.Routes[i].Waiting = false, false
			}
		}
		store.BootEpoch = boot
	}
	c.store = store
	for iface, lo := range store.Lanes {
		c.applyLaneOptions(iface, lo)
	}
	c.saveLocked()
	return c, nil
}

func absDiff(a, b int64) int64 {
	if a > b {
		return a - b
	}
	return b - a
}

func (c *Core) storePath() string { return filepath.Join(c.dataDir, StoreFile) }

func (c *Core) platform() Platform {
	if b := c.plat.Load(); b != nil {
		return b.p
	}
	return nil
}

// SetPlatform replaces the platform (a re-Init from a new service instance). The next sync
// sends the allowed apps and the network holds again, since the new side has neither.
func (c *Core) SetPlatform(p Platform) {
	c.plat.Store(&platformBox{p})
	c.resync.Store(true)
}

func (c *Core) logf(level int, format string, args ...any) {
	if p := c.platform(); p != nil {
		func() {
			defer func() { _ = recover() }()
			p.Log(level, fmt.Sprintf(format, args...))
		}()
	}
}

// saveLocked writes the store; the caller holds c.mu (or is the only user).
func (c *Core) saveLocked() {
	data, err := json.MarshalIndent(c.store, "", "  ")
	if err == nil {
		err = WriteAtomic(c.storePath(), data)
	}
	if err != nil {
		c.logf(LogError, "could not save the routes: %v", err)
	}
}

// Start kicks off the first platform sync (the VPN comes up for routes kept from before).
func (c *Core) Start() { go c.syncPlatform() }

// ---- tun ---------------------------------------------------------------------------------

// AttachTun starts the stack on fd, or moves the running stack to fd (the VPN was rebuilt with
// another allowed list). The engine owns fd from now on.
func (c *Core) AttachTun(fd, mtu int) error {
	c.tunMu.Lock()
	defer c.tunMu.Unlock()
	if mtu <= 0 {
		mtu = DefaultMTU
	}
	if stk := c.stk.Load(); stk != nil && c.dev != nil {
		if err := c.dev.Attach(fd, mtu); err != nil {
			return err
		}
		stk.SetLinkMTU(uint32(mtu))
		c.setVPN(true, "")
		c.logf(LogInfo, "tun replaced (fd %d, mtu %d)", fd, mtu)
		return nil
	}
	dev := NewFDDevice(mtu, func(err error) { c.logf(LogWarn, "tun descriptor failed: %v", err) })
	if err := dev.Attach(fd, mtu); err != nil {
		_ = dev.Close()
		return err
	}
	stk, err := netstack.New(netstack.Config{
		Device:         dev,
		Resolver:       c,
		Dialer:         c.out,
		DNS:            c.dnsMgr,
		Counters:       c.counters,
		Shaping:        c.shaping,
		UDPIdleTimeout: 60 * time.Second,
		TrackFlows:     true,
	})
	if err != nil {
		_ = dev.Close()
		return fmt.Errorf("start the network stack: %w", err)
	}
	c.dev = dev
	c.stk.Store(stk)
	c.setVPN(true, "")
	c.logf(LogInfo, "tun attached (fd %d, mtu %d)", fd, mtu)
	return nil
}

// DetachTun stops the stack: the VPN went down.
func (c *Core) DetachTun() {
	c.tunMu.Lock()
	defer c.tunMu.Unlock()
	c.markVPNDown(ReasonStopped) // keeps a more specific reason Kotlin already gave
	if stk := c.stk.Swap(nil); stk != nil {
		_ = stk.Close()
	}
	if c.dev != nil {
		_ = c.dev.Close()
		c.dev = nil
	}
	c.uids.clear()
}

func (c *Core) tunAttached() bool {
	c.tunMu.Lock()
	defer c.tunMu.Unlock()
	return c.dev != nil && c.dev.Attached()
}

// Shutdown stops everything and saves the state.
func (c *Core) Shutdown() {
	c.DetachTun()
	c.mu.Lock()
	if c.graceStop != nil {
		c.graceStop()
		c.graceStop = nil
	}
	c.saveLocked()
	c.mu.Unlock()
	c.plat.Store(nil)
}

// resetUIDs ends the flows of these UIDs so the apps reconnect on their new path when reconnect_on_move is on.
func (c *Core) resetUIDs(uids []int) {
	c.mu.RLock()
	on := c.store.Settings.ReconnectOnMove
	c.mu.RUnlock()
	if !on {
		return
	}
	stk := c.stk.Load()
	if stk == nil || len(uids) == 0 {
		return
	}
	set := map[uint32]bool{}
	for _, u := range uids {
		if u >= 0 {
			set[uint32(u)] = true
		}
	}
	n := stk.ResetFlows(func(d netstack.Decision) bool { return d.IsBound && set[d.PID] })
	if n > 0 {
		c.logf(LogDebug, "reset %d flows", n)
	}
}

// ---- networks ----------------------------------------------------------------------------

// UpdateNetworks takes Kotlin's full list of networks and runs the network watcher.
func (c *Core) UpdateNetworks(text string) error {
	list, err := ParseNetworks(text)
	if err != nil {
		c.logf(LogError, "%v", err)
		return err
	}
	t := &txn{}
	c.mu.Lock()
	c.nets = c.reg.set(list)
	if !c.netsKnown {
		c.firstNetsAt = c.opt.Now()
	}
	c.netsKnown = true
	for _, n := range c.nets {
		c.counters.EnsureInterface(n.Iface)
		if n.Usable() {
			c.seenUp[n.Iface] = true
		}
	}
	before := c.storeJSONLocked()
	c.migrateSimRoutesLocked()
	c.watchLocked(t)
	c.rememberAdaptersLocked()
	if c.storeJSONLocked() != before {
		c.saveLocked()
	}
	c.mu.Unlock()
	c.finish(t)
	return nil
}

func (c *Core) storeJSONLocked() string {
	b, _ := json.Marshal(c.store)
	return string(b)
}

// rememberAdaptersLocked keeps what present networks look like and forgets memos no route uses.
func (c *Core) rememberAdaptersLocked() {
	usedSim := map[string]bool{}
	for _, n := range c.nets {
		c.store.rememberAdapter(n.Iface, n.Kind(), n.Identity(), n.LaneTitle())
		if id := n.Identity(); id != nil && isSimIdentity(*id) {
			c.store.Sims[*id] = n.LaneTitle()
			usedSim[*id] = true
		}
	}
	used := map[string]bool{}
	for _, r := range c.store.Routes {
		used[r.Iface] = true
		if r.Network != nil {
			usedSim[*r.Network] = true
		}
	}
	for _, r := range c.store.RecentlyRemoved {
		used[r.Route.Iface] = true
		if r.Route.Network != nil {
			usedSim[*r.Route.Network] = true
		}
	}
	for _, n := range c.nets {
		used[n.Iface] = true
	}
	for name := range c.store.Adapters {
		if !used[name] {
			delete(c.store.Adapters, name)
		}
	}
	for id := range c.store.Sims {
		if !usedSim[id] {
			delete(c.store.Sims, id)
		}
	}
}

// migrateSimRoutesLocked moves routes saved with a carrier name as their network identity to the
// SIM identity ("sim:<subId>") once Kotlin reports which SIM that carrier is. It matches by
// carrier when exactly one SIM has it. When several SIMs share the carrier, a route whose lane is
// up right now takes the SIM of that lane. Anything still ambiguous keeps its old identity.
func (c *Core) migrateSimRoutesLocked() {
	var sims []Network // one entry per SIM, live ones first so their lane wins
	seen := map[int]bool{}
	for _, pass := range []bool{false, true} {
		for _, n := range c.nets {
			if n.Transport != TransportCellular || n.SubID == nil || seen[*n.SubID] || n.Unavailable() != pass {
				continue
			}
			seen[*n.SubID] = true
			sims = append(sims, n)
		}
	}
	if len(sims) == 0 {
		return
	}
	fix := func(r *SavedRoute) {
		if r.Network == nil || isSimIdentity(*r.Network) {
			return
		}
		var match []Network
		for _, n := range sims {
			if n.Carrier != nil && *n.Carrier == *r.Network {
				match = append(match, n)
			}
		}
		pick := Network{}
		switch {
		case len(match) == 1:
			pick = match[0]
		case len(match) > 1:
			// The route's own lane, when it is one of them and is up.
			for _, n := range match {
				if n.Iface == r.Iface && !n.Unavailable() {
					pick = n
				}
			}
		}
		if id := pick.Identity(); id != nil && isSimIdentity(*id) {
			r.Network = copyStr(id)
		}
	}
	for i := range c.store.Routes {
		fix(&c.store.Routes[i])
	}
	for i := range c.store.RecentlyRemoved {
		fix(&c.store.RecentlyRemoved[i].Route)
	}
}

// ---- after a change ----------------------------------------------------------------------

// txn collects what must happen once c.mu is released.
type txn struct {
	resets  []int
	notices []Notice
	sync    bool
}

func (t *txn) reset(uid int) { t.resets = append(t.resets, uid); t.sync = true }

func (c *Core) finish(t *txn) {
	c.resetUIDs(t.resets)
	if p := c.platform(); p != nil {
		for _, n := range t.notices {
			b, _ := json.Marshal(map[string]any{"id": n.ID, "text": n.Text, "undo": n.Undo})
			func() {
				defer func() { _ = recover() }()
				p.Notify(string(b))
			}()
		}
	}
	c.syncPlatform()
}

// desiredLocked: the packages that must be in the VPN (active routes, waiting ones too so
// their traffic is blocked rather than leaked) and the transports to hold up.
func (c *Core) desiredLocked() ([]string, map[string]bool) {
	apps := []string{}
	seen := map[string]bool{}
	hold := map[string]bool{}
	for _, r := range c.store.Routes {
		if !r.Active {
			continue
		}
		if !seen[r.App] {
			seen[r.App] = true
			apps = append(apps, r.App)
		}
		if n, ok := findNetwork(c.nets, r.Iface); ok && n.Unavailable() {
			continue // a SIM that is not the default data SIM: nothing to keep up
		}
		if tr := c.transportOfLaneLocked(r.Iface); tr != "" {
			hold[tr] = true
		}
	}
	sort.Strings(apps)
	return apps, hold
}

func (c *Core) transportOfLaneLocked(iface string) string {
	if n, ok := findNetwork(c.nets, iface); ok {
		return n.Transport
	}
	if m, ok := c.store.Adapters[iface]; ok {
		return transportOfKind(m.Kind)
	}
	return ""
}

var holdTransports = []string{TransportCellular, TransportEthernet, TransportWiFi}

// syncPlatform brings Android in line with the routes: holds networks the routes use, applies
// the allowed-app list, then releases networks no route uses. Calls are serialized; a call made
// while another runs (including from inside a platform callback) is folded into it.
func (c *Core) syncPlatform() {
	c.syncMu.Lock()
	c.syncDirty = true
	if c.syncing {
		c.syncMu.Unlock()
		return
	}
	c.syncing = true
	for c.syncDirty {
		c.syncDirty = false
		c.syncMu.Unlock()
		c.syncOnce()
		c.syncMu.Lock()
	}
	c.syncing = false
	c.syncMu.Unlock()
}

func (c *Core) syncOnce() {
	p := c.platform()
	if p == nil {
		return
	}
	if c.resync.Swap(false) {
		c.applied = nil
		c.held = map[string]bool{}
	}
	if c.reapply.Swap(false) {
		c.applied = nil
	}
	c.mu.RLock()
	apps, hold := c.desiredLocked()
	c.mu.RUnlock()

	call := func(f func()) {
		defer func() {
			if r := recover(); r != nil {
				c.logf(LogError, "platform call failed: %v", r)
			}
		}()
		f()
	}
	// held is only touched here, and syncOnce never runs twice at once.
	for _, tr := range holdTransports {
		if hold[tr] && !c.held[tr] {
			c.held[tr] = true
			call(func() { p.HoldNetwork(tr, true) })
		}
	}
	if c.applied == nil || !equalStrings(c.applied, apps) {
		c.applied = apps
		b, _ := json.Marshal(apps)
		c.applying.Store(true)
		call(func() { p.ApplyRoutedApps(string(b)) })
		c.applying.Store(false)
	}
	for _, tr := range holdTransports {
		if !hold[tr] && c.held[tr] {
			delete(c.held, tr)
			call(func() { p.HoldNetwork(tr, false) })
		}
	}
}

func equalStrings(a, b []string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

// VPNConfig is what the VpnService needs to build the interface (the "vpn_config" op).
func (c *Core) VPNConfig() map[string]any {
	c.mu.RLock()
	defer c.mu.RUnlock()
	apps, _ := c.desiredLocked()
	var under []uint64
	seen := map[uint64]bool{}
	for _, r := range c.store.Routes {
		if !r.Active || r.Waiting {
			continue
		}
		if n, ok := findNetwork(c.nets, r.Iface); ok && n.Usable() && !seen[uint64(n.Handle)] {
			seen[uint64(n.Handle)] = true
			under = append(under, uint64(n.Handle))
		}
	}
	if under == nil {
		under = []uint64{}
	}
	out := Constants()
	out["apps"] = apps
	out["underlying"] = under
	out["dns"] = []string{DNSAddrV4.String(), DNSAddrV6.String()}
	out["ready"] = len(under) > 0
	return out
}

// ---- lane options ------------------------------------------------------------------------

func (c *Core) applyLaneOptions(iface string, lo LaneOptions) {
	switch v := lo.DNS.(type) {
	case []any:
		var servers []string
		for _, s := range v {
			if str, ok := s.(string); ok {
				servers = append(servers, str)
			}
		}
		if len(servers) > 0 {
			c.dnsMgr.SetPolicy(iface, servers, false)
		}
	default:
		c.dnsMgr.ClearPolicy(iface)
	}
	if lo.Down != nil || lo.Up != nil {
		if _, err := c.shaping.SetLimit(iface, lo.Down, lo.Up); err != nil {
			c.logf(LogWarn, "limit for %s: %v", iface, err)
		}
	}
}

// ---- traffic seen ------------------------------------------------------------------------

func (c *Core) markSeen(app string, now time.Time) {
	c.seenMu.Lock()
	c.seen[app] = now
	c.seenMu.Unlock()
}

func (c *Core) lastSeen(app string) time.Time {
	c.seenMu.Lock()
	defer c.seenMu.Unlock()
	return c.seen[app]
}

// background context for engine-initiated network work (verify, DNS probes).
func (c *Core) ctx() context.Context { return context.Background() }
