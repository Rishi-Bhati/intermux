module github.com/Rishi-Bhati/intermux/windows/engine/e2e/fakenet

go 1.26.3

require (
	github.com/Rishi-Bhati/intermux/windows/engine v0.0.0
	golang.org/x/sys v0.50.0
	golang.zx2c4.com/wintun v0.0.0-20230126152724-0fa3db229ce2
	golang.zx2c4.com/wireguard/windows v1.1.1
)

require (
	github.com/google/btree v1.1.3 // indirect
	golang.org/x/exp v0.0.0-20260611194520-c48552f49976 // indirect
	golang.org/x/time v0.16.0 // indirect
	gvisor.dev/gvisor v0.0.0-20260701204157-69c2d17aea96 // indirect
)

replace github.com/Rishi-Bhati/intermux/windows/engine => ../..
