package engine

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"net/netip"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/netstack"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/socks"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

const (
	Version             = "3.0.0-beta.2.1"
	MaxAdoptionsPerUser = 20
	// MaxBindingsPerUser is far above real use.
	MaxBindingsPerUser = 256
	// MaxAbsentLimitsPerUser is how many adapters that are not there now a user may keep a limit for.
	MaxAbsentLimitsPerUser = 64
	DefaultVerifyURL    = "https://api.ipify.org"
)

var ErrInterfaceDown = errors.New("bound interface is down or unbindable")

// PIDResolver abstracts Windows IP Helper socket & process attribution for testing.
type PIDResolver interface {
	LookupTCP(srcIP netip.Addr, srcPort uint16, dstIP netip.Addr, dstPort uint16) (uint32, string, string, bool)
	LookupUDP(srcIP netip.Addr, srcPort uint16) (uint32, string, string, bool)
	InspectPID(pid uint32) (pidmap.ProcInfo, bool)
	SnapshotProcs() []pidmap.ProcInfo
	LivePIDs(pids []uint32) []uint32
	TerminatePIDs(pids []uint32, expectedSID string, force bool) ([]uint32, []uint32)
}

// RouteFlags are the per-route options shared by bindings, adoptions and pins.
type RouteFlags struct {
	// Restore keeps the route when its network goes away (traffic blocked, Waiting set) and
	// resumes it when the network returns. Without it the route is removed on loss.
	Restore bool `json:"restore"`
	// Network is the SSID the route is tied to, or nil for "this adapter, whatever it is on".
	Network *string `json:"network"`
	// Waiting is set while the route's network is gone; its traffic is blocked.
	Waiting bool `json:"waiting"`
}

// DefaultRouteFlags is used when a caller sends no flags: keep the route and block on loss,
// which is what the engine always did before flags existed.
func DefaultRouteFlags() RouteFlags { return RouteFlags{Restore: true} }

func (f RouteFlags) network() string {
	if f.Network == nil {
		return ""
	}
	return *f.Network
}

type BindingRecord struct {
	ID        string   `json:"id"`
	Iface     string   `json:"iface"`
	App       string   `json:"app"`
	AppName   string   `json:"app_name"`
	PIDs      []uint32 `json:"pids"`
	OwnerSID  string   `json:"owner_sid,omitempty"`
	CreatedAt string   `json:"created_at"`
	RouteFlags
	// LivePIDs is filled in by Status: every process this record routes right now.
	LivePIDs []uint32 `json:"live_pids"`
}

type AdoptionRecord struct {
	ID        string   `json:"id"`
	Iface     string   `json:"iface"`
	App       string   `json:"app"`
	AppName   string   `json:"app_name"`
	PIDs      []uint32 `json:"pids"`
	OwnerSID  string   `json:"owner_sid,omitempty"`
	CreatedAt string   `json:"created_at"`
	RouteFlags
	// LivePIDs is filled in by Status: every process this record routes right now.
	LivePIDs []uint32 `json:"live_pids"`
}

// PinRecord is a persistent executable rule: any process of OwnerSID running App is routed
// through Iface, also when it was started outside InterMux (route_on_start).
type PinRecord struct {
	ID        string `json:"id"`
	Iface     string `json:"iface"`
	App       string `json:"app"`
	AppName   string `json:"app_name"`
	OwnerSID  string `json:"owner_sid,omitempty"`
	CreatedAt string `json:"created_at"`
	RouteFlags
	// LivePIDs is filled in by Status: processes the pin routes right now.
	LivePIDs []uint32 `json:"live_pids"`
}

type VerifyResult struct {
	Iface    string  `json:"iface"`
	PublicIP *string `json:"public_ip"`
	Error    *string `json:"error"`
}

type SetDNSResult struct {
	Iface     string   `json:"iface"`
	Servers   []string `json:"servers"`
	Automatic bool     `json:"automatic"`
	Warnings  []string `json:"warnings"`
}

type Engine struct {
	tunSem chan struct{} // capacity-1 lock always acquired before mu when managing TUN/VPN lifecycle
	mu     sync.RWMutex

	mode        string // "wintun" or "socks"
	enforceSID  bool
	startedAt   time.Time
	verifyURL   string
	nicProvider nics.Provider
	dialer      nics.OutboundDialer
	pidLookup   PIDResolver
	vpnRouter   nics.VPNRouter
	tunOpener   func(tun.Config) (tun.Device, error)
	journalPath string
	journal     *journal.Journal
	logDir      string
	localUsers  func() ([]LocalUser, error)

	rules    *pidmap.RuleTable
	counters *counters.Registry
	shaping  *shaping.Manager
	limitMu  sync.Mutex // held while a limit is counted and set
	dnsMgr   *dns.Manager

	wintunEnabled   bool
	wintunMTU       uint32
	reconnectOnMove bool
	tunDev          tun.Device
	netStk          *netstack.Stack
	tunErr          string
	snapOnce        sync.Once

	bindings   map[string]*BindingRecord
	adoptions  map[string]*AdoptionRecord
	pins       map[string]*PinRecord
	vpnRoutes  map[string][]nics.VPNRouteHandle
	socksSrvs  map[string]*socks.Server // by settingsKey, like DNS servers and limits
	socksCreds map[string]socks.Credential

	now       func() time.Time
	bootID    string
	events    *EventRing
	watchOnce sync.Once

	statePath      string
	persist        atomic.Bool // set once the saved state has been loaded; saves before that would clobber it
	saveMu         sync.Mutex
	lastSaved      []byte

	ctx    context.Context
	cancel context.CancelFunc
}

type Config struct {
	Mode        string
	EnforceSID  bool
	NICProvider nics.Provider
	Dialer      nics.OutboundDialer
	PIDLookup   PIDResolver
	VPNRouter   nics.VPNRouter
	TUNOpener   func(tun.Config) (tun.Device, error)
	JournalPath string
	VerifyURL   string
	// StatePath is where routes survive service restarts; default routes-state.json beside the journal.
	StatePath string
	// ReconnectOnMove overrides the default reconnect_on_move setting (true) before any
	// persisted state is loaded. Used by tests.
	ReconnectOnMove *bool
	// LogDir is the folder that holds setup.log and logs\engine.log; "" when there are no logs.
	LogDir string
	// Users lists the accounts of this computer; the default asks Windows.
	Users func() ([]LocalUser, error)
	// Now is the clock (tests use a fake one).
	Now func() time.Time
}

