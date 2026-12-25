package droid

import (
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
)

// kindOrder sorts lanes the way the desktop editions do.
var kindOrder = []string{"ethernet", "wifi", "usb", "mobile", "bluetooth", "vpn"}

func kindRank(kind string) int {
	for i, k := range kindOrder {
		if k == kind {
			return i
		}
	}
	return len(kindOrder)
}

// rateTracker turns byte totals from successive snapshots into bytes per second. A name's first
// sample, or a total that went down (counters reset), reads as unknown (null).
type rateTracker struct {
	mu    sync.Mutex
	prev  map[string]rateSample
	rates map[string][2]*float64
}

type rateSample struct {
	down, up uint64
	at       time.Time
}

func (r *rateTracker) update(samples map[string][2]uint64, now time.Time) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.prev == nil {
		r.prev = map[string]rateSample{}
	}
	rates := make(map[string][2]*float64, len(samples))
	for name, s := range samples {
		var pair [2]*float64
		if p, ok := r.prev[name]; ok && s[0] >= p.down && s[1] >= p.up {
			if dt := now.Sub(p.at).Seconds(); dt > 0 {
				d := float64(s[0]-p.down) / dt
				u := float64(s[1]-p.up) / dt
				pair = [2]*float64{&d, &u}
			} else if old, ok := r.rates[name]; ok {
				pair = old
			}
		}
		if p, ok := r.prev[name]; !ok || now.Sub(p.at) > 0 || s[0] < p.down || s[1] < p.up {
			r.prev[name] = rateSample{down: s[0], up: s[1], at: now}
		}
		rates[name] = pair
	}
	for name := range r.prev {
		if _, ok := samples[name]; !ok {
			delete(r.prev, name)
		}
	}
	r.rates = rates
}

func (r *rateTracker) rate(name string) any {
	r.mu.Lock()
	defer r.mu.Unlock()
	pair, ok := r.rates[name]
	if !ok {
		return nil
	}
	return map[string]any{"down": pair[0], "up": pair[1]}
}

type lane struct {
	name       string
	net        *Network
	kind       string
	ssid       *string
	title      string
	remembered bool
}

// Snapshot is the "snapshot" reply: the same shape as the desktop editions plus the Android flags.
func (c *Core) Snapshot() map[string]any {
	vpnDown, vpnReason, vpnStarting := c.vpnOff()
	vpnActive := c.tunAttached() && !vpnDown
	cs := c.counters.Snapshot()
	now := c.opt.Now()

	c.mu.RLock()
	defer c.mu.RUnlock()

	samples := map[string][2]uint64{}
	for name, st := range cs.Interfaces {
		samples[name] = [2]uint64{st.RXBytes, st.TXBytes}
	}
	for app, st := range cs.Bindings {
		samples["route/"+app] = [2]uint64{st.RXBytes, st.TXBytes}
		if st.ActiveFlows > 0 {
			c.markSeen(app, now)
		}
	}
	c.rates.update(samples, now)

	return map[string]any{
		"interfaces":       c.laneRowsLocked(cs),
		"bindings":         c.bindingRowsLocked(now),
		"settings":         c.store.settingsJSON(),
		"recently_removed": c.store.recentlyRemovedJSON(),
		"notices":          c.store.noticesJSON(),
		"daemon_connected": true,
		"passwordless":     false,
		"vpn_available":    false,
		"dependencies":     []any{},
		"platform":         "android",
		"can_stop_apps":    false,
		"live_move":        true,
		"running_by_flows": true,
		"dns_attribution":  c.dnsAttribution(),
		"sim_details":      c.simDetailsJSON(),
		"engine": map[string]any{
			"installed":      true,
			"running":        true,
			"version":        Version,
			"needs_setup":    c.needsSetup,
			"vpn_active":     vpnActive,
			"vpn_reason":     vpnReasonJSON(vpnDown, vpnReason),
			"vpn_message":    vpnMessageJSON(vpnDown, vpnReason, c.otherVPN),
			"vpn_starting":   vpnDown && vpnStarting,
			"other_vpn":      c.otherVPN,
			"networks_known": c.netsKnown,
			"stats":          c.statsJSON(),
		},
	}
}

