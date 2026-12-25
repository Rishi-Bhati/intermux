// Package ipc serves the engine's requests (one JSON object per line) to the users of the computer.
//
// Who sent a request comes from the pipe client's token, never from the request. A new action needs
// an answer to three questions before it is added to validActions: what does it touch, whose is
// that, and what happens when another user of the computer sends it. The answers for every action
// are in the table "Several users on one computer" in windows/README.md, which two_users_test.go
// checks.
package ipc

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"regexp"
	"strings"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/shaping"
)

const (
	ProtocolVersion = 1
	// The longest request there is names MaxPIDs processes and takes about 50 KB. An answer is held
	// in memory until its client has read it, so its size has a bound too.
	MaxRequestBytes = 256 * 1024
	// No program has a path as long as this, and nobody routes this many processes at once.
	MaxAppBytes = 4 * 1024
	MaxPIDs     = 4096
)

var (
	adoptIDRe    = regexp.MustCompile(`^[0-9a-f]{8,32}$`)
	validActions = map[string]bool{
		"ping":                 true,
		"interfaces":           true,
		"status":               true,
		"bind_register":        true,
		"bind_unregister":      true,
		"adopt_pids":           true,
		"release_adoption":     true,
		"set_dns":              true,
		"set_limit":            true,
		"counters":             true,
		"verify":               true,
		"reconnect":            true,
		"teardown_idle":        true,
		"reset":                true,
		"shutdown":             true,
		"passwordless_enable":  true,
		"passwordless_disable": true,
		"set_route_options":    true,
		"move_route":           true,
		"set_settings":         true,
		"pin_exe":              true,
		"unpin_exe":            true,
		"remove_route":         true,
		"events":               true,
		"log_tail":             true,
	}
	routeIDRe = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)
)

const tooLongMsg = "request exceeds 256 KiB limit"

type Request struct {
	V      int            `json:"v"`
	Action string         `json:"action"`
	Params map[string]any `json:"params"`
}

type ErrorBody struct {
	Code    string `json:"code"`
	Message string `json:"message"`
	Data    any    `json:"data"`
}

type Response struct {
	OK    bool       `json:"ok"`
	Data  any        `json:"data,omitempty"`
	Error *ErrorBody `json:"error,omitempty"`
}

// encode is one line for the client. Without HTML's escapes, which make some letters six times as
// long: the answer is not a web page.
func encode(resp any) []byte {
	var out bytes.Buffer
	enc := json.NewEncoder(&out)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(resp); err != nil { // Encode ends the line
		return encode(ErrorResponse("internal", err.Error(), nil))
	}
	return out.Bytes()
}

func OkResponse(data any) Response {
	return Response{OK: true, Data: data}
}

func ErrorResponse(code, message string, data any) Response {
	return Response{OK: false, Error: &ErrorBody{Code: code, Message: message, Data: data}}
}

func ValidateIfaceName(iface string) (string, error) {
	if iface == "" || strings.TrimSpace(iface) == "" || len(iface) > 256 {
		return "", errors.New("invalid interface name")
	}
	if iface == "." || iface == ".." || strings.Contains(iface, "..") ||
		strings.ContainsAny(iface, "/\\") {
		return "", errors.New("invalid interface name: path separators or '..' not allowed")
	}
	for i := 0; i < len(iface); i++ {
		if iface[i] < 0x20 || iface[i] == 0x7f {
			return "", errors.New("invalid interface name: control characters not allowed")
		}
	}
	return iface, nil
}

// ParseRequest strictly validates a JSON v1 request envelope (matching intermux/helper/protocol.py).
func ParseRequest(raw []byte) (Request, error) {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 {
		return Request{}, errors.New("empty request")
	}
	if len(trimmed) > MaxRequestBytes {
		return Request{}, errors.New(tooLongMsg)
	}

	var top map[string]json.RawMessage
	if err := json.Unmarshal(trimmed, &top); err != nil {
		return Request{}, fmt.Errorf("invalid JSON: %w", err)
	}
	for k := range top {
		if k != "v" && k != "action" && k != "params" {
			return Request{}, fmt.Errorf("unknown request field: %s", k)
		}
	}

	var ver int
	vRaw, ok := top["v"]
	if !ok || json.Unmarshal(vRaw, &ver) != nil || ver != ProtocolVersion {
		return Request{}, fmt.Errorf("unsupported protocol version; expected %d", ProtocolVersion)
	}

	var action string
	aRaw, ok := top["action"]
	if !ok || json.Unmarshal(aRaw, &action) != nil || !validActions[action] {
		return Request{}, errors.New("unknown action")
	}

	params := make(map[string]any)
	if pRaw, exists := top["params"]; exists {
		dec := json.NewDecoder(bytes.NewReader(pRaw))
		dec.UseNumber()
		if err := dec.Decode(&params); err != nil || params == nil {
			return Request{}, errors.New("params must be an object")
		}
	}
	return Request{V: ver, Action: action, Params: params}, nil
}

