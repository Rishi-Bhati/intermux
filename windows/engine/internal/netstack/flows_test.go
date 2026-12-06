package netstack

import (
	"io"
	"net"
	"net/netip"
	"testing"
	"time"

	"gvisor.dev/gvisor/pkg/tcpip/header"
)

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func TestResetFlowsEndsTrackedTCPAndUDP(t *testing.T) {
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); _, _ = io.Copy(c, c) }()
		}
	}()
	udpSrv, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer udpSrv.Close()
	go func() {
		buf := make([]byte, 2048)
		for {
			n, addr, err := udpSrv.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = udpSrv.WriteTo(buf[:n], addr)
		}
	}()

	for _, track := range []bool{true, false} {
		dev := newFakeTUNDevice()
		stk, err := New(Config{Device: dev, Resolver: &testResolver{}, Dialer: &localLoopDialer{}, TrackFlows: track})
		if err != nil {
			t.Fatal(err)
		}
		client := netip.MustParseAddr("198.19.0.1")
		pub := netip.MustParseAddr("203.0.113.10")
		src := netip.AddrPortFrom(client, 40100)
		dst := netip.AddrPortFrom(pub, uint16(ln.Addr().(*net.TCPAddr).Port))
		dev.inCh <- buildTCPSYN(src, dst, 7000)
		synAck := waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
				return false
			}
			h := header.TCP(header.IPv4(b).Payload())
			return h.DestinationPort() == 40100 && h.Flags().Contains(header.TCPFlagSyn|header.TCPFlagAck)
		})
		srvSeq := header.TCP(header.IPv4(synAck).Payload()).SequenceNumber()
		dev.inCh <- buildTCPAckDataFin(src, dst, 7001, srvSeq+1, header.TCPFlagAck, nil)

		usrc := netip.AddrPortFrom(client, 40101)
		udst := netip.AddrPortFrom(pub, uint16(udpSrv.LocalAddr().(*net.UDPAddr).Port))
		pkt, _, _ := BuildUDPPacket(usrc, udst, []byte("ping"))
		dev.inCh <- pkt
		_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			return b[0]>>4 == 4 && header.IPv4(b).TransportProtocol() == header.UDPProtocolNumber
		})

		if !track {
			if stk.FlowCount() != 0 || stk.ResetFlows(func(Decision) bool { return true }) != 0 {
				t.Fatal("flows tracked with TrackFlows off")
			}
			_ = stk.Close()
			continue
		}
		waitFor(t, "two tracked flows", func() bool { return stk.FlowCount() == 2 })
		if n := stk.ResetFlows(func(d Decision) bool { return d.BindingID == "other" }); n != 0 {
			t.Fatalf("reset %d flows of another route", n)
		}
		if n := stk.ResetFlows(func(d Decision) bool { return d.BindingID == "b1" && d.PID == 1000 }); n != 2 {
			t.Fatalf("reset %d flows, want 2", n)
		}
		_ = waitOutPacket(t, dev, 2*time.Second, func(b []byte) bool {
			if b[0]>>4 != 4 || header.IPv4(b).TransportProtocol() != header.TCPProtocolNumber {
				return false
			}
			h := header.TCP(header.IPv4(b).Payload())
			return h.DestinationPort() == 40100 && h.Flags().Contains(header.TCPFlagRst)
		})
		waitFor(t, "the UDP session to go", func() bool { return stk.NAT().Len() == 0 && stk.FlowCount() == 0 })
		_ = stk.Close()
	}
}