func vpnReasonJSON(down bool, reason string) any {
	if !down {
		return nil
	}
	return reason
}

func vpnMessageJSON(down bool, reason string, otherVPN bool) any {
	if !down {
		return nil
	}
	return vpnOffMessage(reason, otherVPN)
}

// simDetailsJSON: whether Android lets the app read the SIM list ("ok", "needs_permission",
// "unsupported"), null until Kotlin has said.
func (c *Core) simDetailsJSON() any {
	if c.simDetails == "" {
		return nil
	}
	return c.simDetails
}

func (c *Core) statsJSON() map[string]any {
	return map[string]any{
		"unattributed":      c.stats.unattributed.Load(),
		"unrouted":          c.stats.unrouted.Load(),
		"blocked":           c.stats.blocked.Load(),
		"dropped_multicast": c.stats.droppedMulticast.Load(),
		"unsupported":       c.stats.unsupported.Load(),
		"dns_per_app":       c.stats.dnsPerApp.Load(),
		"dns_fallback":      c.stats.dnsFallback.Load(),
	}
}

// laneRowsLocked lists present networks plus every lane a saved route uses (a missing one keeps
// the kind, Wi-Fi name and title it was last seen with). Routable lanes first, then by kind
// and name; a missing lane with routes sorts as if it were up, so it keeps its place.
func (c *Core) laneRowsLocked(cs counters.Snapshot) []any {
	var remembered []string
	isRemembered := map[string]bool{}
	for _, r := range c.store.Routes {
		if !isRemembered[r.Iface] {
			isRemembered[r.Iface] = true
			remembered = append(remembered, r.Iface)
		}
	}
	var lanes []lane
	for i := range c.nets {
		n := &c.nets[i]
		lanes = append(lanes, lane{name: n.Iface, net: n, kind: n.Kind(), ssid: n.SSID, title: n.LaneTitle(), remembered: isRemembered[n.Iface]})
	}
	for _, name := range remembered {
		if _, ok := findNetwork(c.nets, name); ok {
			continue
		}
		memo := c.store.Adapters[name]
		kind := memo.Kind
		if kind == "" {
			kind = "other"
		}
		title := memo.Title
		if title == "" {
			if memo.SSID != nil {
				title = *memo.SSID
			} else {
				title = name
			}
		}
		var ssid *string
		if kind == "wifi" {
			ssid = copyStr(memo.SSID)
		}
		lanes = append(lanes, lane{name: name, kind: kind, ssid: ssid, title: title, remembered: true})
	}
	sort.SliceStable(lanes, func(i, j int) bool {
		bi := listed(lanes[i])
		bj := listed(lanes[j])
		if bi != bj {
			return bi
		}
		if ki, kj := kindRank(lanes[i].kind), kindRank(lanes[j].kind); ki != kj {
			return ki < kj
		}
		return strings.ToLower(lanes[i].name) < strings.ToLower(lanes[j].name)
	})
	rows := make([]any, 0, len(lanes))
	for _, l := range lanes {
		rows = append(rows, c.laneRowLocked(l))
	}
	return rows
}

// listed: a lane the user can see as part of the working set (up, unavailable but routable, or
// holding a saved route), sorted before lanes that are only remembered.
func listed(l lane) bool {
	return (l.net != nil && (l.net.Usable() || l.net.Unavailable())) || l.remembered
}