func New(cfg Config) *Engine {
	if cfg.Mode == "" {
		cfg.Mode = "socks"
	}
	if cfg.NICProvider == nil {
		cfg.NICProvider = &nics.SystemProvider{ExcludeAdapterName: tun.DefaultAdapterName}
	}
	if cfg.Dialer == nil {
		cfg.Dialer = nics.NewSystemDialer()
	}
	if cfg.PIDLookup == nil {
		cfg.PIDLookup = pidmap.NewSystemLookup()
	}
	if cfg.VPNRouter == nil {
		cfg.VPNRouter = nics.SystemVPNRouter{}
	}
	if cfg.TUNOpener == nil {
		cfg.TUNOpener = tun.Open
	}
	if cfg.JournalPath == "" {
		cfg.JournalPath = journal.DefaultPath()
	}
	if cfg.VerifyURL == "" {
		cfg.VerifyURL = DefaultVerifyURL
	}
	if cfg.StatePath == "" {
		cfg.StatePath = filepath.Join(filepath.Dir(cfg.JournalPath), StateFileName)
	}
	if cfg.Users == nil {
		cfg.Users = systemUsers
	}
	if cfg.Now == nil {
		cfg.Now = time.Now
	}
	reconnectOnMove := true
	if cfg.ReconnectOnMove != nil {
		reconnectOnMove = *cfg.ReconnectOnMove
	}
	ctx, cancel := context.WithCancel(context.Background())
	e := &Engine{
		tunSem:          make(chan struct{}, 1),
		mode:            cfg.Mode,
		enforceSID:      cfg.EnforceSID,
		startedAt:       time.Now(),
		verifyURL:       cfg.VerifyURL,
		nicProvider:     cfg.NICProvider,
		dialer:          cfg.Dialer,
		pidLookup:       cfg.PIDLookup,
		vpnRouter:       cfg.VPNRouter,
		tunOpener:       cfg.TUNOpener,
		journalPath:     cfg.JournalPath,
		logDir:          cfg.LogDir,
		localUsers:      cfg.Users,
		rules:           pidmap.NewRuleTable(),
		counters:        counters.NewRegistry(),
		shaping:         shaping.NewManager(),
		dnsMgr:          dns.NewManager(cfg.Dialer),
		wintunMTU:       tun.DefaultMTU,
		reconnectOnMove: reconnectOnMove,
		bindings:         make(map[string]*BindingRecord),
		adoptions:        make(map[string]*AdoptionRecord),
		pins:             make(map[string]*PinRecord),
		now:              cfg.Now,
		bootID:           genHexID(8),
		events:           NewEventRing(EventRingSize),
		statePath:        cfg.StatePath,
		vpnRoutes:        make(map[string][]nics.VPNRouteHandle),
		socksSrvs:        make(map[string]*socks.Server),
		socksCreds:       make(map[string]socks.Credential),
		ctx:              ctx,
		cancel:           cancel,
	}
	go e.counters.Start(ctx)
	return e
}

func (e *Engine) lockTUN() {
	e.tunSem <- struct{}{}
}

func (e *Engine) lockTUNContext(ctx context.Context) bool {
	select {
	case e.tunSem <- struct{}{}:
		return true
	case <-ctx.Done():
		return false
	}
}

func (e *Engine) unlockTUN() {
	<-e.tunSem
}

// StartWintun recovers any stale crash-journal state, enables lazy capture mode, and
// records the requested MTU without creating the Wintun adapter until the first binding.
func (e *Engine) StartWintun(mtu uint32) error {
	e.lockTUN()
	defer e.unlockTUN()

	if err := journal.Recover(e.journalPath); err != nil {
		return fmt.Errorf("crash journal recovery failed: %w", err)
	}
	j, err := journal.Open(e.journalPath)
	if err != nil {
		return fmt.Errorf("cannot open crash journal: %w", err)
	}
	if mtu == 0 {
		mtu = tun.DefaultMTU
	}

	e.loadState()

	e.mu.Lock()
	e.journal = j
	e.mode = "wintun"
	e.wintunEnabled = true
	e.wintunMTU = mtu
	e.tunErr = ""
	hasActive := e.activeCountLocked() > 0
	e.mu.Unlock()

	e.snapOnce.Do(func() {
		go e.procSnapshotLoop()
	})
	e.watchOnce.Do(func() {
		go e.networkWatchLoop()
	})

	if hasActive {
		return e.ensureTUNUpLocked()
	}
	return nil
}

func (e *Engine) ensureJournalLocked() *journal.Journal {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.journal == nil && e.journalPath != "" {
		if j, err := journal.Open(e.journalPath); err == nil {
			e.journal = j
		}
	}
	return e.journal
}

func (e *Engine) ensureTUNUp() error {
	e.lockTUN()
	defer e.unlockTUN()
	return e.ensureTUNUpLocked()
}

func (e *Engine) ensureTUNUpLocked() error {
	e.mu.RLock()
	enabled := e.wintunEnabled
	up := e.tunDev != nil && e.netStk != nil
	mtu := e.wintunMTU
	e.mu.RUnlock()

	if !enabled || up {
		return nil
	}

	j := e.ensureJournalLocked()
	dev, err := e.openTUNDevice(mtu, j)
	if err != nil {
		e.setTUNError(err)
		return err
	}

	stk, err := netstack.New(netstack.Config{
		Device:      dev,
		RecreateTUN: e.recreateTUN,
		OnTUNError:  e.setTUNError,
		Resolver:    e,
		Dialer:      e.dialer,
		DNS:         e.dnsMgr,
		Counters:    e.counters,
		Shaping:     e.shaping,
		TrackFlows:  true,
	})
	if err != nil {
		_ = dev.Close()
		e.setTUNError(err)
		return err
	}

	e.mu.Lock()
	e.tunDev = dev
	e.netStk = stk
	e.tunErr = ""
	e.mu.Unlock()
	return nil
}

func (e *Engine) openTUNDevice(mtu uint32, j *journal.Journal) (tun.Device, error) {
	if mtu == 0 {
		mtu = tun.DefaultMTU
	}
	var ex4, ex6 []netip.Prefix
	if list, err := e.nicProvider.List(e.ctx, true); err == nil {
		for _, nic := range list {
			for _, c := range nic.IPv4CIDRs {
				if p, perr := netip.ParsePrefix(c); perr == nil {
					ex4 = append(ex4, p)
				}
			}
			for _, c := range nic.IPv6CIDRs {
				if p, perr := netip.ParsePrefix(c); perr == nil {
					ex6 = append(ex6, p)
				}
			}
		}
	}
	return e.tunOpener(tun.Config{
		AdapterName: tun.DefaultAdapterName,
		MTU:         mtu,
		ExcludeV4:   ex4,
		ExcludeV6:   ex6,
		EnableIPv6:  true,
		Journal:     j,
	})
}

func (e *Engine) recreateTUN(ctx context.Context) (tun.Device, error) {
	if !e.lockTUNContext(ctx) {
		return nil, ctx.Err()
	}
	defer e.unlockTUN()

	if e.ctx.Err() != nil {
		return nil, e.ctx.Err()
	}
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	e.mu.RLock()
	enabled := e.wintunEnabled
	mtu := e.wintunMTU
	active := e.activeCountLocked()
	e.mu.RUnlock()
	if !enabled || active == 0 {
		return nil, errors.New("capture adapter no longer active")
	}

	j := e.ensureJournalLocked()
	dev, err := e.openTUNDevice(mtu, j)
	if err != nil {
		return nil, err
	}
	e.mu.Lock()
	e.tunDev = dev
	e.tunErr = ""
	e.mu.Unlock()
	return dev, nil
}

