//go:build linux

package droid

import "golang.org/x/sys/unix"

// setSendBuffer sets SO_SNDBUF; the kernel may clamp it, and a failure is not fatal.
func setSendBuffer(fd uintptr, n int) {
	_ = unix.SetsockoptInt(int(fd), unix.SOL_SOCKET, unix.SO_SNDBUF, n)
}
