//go:build !windows

package ipc

import (
	"context"
	"errors"
)

func ServeEnginePipe(ctx context.Context, handler *Handler) error {
	return errors.New("the engine pipe is only supported on Windows")
}
