package droid

import (
	"fmt"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/routewatch"
)

// networkWordLocked is what a notice calls a route's network: its identity (Wi-Fi name,
// carrier), else the lane's title, else the interface.
func (c *Core) networkWordLocked(network *string, iface string) string {
	if network != nil && *network != "" {
		return *network
	}
	if n, ok := findNetwork(c.nets, iface); ok {
		return n.LaneTitle()
	}
	if m, ok := c.store.Adapters[iface]; ok && m.Title != "" {
		return m.Title
	}
	return iface
}

// noticeText is the same wording as the desktop editions.
func noticeText(kind, name, net, iface string) string {
	switch kind {
	case string(routewatch.ActWait):
		return fmt.Sprintf("%s is gone. %s paused until it returns.", net, name)
	case string(routewatch.ActResume):
		return fmt.Sprintf("%s is back. %s is routed through it again.", net, name)
	case string(routewatch.ActMove):
		return fmt.Sprintf("%s is back on %s. %s is routed through it again.", net, iface, name)
	case string(routewatch.ActRemove):
		return fmt.Sprintf("%s is gone. %s now uses the default network.", net, name)
	}
	return ""
}

func (c *Core) noticeLocked(t *txn, text string, undo any) {
	id := c.store.pushNotice(text, undo)
	t.notices = append(t.notices, Notice{ID: id, Text: text, Undo: undo})
}

// watchLocked runs one pass of the network watcher over the active routes: resume a waiting
// route whose network is back, move a route to another interface on the same network, and,
// once a route's network has been gone for LossGraceSec, make it wait (restore on) or remove
// it (restore off). Flows of a route whose network went are reset. Nothing happens before
// Kotlin has sent the networks once.
func (c *Core) watchLocked(t *txn) {
	if !c.netsKnown {
		return
	}
	now := c.opt.Now()
	wn := make([]routewatch.WatchNIC, 0, len(c.nets))
	for _, n := range c.nets {
		wn = append(wn, routewatch.WatchNIC{Name: n.Iface, Usable: n.Usable(), SSID: n.Identity()})
	}
	var routes []routewatch.WatchRoute
	for _, r := range c.store.Routes {
		if r.Active {
			routes = append(routes, routewatch.WatchRoute{
				ID: r.App, Iface: r.Iface, Network: r.network(),
				Restore: c.store.effectiveRestore(r), Waiting: r.Waiting,
			})
		}
	}
	acts := routewatch.DecideNetwork(routes, wn)
	lost := map[string]bool{}
	var nextCheck time.Duration
	for _, act := range acts {
		r := c.store.activeOf(act.ID)
		if r == nil {
			continue
		}
		name := r.DisplayName()
		switch act.Kind {
		case routewatch.ActResume:
			r.Waiting = false
			c.noticeLocked(t, noticeText(string(act.Kind), name, c.networkWordLocked(r.Network, r.Iface), r.Iface), nil)
			t.sync = true

		case routewatch.ActMove:
			from := r.Iface
			moved := *r
			moved.Iface, moved.Waiting, moved.Error = act.Iface, false, nil
			c.store.forget(act.Iface, r.App) // an older saved route of the app on that lane
			if cur := c.store.find(from, moved.App); cur != nil {
				*cur = moved
			}
			c.carryLaneOptionsLocked(from, act.Iface)
			c.noticeLocked(t, noticeText(string(act.Kind), name, c.networkWordLocked(moved.Network, from), act.Iface), nil)
			t.reset(moved.UID)

		case routewatch.ActWait, routewatch.ActRemove:
			lost[r.App] = true
			since, ok := c.missingSince[r.App]
			if r.Waiting {
				// Already waiting: its grace time is long over (restore was just turned off).
				since, ok = now.Add(-time.Duration(LossGraceSec)*time.Second), true
			}
			if !ok {
				since = now
				c.missingSince[r.App] = now
			}
			if wait := time.Duration(LossGraceSec)*time.Second - now.Sub(since); wait > 0 {
				if nextCheck == 0 || wait < nextCheck {
					nextCheck = wait
				}
				continue
			}
			delete(c.missingSince, r.App)
			word := c.networkWordLocked(r.Network, r.Iface)
			uid, iface, app := r.UID, r.Iface, r.App
			if act.Kind == routewatch.ActWait {
				r.Waiting = true
				c.noticeLocked(t, noticeText(string(act.Kind), name, word, iface), nil)
			} else {
				c.store.removeToRecent(iface, app, now.Unix())
				undo := map[string]any{"op": "restore_route", "args": map[string]any{"iface": iface, "app": app}}
				c.noticeLocked(t, noticeText(string(act.Kind), name, word, iface), undo)
			}
			t.reset(uid)
		}
	}
	for app := range c.missingSince {
		if !lost[app] {
			delete(c.missingSince, app)
		}
	}
	c.retargetSavedLocked()
	if c.graceStop != nil {
		c.graceStop()
		c.graceStop = nil
	}
	if nextCheck > 0 {
		c.graceStop = c.opt.AfterFunc(nextCheck+50*time.Millisecond, c.rewatch)
	}
}

// rewatch is the timer-driven pass after a grace time.
func (c *Core) rewatch() {
	t := &txn{}
	c.mu.Lock()
	before := c.storeJSONLocked()
	c.watchLocked(t)
	if c.storeJSONLocked() != before {
		c.saveLocked()
	}
	c.mu.Unlock()
	c.finish(t)
}

// retargetSavedLocked follows interface renames for routes that are not active: a saved route
// whose interface is gone, while its network (same identity) is up on another interface, moves
// there (mobile data often comes back on another rmnet interface).
func (c *Core) retargetSavedLocked() {
	for i := range c.store.Routes {
		r := &c.store.Routes[i]
		if r.Active || r.Network == nil {
			continue
		}
		if _, ok := findNetwork(c.nets, r.Iface); ok {
			continue
		}
		for _, n := range c.nets {
			if id := n.Identity(); id != nil && *id == *r.Network && n.Usable() && c.store.find(n.Iface, r.App) == nil {
				c.carryLaneOptionsLocked(r.Iface, n.Iface)
				r.Iface = n.Iface
				break
			}
		}
	}
}

// carryLaneOptionsLocked gives a lane the DNS and limit of the lane its routes came from, when
// it has none of its own (DNS and limits are kept per network).
func (c *Core) carryLaneOptionsLocked(from, to string) {
	lo, ok := c.store.Lanes[from]
	if !ok {
		return
	}
	if _, has := c.store.Lanes[to]; has {
		return
	}
	c.store.Lanes[to] = lo
	c.applyLaneOptions(to, lo)
}
