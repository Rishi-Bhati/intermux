package engine

import (
	"fmt"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/pidmap"
)

// What the engine keeps for a user has a bound.

func TestLimitsForMissingAdaptersHaveABound(t *testing.T) {
	eng, np, _ := watchFixture(t)
	limit := func(iface string, down *float64, c Caller) error {
		_, err := eng.SetLimit(iface, down, nil, c)
		return err
	}
	// Taking a limit away that was never there leaves nothing.
	for i := 0; i < 1000; i++ {
		if err := limit(fmt.Sprintf("gone %d", i), nil, userA); err != nil {
			t.Fatal(err)
		}
	}
	if n := len(eng.shaping.Keys()); n != 0 {
		t.Fatalf("%d entries for nothing", n)
	}
	refused := 0
	for i := 0; i < 1000; i++ {
		if err := limit(fmt.Sprintf("made up %d", i), mbit(1), userA); err != nil {
			if !strings.HasPrefix(err.Error(), "no_slot: ") || !strings.Contains(err.Error(), "not connected") {
				t.Fatalf("unclear: %v", err)
			}
			refused++
		}
	}
	if n := len(eng.shaping.Keys()); n != MaxAbsentLimitsPerUser || refused != 1000-MaxAbsentLimitsPerUser {
		t.Fatalf("%d entries, %d refused", n, refused)
	}
	// What is there already may change, an adapter that is there always works, and so does
	// another user.
	for what, err := range map[string]error{
		"a change":            limit("made up 3", mbit(2), userA),
		"a present adapter":   limit("wi-fi", mbit(3), userA),
		"another user":        limit("made up 3", mbit(4), userB),
		"taking one away":     limit("made up 5", nil, userA),
		"with 0 as no limit":  limit("made up 6", mbit(0), userA),
		"one in its place":    limit("a phone", mbit(5), userA),
		"a second one":        limit("a VPN", mbit(5), userA),
		"no limit on nothing": limit("made up 999", nil, userA),
	} {
		if err != nil {
			t.Errorf("%s: %v", what, err)
		}
	}
	if err := limit("one more", mbit(1), userA); err == nil {
		t.Error("over the bound again")
	}
	// The limit for the phone holds when it is plugged in, and it makes room then.
	np.list = append(np.list, nics.NICInfo{Name: "a phone", IfIndex: 40, Kind: nics.KindEthernet, Up: true, Bindable: true})
	if l := eng.StatusFor(userA)["limits"]; !strings.Contains(fmt.Sprint(l), "a phone") {
		t.Errorf("the phone's limit is lost: %v", l)
	}
	if err := limit("one more", mbit(1), userA); err != nil {
		t.Error(err)
	}
}

// The count and the new entry are one step.
func TestLimitsForMissingAdaptersHaveABoundInParallel(t *testing.T) {
	eng, _, _ := watchFixture(t)
	var wg sync.WaitGroup
	for w := 0; w < 16; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				_, _ = eng.SetLimit(fmt.Sprintf("made up %d %d", w, i), mbit(1), nil, userA)
			}
		}()
	}
	wg.Wait()
	if n := len(eng.shaping.Keys()); n != MaxAbsentLimitsPerUser {
		t.Fatalf("%d entries", n)
	}
}

func TestPinsToMadeUpAdaptersLeaveNoCounters(t *testing.T) {
	eng, np, _ := watchFixture(t)
	for i := 0; i < 1000; i++ {
		if _, err := eng.PinExe(firefox, fmt.Sprintf("made up %d", i), sidA, DefaultRouteFlags()); err != nil {
			t.Fatal(err)
		}
	}
	if got := eng.Counters(nil, nil, nil).Interfaces; len(got) != 0 {
		t.Fatalf("%d adapters are counted", len(got))
	}
	// A real one that comes later is counted from then on.
	if _, err := eng.PinExe(firefox, "a phone", sidA, DefaultRouteFlags()); err != nil {
		t.Fatal(err)
	}
	np.list = append(np.list, nics.NICInfo{Name: "a phone", IfIndex: 40, Kind: nics.KindEthernet, Up: true, Bindable: true})
	eng.WatchNetworks()
	if _, ok := eng.Counters(nil, nil, nil).Interfaces["a phone"]; !ok {
		t.Fatal("the adapter that came back is not counted")
	}
}

func TestCountersOfEndedProcessesGo(t *testing.T) {
	eng, _, pr := watchFixture(t)
	for pid := uint32(5000); pid < 6000; pid++ {
		eng.counters.FlowStart("Wi-Fi", "", pid).Close()
	}
	open := eng.counters.FlowStart("Wi-Fi", "", 6000)
	eng.counters.FlowStart("Wi-Fi", "", 1000).Close()
	var procs []pidmap.ProcInfo
	for _, p := range pr.procs {
		procs = append(procs, p)
	}
	eng.takeSnapshot(procs)
	left := func() (pids []uint32) {
		for pid := range eng.Counters(nil, nil, nil).PIDs {
			pids = append(pids, pid)
		}
		slices.Sort(pids)
		return pids
	}
	if got := left(); !slices.Equal(got, []uint32{1000, 6000}) {
		t.Fatalf("left %v", got)
	}
	open.Close()
	eng.takeSnapshot(procs)
	if got := left(); !slices.Equal(got, []uint32{1000}) {
		t.Fatalf("left %v", got)
	}
}

// The processes of a route that was moved again and again are the ones that still run.
func TestAMovedRouteForgetsEndedProcesses(t *testing.T) {
	eng, _, pr := watchFixture(t)
	mustBind(t, eng, "a", "Wi-Fi", firefox, 1000, userA, "keep", nil)
	for pid := uint32(5000); pid < 5100; pid++ {
		pr.procs[pid] = pidmap.ProcInfo{PID: pid, Exe: firefox, UserSID: sidA, StartTime: uint64(pid)}
		if _, err := eng.MoveRoute("a", "Wi-Fi", []uint32{pid}, sidA, nil, false, nil); err != nil {
			t.Fatal(err)
		}
		delete(pr.procs, pid)
	}
	if n := len(eng.bindings["a"].PIDs); n > 2 {
		t.Fatalf("%d processes", n)
	}
}

func TestVerifyLeavesNoConnectionOpen(t *testing.T) {
	var open atomic.Int32
	srv := httptest.NewUnstartedServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte("192.0.2.1")) }))
	srv.Config.ConnState = func(_ net.Conn, state http.ConnState) {
		switch state {
		case http.StateNew:
			open.Add(1)
		case http.StateClosed:
			open.Add(-1)
		}
	}
	srv.Start()
	defer srv.Close()
	eng, _, _ := watchFixture(t)
	eng.verifyURL = srv.URL
	for i := 0; i < 20; i++ {
		if res, err := eng.Verify("Wi-Fi"); err != nil || res.PublicIP == nil {
			t.Fatalf("%+v %v", res, err)
		}
	}
	for end := time.Now().Add(5 * time.Second); open.Load() != 0; time.Sleep(time.Millisecond) {
		if time.Now().After(end) {
			t.Fatalf("%d connections stay open", open.Load())
		}
	}
}
