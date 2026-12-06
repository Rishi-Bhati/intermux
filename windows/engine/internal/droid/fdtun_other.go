//go:build !linux

package droid

import (
	"errors"
	"os"
	"sync/atomic"
)

// FDDevice only works on Linux/Android; this build keeps the package compiling elsewhere.
type FDDevice struct {
	mtu   atomic.Uint32
	stats fdStats
}

func NewFDDevice(mtu int, onLost func(error)) *FDDevice {
	d := &FDDevice{}
	d.mtu.Store(uint32(DefaultMTU))
	return d
}

var errNoFD = errors.New("tun descriptors are only supported on Android")

func (d *FDDevice) Attach(fd int, mtu int) error { return errNoFD }
func (d *FDDevice) Detach()                      {}
func (d *FDDevice) Attached() bool               { return false }
func (d *FDDevice) Read(p []byte) (int, error)   { return 0, os.ErrClosed }
func (d *FDDevice) Write(p []byte) (int, error)  { return 0, errNoFD }
func (d *FDDevice) Close() error                 { return nil }
