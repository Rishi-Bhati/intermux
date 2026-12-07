package droid

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
)

// OpError is an op failure with a machine code (the same codes as the desktop bridges).
type OpError struct {
	Code    string
	Message string
}

func (e *OpError) Error() string { return e.Message }

func opErr(code, format string, args ...any) *OpError {
	return &OpError{Code: code, Message: fmt.Sprintf(format, args...)}
}

func invalid(format string, args ...any) *OpError { return opErr("invalid_request", format, args...) }

func notSaved() *OpError { return opErr("not_saved", "This route is not saved.") }

func networkMissing(lane string) *OpError {
	return opErr("network_missing", "%s is not connected. The route is saved and comes back with the network.", lane)
}

func notSupported(what string) *OpError {
	return opErr("not_supported", "%s is not available on Android.", what)
}

// args is one request's arguments.
type args map[string]any

func (a args) str(k string) string {
	s, _ := a[k].(string)
	return s
}

func (a args) has(k string) bool { _, ok := a[k]; return ok }

func (a args) boolp(k string) *bool {
	if b, ok := a[k].(bool); ok {
		return &b
	}
	return nil
}

// intArg reads an integer (JSON number or decimal string).
func (a args) intArg(k string) (int, bool) {
	switch v := a[k].(type) {
	case json.Number:
		n, err := v.Int64()
		return int(n), err == nil
	case string:
		n, err := strconv.Atoi(strings.TrimSpace(v))
		return n, err == nil
	case float64:
		return int(v), v == float64(int(v))
	}
	return 0, false
}

func (a args) floatp(k string) (*float64, bool) {
	switch v := a[k].(type) {
	case nil:
		return nil, true
	case json.Number:
		f, err := v.Float64()
		return &f, err == nil
	case float64:
		return &v, true
	}
	return nil, false
}

// Call runs one request {"op":..,"args":{..}} and returns {"ok":true,"result":..} or
// {"ok":false,"error":"..","code":".."}.
func (c *Core) Call(request string) string {
	var req struct {
		Op   string         `json:"op"`
		Args map[string]any `json:"args"`
	}
	dec := json.NewDecoder(bytes.NewReader([]byte(request)))
	dec.UseNumber()
	var result any
	var err *OpError
	if e := dec.Decode(&req); e != nil || req.Op == "" {
		err = invalid("request must be {\"op\":..,\"args\":{..}}")
	} else {
		if req.Args == nil {
			req.Args = map[string]any{}
		}
		result, err = c.dispatch(req.Op, args(req.Args))
	}
	var out []byte
	if err != nil {
		out, _ = json.Marshal(map[string]any{"ok": false, "error": err.Message, "code": err.Code})
	} else {
		out, _ = json.Marshal(map[string]any{"ok": true, "result": result})
	}
	return string(out)
}

func (c *Core) dispatch(op string, a args) (res any, err *OpError) {
	defer func() {
		if r := recover(); r != nil {
			c.logf(LogError, "op %s panicked: %v", op, r)
			res, err = nil, opErr("internal", "Something went wrong inside the engine.")
		}
	}()
	switch op {
	case "snapshot":
		return c.Snapshot(), nil
	case "constants":
		return Constants(), nil
	case "vpn_config":
		return c.VPNConfig(), nil
	case "version":
		return map[string]any{"version": Version}, nil
	case "platform_state":
		return c.setPlatformState(a), nil
	case "vpn_retry":
		return c.vpnRetry(), nil
	case "batch":
		return c.batch(a)
	case "move_app":
		return c.moveApp(a)
	case "remove_route":
		return c.removeRoute(a)
	case "restore_route":
		return c.restoreRoute(a)
	case "forget_route":
		return c.forgetRoute(a)
	case "start_app":
		return c.startApp(a)
	case "set_settings":
		return c.setSettings(a)
	case "set_route_options":
		return c.setRouteOptions(a)
	case "restore_now":
		return c.restoreNow(a)
	case "verify":
		return c.verify(a.str("iface"))
	case "set_dns":
		return c.setDNS(a)
	case "set_limit":
		return c.setLimit(a)
	case "remove_namespace":
		return c.removeNamespace(a)
	case "reconnect":
		return c.reconnect(), nil
	case "teardown_idle":
		return c.teardownIdle(), nil
	case "reset":
		return c.reset(), nil
	case "stop_app", "kill_app", "restart_app":
		return nil, notSupported("Closing other apps")
	case "release_adoption":
		return nil, notSupported("release_adoption")
	}
	return nil, invalid("unknown operation %q", op)
}

