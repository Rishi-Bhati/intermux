//go:build windows

package service

import (
	"context"
	"fmt"
	"os"
	"time"

	"golang.org/x/sys/windows/svc"
)

// IsService reports whether the process was started by the SCM.
func IsService() (bool, error) { return svc.IsWindowsService() }

// Run hands the process to the SCM and calls run until the service is
// stopped. A non-nil error from run makes the service exit with a failure
// code, so the SCM's recovery actions restart it.
func Run(run RunFunc) error {
	return svc.Run(Name, &handler{run: run})
}

type handler struct{ run RunFunc }

func (h *handler) Execute(_ []string, req <-chan svc.ChangeRequest, st chan<- svc.Status) (bool, uint32) {
	st <- svc.Status{State: svc.StartPending}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := make(chan error, 1)
	go func() { done <- h.run(ctx) }()
	st <- svc.Status{State: svc.Running, Accepts: svc.AcceptStop | svc.AcceptShutdown}

	for {
		select {
		case err := <-done:
			st <- svc.Status{State: svc.StopPending}
			if err != nil {
				fmt.Fprintf(os.Stderr, "engine stopped: %v\n", err)
				return true, 1
			}
			return false, 0
		case c := <-req:
			switch c.Cmd {
			case svc.Interrogate:
				st <- c.CurrentStatus
			case svc.Stop, svc.Shutdown:
				st <- svc.Status{State: svc.StopPending, WaitHint: 20000}
				cancel()
				select {
				case <-done:
				case <-time.After(20 * time.Second):
					fmt.Fprintln(os.Stderr, "engine did not stop within 20s")
				}
				return false, 0
			}
		}
	}
}
