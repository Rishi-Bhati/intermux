package engine

import (
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
)

const (
	// MaxPinsPerUser caps persistent executable rules per user.
	MaxPinsPerUser = 64
	// WatchInterval is how often the engine checks the adapters for routes whose network left or came back.
	WatchInterval = 2 * time.Second
)

// activeCountLocked counts the records that need the capture adapter. Caller holds e.mu.
func (e *Engine) activeCountLocked() int {
	return len(e.bindings) + len(e.adoptions) + len(e.pins)
}

// onNetwork reports whether nic carries the network a route is tied to (see networkMatches).
func onNetwork(nic nics.NICInfo, network string) bool {
	return network == "" || nic.SSID == nil || *nic.SSID == network
}

// routeRef points into one record of any kind. Caller holds e.mu while using it.
type routeRef struct {
	kind  string // binding, adoption, pin
	id    string
	iface *string
	flags *RouteFlags
	app   string
	name  string
	owner string
}

func (e *Engine) findRouteLocked(id string) (routeRef, bool) {
	if b := e.bindings[id]; b != nil {
		return routeRef{"binding", b.ID, &b.Iface, &b.RouteFlags, b.App, b.AppName, b.OwnerSID}, true
	}
	if a := e.adoptions[id]; a != nil {
		return routeRef{"adoption", a.ID, &a.Iface, &a.RouteFlags, a.App, a.AppName, a.OwnerSID}, true
	}
	if p := e.pins[id]; p != nil {
		return routeRef{"pin", p.ID, &p.Iface, &p.RouteFlags, p.App, p.AppName, p.OwnerSID}, true
	}
	return routeRef{}, false
}

// routeGate returns whether the route behind a rule is waiting and the network it is tied to.
func (e *Engine) routeGate(id string) (bool, string) {
	e.mu.RLock()
	defer e.mu.RUnlock()
	if ref, ok := e.findRouteLocked(id); ok {
		return ref.flags.Waiting, ref.flags.network()
	}
	return false, ""
}

func (e *Engine) callerOwns(owner, callerSID string) bool {
	return !e.enforceSID || callerSID == "" || owner == "" || strings.EqualFold(owner, callerSID)
}

// SetRouteOptions changes restore and/or network of one binding, adoption or pin.
func (e *Engine) SetRouteOptions(id, callerSID string, restore *bool, setNetwork bool, network *string) (map[string]any, error) {
	e.mu.Lock()
	ref, ok := e.findRouteLocked(id)
	if !ok {
		e.mu.Unlock()
		return nil, fmt.Errorf("not_found: route %s not found", id)
	}
	if !e.callerOwns(ref.owner, callerSID) {
		e.mu.Unlock()
		return nil, errors.New("permission_denied: route belongs to another user")
	}
	if restore != nil {
		ref.flags.Restore = *restore
	}
	if setNetwork {
		if network == nil || *network == "" {
			ref.flags.Network = nil
		} else {
			v := *network
			ref.flags.Network = &v
		}
	}
	out := map[string]any{
		"id":      ref.id,
		"kind":    ref.kind,
		"iface":   *ref.iface,
		"restore": ref.flags.Restore,
		"network": ref.flags.Network,
		"waiting": ref.flags.Waiting,
	}
	e.mu.Unlock()
	e.saveState()
	return out, nil
}

// RemoveRoute takes a binding, adoption or pin away without ending any process. The app's new
// connections use the default route from then on; connections already open may finish.
func (e *Engine) RemoveRoute(id, callerSID string) (map[string]any, error) {
	e.mu.RLock()
	ref, ok := e.findRouteLocked(id)
	e.mu.RUnlock()
	if !ok {
		return map[string]any{"removed": false, "id": id}, nil
	}
	if !e.callerOwns(ref.owner, callerSID) {
		return nil, errors.New("permission_denied: route belongs to another user")
	}
	switch ref.kind {
	case "binding":
		if _, err := e.BindUnregister(id, "", "", callerSID); err != nil {
			return nil, err
		}
	case "adoption":
		if _, err := e.ReleaseAdoption(id, callerSID); err != nil {
			return nil, err
		}
	case "pin":
		e.removePin(id)
	}
	return map[string]any{"removed": true, "id": id, "kind": ref.kind}, nil
}

