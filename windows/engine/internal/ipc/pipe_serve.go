package ipc

import (
	"bufio"
	"context"
	"errors"
	"io"
	"log"
	"sync"
	"time"

	"golang.org/x/time/rate"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

const (
	// MaxPipeClients caps the connections of all users together.
	MaxPipeClients = 64
	// MaxPipeClientsPerUser caps the requests of one user that are worked on at the same time. The
	// window and the tray have a few.
	MaxPipeClientsPerUser = 16

	// A client gets this long to send a whole request, and as long to take the answer. Working on
	// the request does not count.
	pipeRequestTime = 10 * time.Second
	pipeAnswerTime  = 10 * time.Second
	// After an error that ends the connection, the client may take this long to read it.
	pipeLingerTime = time.Second
	// So long a new client is not sent away for another one, however many come.
	pipeGraceTime = 100 * time.Millisecond
	// The pause after Windows refused something, before it is asked again.
	pipeRetryPause = 500 * time.Millisecond
)

// errClientLeft is what Accept returns for a client that was gone before it was served.
var errClientLeft = errors.New("the client left again")

// pipeInstance is one instance of a pipe: it waits for a client, and is then the connection to it.
type pipeInstance interface {
	io.ReadWriter
	// Accept waits for a client. After an error, Drop makes the instance ready for the next one.
	Accept() error
	Drop()
	// Caller says who sent what was read last.
	Caller() (engine.Caller, error)
	// Abort ends a running and every later Accept, Read and Write with an error. Any goroutine may
	// call it, at any time.
	Abort()
	// Close is for the goroutine that uses the instance.
	Close()
}

// pipeServer answers the clients of a pipe until its context ends. There is a limit for each user,
// and a client that sends nothing makes room for a new one.
type pipeServer struct {
	open   func() (pipeInstance, error) // a further instance of the pipe
	handle func(line []byte, caller engine.Caller) Response

	max, perUser                  int
	request, answer, linger, wait time.Duration
	grace                         time.Duration

	mu      sync.Mutex
	clients map[*pipeClient]bool
	room    chan struct{} // a client left or began to wait
	report  rate.Sometimes
}

// pipeClient is a connection. The fields below inst belong to pipeServer.mu.
type pipeClient struct {
	inst    pipeInstance
	sid     string    // empty until the first request
	waiting time.Time // since when it is its turn, to take an answer or to send a request; zero while one is worked on
	evicted bool
}

func newPipeServer(open func() (pipeInstance, error), h *Handler) *pipeServer {
	return &pipeServer{
		open: open, handle: h.Handle,
		max: MaxPipeClients, perUser: MaxPipeClientsPerUser,
		request: pipeRequestTime, answer: pipeAnswerTime, linger: pipeLingerTime, wait: pipeRetryPause, grace: pipeGraceTime,
		clients: make(map[*pipeClient]bool),
		room:    make(chan struct{}, 1),
		report:  rate.Sometimes{First: 5, Interval: time.Minute},
	}
}

// logf writes to the engine's log, but not every time, so that the log stays short.
func (s *pipeServer) logf(format string, args ...any) {
	s.report.Do(func() { log.Printf("pipe: "+format, args...) })
}

// first opens the instance that takes the name, and tries again as long as somebody else has it:
// the routes work on meanwhile, and the engine is back as soon as the name is free. It returns nil
// when ctx ends.
func (s *pipeServer) first(ctx context.Context, take func() (pipeInstance, error)) pipeInstance {
	for ctx.Err() == nil {
		inst, err := take()
		if err == nil {
			return inst
		}
		s.logf("the engine cannot be reached yet, trying again: %v", err)
		s.pause(ctx)
	}
	return nil
}

// serve answers clients until ctx ends, starting with cur. There is always at least one instance,
// so that the pipe keeps its name.
func (s *pipeServer) serve(ctx context.Context, cur pipeInstance) {
	for ctx.Err() == nil {
		stop := context.AfterFunc(ctx, cur.Abort)
		err := cur.Accept()
		if !stop() {
			break
		}
		if errors.Is(err, errClientLeft) {
			cur.Drop()
			continue
		}
		if err != nil {
			s.logf("waiting for a client: %v", err)
			s.pause(ctx)
			if next, nerr := s.open(); nerr == nil {
				cur.Close()
				cur = next
			} else {
				cur.Drop()
			}
			continue
		}

		// Its place first, then the next instance.
		client := &pipeClient{inst: cur, waiting: time.Now()}
		if !s.enter(ctx, client) {
			break
		}
		next, err := s.open()
		for err != nil && ctx.Err() == nil {
			s.logf("opening another instance: %v", err)
			s.pause(ctx)
			next, err = s.open()
		}
		if err != nil {
			s.leave(client)
			break
		}
		go s.talk(client)
		cur = next
	}
	cur.Close()
	s.mu.Lock()
	defer s.mu.Unlock()
	for c := range s.clients {
		c.inst.Abort()
	}
}

func (s *pipeServer) pause(ctx context.Context) {
	select {
	case <-ctx.Done():
	case <-time.After(s.wait):
	}
}

// enter gives c a place. When there is none, the client whose turn it has been for the longest time
// has to go; a client that does its part right away is not reached by that, see pipeGraceTime.
func (s *pipeServer) enter(ctx context.Context, c *pipeClient) bool {
	for {
		s.mu.Lock()
		if len(s.clients) < s.max {
			s.clients[c] = true
			s.mu.Unlock()
			return true
		}
		var oldest *pipeClient
		leaving := false
		for o := range s.clients {
			leaving = leaving || o.evicted
			if !o.evicted && !o.waiting.IsZero() && (oldest == nil || o.waiting.Before(oldest.waiting)) {
				oldest = o
			}
		}
		var soon <-chan time.Time
		if oldest != nil && !leaving {
			if left := s.grace - time.Since(oldest.waiting); left > 0 {
				soon = time.After(left)
			} else {
				oldest.evicted = true
				oldest.inst.Abort()
			}
		}
		s.mu.Unlock()
		select {
		case <-s.room:
		case <-soon:
		case <-ctx.Done():
			return false
		}
	}
}

func (s *pipeServer) roomChanged() {
	select {
	case s.room <- struct{}{}:
	default:
	}
}

func (s *pipeServer) leave(c *pipeClient) {
	s.mu.Lock()
	delete(s.clients, c)
	s.mu.Unlock()
	s.roomChanged()
}

// owes notes that it is the turn of c now.
func (s *pipeServer) owes(c *pipeClient) {
	s.mu.Lock()
	c.waiting = time.Now()
	s.mu.Unlock()
	s.roomChanged()
}

// works notes that a request of c is there. It is false when c had to go in the meantime.
func (s *pipeServer) works(c *pipeClient) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	if c.evicted {
		return false
	}
	c.waiting = time.Time{}
	return true
}

