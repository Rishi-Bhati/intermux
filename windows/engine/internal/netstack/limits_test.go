package netstack

import (
	"testing"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
)

func TestTheLimitsOfAFlow(t *testing.T) {
	s := &Stack{cfg: Config{Shaping: shaping.NewManager()}}
	for _, c := range []struct {
		dec Decision
		key string
	}{
		{Decision{IsBound: true, IfaceName: "Wi-Fi"}, "Wi-Fi"},
		{Decision{IsBound: true, IfaceName: "Wi-Fi", LimitKey: "Wi-Fi of a user"}, "Wi-Fi of a user"},
	} {
		want := s.cfg.Shaping.GetOrCreate(c.key)
		if down, up := s.limits(c.dec); down != want.Down || up != want.Up {
			t.Errorf("%+v does not have the limits of %q", c.dec, c.key)
		}
	}
	if down, up := s.limits(Decision{IfaceName: "Wi-Fi"}); down != nil || up != nil {
		t.Error("a flow without a route has limits")
	}
}