func getOptionalFloatPtr(params map[string]any, keys ...string) (*float64, bool, error) {
	for _, k := range keys {
		val, exists := params[k]
		if !exists {
			continue
		}
		if val == nil {
			return nil, true, nil
		}
		switch t := val.(type) {
		case json.Number:
			f, err := t.Float64()
			if err != nil {
				return nil, true, err
			}
			clean, err := shaping.ValidateMbit(&f)
			return clean, true, err
		case float64:
			clean, err := shaping.ValidateMbit(&t)
			return clean, true, err
		default:
			return nil, true, fmt.Errorf("%s must be a number or null", k)
		}
	}
	return nil, false, nil
}

func appParam(params map[string]any) (string, error) {
	app, _ := params["app"].(string)
	if app == "" {
		return "", errors.New("app is required")
	}
	if len(app) > MaxAppBytes {
		return "", errors.New("app is too long")
	}
	if strings.ContainsFunc(app, func(r rune) bool { return r < 0x20 || r == 0x7f }) {
		return "", errors.New("app contains control characters")
	}
	return app, nil
}

func getUint32Slice(params map[string]any, key string) ([]uint32, error) {
	raw, exists := params[key]
	if !exists || raw == nil {
		return nil, nil
	}
	arr, ok := raw.([]any)
	if !ok {
		return nil, fmt.Errorf("%s must be an array of integers", key)
	}
	if len(arr) > MaxPIDs {
		return nil, fmt.Errorf("%s has too many entries", key)
	}
	out := make([]uint32, 0, len(arr))
	seen := make(map[uint32]bool, len(arr))
	for _, item := range arr {
		num, ok := item.(json.Number)
		if !ok {
			return nil, fmt.Errorf("%s entries must be integers", key)
		}
		v, err := num.Int64()
		if err != nil || v <= 0 || v > 0xFFFFFFFF {
			return nil, fmt.Errorf("invalid PID in %s: %v", key, item)
		}
		if pid := uint32(v); !seen[pid] {
			seen[pid] = true
			out = append(out, pid)
		}
	}
	return out, nil
}

func parseDNSParam(raw any, allowKeep bool) (any, error) {
	if raw == nil {
		if allowKeep {
			return dns.Keep, nil
		}
		return nil, errors.New("dns is required")
	}
	switch v := raw.(type) {
	case string:
		if v == dns.Auto || (allowKeep && v == dns.Keep) {
			return v, nil
		}
		return nil, fmt.Errorf("invalid dns string %q", v)
	case []any:
		srvs := make([]string, 0, len(v))
		for _, item := range v {
			s, ok := item.(string)
			if !ok {
				return nil, errors.New("dns entries must be IPv4 strings")
			}
			srvs = append(srvs, s)
		}
		return dns.ValidateServers(srvs)
	default:
		return nil, errors.New("dns must be 'auto', 'keep', or list of IPv4 strings")
	}
}

// MaxNetworkBytes bounds a network identity (an SSID is at most 32 bytes; sanitising may grow it).
const MaxNetworkBytes = 128

// parseNetworkParam reads "network": a non-empty string, or null/"" for none. present reports
// whether the key was sent at all.
func parseNetworkParam(params map[string]any) (network *string, present bool, err error) {
	raw, ok := params["network"]
	if !ok {
		return nil, false, nil
	}
	if raw == nil {
		return nil, true, nil
	}
	s, ok := raw.(string)
	if !ok {
		return nil, true, errors.New("network must be a string or null")
	}
	if s == "" {
		return nil, true, nil
	}
	if len(s) > MaxNetworkBytes {
		return nil, true, errors.New("network is too long")
	}
	for _, r := range s {
		if r < 0x20 || r == 0x7f {
			return nil, true, errors.New("network contains control characters")
		}
	}
	return &s, true, nil
}

// parseOptBoolParam reads a boolean param; when allowNil is true, null means absent.
func parseOptBoolParam(params map[string]any, key string, allowNil bool) (val bool, present bool, err error) {
	raw, ok := params[key]
	if !ok || (allowNil && raw == nil) {
		return false, false, nil
	}
	b, ok := raw.(bool)
	if !ok {
		return false, true, fmt.Errorf("%s must be a boolean", key)
	}
	return b, true, nil
}

// parseRestoreParam reads "restore" (bool). present reports whether it was sent.
func parseRestoreParam(params map[string]any) (restore bool, present bool, err error) {
	return parseOptBoolParam(params, "restore", true)
}

// parseRouteFlags reads restore and network for bind_register, adopt_pids and pin_exe.
// Restore defaults to true: a route whose network goes away is kept and blocked, as before.
func parseRouteFlags(params map[string]any) (engine.RouteFlags, error) {
	flags := engine.DefaultRouteFlags()
	restore, present, err := parseRestoreParam(params)
	if err != nil {
		return flags, err
	}
	if present {
		flags.Restore = restore
	}
	network, _, err := parseNetworkParam(params)
	if err != nil {
		return flags, err
	}
	flags.Network = network
	return flags, nil
}

func validateRouteID(id string) error {
	if !routeIDRe.MatchString(id) {
		return errors.New("invalid route id")
	}
	return nil
}

func parseSince(params map[string]any) (uint64, error) {
	raw, ok := params["since"]
	if !ok || raw == nil {
		return 0, nil
	}
	num, ok := raw.(json.Number)
	if !ok {
		return 0, errors.New("since must be an integer")
	}
	v, err := num.Int64()
	if err != nil || v < 0 {
		return 0, errors.New("since must be a non-negative integer")
	}
	return uint64(v), nil
}
