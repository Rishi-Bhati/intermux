package droid

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/tls"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/dns"
)

// DefaultVerifyURL is the public IP service (the same as the Windows engine's).
const DefaultVerifyURL = "https://api.ipify.org"

const verifyTimeout = 8 * time.Second

// verify asks the public IP service which IPv4 address this network's traffic leaves from.
// The name is looked up and the connection made through the network itself. The reply has the
// Windows shape {iface, public_ip, error}.
func (c *Core) verify(iface string) (any, *OpError) {
	c.mu.RLock()
	n, usable := c.laneStateLocked(iface)
	known := c.laneKnownLocked(iface)
	c.mu.RUnlock()
	if iface == "" || !known {
		return nil, opErr("not_found", "No network named %q.", iface)
	}
	res := map[string]any{"iface": iface, "public_ip": nil, "error": nil}
	if !usable {
		res["error"] = "network is not connected"
		return res, nil
	}
	ctx, cancel := context.WithTimeout(c.ctx(), verifyTimeout)
	defer cancel()
	ip, err := c.publicIP(ctx, n)
	if err != nil {
		res["error"] = err.Error()
	} else {
		res["public_ip"] = ip
	}
	return res, nil
}

func (c *Core) publicIP(ctx context.Context, n Network) (string, error) {
	u, err := url.Parse(c.opt.VerifyURL)
	if err != nil || u.Host == "" {
		return "", fmt.Errorf("bad verify URL %q", c.opt.VerifyURL)
	}
	host := u.Hostname()
	port := u.Port()
	if port == "" {
		port = "443"
		if u.Scheme == "http" {
			port = "80"
		}
	}
	addrs := []netip.Addr{}
	if a, err := netip.ParseAddr(host); err == nil {
		addrs = append(addrs, a)
	} else {
		pd := c.dnsMgr.ResolvePolicy(dns.PolicyInput{Bound: true, BoundIface: n.Iface, BoundTarget: n.Target(), BoundNICDNS: n.DNS})
		if addrs, err = c.lookupA(ctx, n, host, pd.Servers); err != nil {
			return "", err
		}
	}
	var conn net.Conn
	var lastErr error
	for _, a := range addrs {
		conn, lastErr = c.out.DialTCP(ctx, n.index, "tcp4", net.JoinHostPort(a.String(), port))
		if lastErr == nil {
			break
		}
	}
	if conn == nil {
		return "", lastErr
	}
	defer conn.Close()
	if dl, ok := ctx.Deadline(); ok {
		_ = conn.SetDeadline(dl)
	}
	rw := io.ReadWriter(conn)
	if u.Scheme != "http" {
		tc := tls.Client(conn, &tls.Config{ServerName: host, MinVersion: tls.VersionTLS12})
		if err := tc.HandshakeContext(ctx); err != nil {
			return "", err
		}
		rw = tc
	}
	path := u.RequestURI()
	if path == "" {
		path = "/"
	}
	req := "GET " + path + " HTTP/1.1\r\nHost: " + host + "\r\nUser-Agent: InterMux/" + Version +
		"\r\nAccept: text/plain\r\nConnection: close\r\n\r\n"
	if _, err := io.WriteString(rw, req); err != nil {
		return "", err
	}
	body, err := readHTTPBody(bufio.NewReader(io.LimitReader(rw, 16<<10)))
	if err != nil {
		return "", err
	}
	text := strings.TrimSpace(body)
	addr, err := netip.ParseAddr(text)
	if err != nil || !addr.Is4() {
		return "", fmt.Errorf("invalid public IP response: %q", text)
	}
	return addr.String(), nil
}