// mutate runs fn under the lock, saves when the store changed and does the follow-up work
// (flow resets, notifications, platform sync) after the lock is released.
func (c *Core) mutate(fn func(t *txn) (any, *OpError)) (any, *OpError) {
	t := &txn{}
	c.mu.Lock()
	before := c.storeJSONLocked()
	res, err := fn(t)
	if c.storeJSONLocked() != before {
		c.saveLocked()
	}
	c.mu.Unlock()
	c.finish(t)
	return res, err
}

func (c *Core) now() int64 { return c.opt.Now().Unix() }

func (c *Core) setPlatformState(a args) map[string]any {
	c.mu.Lock()
	defer c.mu.Unlock()
	if v := a.boolp("needs_setup"); v != nil {
		c.needsSetup = *v
	}
	if v := a.boolp("other_vpn"); v != nil {
		c.otherVPN = *v
	}
	if v := a.str("sim_details"); v != "" {
		c.simDetails = v
	}
	if v := a.boolp("vpn_active"); v != nil {
		if *v {
			c.setVPN(true, "")
		} else {
			c.setVPN(false, a.str("vpn_reason"))
		}
	}
	out := map[string]any{"needs_setup": c.needsSetup, "other_vpn": c.otherVPN}
	if c.simDetails != "" {
		out["sim_details"] = c.simDetails
	}
	return out
}

// activateLocked makes r the app's active route: any other active route of the app stops
// (one UID leaves through one network) and the app's flows are reset when its path changed.
func (c *Core) activateLocked(t *txn, r *SavedRoute) {
	for i := range c.store.Routes {
		o := &c.store.Routes[i]
		if o.Active && o.App == r.App && o.Iface != r.Iface {
			o.Active, o.Waiting = false, false
			t.reset(o.UID)
		}
	}
	r.Active = true
	t.sync = true
}

// laneStateLocked: the network on iface if it is present and usable.
func (c *Core) laneStateLocked(iface string) (Network, bool) {
	n, ok := findNetwork(c.nets, iface)
	return n, ok && n.Usable()
}

func (c *Core) laneWordLocked(iface string) string { return c.networkWordLocked(nil, iface) }

// simLaneLocked: a lane Kotlin lists for a SIM that is not the default data SIM. Routes to it are
// allowed; they wait (their app is blocked, not leaked) until that SIM carries mobile data.
func (c *Core) simLaneLocked(iface string) (Network, bool) {
	n, ok := findNetwork(c.nets, iface)
	if !ok || !n.Unavailable() || n.Transport != TransportCellular {
		return Network{}, false
	}
	id := n.Identity()
	return n, id != nil && isSimIdentity(*id)
}

// ---- route ops ---------------------------------------------------------------------------

func (c *Core) batch(a args) (any, *OpError) {
	ops, _ := a["ops"].([]any)
	if ops == nil {
		return nil, invalid("batch needs ops")
	}
	results := make([]any, 0, len(ops))
	for _, raw := range ops {
		item, _ := raw.(map[string]any)
		data, err := c.mutate(func(t *txn) (any, *OpError) { return c.routeAppLocked(t, args(item)) })
		if err != nil {
			results = append(results, map[string]any{"ok": false, "error": map[string]any{"code": err.Code, "message": err.Message}})
		} else {
			results = append(results, map[string]any{"ok": true, "data": data})
		}
	}
	return results, nil
}

