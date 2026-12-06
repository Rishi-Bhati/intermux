//go:build !android || !cgo

package droid

import "errors"

// platformPin is only real on Android (pin_android.go). Elsewhere every pin fails, so nothing
// can leave through a wrong network; tests inject their own pin.
func platformPin(handle uint64, fd uintptr) error {
	return errors.New("network pinning is only available on Android")
}
