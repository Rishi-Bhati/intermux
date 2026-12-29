package engine

import (
	"strings"
	"sync"
)

// EventRingSize is how many route events the engine keeps.
const EventRingSize = 256

// folderReplaced is the kind of the event that says that the engine's folder was moved aside. It is
// about no route, and for every user.
const folderReplaced = "folder_replaced"

// Event records something the engine did to a route on its own (network lost, back, moved), or that
// its folder was replaced.
type Event struct {
	ID        uint64  `json:"id"`
	Time      int64   `json:"time"` // Unix seconds
	Kind      string  `json:"kind"` // waiting, restored, moved, removed, folder_replaced
	RouteID   string  `json:"route_id"`
	RouteKind string  `json:"route_kind"` // binding, adoption, pin
	App       string  `json:"app"`
	AppName   string  `json:"app_name"`
	Iface     string  `json:"iface"`
	FromIface string  `json:"from_iface,omitempty"`
	Network   *string `json:"network"`
	OwnerSID  string  `json:"owner_sid,omitempty"`
	Folder    string  `json:"folder,omitempty"` // where the replaced folder is now
}

// EventRing is a fixed-size ring of events with increasing IDs.
type EventRing struct {
	mu     sync.Mutex
	size   int
	buf    []Event
	nextID uint64
}

// NewEventRing returns a ring holding at most size events.
func NewEventRing(size int) *EventRing {
	if size <= 0 {
		size = EventRingSize
	}
	return &EventRing{size: size, nextID: 1}
}

// Add stores ev with the next ID and returns that ID.
func (r *EventRing) Add(ev Event) uint64 {
	r.mu.Lock()
	defer r.mu.Unlock()
	ev.ID = r.nextID
	r.nextID++
	r.buf = append(r.buf, ev)
	if len(r.buf) > r.size {
		r.buf = append([]Event(nil), r.buf[len(r.buf)-r.size:]...)
	}
	return ev.ID
}

// LastID is the ID of the newest event ever added (0 when none).
func (r *EventRing) LastID() uint64 {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.nextID - 1
}

// Since returns events newer than since, oldest first. When ownerSID is not empty only that
// user's events are returned, and those for everyone.
func (r *EventRing) Since(since uint64, ownerSID string) []Event {
	r.mu.Lock()
	defer r.mu.Unlock()
	out := []Event{}
	for _, ev := range r.buf {
		if ev.ID <= since {
			continue
		}
		if ownerSID != "" && ev.Kind != folderReplaced && !strings.EqualFold(ev.OwnerSID, ownerSID) {
			continue
		}
		out = append(out, ev)
	}
	return out
}
