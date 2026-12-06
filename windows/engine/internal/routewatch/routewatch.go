// Package routewatch decides what happens to routes when their network leaves or comes back.
// It is pure and shared by the Windows engine and the Android engine.
package routewatch

import "strings"

// WatchRoute is what the network watcher needs to know about one route (binding, adoption or pin).
type WatchRoute struct {
	ID      string
	Iface   string
	Network string // SSID the route is tied to; "" when it is tied to the adapter only
	Restore bool
	Waiting bool
}

// WatchNIC is one adapter as the watcher sees it.
type WatchNIC struct {
	Name   string
	Usable bool    // up and bindable
	SSID   *string // nil when unknown (not Wi-Fi, not connected, or no WLAN service)
}

// WatchActionKind says what the engine must do with a route.
type WatchActionKind string

const (
	ActWait   WatchActionKind = "waiting"  // network gone, restore on: keep the route, block its traffic
	ActResume WatchActionKind = "restored" // the same network is back: unblock
	ActMove   WatchActionKind = "moved"    // the adapter is unusable but another one is on the same SSID
	ActRemove WatchActionKind = "removed"  // network gone, restore off: drop the route
)

// WatchAction is one decision for one route.
type WatchAction struct {
	ID    string
	Kind  WatchActionKind
	Iface string // the new adapter for ActMove
}

// NetworkMatches reports whether nic carries the route's network. A route without a network
// only needs its adapter. An adapter whose SSID is unknown is trusted: without the WLAN service
// the engine cannot tell networks apart, and a disconnected Wi-Fi adapter is down anyway.
func NetworkMatches(network string, nic WatchNIC) bool {
	if network == "" || nic.SSID == nil {
		return true
	}
	return *nic.SSID == network
}

// DecideNetwork compares routes with the current adapters and returns what changed. It is pure:
// the engine applies the actions. Routes needing nothing are left out.
//
//   - The route's adapter is usable and on the route's network: resume it if it was waiting.
//   - Otherwise, restore off: remove the route.
//   - Otherwise, if another usable adapter is connected to the route's SSID: move the route there.
//   - Otherwise: mark it waiting (once).
func DecideNetwork(routes []WatchRoute, list []WatchNIC) []WatchAction {
	var out []WatchAction
	for _, r := range routes {
		var cur *WatchNIC
		for i := range list {
			if strings.EqualFold(list[i].Name, r.Iface) {
				cur = &list[i]
				break
			}
		}
		if cur != nil && cur.Usable && NetworkMatches(r.Network, *cur) {
			if r.Waiting {
				out = append(out, WatchAction{ID: r.ID, Kind: ActResume})
			}
			continue
		}
		if !r.Restore {
			out = append(out, WatchAction{ID: r.ID, Kind: ActRemove})
			continue
		}
		if r.Network != "" {
			moved := false
			for _, n := range list {
				if strings.EqualFold(n.Name, r.Iface) || !n.Usable || n.SSID == nil || *n.SSID != r.Network {
					continue
				}
				out = append(out, WatchAction{ID: r.ID, Kind: ActMove, Iface: n.Name})
				moved = true
				break
			}
			if moved {
				continue
			}
		}
		if !r.Waiting {
			out = append(out, WatchAction{ID: r.ID, Kind: ActWait})
		}
	}
	return out
}