func isKeep(v any) bool {
	s, ok := v.(string)
	return v == nil || (ok && s == dnsKeep)
}

// routeAppLocked is one batch item (bind or adopt): register the route and make it active.
// Kotlin starts the app afterwards when "launch" is true.
func (c *Core) routeAppLocked(t *txn, a args) (any, *OpError) {
	if a == nil {
		return nil, invalid("batch item must be an object")
	}
	iface, app := a.str("iface"), a.str("app")
	if iface == "" || app == "" {
		return nil, invalid("iface and app are required")
	}
	saved := c.store.find(iface, app)
	uid, ok := a.intArg("uid")
	if !ok && saved != nil {
		uid, ok = saved.UID, true
	}
	if !ok || uid < 0 {
		return nil, invalid("uid is required")
	}
	n, usable := c.laneStateLocked(iface)
	onSim := false // routed to a SIM that is not the default data SIM: waits for it
	if !usable {
		sim, ok := c.simLaneLocked(iface)
		if !ok {
			err := networkMissing(c.laneWordLocked(iface))
			if saved != nil {
				saved.Error = &err.Message
			}
			return nil, err
		}
		n, onSim = sim, true
	}
	route := newSavedRoute(app, app, iface)
	if saved != nil {
		route = *saved
	}
	if name := strings.TrimSpace(a.str("name")); name != "" {
		route.Name = name
	}
	if r := a.boolp("restore"); r != nil {
		route.Restore = *r
	}
	if id := n.Identity(); id != nil {
		route.Network = copyStr(id)
	}
	route.UID = uid
	if !isKeep(a["dns"]) {
		route.DNS = a["dns"]
		c.setLaneDNSLocked(iface, a["dns"])
	}
	if lim, ok := a["limit"].(map[string]any); ok {
		route.Limit = lim
		down, _ := args(lim).floatp("down")
		up, _ := args(lim).floatp("up")
		c.setLaneLimitLocked(iface, down, up)
	}
	route.Error, route.Waiting = nil, onSim
	route.SavedAt = c.now()
	c.store.upsert(route)
	r := c.store.find(iface, app)
	c.activateLocked(t, r)
	launch := a.str("op") != "adopt" && a.str("running_policy") != "adopt"
	if onSim {
		// Blocked until the SIM is the default data SIM: nothing to start yet.
		return map[string]any{"id": app, "pid": nil, "pids": []int{}, "warnings": []string{n.Reason}, "launch": false, "waiting": true}, nil
	}
	return map[string]any{"id": app, "pid": nil, "pids": []int{}, "warnings": []string{}, "launch": launch}, nil
}

func (c *Core) moveApp(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		iface, app, to := a.str("iface"), a.str("app"), a.str("to")
		if iface == "" || app == "" || to == "" {
			return nil, invalid("iface, app and to are required")
		}
		cur := c.store.find(iface, app)
		if cur == nil {
			return nil, opErr("not_found", "No routed app matches this request.")
		}
		undo := map[string]any{"op": "move_app", "args": map[string]any{"iface": to, "app": app, "to": iface, "running_policy": "adopt"}}
		result := map[string]any{"id": app, "pids": []int{}, "warnings": []string{}, "launch": false, "undo": undo}
		n, usable := c.laneStateLocked(to)
		onSim := false
		if !usable {
			sim, ok := c.simLaneLocked(to)
			if !ok {
				return nil, networkMissing(c.laneWordLocked(to))
			}
			n, onSim = sim, true
			result["waiting"] = true
			result["warnings"] = []string{n.Reason}
		}
		if iface == to {
			return result, nil
		}
		route := *cur
		if uid, ok := a.intArg("uid"); ok && uid >= 0 {
			route.UID = uid
		}
		c.store.forget(iface, app)
		c.store.forget(to, app)
		route.Iface, route.Network, route.Error, route.Waiting = to, copyStr(n.Identity()), nil, onSim
		route.Active = false
		route.SavedAt = c.now()
		c.store.upsert(route)
		c.activateLocked(t, c.store.find(to, app))
		t.reset(route.UID)
		return result, nil
	})
}