// PinExe adds or updates the caller's persistent rule for app. The adapter may be missing right
// now: the pin is then created waiting, so the app is blocked rather than sent another way.
func (e *Engine) PinExe(app, iface, callerSID string, flags RouteFlags) (map[string]any, error) {
	norm := pidmap.NormalizeExe(app)
	if norm == "" {
		return nil, errors.New("invalid_request: app is required")
	}
	nic, nerr := e.nicProvider.GetByName(e.ctx, iface)
	usable := nerr == nil && nic.Up && nic.Bindable && onNetwork(nic, flags.network())
	if nerr == nil {
		iface = nic.Name
	}
	flags.Waiting = !usable && flags.Restore
	if !usable && !flags.Restore {
		return nil, fmt.Errorf("not_bindable: interface %s is not up or bindable", iface)
	}

	e.mu.Lock()
	var rec *PinRecord
	count := 0
	for _, p := range e.pins {
		if !strings.EqualFold(p.OwnerSID, callerSID) {
			continue
		}
		count++
		if pidmap.NormalizeExe(p.App) == norm {
			rec = p
		}
	}
	created := false
	if rec == nil {
		if count >= MaxPinsPerUser {
			e.mu.Unlock()
			return nil, fmt.Errorf("no_slot: maximum %d pinned apps per user reached", MaxPinsPerUser)
		}
		rec = &PinRecord{
			ID:        "pin-" + genHexID(4),
			App:       app,
			AppName:   appBaseName(app),
			OwnerSID:  callerSID,
			CreatedAt: e.now().UTC().Format(time.RFC3339),
		}
		e.pins[rec.ID] = rec
		created = true
	}
	rec.Iface = iface
	rec.RouteFlags = flags
	view := *rec
	e.mu.Unlock()

	e.rules.RegisterExe(app, pidmap.RouteRule{BindingID: view.ID, Iface: iface, AppPath: app, OwnerSID: callerSID, IsPin: true})
	e.counters.EnsureInterface(iface)
	e.counters.EnsureBinding(view.ID)

	if usable {
		if err := e.ensureVPNRoutesForNIC(nic); err != nil && created {
			e.removePin(view.ID)
			return nil, err
		}
	}
	if err := e.ensureTUNUp(); err != nil {
		if created {
			e.removePin(view.ID)
		}
		return nil, fmt.Errorf("capture adapter startup failed: %w", err)
	}
	e.cleanupUnusedVPNRoutes()
	dns.Flush()
	e.saveState()
	return map[string]any{"pin": view, "created": created}, nil
}

// UnpinExe removes the caller's persistent rule for app.
func (e *Engine) UnpinExe(app, callerSID string) (map[string]any, error) {
	norm := pidmap.NormalizeExe(app)
	if norm == "" {
		return nil, errors.New("invalid_request: app is required")
	}
	e.mu.RLock()
	id := ""
	for _, p := range e.pins {
		if strings.EqualFold(p.OwnerSID, callerSID) && pidmap.NormalizeExe(p.App) == norm {
			id = p.ID
			break
		}
	}
	e.mu.RUnlock()
	if id == "" {
		return map[string]any{"removed": false}, nil
	}
	e.removePin(id)
	return map[string]any{"removed": true, "id": id}, nil
}

func (e *Engine) removePin(id string) {
	e.mu.Lock()
	_, ok := e.pins[id]
	delete(e.pins, id)
	e.mu.Unlock()
	if !ok {
		return
	}
	e.rules.UnregisterBinding(id)
	e.resetBindingFlows(id)
	e.counters.RemoveBinding(id)
	e.cleanupUnusedVPNRoutes()
	e.teardownTUNIfIdle()
	dns.Flush()
	e.saveState()
}

// Events returns the caller's route events newer than since. "boot" changes whenever the
// engine restarts (event IDs start again at 1).
func (e *Engine) Events(since uint64, callerSID string) map[string]any {
	var list []Event
	if e.enforceSID && callerSID == "" {
		list = []Event{}
	} else {
		list = e.events.Since(since, callerSID)
	}
	return map[string]any{
		"boot":    e.bootID,
		"last_id": e.events.LastID(),
		"events":  list,
	}
}

func copyNetwork(n *string) *string {
	if n == nil {
		return nil
	}
	v := *n
	return &v
}

