//go:build !linux

package droid

func setSendBuffer(fd uintptr, n int) {}
