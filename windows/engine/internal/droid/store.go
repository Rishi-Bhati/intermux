package droid

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

// The saved state, kept as routes.json in the app's data directory. It has the same shape and
// rules as the desktop editions' store (rust/intermux-ui/src/wincore/routes.rs), plus what the
// Android engine also owns there: which routes are active (in the VPN), their UID, and the DNS
// and limit chosen per network.

const (
	StoreVersion        = 1
	RecentlyRemovedMax  = 20
	NoticesMax          = 10
	StoreFile           = "routes.json"
	runningChoiceAsk    = "ask"
	dnsKeep             = "keep"
	bootTolerateSeconds = 120
)

var runningChoices = []string{"ask", "close", "adopt", "separate"}

// SavedRoute is one app (package) sent through one network.
type SavedRoute struct {
	App     string  `json:"app"` // package name
	Name    string  `json:"name"`
	Iface   string  `json:"iface"`
	Network *string `json:"network"` // network identity (SSID / carrier), nil = the interface only
	UID     int     `json:"uid"`
	// DNS is "keep", "auto" or a list of servers, as the window sent it.
	DNS any `json:"dns"`
	// Limit is null or {"down", "up"} in Mbit/s.
	Limit         any     `json:"limit"`
	Restore       bool    `json:"restore"`
	RunningChoice string  `json:"running_choice"`
	Error         *string `json:"error"`
	SavedAt       int64   `json:"saved_at"`
	// Active: the route is applied (its app is in the VPN). Waiting: active, but its network is
	// gone, so its traffic is blocked until the network returns.
	Active  bool `json:"active"`
	Waiting bool `json:"waiting"`
}

func newSavedRoute(app, name, iface string) SavedRoute {
	return SavedRoute{App: app, Name: name, Iface: iface, DNS: dnsKeep, Restore: true, RunningChoice: runningChoiceAsk}
}

func (r *SavedRoute) UnmarshalJSON(b []byte) error {
	type plain SavedRoute
	v := plain(newSavedRoute("", "", ""))
	if err := json.Unmarshal(b, &v); err != nil {
		return err
	}
	*r = SavedRoute(v)
	return nil
}

func (r SavedRoute) is(iface, app string) bool { return r.Iface == iface && r.App == app }

// DisplayName is the name shown for the app.
func (r SavedRoute) DisplayName() string {
	if r.Name != "" {
		return r.Name
	}
	return r.App
}

func (r SavedRoute) network() string {
	if r.Network == nil {
		return ""
	}
	return *r.Network
}

type Settings struct {
	AutoRestore     bool `json:"auto_restore"`
	RouteOnStart    bool `json:"route_on_start"`
	ReconnectOnMove bool `json:"reconnect_on_move"`
}

func (s *Settings) UnmarshalJSON(b []byte) error {
	type plain Settings
	v := plain{AutoRestore: true, ReconnectOnMove: true}
	if err := json.Unmarshal(b, &v); err != nil {
		return err
	}
	*s = Settings(v)
	return nil
}

type RemovedRoute struct {
	Route     SavedRoute `json:"route"`
	RemovedAt int64      `json:"removed_at"`
}

type Notice struct {
	ID   uint64 `json:"id"`
	Text string `json:"text"`
	Undo any    `json:"undo"`
}

// AdapterMemo is what a network was last seen as, so a lane whose network is gone keeps its
// kind, name and place.
type AdapterMemo struct {
	Kind  string  `json:"kind"`
	SSID  *string `json:"ssid"`
	Title string  `json:"title"`
}

// LaneOptions are the DNS and limit chosen for one network.
type LaneOptions struct {
	DNS  any      `json:"dns"` // "auto" or a list of servers
	Down *float64 `json:"down"`
	Up   *float64 `json:"up"`
}

type Store struct {
	Version         int                    `json:"version"`
	Routes          []SavedRoute           `json:"routes"`
	Settings        Settings               `json:"settings"`
	RecentlyRemoved []RemovedRoute         `json:"recently_removed"`
	Notices         []Notice               `json:"notices"`
	NextNoticeID    uint64                 `json:"next_notice_id"`
	Adapters        map[string]AdapterMemo `json:"adapters"`
	Lanes           map[string]LaneOptions `json:"lanes"`
	// Sims is what each SIM identity ("sim:<subId>") was last called, for notices.
	Sims map[string]string `json:"sims"`
	// BootEpoch is when the phone last booted (Unix seconds), to tell a reboot from an engine restart.
	BootEpoch int64 `json:"boot_epoch"`
}

