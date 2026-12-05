package netstack

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"sync"
	"sync/atomic"
	"time"

	"gvisor.dev/gvisor/pkg/buffer"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/stack"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

type tunLinkEndpoint struct {
	mu           sync.RWMutex
	dev          tun.Device
	dispatcher   stack.NetworkDispatcher
	mtu          atomic.Uint32
	linkAddr     tcpip.LinkAddress
	recreateTUN  func(context.Context) (tun.Device, error)
	onTUNError   func(error)
	onClose      func()

	ctx    context.Context
	cancel context.CancelFunc
	wg     sync.WaitGroup

	writeBufPool sync.Pool

	oversizedDrops atomic.Uint64
	malformedDrops atomic.Uint64
	txDrops        atomic.Uint64
	readErrors     atomic.Uint64
}

var _ stack.LinkEndpoint = (*tunLinkEndpoint)(nil)

func newTUNLinkEndpoint(
	parent context.Context,
	dev tun.Device,
	recreateTUN func(context.Context) (tun.Device, error),
	onTUNError func(error),
) *tunLinkEndpoint {
	ctx, cancel := context.WithCancel(parent)
	mtu := dev.MTU()
	if mtu == 0 {
		mtu = tun.DefaultMTU
	}
	ep := &tunLinkEndpoint{
		dev:         dev,
		recreateTUN: recreateTUN,
		onTUNError:  onTUNError,
		ctx:         ctx,
		cancel:      cancel,
		writeBufPool: sync.Pool{
			New: func() any {
				b := make([]byte, 65536)
				return &b
			},
		},
	}
	ep.mtu.Store(mtu)
	return ep
}

func (e *tunLinkEndpoint) Device() tun.Device {
	e.mu.RLock()
	d := e.dev
	e.mu.RUnlock()
	return d
}

func (e *tunLinkEndpoint) MTU() uint32 {
	return e.mtu.Load()
}

func (e *tunLinkEndpoint) SetMTU(mtu uint32) {
	if mtu > 0 {
		e.mtu.Store(mtu)
	}
}

func (e *tunLinkEndpoint) MaxHeaderLength() uint16 { return 0 }

func (e *tunLinkEndpoint) LinkAddress() tcpip.LinkAddress {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.linkAddr
}

func (e *tunLinkEndpoint) SetLinkAddress(addr tcpip.LinkAddress) {
	e.mu.Lock()
	e.linkAddr = addr
	e.mu.Unlock()
}

func (e *tunLinkEndpoint) Capabilities() stack.LinkEndpointCapabilities {
	return stack.CapabilityNone
}

func (e *tunLinkEndpoint) Attach(dispatcher stack.NetworkDispatcher) {
	e.mu.Lock()
	wasNil := e.dispatcher == nil
	e.dispatcher = dispatcher
	e.mu.Unlock()

	if dispatcher != nil && wasNil {
		e.wg.Add(1)
		go e.readLoop()
	}
}

func (e *tunLinkEndpoint) IsAttached() bool {
	e.mu.RLock()
	defer e.mu.RUnlock()
	return e.dispatcher != nil
}

func (e *tunLinkEndpoint) Wait() {
	e.wg.Wait()
}

func (e *tunLinkEndpoint) ARPHardwareType() header.ARPHardwareType {
	return header.ARPHardwareNone
}

func (e *tunLinkEndpoint) AddHeader(*stack.PacketBuffer) {}

func (e *tunLinkEndpoint) ParseHeader(*stack.PacketBuffer) bool { return true }

func (e *tunLinkEndpoint) SetOnCloseAction(fn func()) {
	e.mu.Lock()
	e.onClose = fn
	e.mu.Unlock()
}

func (e *tunLinkEndpoint) Close() {
	e.mu.Lock()
	onClose := e.onClose
	d := e.dev
	e.dispatcher = nil
	e.mu.Unlock()

	if onClose != nil {
		onClose()
	}
	e.cancel()
	if d != nil {
		_ = d.Close()
	}
	e.wg.Wait()
}

