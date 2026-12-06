package engine

import "github.com/Rishi-Bhati/intermux/windows/engine/internal/routewatch"

// The watcher's decisions live in routewatch so the Android engine shares them.
type (
	WatchRoute      = routewatch.WatchRoute
	WatchNIC        = routewatch.WatchNIC
	WatchActionKind = routewatch.WatchActionKind
	WatchAction     = routewatch.WatchAction
)

const (
	ActWait   = routewatch.ActWait
	ActResume = routewatch.ActResume
	ActMove   = routewatch.ActMove
	ActRemove = routewatch.ActRemove
)

// DecideNetwork compares routes with the current adapters and returns what changed (see
// routewatch.DecideNetwork).
func DecideNetwork(routes []WatchRoute, list []WatchNIC) []WatchAction {
	return routewatch.DecideNetwork(routes, list)
}