func (c *Core) laneRowLocked(l lane) map[string]any {
	usable := l.net != nil && l.net.Usable()
	unavailable := l.net != nil && l.net.Unavailable()
	waiting, savedWaiting := false, false
	vpnDown, _, _ := c.vpnOff()
	for _, r := range c.store.Routes {
		if r.Iface != l.name {
			continue
		}
		if r.Active && (r.Waiting || vpnDown) {
			waiting = true // with the VPN down the route waits for it
		}
		if !usable && c.store.effectiveRestore(r) {
			savedWaiting = true
		}
	}
	state := "missing"
	switch {
	case unavailable:
		state = StateUnavailable
	case l.net != nil:
		state = "up"
	}
	ipv4 := []string{}
	var gateway, carrier any
	netDNS := []string{}
	row := map[string]any{}
	if l.net != nil {
		ipv4 = l.net.IPv4CIDRs()
		if l.net.Gateway != nil {
			gateway = *l.net.Gateway
		}
		if l.net.Carrier != nil {
			carrier = *l.net.Carrier
		}
		if l.net.DNS != nil {
			netDNS = l.net.DNS
		}
		row["transport"] = l.net.Transport
		row["metered"] = l.net.Metered
		row["validated"] = l.net.Validated
		row["default"] = l.net.Default
		row["ipv6"] = l.net.HasGlobalIPv6()
		if l.net.SubID != nil {
			row["sub_id"] = *l.net.SubID
		}
		if l.net.SimSlot != nil {
			row["sim_slot"] = *l.net.SimSlot
		}
		if unavailable && l.net.Reason != "" {
			row["reason"] = l.net.Reason
		}
	} else {
		row["transport"] = transportOfKind(l.kind)
	}
	lo := c.store.Lanes[l.name]
	dnsList := []any{}
	dnsAuto := true
	if list, ok := lo.DNS.([]any); ok {
		dnsList, dnsAuto = list, false
	}
	var limit any
	if lo.Down != nil || lo.Up != nil {
		limit = map[string]any{"down": lo.Down, "up": lo.Up}
	}
	var rate any
	if l.net != nil {
		rate = c.rates.rate(l.name)
	}
	for k, v := range map[string]any{
		"name":            l.name,
		"kind":            l.kind,
		"state":           state,
		"bindable":        usable || unavailable, // routes to an unavailable SIM lane wait for it
		"ipv4":            ipv4,
		"gateway":         gateway,
		"dns":             dnsList,
		"dns_auto":        dnsAuto,
		"network_dns":     netDNS,
		"limit":           limit,
		"rates":           rate,
		"namespace_rates": rate,
		"has_namespace":   true,
		"ssid":            l.ssid,
		"carrier":         carrier,
		"title":           l.title,
		"waiting":         waiting || savedWaiting,
		"can_set_dns":     true,
		"can_set_limit":   true,
		"can_check_ip":    usable,
	} {
		row[k] = v
	}
	return row
}

func (c *Core) bindingRowsLocked(now time.Time) []any {
	vpnDown, vpnReason, starting := c.vpnOff()
	rows := make([]any, 0, len(c.store.Routes))
	for _, r := range c.store.Routes {
		_, usable := c.laneUsableLocked(r)
		status := "not_running"
		routeErr := r.Error
		switch {
		case r.Active && (r.Waiting || !usable):
			status = "waiting"
		case r.Active && vpnDown:
			// The route is registered but Android's VPN is not up: the app's traffic is not
			// going through InterMux, so it is never "routed".
			status = "waiting"
			if !starting {
				msg := vpnOffMessage(vpnReason, c.otherVPN)
				routeErr = &msg
			}
		case r.Active:
			status = "routed"
		case r.Error != nil:
			status = "failed"
		}
		running := status == "routed" && now.Sub(c.lastSeen(r.App)) < RunningWindowSec*time.Second
		rows = append(rows, map[string]any{
			"iface": r.Iface, "app": r.App, "name": r.DisplayName(),
			"kind": "bound", "id": nil, "running": running, "pids": []int{}, "log_path": nil,
			"status": status, "restore": r.Restore, "network": r.Network,
			"running_choice": r.RunningChoice, "error": routeErr, "saved": true,
			"uid": r.UID, "active": r.Active, "live_move": true,
			"rates": c.rates.rate("route/" + r.App),
		})
	}
	return rows
}