func (c *Core) removeRoute(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		return c.removeRouteLocked(t, a.str("iface"), a.str("app"))
	})
}

func (c *Core) removeRouteLocked(t *txn, iface, app string) (any, *OpError) {
	r, ok := c.store.removeToRecent(iface, app, c.now())
	if !ok {
		return nil, notSaved()
	}
	if r.Active {
		t.reset(r.UID)
	}
	return map[string]any{"undo": map[string]any{"op": "restore_route", "args": map[string]any{"iface": iface, "app": app}}}, nil
}

func (c *Core) restoreRoute(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		iface, app := a.str("iface"), a.str("app")
		route, ok := c.store.takeForRestore(iface, app)
		if !ok {
			return nil, notSaved()
		}
		if uid, ok := a.intArg("uid"); ok && uid >= 0 {
			route.UID = uid
		}
		route.Error = nil
		route.Active = false
		route.Waiting = false
		lane, usable := c.laneStateLocked(iface)
		onNet := usable && (route.Network == nil || lane.Identity() == nil || *lane.Identity() == *route.Network)
		if !onNet && !c.store.effectiveRestore(route) {
			c.store.upsert(route)
			return nil, networkMissing(c.networkWordLocked(route.Network, iface))
		}
		route.Waiting = !onNet
		c.store.upsert(route)
		r := c.store.find(iface, app)
		c.activateLocked(t, r)
		r.Waiting = !onNet
		t.reset(route.UID)
		return map[string]any{"launch": false}, nil
	})
}

func (c *Core) forgetRoute(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		iface, app := a.str("iface"), a.str("app")
		cur := c.store.find(iface, app)
		wasActive, uid := cur != nil && cur.Active, 0
		if cur != nil {
			uid = cur.UID
		}
		if !c.store.forget(iface, app) {
			return nil, notSaved()
		}
		if wasActive {
			t.reset(uid)
		}
		return map[string]any{}, nil
	})
}

func (c *Core) startApp(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		iface, app := a.str("iface"), a.str("app")
		r := c.store.find(iface, app)
		if r == nil {
			return nil, notSaved()
		}
		if uid, ok := a.intArg("uid"); ok && uid >= 0 {
			r.UID = uid
		}
		lane, usable := c.laneStateLocked(iface)
		if !usable || (r.Network != nil && lane.Identity() != nil && *lane.Identity() != *r.Network) {
			msg := networkMissing(c.networkWordLocked(r.Network, iface))
			r.Error = &msg.Message
			return nil, msg
		}
		r.Error, r.Waiting = nil, false
		c.activateLocked(t, r)
		return map[string]any{"pid": nil, "launch": true}, nil
	})
}

func (c *Core) setSettings(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		if v := a.boolp("auto_restore"); v != nil {
			c.store.Settings.AutoRestore = *v
		}
		if v := a.boolp("route_on_start"); v != nil {
			c.store.Settings.RouteOnStart = *v
		}
		if v := a.boolp("reconnect_on_move"); v != nil {
			c.store.Settings.ReconnectOnMove = *v
		}
		c.watchLocked(t)
		return map[string]any{"settings": c.store.settingsJSON()}, nil
	})
}

func (c *Core) setRouteOptions(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		r := c.store.find(a.str("iface"), a.str("app"))
		if r == nil {
			return nil, notSaved()
		}
		if v := a.boolp("restore"); v != nil {
			r.Restore = *v
		}
		if v := a.str("running_choice"); v != "" {
			if !validChoice(v) {
				return nil, invalid("running_choice must be one of %s", strings.Join(runningChoices, ", "))
			}
			r.RunningChoice = v
		}
		if a.has("network") {
			r.Network = strPtr(a.str("network"))
		}
		c.watchLocked(t)
		return map[string]any{}, nil
	})
}

