//go:build android && cgo

package droid

/*
#cgo LDFLAGS: -ldl
#include <dlfcn.h>
#include <errno.h>
#include <stdint.h>

typedef int (*im_setsocknetwork_fn)(uint64_t, int);
static im_setsocknetwork_fn im_fn;

// im_load finds android_setsocknetwork in libandroid.so (API 23+). 0 on success.
static int im_load(void) {
	void *lib = dlopen("libandroid.so", RTLD_NOW);
	if (!lib) return -1;
	im_fn = (im_setsocknetwork_fn)dlsym(lib, "android_setsocknetwork");
	return im_fn ? 0 : -2;
}

// im_pin returns 0 or errno.
static int im_pin(uint64_t handle, int fd) {
	if (!im_fn) return ENOSYS;
	if (im_fn(handle, fd) == 0) return 0;
	return errno ? errno : EINVAL;
}
*/
import "C"

import (
	"errors"
	"sync"
	"syscall"
)

var (
	pinOnce sync.Once
	pinErr  error
)

// platformPin calls android_setsocknetwork(handle, fd), loaded once with dlopen.
func platformPin(handle uint64, fd uintptr) error {
	pinOnce.Do(func() {
		switch C.im_load() {
		case -1:
			pinErr = errors.New("libandroid.so could not be loaded")
		case -2:
			pinErr = errors.New("android_setsocknetwork is missing")
		}
	})
	if pinErr != nil {
		return pinErr
	}
	if rc := C.im_pin(C.uint64_t(handle), C.int(fd)); rc != 0 {
		return syscall.Errno(rc)
	}
	return nil
}
