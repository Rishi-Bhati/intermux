//go:build linux

package droid

import (
	"errors"
	"fmt"
	"io"
	"os"
	"sync"
	"sync/atomic"
	"syscall"

	"golang.org/x/sys/unix"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

// FDDevice is a tun.Device over the VPN file descriptor Android gives the app. The descriptor
// can be replaced at any time (Attach with a new fd) without stopping the stack reading from
// it: a Read blocked on the old descriptor moves to the new one. While no descriptor is
// attached, Read waits and Write drops. The device owns each descriptor it is given and
// closes it when it is replaced, detached or closed.
type FDDevice struct {
	mu     sync.Mutex
	cond   *sync.Cond
	file   *os.File
	raw    syscall.RawConn
	gen    uint64
	closed bool
	mtu    atomic.Uint32
	stats  fdStats
	// onLost is called (outside locks) when the attached descriptor fails on its own, for
	// example when Android tears the VPN interface down.
	onLost func(error)
}

// NewFDDevice returns a device with no descriptor attached.
func NewFDDevice(mtu int, onLost func(error)) *FDDevice {
	d := &FDDevice{onLost: onLost}
	d.cond = sync.NewCond(&d.mu)
	if mtu <= 0 {
		mtu = DefaultMTU
	}
	d.mtu.Store(uint32(mtu))
	return d
}

// Attach makes fd the device's descriptor (taking ownership) and closes the previous one.
func (d *FDDevice) Attach(fd int, mtu int) error {
	if fd < 0 {
		return fmt.Errorf("invalid tun descriptor %d", fd)
	}
	if err := unix.SetNonblock(fd, true); err != nil {
		_ = unix.Close(fd)
		return fmt.Errorf("tun descriptor: %w", err)
	}
	f := os.NewFile(uintptr(fd), "tun")
	if f == nil {
		return fmt.Errorf("invalid tun descriptor %d", fd)
	}
	raw, err := f.SyscallConn()
	if err != nil {
		_ = f.Close()
		return fmt.Errorf("tun descriptor: %w", err)
	}
	d.mu.Lock()
	if d.closed {
		d.mu.Unlock()
		_ = f.Close()
		return os.ErrClosed
	}
	old := d.file
	d.file, d.raw = f, raw
	d.gen++
	if mtu > 0 {
		d.mtu.Store(uint32(mtu))
	}
	d.cond.Broadcast()
	d.mu.Unlock()
	if old != nil {
		d.stats.swaps.Add(1)
		_ = old.Close() // wakes a Read blocked on it; it moves to the new descriptor
	}
	return nil
}

// Detach closes the current descriptor; reads wait for the next Attach.
func (d *FDDevice) Detach() {
	d.mu.Lock()
	old := d.file
	d.file, d.raw = nil, nil
	d.gen++
	d.mu.Unlock()
	if old != nil {
		_ = old.Close()
	}
}

// Attached reports whether a descriptor is attached.
func (d *FDDevice) Attached() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.file != nil
}

// Read reads one packet. It returns os.ErrClosed only after Close.
func (d *FDDevice) Read(p []byte) (int, error) {
	for {
		d.mu.Lock()
		for d.file == nil && !d.closed {
			d.cond.Wait()
		}
		if d.closed {
			d.mu.Unlock()
			return 0, os.ErrClosed
		}
		f, gen := d.file, d.gen
		d.mu.Unlock()

		n, err := f.Read(p)
		if err == nil && n > 0 {
			return n, nil
		}
		if err == nil {
			err = io.EOF
		}
		d.mu.Lock()
		if d.closed {
			d.mu.Unlock()
			return 0, os.ErrClosed
		}
		if d.gen != gen {
			// Replaced or detached while reading: carry on with the current descriptor.
			d.mu.Unlock()
			continue
		}
		// The descriptor failed by itself (the VPN interface went away): drop it and wait.
		d.file, d.raw = nil, nil
		d.gen++
		d.mu.Unlock()
		_ = f.Close()
		d.stats.readErrors.Add(1)
		d.stats.lost.Add(1)
		if d.onLost != nil {
			d.onLost(err)
		}
	}
}

// Write sends one packet without blocking; a full queue or no descriptor drops it.
func (d *FDDevice) Write(p []byte) (int, error) {
	d.mu.Lock()
	raw := d.raw
	d.mu.Unlock()
	if raw == nil {
		d.stats.txDrops.Add(1)
		return 0, errNoTun
	}
	var n int
	var werr error
	err := raw.Write(func(fd uintptr) bool {
		n, werr = unix.Write(int(fd), p)
		return true
	})
	if err == nil {
		err = werr
	}
	if err != nil {
		if errors.Is(err, unix.EAGAIN) {
			d.stats.txDrops.Add(1)
			return 0, tun.ErrRingFull
		}
		return 0, err
	}
	return n, nil
}

// Close closes the device and its descriptor for good.
func (d *FDDevice) Close() error {
	d.mu.Lock()
	if d.closed {
		d.mu.Unlock()
		return nil
	}
	d.closed = true
	old := d.file
	d.file, d.raw = nil, nil
	d.gen++
	d.cond.Broadcast()
	d.mu.Unlock()
	if old != nil {
		_ = old.Close()
	}
	return nil
}

var errNoTun = errors.New("no tun attached")