func (c *Core) restoreNow(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		iface := a.str("iface")
		var waiting []string
		for _, r := range c.store.Routes {
			if r.Active && r.Waiting && r.Iface == iface {
				waiting = append(waiting, r.App)
			}
		}
		c.watchLocked(t)
		restored := []string{}
		for _, app := range waiting {
			if r := c.store.activeOf(app); r != nil && !r.Waiting {
				restored = append(restored, r.DisplayName())
			}
		}
		if len(restored) == 0 && len(waiting) > 0 {
			return nil, networkMissing(c.laneWordLocked(iface))
		}
		return map[string]any{"restored": restored}, nil
	})
}

func (c *Core) removeNamespace(a args) (any, *OpError) {
	return c.mutate(func(t *txn) (any, *OpError) {
		iface := a.str("iface")
		var apps []string
		for _, r := range c.store.Routes {
			if r.Iface == iface {
				apps = append(apps, r.App)
			}
		}
		for _, app := range apps {
			if _, err := c.removeRouteLocked(t, iface, app); err != nil {
				return nil, err
			}
		}
		return map[string]any{"removed": true}, nil
	})
}

func (c *Core) reconnect() map[string]any {
	res, _ := c.mutate(func(t *txn) (any, *OpError) {
		c.watchLocked(t)
		refreshed := []string{}
		for _, n := range c.nets {
			if n.Usable() {
				refreshed = append(refreshed, n.Iface)
			}
		}
		return map[string]any{"refreshed": refreshed}, nil
	})
	out := res.(map[string]any)
	out["tun_reattached"] = c.tunAttached()
	return out
}

// teardownIdle removes routes without running apps on the desktop. Android cannot see other
// apps' processes, and an active route costs nothing while its app is idle, so nothing goes.
func (c *Core) teardownIdle() map[string]any {
	c.mu.RLock()
	defer c.mu.RUnlock()
	n := 0
	for _, r := range c.store.Routes {
		if r.Active {
			n++
		}
	}
	return map[string]any{"removed": []string{}, "remaining": n}
}

// reset sends every saved route to Recently removed (each can still be restored), resets the
// routed apps' flows and clears DNS and limits.
func (c *Core) reset() any {
	res, _ := c.mutate(func(t *txn) (any, *OpError) {
		now := c.now()
		removed := 0
		for _, r := range c.store.Routes {
			if r.Active {
				removed++
				t.reset(r.UID)
			}
			c.store.pushRecent(r, now)
		}
		c.store.Routes = nil
		for iface := range c.store.Lanes {
			c.dnsMgr.ClearPolicy(iface)
			c.shaping.Remove(iface)
		}
		c.store.Lanes = map[string]LaneOptions{}
		t.sync = true
		return map[string]any{
			"removed_bindings": removed, "removed_adoptions": 0, "removed_pins": 0,
			"still_running": []int{}, "routes_restored": true,
		}, nil
	})
	return res
}

// ---- DNS and limits ----------------------------------------------------------------------

// setLaneDNSLocked stores and applies a DNS choice for a lane without probing.
func (c *Core) setLaneDNSLocked(iface string, spec any) {
	lo := c.store.Lanes[iface]
	switch v := spec.(type) {
	case string:
		if v != dns.Auto {
			return
		}
		lo.DNS = dns.Auto
	case []any:
		var list []string
		for _, s := range v {
			if str, ok := s.(string); ok {
				list = append(list, str)
			}
		}
		servers, err := dns.ValidateServers(list)
		if err != nil {
			c.logf(LogWarn, "DNS for %s: %v", iface, err)
			return
		}
		lo.DNS = toAnyList(servers)
	default:
		return
	}
	c.store.Lanes[iface] = lo
	c.applyLaneOptions(iface, lo)
}