// readHTTPBody reads a small HTTP/1.1 response and returns its body (plain or chunked).
func readHTTPBody(r *bufio.Reader) (string, error) {
	status, err := r.ReadString('\n')
	if err != nil {
		return "", fmt.Errorf("no HTTP response: %w", err)
	}
	f := strings.Fields(status)
	if len(f) < 2 || !strings.HasPrefix(f[0], "HTTP/") {
		return "", errors.New("not an HTTP response")
	}
	if f[1] != "200" {
		return "", fmt.Errorf("public IP service answered %s", strings.Join(f[1:], " "))
	}
	chunked := false
	length := -1
	for {
		line, err := r.ReadString('\n')
		if err != nil {
			return "", err
		}
		line = strings.TrimRight(line, "\r\n")
		if line == "" {
			break
		}
		k, v, _ := strings.Cut(line, ":")
		switch strings.ToLower(strings.TrimSpace(k)) {
		case "transfer-encoding":
			chunked = strings.Contains(strings.ToLower(v), "chunked")
		case "content-length":
			length, _ = strconv.Atoi(strings.TrimSpace(v))
		}
	}
	if chunked {
		var sb strings.Builder
		for {
			line, err := r.ReadString('\n')
			if err != nil {
				return "", err
			}
			size, err := strconv.ParseInt(strings.TrimSpace(strings.SplitN(line, ";", 2)[0]), 16, 32)
			if err != nil {
				return "", errors.New("bad chunked body")
			}
			if size == 0 {
				return sb.String(), nil
			}
			buf := make([]byte, size+2)
			if _, err := io.ReadFull(r, buf); err != nil {
				return "", err
			}
			sb.Write(buf[:size])
		}
	}
	if length >= 0 {
		buf := make([]byte, length)
		_, err := io.ReadFull(r, buf)
		return string(buf), err
	}
	b, err := io.ReadAll(r)
	return string(b), err
}

// lookupA resolves host's IPv4 addresses with the network's DNS servers, through the network.
func (c *Core) lookupA(ctx context.Context, n Network, host string, servers []string) ([]netip.Addr, error) {
	q, id, err := buildAQuery(host)
	if err != nil {
		return nil, err
	}
	reply, err := c.dnsMgr.ForwardUDPTarget(ctx, q, n.Target(), servers)
	if err != nil {
		return nil, fmt.Errorf("look up %s: %w", host, err)
	}
	addrs, err := parseAReply(reply, id)
	if err != nil {
		return nil, fmt.Errorf("look up %s: %w", host, err)
	}
	return addrs, nil
}

func buildAQuery(host string) ([]byte, uint16, error) {
	var idb [2]byte
	_, _ = rand.Read(idb[:])
	id := binary.BigEndian.Uint16(idb[:])
	q := []byte{idb[0], idb[1], 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0}
	for _, label := range strings.Split(strings.TrimSuffix(host, "."), ".") {
		if label == "" || len(label) > 63 {
			return nil, 0, fmt.Errorf("bad host name %q", host)
		}
		q = append(q, byte(len(label)))
		q = append(q, label...)
	}
	q = append(q, 0, 0, 1, 0, 1) // root, type A, class IN
	return q, id, nil
}

func skipName(b []byte, off int) (int, error) {
	for {
		if off >= len(b) {
			return 0, errors.New("short DNS reply")
		}
		l := int(b[off])
		switch {
		case l == 0:
			return off + 1, nil
		case l&0xC0 == 0xC0:
			return off + 2, nil
		default:
			off += 1 + l
		}
	}
}

func parseAReply(b []byte, id uint16) ([]netip.Addr, error) {
	if len(b) < 12 || binary.BigEndian.Uint16(b) != id {
		return nil, errors.New("bad DNS reply")
	}
	if rcode := b[3] & 0x0F; rcode != 0 {
		return nil, fmt.Errorf("DNS error %d", rcode)
	}
	qd, an := int(binary.BigEndian.Uint16(b[4:])), int(binary.BigEndian.Uint16(b[6:]))
	off := 12
	var err error
	for i := 0; i < qd; i++ {
		if off, err = skipName(b, off); err != nil {
			return nil, err
		}
		off += 4
	}
	var out []netip.Addr
	for i := 0; i < an; i++ {
		if off, err = skipName(b, off); err != nil {
			return nil, err
		}
		if off+10 > len(b) {
			return nil, errors.New("short DNS reply")
		}
		typ := binary.BigEndian.Uint16(b[off:])
		rdlen := int(binary.BigEndian.Uint16(b[off+8:]))
		off += 10
		if off+rdlen > len(b) {
			return nil, errors.New("short DNS reply")
		}
		if typ == 1 && rdlen == 4 {
			out = append(out, netip.AddrFrom4([4]byte(b[off:off+4])))
		}
		off += rdlen
	}
	if len(out) == 0 {
		return nil, errors.New("no IPv4 address")
	}
	return out, nil
}