func (e *Engine) setTUNError(err error) {
	e.mu.Lock()
	if err == nil {
		e.tunErr = ""
	} else {
		e.tunErr = err.Error()
	}
	e.mu.Unlock()
}

func (e *Engine) teardownTUNIfIdle() {
	e.lockTUN()
	defer e.unlockTUN()

	e.mu.RLock()
	idle := e.activeCountLocked() == 0
	e.mu.RUnlock()
	if !idle {
		return
	}
	e.teardownTUNLocked()
}

func (e *Engine) teardownTUNLocked() {
	e.mu.Lock()
	stk := e.netStk
	dev := e.tunDev
	e.netStk = nil
	e.tunDev = nil
	e.mu.Unlock()

	if stk != nil {
		_ = stk.Close()
	} else if dev != nil {
		_ = dev.Close()
	}
}

// ensureVPNRoutesForNIC gives nic the default routes it lacks. Windows drops them together with
// the adapter, so an adapter that came back needs them again, also under the same name.
func (e *Engine) ensureVPNRoutesForNIC(nic nics.NICInfo) error {
	e.lockTUN()
	defer e.unlockTUN()

	e.mu.RLock()
	enabled := e.wintunEnabled
	key := strings.ToLower(nic.Name)
	var handles, stale []nics.VPNRouteHandle
	for _, h := range e.vpnRoutes[key] {
		if h.LUID == nic.LUID {
			handles = append(handles, h)
		} else {
			stale = append(stale, h)
		}
	}
	e.mu.RUnlock()

	if !enabled || e.vpnRouter == nil {
		return nil
	}
	j := e.ensureJournalLocked()
	if len(stale) > 0 {
		// The adapter was created again: clear the old one's journal entries.
		_ = e.vpnRouter.RemoveDefaultRoutes(stale, j)
	}
	added, err := e.vpnRouter.EnsureDefaultRoutes(e.ctx, nic, j)
	for _, a := range added {
		handles = slices.DeleteFunc(handles, func(h nics.VPNRouteHandle) bool { return h.Prefix == a.Prefix })
		handles = append(handles, a)
	}
	e.mu.Lock()
	if len(handles) > 0 {
		e.vpnRoutes[key] = handles
	} else {
		delete(e.vpnRoutes, key)
	}
	e.mu.Unlock()
	return err
}

func (e *Engine) cleanupUnusedVPNRoutes() {
	e.lockTUN()
	defer e.unlockTUN()

	e.mu.Lock()
	active := make(map[string]bool)
	for _, b := range e.bindings {
		active[strings.ToLower(b.Iface)] = true
	}
	for _, a := range e.adoptions {
		active[strings.ToLower(a.Iface)] = true
	}
	for _, p := range e.pins {
		active[strings.ToLower(p.Iface)] = true
	}
	var toRemove [][]nics.VPNRouteHandle
	for k, handles := range e.vpnRoutes {
		if !active[k] {
			toRemove = append(toRemove, handles)
			delete(e.vpnRoutes, k)
		}
	}
	j := e.journal
	e.mu.Unlock()

	if e.vpnRouter != nil {
		for _, handles := range toRemove {
			_ = e.vpnRouter.RemoveDefaultRoutes(handles, j)
		}
	}
}

func (e *Engine) procSnapshotLoop() {
	ticker := time.NewTicker(500 * time.Millisecond)
	defer ticker.Stop()
	for {
		select {
		case <-e.ctx.Done():
			return
		case <-ticker.C:
			if snap := e.pidLookup.SnapshotProcs(); len(snap) > 0 {
				e.takeSnapshot(snap)
			}
		}
	}
}

// takeSnapshot brings the rules and counters up to date with the running processes.
func (e *Engine) takeSnapshot(procs []pidmap.ProcInfo) {
	e.rules.UpdateSnapshot(procs)
	e.counters.PrunePIDs(func(pid uint32) bool {
		_, alive := e.rules.Proc(pid)
		return alive
	})
}

// Close shuts down SOCKS5 listeners, gVisor netstack, VPN routes, and Wintun adapter cleanly.
func (e *Engine) Close() error {
	e.cancel()

	e.lockTUN()
	defer e.unlockTUN()

	e.mu.Lock()
	srvs := make([]*socks.Server, 0, len(e.socksSrvs))
	for _, s := range e.socksSrvs {
		srvs = append(srvs, s)
	}
	e.socksSrvs = make(map[string]*socks.Server)
	vpnMap := e.vpnRoutes
	e.vpnRoutes = make(map[string][]nics.VPNRouteHandle)
	j := e.journal
	e.mu.Unlock()

	for _, s := range srvs {
		_ = s.Close()
	}
	e.teardownTUNLocked()
	if e.vpnRouter != nil {
		for _, handles := range vpnMap {
			_ = e.vpnRouter.RemoveDefaultRoutes(handles, j)
		}
	}
	return nil
}

// EnforcesSID reports whether requests are checked against the caller's SID.
func (e *Engine) EnforcesSID() bool { return e.enforceSID }

func (e *Engine) Mode() string       { e.mu.RLock(); defer e.mu.RUnlock(); return e.mode }
func (e *Engine) UptimeSec() float64 { return time.Since(e.startedAt).Seconds() }
func (e *Engine) TunUp() bool        { e.mu.RLock(); defer e.mu.RUnlock(); return e.tunDev != nil }

func (e *Engine) ListInterfaces(includeAll bool) ([]nics.NICInfo, error) {
	return e.nicProvider.List(e.ctx, includeAll)
}

func (e *Engine) Status() map[string]any { return e.status("") }