// addEvent records an event; network is a copy taken while e.mu was held.
func (e *Engine) addEvent(kind WatchActionKind, ref routeRef, network *string, iface, from string) {
	e.events.Add(Event{
		Time:      e.now().Unix(),
		Kind:      string(kind),
		RouteID:   ref.id,
		RouteKind: ref.kind,
		App:       ref.app,
		AppName:   ref.name,
		Iface:     iface,
		FromIface: from,
		Network:   network,
		OwnerSID:  ref.owner,
	})
}

func (e *Engine) networkWatchLoop() {
	e.WatchNetworks()
	ticker := time.NewTicker(WatchInterval)
	defer ticker.Stop()
	for {
		select {
		case <-e.ctx.Done():
			return
		case <-ticker.C:
			e.WatchNetworks()
		}
	}
}

// WatchNetworks runs one pass of the network watcher: it pauses, resumes, moves or removes
// routes whose network left or came back, and saves the state when anything changed.
func (e *Engine) WatchNetworks() {
	list, err := e.nicProvider.List(e.ctx, true)
	if err != nil {
		return
	}
	byName := make(map[string]nics.NICInfo, len(list))
	wn := make([]WatchNIC, 0, len(list))
	for _, n := range list {
		byName[strings.ToLower(n.Name)] = n
		wn = append(wn, WatchNIC{Name: n.Name, Usable: n.Up && n.Bindable, SSID: n.SSID})
	}

	e.mu.RLock()
	routes := make([]WatchRoute, 0, e.activeCountLocked())
	add := func(id, iface string, f RouteFlags) {
		routes = append(routes, WatchRoute{ID: id, Iface: iface, Network: f.network(), Restore: f.Restore, Waiting: f.Waiting})
	}
	for _, b := range e.bindings {
		add(b.ID, b.Iface, b.RouteFlags)
	}
	for _, a := range e.adoptions {
		add(a.ID, a.Iface, a.RouteFlags)
	}
	for _, p := range e.pins {
		add(p.ID, p.Iface, p.RouteFlags)
	}
	e.mu.RUnlock()
	vpnSync := e.vpnSyncPending.Swap(false)

	acts := DecideNetwork(routes, wn)
	for _, act := range acts {
		e.applyWatchAction(act, byName)
	}
	if vpnSync {
		// Routes reloaded at start: add the VPN default routes their adapters need.
		for _, r := range routes {
			if n, ok := byName[strings.ToLower(r.Iface)]; ok && n.Up && n.Bindable {
				_ = e.ensureVPNRoutesForNIC(n)
			}
		}
	}
	if len(acts) > 0 {
		e.cleanupUnusedVPNRoutes()
		dns.Flush()
	}
	e.saveState()
}

func (e *Engine) applyWatchAction(act WatchAction, byName map[string]nics.NICInfo) {
	e.mu.Lock()
	ref, ok := e.findRouteLocked(act.ID)
	if !ok {
		e.mu.Unlock()
		return
	}
	network := copyNetwork(ref.flags.Network)
	switch act.Kind {
	case ActWait:
		if ref.flags.Waiting {
			e.mu.Unlock()
			return
		}
		ref.flags.Waiting = true
		iface := *ref.iface
		e.mu.Unlock()
		e.resetBindingFlows(ref.id)
		e.addEvent(ActWait, ref, network, iface, "")

	case ActResume:
		ref.flags.Waiting = false
		iface := *ref.iface
		e.mu.Unlock()
		e.addEvent(ActResume, ref, network, iface, "")

	case ActMove:
		nic, found := byName[strings.ToLower(act.Iface)]
		if !found {
			e.mu.Unlock()
			return
		}
		from := *ref.iface
		*ref.iface = nic.Name
		ref.flags.Waiting = false
		e.mu.Unlock()
		e.rules.RetargetBinding(ref.id, nic.Name)
		e.resetBindingFlows(ref.id)
		e.counters.EnsureInterface(nic.Name)
		_ = e.ensureVPNRoutesForNIC(nic)
		e.addEvent(ActMove, ref, network, nic.Name, from)

	case ActRemove:
		iface := *ref.iface
		e.mu.Unlock()
		switch ref.kind {
		case "binding":
			_, _ = e.BindUnregister(ref.id, "", "", "")
		case "adoption":
			_, _ = e.ReleaseAdoption(ref.id, "")
		case "pin":
			e.removePin(ref.id)
		}
		e.addEvent(ActRemove, ref, network, iface, "")

	default:
		e.mu.Unlock()
	}
}
