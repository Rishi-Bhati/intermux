package engine

import (
	"bytes"
	"encoding/json"
	"errors"
	"io/fs"
	"log"
	"os"
	"slices"
	"sort"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/safedir"
)

// StateFileName is the route state kept beside the journal (%ProgramData%\InterMux).
const StateFileName = "routes-state.json"

const stateVersion = 1

type persistedProc struct {
	PID   uint32 `json:"pid"`
	Start uint64 `json:"start"` // process creation time (FILETIME), guards against PID reuse
}

type persistedRoute struct {
	Kind      string `json:"kind"` // binding, adoption, pin
	ID        string `json:"id"`
	Iface     string `json:"iface"`
	App       string `json:"app"`
	AppName   string `json:"app_name"`
	OwnerSID  string `json:"owner_sid,omitempty"`
	CreatedAt string `json:"created_at"`
	RouteFlags
	Procs []persistedProc `json:"procs,omitempty"`
}

type engineSettings struct {
	ReconnectOnMove bool `json:"reconnect_on_move"`
}

func (s *engineSettings) UnmarshalJSON(b []byte) error {
	type plain engineSettings
	v := plain{ReconnectOnMove: true}
	if err := json.Unmarshal(b, &v); err != nil {
		return err
	}
	*s = engineSettings(v)
	return nil
}

type persistedState struct {
	Version  int              `json:"version"`
	Settings engineSettings   `json:"settings"`
	Routes   []persistedRoute `json:"routes"`
}

// reviveRoutes decides which saved routes come back after a service start. Pins always do.
// Bindings and adoptions come back with the processes that still run with the same start time;
// one with no such process left is dropped. inspect is the live process table.
func reviveRoutes(routes []persistedRoute, inspect func(uint32) (pidmap.ProcInfo, bool)) []persistedRoute {
	var out []persistedRoute
	for _, r := range routes {
		switch r.Kind {
		case "pin":
			r.Procs = nil
			out = append(out, r)
		case "binding", "adoption":
			var alive []persistedProc
			for _, p := range r.Procs {
				if p.PID == 0 || p.PID == 4 || p.Start == 0 {
					continue
				}
				info, ok := inspect(p.PID)
				if !ok || info.StartTime != p.Start {
					continue // exited, or the PID now belongs to another process
				}
				alive = append(alive, p)
			}
			if len(alive) == 0 {
				continue
			}
			r.Procs = alive
			out = append(out, r)
		}
	}
	return out
}

// procStart finds a process start time, from the last snapshot or by asking the OS.
func (e *Engine) procStart(pid uint32) (uint64, bool) {
	if p, ok := e.rules.Proc(pid); ok && p.StartTime != 0 {
		return p.StartTime, true
	}
	if p, ok := e.pidLookup.InspectPID(pid); ok && p.StartTime != 0 {
		return p.StartTime, true
	}
	return 0, false
}

func (e *Engine) buildState() persistedState {
	members := e.rules.MembersByBinding()
	type rec struct {
		r    persistedRoute
		pids []uint32
	}
	var recs []rec
	e.mu.RLock()
	reconnectOnMove := e.reconnectOnMove
	for _, b := range e.bindings {
		recs = append(recs, rec{persistedRoute{Kind: "binding", ID: b.ID, Iface: b.Iface, App: b.App, AppName: b.AppName, OwnerSID: b.OwnerSID, CreatedAt: b.CreatedAt, RouteFlags: b.RouteFlags}, liveMembers(members[b.ID], b.PIDs)})
	}
	for _, a := range e.adoptions {
		recs = append(recs, rec{persistedRoute{Kind: "adoption", ID: a.ID, Iface: a.Iface, App: a.App, AppName: a.AppName, OwnerSID: a.OwnerSID, CreatedAt: a.CreatedAt, RouteFlags: a.RouteFlags}, liveMembers(members[a.ID], a.PIDs)})
	}
	for _, p := range e.pins {
		recs = append(recs, rec{r: persistedRoute{Kind: "pin", ID: p.ID, Iface: p.Iface, App: p.App, AppName: p.AppName, OwnerSID: p.OwnerSID, CreatedAt: p.CreatedAt, RouteFlags: p.RouteFlags}})
	}
	e.mu.RUnlock()

	st := persistedState{
		Version:  stateVersion,
		Settings: engineSettings{ReconnectOnMove: reconnectOnMove},
		Routes:   make([]persistedRoute, 0, len(recs)),
	}
	for _, x := range recs {
		r := x.r
		r.RouteFlags.Network = copyNetwork(r.RouteFlags.Network)
		for _, pid := range x.pids {
			if start, ok := e.procStart(pid); ok {
				r.Procs = append(r.Procs, persistedProc{PID: pid, Start: start})
			}
		}
		st.Routes = append(st.Routes, r)
	}
	sort.Slice(st.Routes, func(i, j int) bool {
		if st.Routes[i].Kind != st.Routes[j].Kind {
			return st.Routes[i].Kind < st.Routes[j].Kind
		}
		return st.Routes[i].ID < st.Routes[j].ID
	})
	return st
}