func NewStore() *Store {
	return &Store{
		Version:      StoreVersion,
		Settings:     Settings{AutoRestore: true, ReconnectOnMove: true},
		NextNoticeID: 1,
		Adapters:     map[string]AdapterMemo{},
		Lanes:        map[string]LaneOptions{},
		Sims:         map[string]string{},
	}
}

// ParseStore reads the file's text; an error means it is not a store.
func ParseStore(text []byte) (*Store, error) {
	var probe any
	if err := json.Unmarshal(text, &probe); err != nil {
		return nil, err
	}
	if _, ok := probe.(map[string]any); !ok {
		return nil, errors.New("not an object")
	}
	s := NewStore()
	if err := json.Unmarshal(text, s); err != nil {
		return nil, err
	}
	s.clean()
	return s, nil
}

func validChoice(c string) bool {
	for _, v := range runningChoices {
		if v == c {
			return true
		}
	}
	return false
}

// clean drops entries the engine cannot use and repairs counters.
func (s *Store) clean() {
	s.Version = StoreVersion
	keep := s.Routes[:0]
	for _, r := range s.Routes {
		if r.App == "" || r.Iface == "" {
			continue
		}
		if !validChoice(r.RunningChoice) {
			r.RunningChoice = runningChoiceAsk
		}
		if r.DNS == nil {
			r.DNS = dnsKeep
		}
		if !r.Active {
			r.Waiting = false
		}
		keep = append(keep, r)
	}
	s.Routes = keep
	rr := s.RecentlyRemoved[:0]
	for _, r := range s.RecentlyRemoved {
		if r.Route.App != "" && r.Route.Iface != "" {
			r.Route.Active, r.Route.Waiting = false, false
			rr = append(rr, r)
		}
	}
	s.RecentlyRemoved = rr
	if len(s.RecentlyRemoved) > RecentlyRemovedMax {
		s.RecentlyRemoved = s.RecentlyRemoved[:RecentlyRemovedMax]
	}
	if n := len(s.Notices) - NoticesMax; n > 0 {
		s.Notices = s.Notices[n:]
	}
	var highest uint64
	for _, n := range s.Notices {
		if n.ID > highest {
			highest = n.ID
		}
	}
	if s.NextNoticeID < highest+1 {
		s.NextNoticeID = highest + 1
	}
	if s.NextNoticeID < 1 {
		s.NextNoticeID = 1
	}
	if s.Adapters == nil {
		s.Adapters = map[string]AdapterMemo{}
	}
	if s.Lanes == nil {
		s.Lanes = map[string]LaneOptions{}
	}
	if s.Sims == nil {
		s.Sims = map[string]string{}
	}
}

func (s *Store) find(iface, app string) *SavedRoute {
	for i := range s.Routes {
		if s.Routes[i].is(iface, app) {
			return &s.Routes[i]
		}
	}
	return nil
}

// activeOf returns the active route of app (at most one: an app's UID can leave through one
// network only).
func (s *Store) activeOf(app string) *SavedRoute {
	for i := range s.Routes {
		if s.Routes[i].Active && s.Routes[i].App == app {
			return &s.Routes[i]
		}
	}
	return nil
}

// upsert saves a route, replacing the one for the same lane and app. A route for the same app
// on another lane stays (saved, not active when this one is).
func (s *Store) upsert(r SavedRoute) {
	s.dropRecent(r.Iface, r.App)
	if old := s.find(r.Iface, r.App); old != nil {
		*old = r
		return
	}
	s.Routes = append([]SavedRoute{r}, s.Routes...)
}

func (s *Store) dropRecent(iface, app string) {
	out := s.RecentlyRemoved[:0]
	for _, x := range s.RecentlyRemoved {
		if !x.Route.is(iface, app) {
			out = append(out, x)
		}
	}
	s.RecentlyRemoved = out
}

// removeToRecent takes a saved route off and puts it first in Recently removed.
func (s *Store) removeToRecent(iface, app string, now int64) (SavedRoute, bool) {
	for i, r := range s.Routes {
		if r.is(iface, app) {
			s.Routes = append(s.Routes[:i], s.Routes[i+1:]...)
			s.pushRecent(r, now)
			return r, true
		}
	}
	return SavedRoute{}, false
}

func (s *Store) pushRecent(r SavedRoute, now int64) {
	r.Active, r.Waiting = false, false
	s.dropRecent(r.Iface, r.App)
	s.RecentlyRemoved = append([]RemovedRoute{{Route: r, RemovedAt: now}}, s.RecentlyRemoved...)
	if len(s.RecentlyRemoved) > RecentlyRemovedMax {
		s.RecentlyRemoved = s.RecentlyRemoved[:RecentlyRemovedMax]
	}
}