// status is Status with the DNS servers, limits and proxies of the user sid.
func (e *Engine) status(sid string) map[string]any {
	e.mu.RLock()
	defer e.mu.RUnlock()

	members := e.rules.MembersByBinding()
	bindings := make([]BindingRecord, 0, len(e.bindings))
	for _, b := range e.bindings {
		view := *b
		view.LivePIDs = e.pidLookup.LivePIDs(liveMembers(members[b.ID], b.PIDs))
		bindings = append(bindings, view)
	}
	adoptions := make([]AdoptionRecord, 0, len(e.adoptions))
	for _, a := range e.adoptions {
		view := *a
		view.LivePIDs = e.pidLookup.LivePIDs(liveMembers(members[a.ID], a.PIDs))
		adoptions = append(adoptions, view)
	}
	pins := make([]PinRecord, 0, len(e.pins))
	for _, p := range e.pins {
		view := *p
		view.LivePIDs = e.pidLookup.LivePIDs(liveMembers(members[p.ID], nil))
		pins = append(pins, view)
	}
	socksPorts := make(map[string]int, len(e.socksSrvs))
	for iface, s := range ownSettings(e, e.socksSrvs, sid) {
		socksPorts[iface] = s.Port()
	}
	return map[string]any{
		"mode":          e.mode,
		"tun_up":        e.tunDev != nil,
		"tun_error":     e.tunErr,
		"bindings":      bindings,
		"adoptions":     adoptions,
		"pins":          pins,
		"settings":      map[string]any{"reconnect_on_move": e.reconnectOnMove},
		"events_boot":   e.bootID,
		"events_last":   e.events.LastID(),
		"dns":           ownSettings(e, e.dnsMgr.Snapshot(), sid),
		"limits":        ownSettings(e, e.shaping.Snapshot(), sid),
		"socks_proxies": socksPorts,
	}
}

// SetSettings updates persisted engine settings (currently reconnect_on_move). They are one for
// all users, see checkSharedLocked; a request that changes nothing is always fine.
func (e *Engine) SetSettings(reconnectOnMove *bool, caller Caller) (map[string]any, error) {
	e.mu.Lock()
	changed := false
	if reconnectOnMove != nil && e.reconnectOnMove != *reconnectOnMove {
		if err := e.checkSharedLocked(caller); err != nil {
			e.mu.Unlock()
			return nil, err
		}
		e.reconnectOnMove = *reconnectOnMove
		changed = true
	}
	cur := e.reconnectOnMove
	e.mu.Unlock()
	if changed {
		e.saveState()
	}
	return map[string]any{
		"settings": map[string]any{"reconnect_on_move": cur},
	}, nil
}

// liveMembers merges two PID lists into one sorted list without duplicates, never nil.
func liveMembers(a, b []uint32) []uint32 {
	out := make([]uint32, 0, len(a)+len(b))
	out = append(out, a...)
	out = append(out, b...)
	slices.Sort(out)
	return slices.Compact(out)
}