func (c *Core) setLaneLimitLocked(iface string, down, up *float64) error {
	snap, err := c.shaping.SetLimit(iface, down, up)
	if err != nil {
		return err
	}
	lo := c.store.Lanes[iface]
	lo.Down, lo.Up = snap.Down, snap.Up
	c.store.Lanes[iface] = lo
	return nil
}

func toAnyList(list []string) []any {
	out := make([]any, len(list))
	for i, s := range list {
		out[i] = s
	}
	return out
}

func (c *Core) laneKnownLocked(iface string) bool {
	if _, ok := findNetwork(c.nets, iface); ok {
		return true
	}
	_, ok := c.store.Adapters[iface]
	return ok
}

// setDNS: "auto" (the network's own servers) or 1..4 IPv4 servers, probed through the network
// when it is up and ordered answering-first.
func (c *Core) setDNS(a args) (any, *OpError) {
	iface := a.str("iface")
	c.mu.RLock()
	known := c.laneKnownLocked(iface)
	n, up := c.laneStateLocked(iface)
	c.mu.RUnlock()
	if iface == "" || !known {
		return nil, opErr("not_found", "No network named %q.", iface)
	}
	var servers []string
	automatic := false
	var warnings []string
	switch v := a["dns"].(type) {
	case string:
		if v != dns.Auto {
			return nil, invalid("unsupported dns value %q", v)
		}
		automatic = true
		servers = autoServers(n.DNS)
	case []any:
		var list []string
		for _, s := range v {
			if str, ok := s.(string); ok {
				list = append(list, str)
			}
		}
		var err error
		if servers, err = dns.ValidateServers(list); err != nil {
			return nil, invalid("%v", err)
		}
		if up {
			ans := c.dnsMgr.ProbeServers(c.ctx(), n.index, servers, 1500*time.Millisecond)
			if len(ans) == 0 {
				warnings = append(warnings, "no DNS server answered through this network yet; name lookups may fail")
			} else {
				servers = dns.OrderServers(servers, ans)
			}
		}
	default:
		return nil, invalid("dns must be 'auto' or a server list")
	}
	_, _ = c.mutate(func(t *txn) (any, *OpError) {
		lo := c.store.Lanes[iface]
		if automatic {
			lo.DNS = dns.Auto
		} else {
			lo.DNS = toAnyList(servers)
		}
		c.store.Lanes[iface] = lo
		c.applyLaneOptions(iface, lo)
		return nil, nil
	})
	if warnings == nil {
		warnings = []string{}
	}
	return map[string]any{"iface": iface, "servers": servers, "automatic": automatic, "warnings": warnings}, nil
}

func (c *Core) setLimit(a args) (any, *OpError) {
	iface := a.str("iface")
	down, ok1 := a.floatp("down")
	up, ok2 := a.floatp("up")
	if iface == "" || !ok1 || !ok2 {
		return nil, invalid("set_limit needs iface, down and up (Mbit/s or null)")
	}
	return c.mutate(func(t *txn) (any, *OpError) {
		if err := c.setLaneLimitLocked(iface, down, up); err != nil {
			return nil, invalid("%v", err)
		}
		lo := c.store.Lanes[iface]
		return map[string]any{"iface": iface, "down": lo.Down, "up": lo.Up}, nil
	})
}

// autoServers is what "auto" resolves to: the network's IPv4 servers, then the public
// fallback, at most dns.MaxServers (as on Windows).
func autoServers(netDNS []string) []string {
	seen := map[string]bool{}
	out := []string{}
	for _, s := range append(append([]string(nil), netDNS...), dns.PublicFallback...) {
		norm, err := dns.ValidateServer(s)
		if err != nil || seen[norm] {
			continue
		}
		seen[norm] = true
		out = append(out, norm)
	}
	if len(out) > dns.MaxServers {
		out = out[:dns.MaxServers]
	}
	return out
}