// belongs notes whose request c has sent. It is false when the engine works on too many requests of
// that user already. Connections of theirs that say nothing do not count: they make room anyway.
func (s *pipeServer) belongs(c *pipeClient, sid string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	c.sid = sid
	n := 0
	for o := range s.clients {
		if o.sid == sid && o.waiting.IsZero() {
			n++
		}
	}
	return n <= s.perUser
}

func (s *pipeServer) talk(c *pipeClient) {
	defer s.leave(c)
	defer c.inst.Close()
	refuse := func(code, message string) {
		if s.send(c, ErrorResponse(code, message, nil)) {
			// Wait until the client has read it: ending the connection takes the answer away.
			defer time.AfterFunc(s.linger, c.inst.Abort).Stop()
			_, _ = io.Copy(io.Discard, c.inst)
		}
	}
	reader := bufio.NewReader(c.inst)
	for {
		limit := time.AfterFunc(s.request, c.inst.Abort)
		line, err := readLine(reader)
		inTime := limit.Stop()
		if !inTime {
			return
		}
		if errors.Is(err, errLineTooLong) {
			refuse("invalid_request", tooLongMsg)
			return
		}
		if err != nil && err != io.EOF {
			return
		}
		if len(line) > 0 {
			if !s.works(c) {
				return
			}
			// Asked for every line: only the token says who sent it.
			caller, cerr := c.inst.Caller()
			if cerr != nil {
				s.logf("cannot tell who the client is: %v", cerr)
				refuse("permission_denied", "InterMux could not tell which user sent this request.")
				return
			}
			if !s.belongs(c, caller.SID) {
				refuse("busy", "Too many requests of yours are open at the same time. Try again in a moment.")
				return
			}
			if !s.send(c, s.handle(line, caller)) {
				return
			}
		}
		if err != nil {
			return
		}
	}
}

// send writes one answer and reports whether the client took it in time. The work is done before:
// a client that has its answer may come back at once and must not meet its own last request.
func (s *pipeServer) send(c *pipeClient, resp Response) bool {
	s.owes(c)
	limit := time.AfterFunc(s.answer, c.inst.Abort)
	defer limit.Stop()
	_, err := c.inst.Write(encode(resp))
	return err == nil
}

var errLineTooLong = errors.New("line too long")

// readLine reads one line, but never more than one request's worth. The line comes
// with io.EOF when it was the last one and has no end.
func readLine(r *bufio.Reader) ([]byte, error) {
	var line []byte
	for {
		part, err := r.ReadSlice('\n')
		line = append(line, part...)
		if len(line) > MaxRequestBytes+1024 {
			return nil, errLineTooLong
		}
		if !errors.Is(err, bufio.ErrBufferFull) {
			return line, err
		}
	}
}
