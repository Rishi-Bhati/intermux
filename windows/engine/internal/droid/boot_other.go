//go:build !linux

package droid

func bootEpoch() int64 { return 0 }
