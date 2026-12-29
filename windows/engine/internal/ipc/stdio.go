package ipc

import (
	"bufio"
	"io"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

// ServeStdio reads one (or streaming) JSON v1 lines from r and writes JSON v1 responses to w.
func ServeStdio(r io.Reader, w io.Writer, callerSID string, handler *Handler, stream bool) bool {
	reader := bufio.NewReaderSize(r, MaxRequestBytes+1024)
	allOK := true
	for {
		line, err := reader.ReadBytes('\n')
		if len(line) > 0 {
			resp := handler.Handle(line, engine.Caller{SID: callerSID})
			if !resp.OK {
				allOK = false
			}
			_, _ = w.Write(encode(resp))
		}
		if !stream || err != nil {
			break
		}
	}
	return allOK
}