// saveState writes the current routes when they differ from the last write. It is a no-op
// until loadState has run, so a fresh engine never overwrites saved routes it has not read.
func (e *Engine) saveState() {
	if !e.persist.Load() || e.statePath == "" {
		return
	}
	e.saveMu.Lock()
	defer e.saveMu.Unlock()
	raw, err := json.MarshalIndent(e.buildState(), "", "  ")
	if err != nil {
		return
	}
	raw = append(raw, '\n')
	if bytes.Equal(raw, e.lastSaved) {
		return
	}
	if err := journal.WriteProtectedFile(e.statePath, raw); err != nil {
		log.Printf("save %s: %v", e.statePath, err)
		return
	}
	e.lastSaved = raw
}

func readState(path string) (persistedState, error) {
	st := persistedState{
		Settings: engineSettings{ReconnectOnMove: true},
	}
	raw, err := safedir.ReadFile(path)
	if err != nil {
		return st, err
	}
	if err := json.Unmarshal(raw, &st); err != nil {
		return st, err
	}
	if st.Version != stateVersion {
		return st, errors.New("unsupported state version")
	}
	return st, nil
}

// loadState brings back saved routes (see reviveRoutes) and turns saving on. A corrupt file is
// kept as .bad and the engine starts empty.
func (e *Engine) loadState() {
	defer func() {
		e.persist.Store(true)
		e.saveState()
	}()
	if e.statePath == "" {
		return
	}
	st, err := readState(e.statePath)
	if err != nil {
		if !errors.Is(err, fs.ErrNotExist) {
			log.Printf("routes state %s unreadable, starting empty: %v", e.statePath, err)
			_ = os.Rename(e.statePath, e.statePath+".bad")
		}
		return
	}
	e.mu.Lock()
	e.reconnectOnMove = st.Settings.ReconnectOnMove
	e.mu.Unlock()
	routes := st.Routes
	if e.enforceSID {
		// Every route has an owner; one without is not used.
		routes = slices.DeleteFunc(slices.Clone(routes), func(r persistedRoute) bool { return r.OwnerSID == "" })
		if n := len(st.Routes) - len(routes); n > 0 {
			log.Printf("dropped %d saved routes that belong to nobody", n)
		}
	}
	for _, r := range reviveRoutes(routes, e.pidLookup.InspectPID) {
		e.restoreRoute(r)
	}
}

func (e *Engine) restoreRoute(r persistedRoute) {
	rule := pidmap.RouteRule{BindingID: r.ID, Iface: r.Iface, AppPath: r.App, OwnerSID: r.OwnerSID}
	switch r.Kind {
	case "pin":
		rule.IsPin = true
		e.rules.RegisterExe(r.App, rule)
		e.mu.Lock()
		e.pins[r.ID] = &PinRecord{ID: r.ID, Iface: r.Iface, App: r.App, AppName: r.AppName, OwnerSID: r.OwnerSID, CreatedAt: r.CreatedAt, RouteFlags: r.RouteFlags}
		e.mu.Unlock()
	case "binding", "adoption":
		rule.IsAdopt = r.Kind == "adoption"
		var pids []uint32
		for _, p := range r.Procs {
			var procSID string
			if e.enforceSID {
				info, ok := e.pidLookup.InspectPID(p.PID)
				if !ok {
					continue
				}
				procSID = info.UserSID
			}
			if err := e.rules.RegisterPID(p.PID, procSID, rule, e.enforceSID); err != nil {
				continue
			}
			pids = append(pids, p.PID)
		}
		if len(pids) == 0 {
			e.rules.UnregisterBinding(r.ID)
			return
		}
		e.mu.Lock()
		if r.Kind == "binding" {
			if r.App != "" {
				e.rules.RegisterExe(r.App, rule)
			}
			e.bindings[r.ID] = &BindingRecord{ID: r.ID, Iface: r.Iface, App: r.App, AppName: r.AppName, PIDs: pids, OwnerSID: r.OwnerSID, CreatedAt: r.CreatedAt, RouteFlags: r.RouteFlags}
		} else {
			e.adoptions[r.ID] = &AdoptionRecord{ID: r.ID, Iface: r.Iface, App: r.App, AppName: r.AppName, PIDs: pids, OwnerSID: r.OwnerSID, CreatedAt: r.CreatedAt, RouteFlags: r.RouteFlags}
		}
		e.mu.Unlock()
	default:
		return
	}
	if _, err := e.nicProvider.GetByName(e.ctx, r.Iface); err == nil {
		e.counters.EnsureInterface(r.Iface)
	}
	e.counters.EnsureBinding(r.ID)
}