func (e *tunLinkEndpoint) WritePackets(pkts stack.PacketBufferList) (int, tcpip.Error) {
	d := e.Device()
	if d == nil {
		return 0, &tcpip.ErrClosedForSend{}
	}

	bp := e.writeBufPool.Get().(*[]byte)
	buf := *bp
	defer func() {
		*bp = buf
		e.writeBufPool.Put(bp)
	}()

	written := 0
	for _, pkt := range pkts.AsSlice() {
		sz := pkt.Size()
		if sz == 0 {
			written++
			continue
		}
		if sz > len(buf) {
			buf = make([]byte, sz)
		}
		off := 0
		for _, s := range pkt.AsSlices() {
			copy(buf[off:], s)
			off += len(s)
		}
		_, err := d.Write(buf[:off])
		if err != nil {
			if errors.Is(err, tun.ErrRingFull) {
				e.txDrops.Add(1)
				written++
				continue
			}
			e.txDrops.Add(1)
			continue
		}
		written++
	}
	return written, nil
}

func (e *tunLinkEndpoint) readLoop() {
	defer e.wg.Done()

	buf := make([]byte, 65536)
	var lastLog time.Time
	backoff := 10 * time.Millisecond
	recoveredOnce := false

	rateLog := func(format string, args ...any) {
		now := time.Now()
		if now.Sub(lastLog) >= 5*time.Second {
			lastLog = now
			log.Printf(format, args...)
		}
	}

	for {
		if e.ctx.Err() != nil {
			return
		}
		d := e.Device()
		if d == nil {
			return
		}
		n, err := d.Read(buf)
		if err != nil {
			if e.ctx.Err() != nil || errors.Is(err, os.ErrClosed) {
				return
			}
			if errors.Is(err, io.ErrShortBuffer) {
				e.oversizedDrops.Add(1)
				rateLog("netstack: dropped oversized Wintun packet (>%d bytes)", len(buf))
				continue
			}
			e.readErrors.Add(1)

			if tun.IsFatalReadError(err) {
				if !recoveredOnce && e.recreateTUN != nil {
					recoveredOnce = true
					log.Printf("netstack: Wintun session died (%v), attempting single adapter/session recreation", err)
					_ = d.Close()
					newDev, rerr := e.recreateTUN(e.ctx)
					if e.ctx.Err() != nil {
						return
					}
					if rerr == nil && newDev != nil {
						e.mu.Lock()
						e.dev = newDev
						e.mu.Unlock()
						if m := newDev.MTU(); m > 0 {
							e.mtu.Store(m)
						}
						if e.onTUNError != nil {
							e.onTUNError(nil)
						}
						backoff = 10 * time.Millisecond
						continue
					}
					err = fmt.Errorf("wintun read failed (%v) and recreate failed: %w", err, rerr)
				}
				log.Printf("netstack: fatal Wintun error: %v", err)
				if e.onTUNError != nil {
					e.onTUNError(err)
				}
				return
			}

			rateLog("netstack: transient Wintun read error (retrying): %v", err)
			timer := time.NewTimer(backoff)
			select {
			case <-e.ctx.Done():
				timer.Stop()
				return
			case <-timer.C:
			}
			backoff *= 2
			if backoff > 100*time.Millisecond {
				backoff = 100 * time.Millisecond
			}
			continue
		}

		backoff = 10 * time.Millisecond
		if n < 1 {
			continue
		}

		var proto tcpip.NetworkProtocolNumber
		switch buf[0] >> 4 {
		case 4:
			if n < header.IPv4MinimumSize {
				e.malformedDrops.Add(1)
				continue
			}
			proto = header.IPv4ProtocolNumber
		case 6:
			if n < header.IPv6MinimumSize {
				e.malformedDrops.Add(1)
				continue
			}
			proto = header.IPv6ProtocolNumber
		default:
			e.malformedDrops.Add(1)
			continue
		}

		e.mu.RLock()
		disp := e.dispatcher
		e.mu.RUnlock()
		if disp == nil {
			return
		}

		pkt := stack.NewPacketBuffer(stack.PacketBufferOptions{
			Payload: buffer.MakeWithData(buf[:n]),
		})
		disp.DeliverNetworkPacket(proto, pkt)
		pkt.DecRef()
	}
}
