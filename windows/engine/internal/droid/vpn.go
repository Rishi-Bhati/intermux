package droid

// Why the VPN is down while routes are active (platform_state "vpn_reason").
const (
	ReasonNotStarted   = "not_started"   // the process just started and the VPN is not up yet
	ReasonStartBlocked = "start_blocked" // Android refused to start the VPN service from the background
	ReasonRevoked      = "revoked"       // another VPN took over, or the user switched InterMux off in Settings
	ReasonNoConsent    = "no_consent"    // the VPN permission is missing
	ReasonStopped      = "stopped"       // the user stopped it (notification, tile) or the tun went away
	ReasonFailed       = "failed"        // the VPN could not be built
	ReasonOtherVPN     = "other_vpn"     // another VPN was connected and nobody asked InterMux to take over
)

// VPNOffMessage is what a route says while its VPN is down.
const VPNOffMessage = "InterMux's VPN is off. Open InterMux to turn it back on."

// vpnOffMessage names another VPN only while one is connected: the user can also disconnect
// InterMux in Android's settings, which is a revoke too.
func vpnOffMessage(reason string, otherVPN bool) string {
	switch {
	case reason == ReasonNoConsent:
		return "InterMux needs your permission to start its VPN. Open InterMux to allow it."
	case otherVPN && reason == ReasonRevoked:
		return "Another VPN took over from InterMux's VPN. Open InterMux to turn it back on."
	case otherVPN:
		return "Another VPN is on, so InterMux's VPN is off. Open InterMux to turn it back on."
	}
	return VPNOffMessage
}

// setVPN records that Android's VPN is up or down (the platform said so, or the tun attached).
func (c *Core) setVPN(up bool, reason string) {
	c.vpnMu.Lock()
	defer c.vpnMu.Unlock()
	if up {
		c.vpnDown, c.vpnReason = false, ""
		return
	}
	if reason == "" {
		reason = ReasonStopped
	}
	c.vpnDown, c.vpnReason = true, reason
}

// markVPNDown is setVPN(false) that does not replace a reason already given.
func (c *Core) markVPNDown(reason string) {
	c.vpnMu.Lock()
	defer c.vpnMu.Unlock()
	if !c.vpnDown {
		c.vpnDown, c.vpnReason = true, reason
	}
}

// vpnOff reports whether the VPN is down, why, and whether the engine is just now asking
// Android to bring it up (then a route is "starting", not "off").
func (c *Core) vpnOff() (down bool, reason string, starting bool) {
	c.vpnMu.Lock()
	down, reason = c.vpnDown, c.vpnReason
	c.vpnMu.Unlock()
	return down, reason, c.applying.Load()
}

// vpnRetry is op "vpn_retry": Android can start the VPN service now (the app is in front, the
// service was restarted, the user tapped Turn on), so the engine sends the allowed apps again.
func (c *Core) vpnRetry() map[string]any {
	c.mu.RLock()
	active := false
	for _, r := range c.store.Routes {
		if r.Active {
			active = true
			break
		}
	}
	c.mu.RUnlock()
	if active {
		c.reapply.Store(true)
		go c.syncPlatform()
	}
	return map[string]any{"retry": active}
}