// appBaseName is the file name of a Windows path, also when tests run elsewhere.
func appBaseName(app string) string {
	return filepath.Base(strings.ReplaceAll(app, `\`, "/"))
}

func genHexID(nbytes int) string {
	b := make([]byte, nbytes)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

func (e *Engine) ensureSocksForIface(nic nics.NICInfo, bindingID, sid string) (int, *socks.Credential, error) {
	e.mu.Lock()
	defer e.mu.Unlock()
	key := e.settingsKey(nic.Name, sid)
	if srv, ok := e.socksSrvs[key]; ok {
		cred := e.socksCreds[key]
		return srv.Port(), &cred, nil
	}
	cred, err := socks.GenerateCredential()
	if err != nil {
		return 0, nil, err
	}
	srv, err := socks.StartServer(e.ctx, "127.0.0.1:0", nic.Name, key, nic.IfIndex, bindingID, cred, e.dialer, e.counters, e.shaping, e.dnsMgr)
	if err != nil {
		return 0, nil, err
	}
	e.socksSrvs[key] = srv
	e.socksCreds[key] = cred
	return srv.Port(), &cred, nil
}

// BindRegister registers a bound application/PIDs on iface with the default route flags.
func (e *Engine) BindRegister(
	id, iface, app string,
	pids []uint32,
	callerSID string,
	dnsMode any,
	limitDown, limitUp *float64,
	wantSocks bool,
) (map[string]any, error) {
	return e.BindRegisterFlags(id, iface, app, pids, Caller{SID: callerSID}, dnsMode, limitDown, limitUp, wantSocks, DefaultRouteFlags())
}

// BindRegisterFlags registers a bound application/PIDs on iface. Enforces same-SID ownership when enforceSID=true.
func (e *Engine) BindRegisterFlags(
	id, iface, app string,
	pids []uint32,
	caller Caller,
	dnsMode any,
	limitDown, limitUp *float64,
	wantSocks bool,
	flags RouteFlags,
) (map[string]any, error) {
	callerSID := caller.SID
	flags.Waiting = false
	nic, err := e.nicProvider.GetByName(e.ctx, iface)
	if err != nil {
		return nil, fmt.Errorf("not_found: %w", err)
	}
	if !nic.Up || !nic.Bindable {
		return nil, fmt.Errorf("not_bindable: interface %s is not up or bindable", iface)
	}
	if id == "" {
		id = "bind-" + genHexID(4)
	}
	if err := e.checkNewRouteID(id, callerSID); err != nil {
		return nil, err
	}
	e.mu.RLock()
	count := 0
	for _, b := range e.bindings {
		if b.ID != id && strings.EqualFold(b.OwnerSID, callerSID) {
			count++
		}
	}
	e.mu.RUnlock()
	if count >= MaxBindingsPerUser {
		return nil, fmt.Errorf("no_slot: maximum %d routed apps per user reached", MaxBindingsPerUser)
	}
	rule := pidmap.RouteRule{
		BindingID: id,
		Iface:     nic.Name,
		AppPath:   app,
		OwnerSID:  callerSID,
	}
	for _, pid := range pids {
		var procSID string
		if e.enforceSID {
			info, ok := e.pidLookup.InspectPID(pid)
			if !ok {
				return nil, fmt.Errorf("not_found: PID %d not found", pid)
			}
			procSID = info.UserSID
		}
		if err := e.rules.RegisterPID(pid, procSID, rule, e.enforceSID); err != nil {
			e.rules.UnregisterBinding(id)
			return nil, err
		}
	}
	if app != "" {
		e.rules.RegisterExe(app, rule)
	}

	var warnings []string
	setDNSApplied := false
	if dnsMode != nil && dnsMode != dns.Keep {
		res, derr := e.SetDNS(nic.Name, dnsMode, caller)
		if derr != nil {
			e.rules.UnregisterBinding(id)
			return nil, derr
		}
		setDNSApplied = true
		warnings = append(warnings, res.Warnings...)
	}
	setLimitApplied := false
	if limitDown != nil || limitUp != nil {
		if _, lerr := e.SetLimit(nic.Name, limitDown, limitUp, caller); lerr != nil {
			e.rules.UnregisterBinding(id)
			if setDNSApplied {
				e.dnsMgr.ClearPolicy(e.settingsKey(nic.Name, callerSID))
			}
			return nil, lerr
		}
		setLimitApplied = true
	}

	rec := &BindingRecord{
		ID:         id,
		Iface:      nic.Name,
		App:        app,
		AppName:    appBaseName(app),
		PIDs:       append([]uint32(nil), pids...),
		OwnerSID:   callerSID,
		CreatedAt:  e.now().UTC().Format(time.RFC3339),
		RouteFlags: flags,
	}
	view := *rec // rec may change as soon as others see it
	e.mu.Lock()
	e.bindings[id] = rec
	e.mu.Unlock()
	e.counters.EnsureInterface(nic.Name)
	e.counters.EnsureBinding(id)

	rollback := func() {
		e.mu.Lock()
		delete(e.bindings, id)
		key := e.settingsKey(nic.Name, callerSID)
		stillUsed := e.usedKeysLocked()[key]
		e.mu.Unlock()
		e.rules.UnregisterBinding(id)
		e.counters.RemoveBinding(id)
		if !stillUsed {
			if setDNSApplied {
				e.dnsMgr.ClearPolicy(key)
			}
			if setLimitApplied {
				e.shaping.Remove(key)
			}
		}
		e.cleanupUnusedVPNRoutes()
		e.teardownTUNIfIdle()
	}

	if err := e.ensureVPNRoutesForNIC(nic); err != nil {
		rollback()
		return nil, err
	}
	if err := e.ensureTUNUp(); err != nil {
		rollback()
		return nil, fmt.Errorf("capture adapter startup failed: %w", err)
	}

	var socksPort any
	var socksCred any
	if wantSocks || e.Mode() == "socks" {
		port, cred, serr := e.ensureSocksForIface(nic, id, callerSID)
		if serr != nil {
			rollback()
			return nil, serr
		}
		socksPort = port
		socksCred = cred
	}
	dns.Flush()
	e.saveState()
	return map[string]any{
		"binding":    view,
		"socks_port": socksPort,
		"socks_auth": socksCred,
		"warnings":   warnings,
	}, nil
}

// BindUnregister removes a binding by id or (iface, app), checking callerSID ownership.
func (e *Engine) BindUnregister(id, iface, app, callerSID string) (map[string]any, error) {
	e.mu.Lock()
	var target *BindingRecord
	if id != "" {
		target = e.bindings[id]
	} else {
		// Two users may route the same app on the same adapter: only the caller's own counts.
		for _, b := range e.bindings {
			if b.Iface == iface && strings.EqualFold(b.App, app) && e.callerOwns(b.OwnerSID, callerSID) {
				target = b
				break
			}
		}
	}
	if target == nil {
		e.mu.Unlock()
		return map[string]any{"removed": false, "id": id}, nil
	}
	if e.enforceSID && callerSID != "" && target.OwnerSID != "" && !strings.EqualFold(target.OwnerSID, callerSID) {
		e.mu.Unlock()
		return nil, errors.New("permission_denied: binding belongs to another user")
	}
	delete(e.bindings, target.ID)
	e.mu.Unlock()

	e.rules.UnregisterBinding(target.ID)
	e.resetBindingFlows(target.ID)
	e.counters.RemoveBinding(target.ID)
	e.cleanupUnusedVPNRoutes()
	e.teardownTUNIfIdle()
	dns.Flush()
	e.saveState()
	return map[string]any{"removed": true, "id": target.ID}, nil
}

// AdoptPIDs shifts already-running PIDs (and same-SID children) onto iface without restarting.
func (e *Engine) AdoptPIDs(id, iface, app string, pids []uint32, callerSID string) (map[string]any, error) {
	return e.AdoptPIDsFlags(id, iface, app, pids, callerSID, DefaultRouteFlags())
}

// AdoptPIDsFlags is AdoptPIDs with explicit route flags.
func (e *Engine) AdoptPIDsFlags(id, iface, app string, pids []uint32, callerSID string, flags RouteFlags) (map[string]any, error) {
	flags.Waiting = false
	if len(pids) == 0 {
		return nil, errors.New("invalid_request: at least one PID is required")
	}
	nic, err := e.nicProvider.GetByName(e.ctx, iface)
	if err != nil {
		return nil, fmt.Errorf("not_found: %w", err)
	}
	if !nic.Up || !nic.Bindable {
		return nil, fmt.Errorf("not_bindable: interface %s is not up or bindable", iface)
	}
	if id == "" {
		id = genHexID(4)
	}
	if err := e.checkNewRouteID(id, callerSID); err != nil {
		return nil, err
	}

	e.mu.RLock()
	if _, exists := e.adoptions[id]; exists {
		e.mu.RUnlock()
		return nil, fmt.Errorf("conflict: adoption %s already exists", id)
	}
	userCount := 0
	for _, a := range e.adoptions {
		if callerSID == "" || strings.EqualFold(a.OwnerSID, callerSID) {
			userCount++
		}
	}
	e.mu.RUnlock()
	if userCount >= MaxAdoptionsPerUser {
		return nil, fmt.Errorf("no_slot: maximum %d adoptions per user reached", MaxAdoptionsPerUser)
	}

	rule := pidmap.RouteRule{
		BindingID: id,
		Iface:     nic.Name,
		AppPath:   app,
		OwnerSID:  callerSID,
		IsAdopt:   true,
	}
	for _, pid := range pids {
		var procSID string
		if e.enforceSID {
			info, ok := e.pidLookup.InspectPID(pid)
			if !ok {
				e.rules.UnregisterBinding(id)
				return nil, fmt.Errorf("not_found: PID %d not found", pid)
			}
			procSID = info.UserSID
		}
		if err := e.rules.RegisterPID(pid, procSID, rule, e.enforceSID); err != nil {
			e.rules.UnregisterBinding(id)
			return nil, err
		}
	}

	rec := &AdoptionRecord{
		ID:         id,
		Iface:      nic.Name,
		App:        app,
		AppName:    appBaseName(app),
		PIDs:       append([]uint32(nil), pids...),
		OwnerSID:   callerSID,
		CreatedAt:  e.now().UTC().Format(time.RFC3339),
		RouteFlags: flags,
	}
	view := *rec // rec may change as soon as others see it
	e.mu.Lock()
	e.adoptions[id] = rec
	e.mu.Unlock()
	e.counters.EnsureInterface(nic.Name)
	e.counters.EnsureBinding(id)

	rollback := func() {
		e.mu.Lock()
		delete(e.adoptions, id)
		e.mu.Unlock()
		e.rules.UnregisterBinding(id)
		e.counters.RemoveBinding(id)
		e.cleanupUnusedVPNRoutes()
		e.teardownTUNIfIdle()
	}

	if err := e.ensureVPNRoutesForNIC(nic); err != nil {
		rollback()
		return nil, err
	}
	if err := e.ensureTUNUp(); err != nil {
		rollback()
		return nil, fmt.Errorf("capture adapter startup failed: %w", err)
	}

	dns.Flush()
	e.resetAppFlows(pids, app, callerSID)
	e.saveState()
	return map[string]any{
		"adoption":   view,
		"moved_pids": pids,
		"warnings":   []string{},
	}, nil
}

// ReleaseAdoption stops routing an adopted group back to default.
func (e *Engine) ReleaseAdoption(id, callerSID string) (map[string]any, error) {
	e.mu.Lock()
	rec := e.adoptions[id]
	if rec == nil {
		e.mu.Unlock()
		return nil, fmt.Errorf("not_found: adoption %s not found", id)
	}
	if e.enforceSID && callerSID != "" && rec.OwnerSID != "" && !strings.EqualFold(rec.OwnerSID, callerSID) {
		e.mu.Unlock()
		return nil, errors.New("permission_denied: adoption belongs to another user")
	}
	delete(e.adoptions, id)
	e.mu.Unlock()

	e.rules.UnregisterBinding(id)
	e.resetBindingFlows(id)
	e.counters.RemoveBinding(id)
	e.cleanupUnusedVPNRoutes()
	e.teardownTUNIfIdle()
	dns.Flush()
	e.saveState()

	still := e.pidLookup.LivePIDs(rec.PIDs)
	return map[string]any{
		"id":            id,
		"released":      rec.PIDs,
		"still_running": still,
	}, nil
}

// SetDNS sets DNS servers for iface ("auto" or 1..4 IPv4 addresses) and probes reachability.
// They serve the caller's routes on iface.
func (e *Engine) SetDNS(iface string, dnsSpec any, caller Caller) (SetDNSResult, error) {
	nic, err := e.nicProvider.GetByName(e.ctx, iface)
	if err != nil {
		return SetDNSResult{}, fmt.Errorf("not_found: %w", err)
	}
	if e.enforceSID && caller.SID == "" {
		return SetDNSResult{}, errors.New(noCallerMsg)
	}
	automatic := false
	var candidates []string
	switch v := dnsSpec.(type) {
	case string:
		if v != dns.Auto {
			return SetDNSResult{}, fmt.Errorf("invalid_request: unsupported dns value %q", v)
		}
		automatic = true
		seen := make(map[string]struct{})
		for _, s := range append(append([]string(nil), nic.DNSServers...), dns.PublicFallback...) {
			norm, verr := dns.ValidateServer(s)
			if verr != nil {
				continue
			}
			if _, ok := seen[norm]; !ok {
				seen[norm] = struct{}{}
				candidates = append(candidates, norm)
			}
		}
		if len(candidates) > dns.MaxServers {
			candidates = candidates[:dns.MaxServers]
		}
	case []string:
		candidates, err = dns.ValidateServers(v)
		if err != nil {
			return SetDNSResult{}, fmt.Errorf("invalid_request: %w", err)
		}
	default:
		return SetDNSResult{}, errors.New("invalid_request: dns must be 'auto' or server list")
	}

	var warnings []string
	ordered := candidates
	if nic.Up && nic.IfIndex != 0 {
		ans := e.dnsMgr.ProbeServers(e.ctx, nic.IfIndex, candidates, 1500*time.Millisecond)
		if len(ans) == 0 {
			warnings = append(warnings, "no DNS server answered through this interface yet; name lookups may fail")
		} else {
			ordered = dns.OrderServers(candidates, ans)
		}
	}
	warnings = append(warnings, "Windows dnscache (svchost.exe) shares system getaddrinfo() cache across processes; direct-DNS and DoH apps get strict per-binding isolation")
	e.dnsMgr.SetPolicy(e.settingsKey(nic.Name, caller.SID), ordered, automatic)
	return SetDNSResult{
		Iface:     nic.Name,
		Servers:   ordered,
		Automatic: automatic,
		Warnings:  warnings,
	}, nil
}

// SetLimit configures dynamic bidirectional bandwidth caps in Mbit/s. They hold for the caller's
// routes on iface, together. iface may be away, as a phone or a VPN often is: its limit waits for it.
func (e *Engine) SetLimit(iface string, down, up *float64, caller Caller) (map[string]any, error) {
	nic, nerr := e.nicProvider.GetByName(e.ctx, iface)
	if nerr == nil {
		iface = nic.Name
	}
	if e.enforceSID && caller.SID == "" {
		return nil, errors.New(noCallerMsg)
	}
	down, err := shaping.ValidateMbit(down)
	if err == nil {
		up, err = shaping.ValidateMbit(up)
	}
	if err != nil {
		return nil, fmt.Errorf("invalid_request: %w", err)
	}
	key := e.settingsKey(iface, caller.SID)
	e.limitMu.Lock()
	defer e.limitMu.Unlock()
	snap := shaping.LimitSnapshot{}
	if nerr != nil && down == nil && up == nil {
		e.shaping.Remove(key)
	} else {
		if nerr != nil {
			if err := e.checkAbsentLimits(iface, caller.SID); err != nil {
				return nil, err
			}
		}
		if snap, err = e.shaping.SetLimit(key, down, up); err != nil {
			return nil, fmt.Errorf("invalid_request: %w", err)
		}
	}
	return map[string]any{
		"iface": iface,
		"down":  snap.Down,
		"up":    snap.Up,
	}, nil
}

// checkAbsentLimits refuses a limit for iface, which is not there, when the user sid has too many
// of that kind already. Caller holds e.limitMu.
func (e *Engine) checkAbsentLimits(iface, sid string) error {
	here, err := e.nicProvider.List(e.ctx, true)
	if err != nil {
		return err
	}
	present := make(map[string]bool, len(here))
	for _, nic := range here {
		present[e.settingsKey(nic.Name, sid)] = true
	}
	own := e.settingsKey(iface, sid)
	count := 0
	for _, key := range e.shaping.Keys() {
		name, _, _ := strings.Cut(key, "\x00")
		if key != own && key == e.settingsKey(name, sid) && !present[key] {
			count++
		}
	}
	if count >= MaxAbsentLimitsPerUser {
		return fmt.Errorf("no_slot: there are speed limits for %d networks that are not connected; remove one of them first", count)
	}
	return nil
}

// Counters returns a filtered snapshot of live counters.
func (e *Engine) Counters(ifaces []string, bindings []string, pids []uint32) counters.Snapshot {
	snap := e.counters.Snapshot()
	if len(ifaces) > 0 {
		keep := make(map[string]counters.DirectionStats, len(ifaces))
		for _, k := range ifaces {
			if v, ok := snap.Interfaces[k]; ok {
				keep[k] = v
			}
		}
		snap.Interfaces = keep
	}
	if len(bindings) > 0 {
		keep := make(map[string]counters.DirectionStats, len(bindings))
		for _, k := range bindings {
			if v, ok := snap.Bindings[k]; ok {
				keep[k] = v
			}
		}
		snap.Bindings = keep
	}
	if len(pids) > 0 {
		keep := make(map[uint32]counters.DirectionStats, len(pids))
		for _, k := range pids {
			if v, ok := snap.PIDs[k]; ok {
				keep[k] = v
			}
		}
		snap.PIDs = keep
	}
	return snap
}

// Verify checks public IPv4 visibility over the pinned target interface (8s timeout).
func (e *Engine) Verify(iface string) (VerifyResult, error) {
	nic, err := e.nicProvider.GetByName(e.ctx, iface)
	if err != nil {
		return VerifyResult{}, fmt.Errorf("not_found: %w", err)
	}
	if !nic.Up || !nic.Bindable {
		msg := "interface is not up or bindable"
		return VerifyResult{Iface: nic.Name, Error: &msg}, nil
	}
	target := nic.Target()
	client := &http.Client{
		Timeout: 8 * time.Second,
		Transport: &http.Transport{
			DisableKeepAlives: true, // this transport is used once
			DialContext: func(ctx context.Context, network, addr string) (net.Conn, error) {
				if td, ok := e.dialer.(nics.TargetDialer); ok {
					return td.DialTCPTarget(ctx, target, "tcp4", addr)
				}
				return e.dialer.DialTCP(ctx, nic.IfIndex, "tcp4", addr)
			},
		},
	}
	resp, err := client.Get(e.verifyURL)
	if err != nil {
		msg := err.Error()
		return VerifyResult{Iface: nic.Name, Error: &msg}, nil
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 128))
	if err != nil {
		msg := err.Error()
		return VerifyResult{Iface: nic.Name, Error: &msg}, nil
	}
	ipStr := strings.TrimSpace(string(raw))
	addr, err := netip.ParseAddr(ipStr)
	if err != nil || !addr.Is4() {
		msg := fmt.Sprintf("invalid public IP response: %q", ipStr)
		return VerifyResult{Iface: nic.Name, Error: &msg}, nil
	}
	ip := addr.String()
	return VerifyResult{Iface: nic.Name, PublicIP: &ip}, nil
}

// Reconnect refreshes interface lists and re-attaches Wintun if active bindings require it.
func (e *Engine) Reconnect() (map[string]any, error) {
	list, err := e.nicProvider.List(e.ctx, false)
	if err != nil {
		return nil, err
	}
	var refreshed []string
	for _, n := range list {
		if n.Up && n.Bindable {
			refreshed = append(refreshed, n.Name)
		}
	}
	e.mu.RLock()
	needTUN := e.wintunEnabled && e.activeCountLocked() > 0 && e.tunDev == nil
	e.mu.RUnlock()
	if needTUN {
		_ = e.ensureTUNUp()
	}
	// Re-check waiting routes now instead of at the next poll ("Restore now").
	e.WatchNetworks()
	return map[string]any{
		"refreshed":      refreshed,
		"tun_reattached": e.TunUp(),
	}, nil
}

// TeardownIdle removes the caller's bindings and adoptions with no live process left, or every
// user's for an administrator. Another user's app that starts again must find its route.
func (e *Engine) TeardownIdle(caller Caller) map[string]any {
	// A binding is idle only when nothing routes through it any more: its launched PIDs have
	// exited and no process runs the bound executable (or descends from one). Apps such as
	// Firefox start through a launcher that exits at once, so the launched PID alone is not enough.
	members := e.rules.MembersByBinding()
	e.mu.Lock()
	var removed []string
	for id, b := range e.bindings {
		if e.ownsRecord(b.OwnerSID, caller) && len(b.PIDs) > 0 && len(e.pidLookup.LivePIDs(liveMembers(members[id], b.PIDs))) == 0 {
			delete(e.bindings, id)
			e.rules.UnregisterBinding(id)
			e.counters.RemoveBinding(id)
			removed = append(removed, id)
		}
	}
	for id, a := range e.adoptions {
		if e.ownsRecord(a.OwnerSID, caller) && len(a.PIDs) > 0 && len(e.pidLookup.LivePIDs(liveMembers(members[id], a.PIDs))) == 0 {
			delete(e.adoptions, id)
			e.rules.UnregisterBinding(id)
			e.counters.RemoveBinding(id)
			removed = append(removed, id)
		}
	}

	used := e.usedKeysLocked()
	var tornDown []string
	for key, srv := range e.socksSrvs {
		if !used[key] {
			_ = srv.Close()
			delete(e.socksSrvs, key)
			delete(e.socksCreds, key)
			e.clearSettings(key)
			iface, _, _ := strings.Cut(key, "\x00")
			tornDown = append(tornDown, iface)
		}
	}
	e.mu.Unlock()

	for _, id := range removed {
		e.resetBindingFlows(id)
	}
	e.cleanupUnusedVPNRoutes()
	e.teardownTUNIfIdle()
	if len(removed) > 0 {
		dns.Flush()
		e.saveState()
	}
	return map[string]any{
		"removed":          removed,
		"torn_down_ifaces": tornDown,
	}
}

// Reset removes the caller's bindings, adoptions, pins, DNS servers and limits. For an
// administrator, and when callers are not told apart, it removes everything.
func (e *Engine) Reset(killApps bool, caller Caller) map[string]any {
	e.mu.Lock()
	var pidsToKill []uint32
	var removed []string
	remBindings, remAdoptions, remPins := 0, 0, 0
	for id, b := range e.bindings {
		if e.ownsRecord(b.OwnerSID, caller) {
			pidsToKill = append(pidsToKill, b.PIDs...)
			removed = append(removed, id)
			remBindings++
			delete(e.bindings, id)
		}
	}
	for id, a := range e.adoptions {
		if e.ownsRecord(a.OwnerSID, caller) {
			pidsToKill = append(pidsToKill, a.PIDs...)
			removed = append(removed, id)
			remAdoptions++
			delete(e.adoptions, id)
		}
	}
	for id, p := range e.pins {
		if e.ownsRecord(p.OwnerSID, caller) {
			removed = append(removed, id)
			remPins++
			delete(e.pins, id)
		}
	}
	used := e.usedKeysLocked()
	for key, srv := range e.socksSrvs {
		if !used[key] {
			_ = srv.Close()
			delete(e.socksSrvs, key)
			delete(e.socksCreds, key)
		}
	}
	for _, keys := range [][]string{slices.Collect(maps.Keys(e.dnsMgr.Snapshot())), slices.Collect(maps.Keys(e.shaping.Snapshot()))} {
		for _, key := range keys {
			iface, _, _ := strings.Cut(key, "\x00")
			if e.actsForAll(caller) || (caller.SID != "" && key == e.settingsKey(iface, caller.SID)) {
				e.clearSettings(key)
			}
		}
	}
	empty := e.activeCountLocked() == 0
	e.mu.Unlock()

	for _, id := range removed {
		e.rules.UnregisterBinding(id)
	}
	if empty {
		e.resetFlows(func(d netstack.Decision) bool { return d.IsBound })
		e.counters.Reset()
	} else {
		gone := make(map[string]bool, len(removed))
		for _, id := range removed {
			gone[id] = true
			e.counters.RemoveBinding(id)
		}
		e.resetFlows(func(d netstack.Decision) bool { return d.IsBound && gone[d.BindingID] })
	}
	e.cleanupUnusedVPNRoutes()
	e.teardownTUNIfIdle()
	dns.Flush()
	e.saveState()

	var stillRunning []uint32
	if killApps && len(pidsToKill) > 0 {
		_, stillRunning = e.pidLookup.TerminatePIDs(pidsToKill, caller.SID, true)
	}
	return map[string]any{
		"removed_bindings":  remBindings,
		"removed_adoptions": remAdoptions,
		"removed_pins":      remPins,
		"still_running":     stillRunning,
		"routes_restored":   true,
	}
}

// resolveFlow resolves (ifIndex, ifaceName, bindingID, isBound, err) for an arriving flow.
func (e *Engine) resolveFlow(pid uint32, exe, userSID string) (uint32, string, string, bool, error) {
	if rule, ok := e.rules.ResolvePID(pid, exe, userSID, e.pidLookup.InspectPID); ok {
		waiting, network := e.routeGate(rule.BindingID)
		if waiting {
			return 0, rule.Iface, rule.BindingID, true, ErrInterfaceDown
		}
		nic, err := e.nicProvider.GetByName(e.ctx, rule.Iface)
		if err != nil || !nic.Up || !nic.Bindable || !onNetwork(nic, network) {
			return 0, rule.Iface, rule.BindingID, true, ErrInterfaceDown
		}
		return nic.IfIndex, nic.Name, rule.BindingID, true, nil
	}
	def, err := e.nicProvider.DefaultPhysical(e.ctx)
	if err != nil {
		return 0, "", "", false, err
	}
	return def.IfIndex, def.Name, "", false, nil
}

// Resolve implements netstack.FlowResolver for TCP, UDP, ICMP, and port-53 DNS flows.
func (e *Engine) Resolve(proto uint8, src, dst netip.AddrPort) (netstack.Decision, error) {
	var pid uint32
	var exe, sid string

	switch proto {
	case 6:
		pid, exe, sid, _ = e.pidLookup.LookupTCP(src.Addr(), src.Port(), dst.Addr(), dst.Port())
	case 17:
		pid, exe, sid, _ = e.pidLookup.LookupUDP(src.Addr(), src.Port())
	}

	var boundNIC nics.NICInfo
	var defaultNIC nics.NICInfo
	var bindingID, settings string
	var isBound bool

	if rule, ok := e.rules.ResolvePID(pid, exe, sid, e.pidLookup.InspectPID); ok {
		// A waiting route's traffic is blocked, never sent another way.
		waiting, network := e.routeGate(rule.BindingID)
		if waiting {
			return netstack.Decision{}, ErrInterfaceDown
		}
		nic, err := e.nicProvider.GetByName(e.ctx, rule.Iface)
		if err != nil || !nic.Up || !nic.Bindable || !onNetwork(nic, network) {
			return netstack.Decision{}, ErrInterfaceDown
		}
		boundNIC = nic
		bindingID = rule.BindingID
		settings = e.settingsKey(nic.Name, rule.OwnerSID)
		isBound = true
	} else {
		def, err := e.nicProvider.DefaultPhysical(e.ctx)
		if err != nil {
			return netstack.Decision{}, err
		}
		defaultNIC = def
	}

	if dst.Port() == 53 && (proto == 6 || proto == 17) {
		if isBound && defaultNIC.IfIndex == 0 {
			if def, derr := e.nicProvider.DefaultPhysical(e.ctx); derr == nil {
				defaultNIC = def
			}
		}
		pd := e.dnsMgr.ResolvePolicy(dns.PolicyInput{
			Bound:         isBound,
			BoundIface:    boundNIC.Name,
			BoundPolicy:   settings,
			BoundTarget:   boundNIC.Target(),
			BoundNICDNS:   boundNIC.DNSServers,
			DefaultIface:  defaultNIC.Name,
			DefaultTarget: defaultNIC.Target(),
			DefaultNICDNS: defaultNIC.DNSServers,
			ExePath:       exe,
		})
		chosen := boundNIC
		if pd.IsDefault {
			chosen = defaultNIC
			if pd.IsSvchost {
				isBound = false
				bindingID = ""
			}
		}
		return netstack.Decision{
			PID:         pid,
			Exe:         exe,
			UserSID:     sid,
			IfaceName:   chosen.Name,
			IfIndex:     pd.Target.IfIndex,
			IfIndex6:    pd.Target.IfIndex6,
			LocalV4:     pd.Target.LocalV4,
			LocalV6:     pd.Target.LocalV6,
			HasGlobalV6: chosen.HasGlobalIPv6(),
			BindingID:   bindingID,
			IsBound:     isBound,
			LimitKey:    settings,
			IsDNS:       true,
			DNSServers:  pd.Servers,
		}, nil
	}

	chosen := defaultNIC
	if isBound {
		chosen = boundNIC
	}
	tgt := chosen.Target()
	return netstack.Decision{
		PID:         pid,
		Exe:         exe,
		UserSID:     sid,
		IfaceName:   chosen.Name,
		IfIndex:     tgt.IfIndex,
		IfIndex6:    tgt.IfIndex6,
		LocalV4:     tgt.LocalV4,
		LocalV6:     tgt.LocalV6,
		HasGlobalV6: chosen.HasGlobalIPv6(),
		BindingID:   bindingID,
		IsBound:     isBound,
		LimitKey:    settings,
	}, nil
}

func (e *Engine) resetFlows(match func(netstack.Decision) bool) int {
	e.mu.RLock()
	enabled := e.reconnectOnMove
	stk := e.netStk
	e.mu.RUnlock()
	if !enabled || stk == nil {
		return 0
	}
	return stk.ResetFlows(match)
}

func (e *Engine) resetBindingFlows(id string) int {
	if id == "" {
		return 0
	}
	return e.resetFlows(func(d netstack.Decision) bool {
		return d.IsBound && d.BindingID == id
	})
}

func (e *Engine) appFlowMatcher(pids []uint32, app, ownerSID string) func(netstack.Decision) bool {
	pidSet := make(map[uint32]bool, len(pids))
	for _, p := range pids {
		if p != 0 {
			pidSet[p] = true
		}
	}
	normApp := pidmap.NormalizeExe(app)
	return func(d netstack.Decision) bool {
		if pidSet[d.PID] {
			return true
		}
		if normApp == "" || d.Exe == "" || pidmap.NormalizeExe(d.Exe) != normApp {
			return false
		}
		return !e.enforceSID || ownerSID == "" || (d.UserSID != "" && strings.EqualFold(ownerSID, d.UserSID))
	}
}

func (e *Engine) resetAppFlows(pids []uint32, app, ownerSID string) int {
	return e.resetFlows(e.appFlowMatcher(pids, app, ownerSID))
}

func (e *Engine) resetRouteAndAppFlows(id string, pids []uint32, app, ownerSID string) int {
	matchApp := e.appFlowMatcher(pids, app, ownerSID)
	return e.resetFlows(func(d netstack.Decision) bool {
		return (id != "" && d.IsBound && d.BindingID == id) || matchApp(d)
	})
}
