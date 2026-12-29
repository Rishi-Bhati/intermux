package engine

import (
	"errors"
	"strings"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/counters"
)

// Caller is who sent a request, as the pipe client's token says. Nothing in a request can
// change it.
type Caller struct {
	SID string
	// Admin is true when the client runs with administrator rights. A normal window of an
	// administrator's account does not: Windows gives it a token without them.
	Admin bool
}

// One engine serves every signed-in user of the computer. A route belongs to the user who made
// it, and so do DNS servers and speed limits: what a user sets for an adapter holds for that
// user's routes on it, and no other user sees it. Only "reconnect on move" is one for all users,
// so a user may change it while no other user has a route. An administrator may always change it.
const (
	sharedSettingsMsg = "Another user of this computer has routes. Only an administrator can change this setting now."
	noCallerMsg       = "permission_denied: caller SID unavailable"
)

// actsForAll reports whether c's requests cover every user's routes.
func (e *Engine) actsForAll(c Caller) bool { return !e.enforceSID || c.Admin }

// ownsRecord reports whether a record belongs to c. Unlike callerOwns, a caller without a SID
// owns nothing.
func (e *Engine) ownsRecord(owner string, c Caller) bool {
	return e.actsForAll(c) || (c.SID != "" && (owner == "" || strings.EqualFold(owner, c.SID)))
}

// eachRouteLocked calls f for every record. Caller holds e.mu.
func (e *Engine) eachRouteLocked(f func(id, iface, owner string)) {
	for _, b := range e.bindings {
		f(b.ID, b.Iface, b.OwnerSID)
	}
	for _, a := range e.adoptions {
		f(a.ID, a.Iface, a.OwnerSID)
	}
	for _, p := range e.pins {
		f(p.ID, p.Iface, p.OwnerSID)
	}
}

// settingsKey names the DNS servers and limits that the user sid set for iface. Without separate
// users the adapter's name is enough.
func (e *Engine) settingsKey(iface, sid string) string {
	if !e.enforceSID {
		return iface
	}
	return iface + "\x00" + strings.ToUpper(sid)
}

// ownSettings picks what the user sid set, by adapter.
func ownSettings[V any](e *Engine, all map[string]V, sid string) map[string]V {
	own := make(map[string]V)
	for key, v := range all {
		if iface, _, _ := strings.Cut(key, "\x00"); key == e.settingsKey(iface, sid) {
			own[iface] = v
		}
	}
	return own
}

// usedKeysLocked are the settings keys that a route uses, waiting ones too. Caller holds e.mu.
func (e *Engine) usedKeysLocked() map[string]bool {
	used := make(map[string]bool)
	e.eachRouteLocked(func(_, iface, owner string) { used[e.settingsKey(iface, owner)] = true })
	return used
}

// clearSettings takes the DNS servers and limits with this key away.
func (e *Engine) clearSettings(key string) {
	e.dnsMgr.ClearPolicy(key)
	e.shaping.Remove(key)
}

// checkSharedLocked refuses a change to the one setting that holds for every user's routes, while
// another user has any. Caller holds e.mu, also while it makes the change.
func (e *Engine) checkSharedLocked(c Caller) error {
	if e.actsForAll(c) {
		return nil
	}
	if c.SID == "" {
		return errors.New(noCallerMsg)
	}
	others := false
	e.eachRouteLocked(func(_, _, owner string) { others = others || !strings.EqualFold(owner, c.SID) })
	if others {
		return errors.New("permission_denied: " + sharedSettingsMsg)
	}
	return nil
}

// checkNewRouteID refuses an ID that names another user's route.
func (e *Engine) checkNewRouteID(id, callerSID string) error {
	e.mu.RLock()
	defer e.mu.RUnlock()
	if ref, ok := e.findRouteLocked(id); ok && !e.callerOwns(ref.owner, callerSID) {
		return errors.New("permission_denied: route belongs to another user")
	}
	return nil
}

// StatusFor is Status with only the caller's own routes, unless the caller is an administrator,
// and with the DNS servers, limits and proxies of the caller.
func (e *Engine) StatusFor(c Caller) map[string]any {
	st := e.status(c.SID)
	if e.actsForAll(c) {
		return st
	}
	bindings := []BindingRecord{}
	for _, b := range st["bindings"].([]BindingRecord) {
		if e.ownsRecord(b.OwnerSID, c) {
			bindings = append(bindings, b)
		}
	}
	adoptions := []AdoptionRecord{}
	for _, a := range st["adoptions"].([]AdoptionRecord) {
		if e.ownsRecord(a.OwnerSID, c) {
			adoptions = append(adoptions, a)
		}
	}
	pins := []PinRecord{}
	for _, p := range st["pins"].([]PinRecord) {
		if e.ownsRecord(p.OwnerSID, c) {
			pins = append(pins, p)
		}
	}
	st["bindings"], st["adoptions"], st["pins"] = bindings, adoptions, pins
	return st
}

// CountersFor is Counters without other users' routes and processes, unless the caller is an
// administrator. Adapter totals are the same for everyone.
func (e *Engine) CountersFor(ifaces, bindings []string, pids []uint32, c Caller) counters.Snapshot {
	snap := e.Counters(ifaces, bindings, pids)
	if e.actsForAll(c) {
		return snap
	}
	mine := make(map[string]counters.DirectionStats)
	e.mu.RLock()
	for id, v := range snap.Bindings {
		if ref, ok := e.findRouteLocked(id); ok && e.ownsRecord(ref.owner, c) {
			mine[id] = v
		}
	}
	e.mu.RUnlock()
	snap.Bindings = mine
	procs := make(map[uint32]counters.DirectionStats)
	for pid, v := range snap.PIDs {
		info, ok := e.rules.Proc(pid)
		if !ok {
			info, ok = e.pidLookup.InspectPID(pid)
		}
		if ok && c.SID != "" && strings.EqualFold(info.UserSID, c.SID) {
			procs[pid] = v
		}
	}
	snap.PIDs = procs
	return snap
}