// takeForRestore returns a route to bring back: from Recently removed (taken out) or the saved one.
func (s *Store) takeForRestore(iface, app string) (SavedRoute, bool) {
	for i, x := range s.RecentlyRemoved {
		if x.Route.is(iface, app) {
			s.RecentlyRemoved = append(s.RecentlyRemoved[:i], s.RecentlyRemoved[i+1:]...)
			return x.Route, true
		}
	}
	if r := s.find(iface, app); r != nil {
		return *r, true
	}
	return SavedRoute{}, false
}

// forget deletes a route everywhere; true when anything was there.
func (s *Store) forget(iface, app string) bool {
	before := len(s.Routes) + len(s.RecentlyRemoved)
	out := s.Routes[:0]
	for _, r := range s.Routes {
		if !r.is(iface, app) {
			out = append(out, r)
		}
	}
	s.Routes = out
	s.dropRecent(iface, app)
	return before != len(s.Routes)+len(s.RecentlyRemoved)
}

// pushNotice adds a notice (at most NoticesMax kept, newest last) and returns its id.
func (s *Store) pushNotice(text string, undo any) uint64 {
	id := s.NextNoticeID
	if id < 1 {
		id = 1
	}
	s.NextNoticeID = id + 1
	s.Notices = append(s.Notices, Notice{ID: id, Text: text, Undo: undo})
	if n := len(s.Notices) - NoticesMax; n > 0 {
		s.Notices = s.Notices[n:]
	}
	return id
}

// effectiveRestore is the route's own restore flag and the global setting. A route tied to a
// SIM always waits for it: which SIM carries mobile data is the user's choice in Android settings
// and not a network that went away, so such a route is never dropped for that.
func (s *Store) effectiveRestore(r SavedRoute) bool {
	return (r.Restore && s.Settings.AutoRestore) || (r.Network != nil && isSimIdentity(*r.Network))
}

// rememberAdapter records what a network looks like now; true when the memo changed.
func (s *Store) rememberAdapter(name, kind string, ssid *string, title string) bool {
	memo := AdapterMemo{Kind: kind, SSID: copyStr(ssid), Title: title}
	if old, ok := s.Adapters[name]; ok && old.Kind == memo.Kind && eqStr(old.SSID, memo.SSID) && old.Title == memo.Title {
		return false
	}
	s.Adapters[name] = memo
	return true
}

func (s *Store) settingsJSON() map[string]any {
	return map[string]any{
		"auto_restore":      s.Settings.AutoRestore,
		"route_on_start":    s.Settings.RouteOnStart,
		"reconnect_on_move": s.Settings.ReconnectOnMove,
	}
}

func (s *Store) recentlyRemovedJSON() []any {
	out := []any{}
	for _, r := range s.RecentlyRemoved {
		out = append(out, map[string]any{
			"app": r.Route.App, "name": r.Route.DisplayName(), "iface": r.Route.Iface,
			"network": r.Route.Network, "removed_at": r.RemovedAt,
		})
	}
	return out
}

func (s *Store) noticesJSON() []any {
	out := []any{}
	for _, n := range s.Notices {
		out = append(out, map[string]any{"id": n.ID, "text": n.Text, "undo": n.Undo})
	}
	return out
}

func (s *Store) clone() *Store {
	b, _ := json.Marshal(s)
	c := NewStore()
	_ = json.Unmarshal(b, c)
	return c
}

// LoadStore reads the store at path. A missing file gives defaults; an unreadable one is kept
// as "<name>.bad" and defaults are used.
func LoadStore(path string) (*Store, string) {
	text, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return NewStore(), "fresh"
	}
	if err == nil {
		if s, perr := ParseStore(text); perr == nil {
			return s, "read"
		}
	}
	_ = os.Rename(path, path+".bad")
	return NewStore(), "corrupt"
}

// WriteAtomic writes data to path through a temporary file and a rename.
func WriteAtomic(path string, data []byte) error {
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, "."+filepath.Base(path)+".*.tmp")
	if err != nil {
		return err
	}
	name := tmp.Name()
	_, werr := tmp.Write(data)
	if werr == nil {
		werr = tmp.Sync()
	}
	if cerr := tmp.Close(); werr == nil {
		werr = cerr
	}
	if werr == nil {
		werr = os.Rename(name, path)
	}
	if werr != nil {
		_ = os.Remove(name)
		return fmt.Errorf("save %s: %w", filepath.Base(path), werr)
	}
	return nil
}

func copyStr(p *string) *string {
	if p == nil {
		return nil
	}
	v := *p
	return &v
}

func eqStr(a, b *string) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	return *a == *b
}

func strPtr(s string) *string {
	if strings.TrimSpace(s) == "" {
		return nil
	}
	return &s
}
