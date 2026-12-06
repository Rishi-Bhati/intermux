//go:build linux

package droid

import (
	"time"

	"golang.org/x/sys/unix"
)

// bootEpoch is when the device booted (Unix seconds), from CLOCK_BOOTTIME.
func bootEpoch() int64 {
	var ts unix.Timespec
	if err := unix.ClockGettime(unix.CLOCK_BOOTTIME, &ts); err != nil {
		return 0
	}
	return time.Now().Unix() - ts.Sec
}
