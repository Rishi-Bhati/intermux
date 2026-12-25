package ipc

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

// fakePipe is a pipe as Windows has it: a client can connect only while an instance waits.
type fakePipe struct {
	t         *testing.T
	dial      chan fakeClient
	mu        sync.Mutex
	instances int     // open now
	opened    int     // ever
	openErrs  []error // what the next open calls return
}

// fakeClient is what a client brings along: its end of the connection, who it is, and whether the
// server can still tell when it comes to look.
type fakeClient struct {
	conn      net.Conn
	who       engine.Caller
	whoErr    error
	acceptErr error
}

type fakeInstance struct {
	p       *fakePipe
	aborted chan struct{}
	once    sync.Once
	mu      sync.Mutex
	client  fakeClient
}

func (p *fakePipe) open() (pipeInstance, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if len(p.openErrs) > 0 {
		err := p.openErrs[0]
		p.openErrs = p.openErrs[1:]
		return nil, err
	}
	p.instances++
	p.opened++
	return &fakeInstance{p: p, aborted: make(chan struct{})}, nil
}

func (p *fakePipe) count() int {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.instances
}

func (i *fakeInstance) Accept() error {
	select {
	case c := <-i.p.dial:
		i.mu.Lock()
		i.client = c
		i.mu.Unlock()
		return c.acceptErr
	case <-i.aborted:
		return net.ErrClosed
	}
}

func (i *fakeInstance) conn() net.Conn {
	i.mu.Lock()
	defer i.mu.Unlock()
	return i.client.conn
}

func (i *fakeInstance) Drop() {
	if c := i.conn(); c != nil {
		_ = c.Close()
	}
}

func (i *fakeInstance) Read(b []byte) (int, error)     { return i.conn().Read(b) }
func (i *fakeInstance) Write(b []byte) (int, error)    { return i.conn().Write(b) }
func (i *fakeInstance) Caller() (engine.Caller, error) { return i.client.who, i.client.whoErr }
func (i *fakeInstance) Abort() {
	i.once.Do(func() {
		close(i.aborted)
		i.Drop()
	})
}
func (i *fakeInstance) Close() {
	i.Abort()
	i.p.mu.Lock()
	i.p.instances--
	i.p.mu.Unlock()
}

// connect waits like WaitNamedPipe until an instance is free, and fails the test when none is.
func (p *fakePipe) connect(c fakeClient) net.Conn {
	p.t.Helper()
	mine, theirs := net.Pipe()
	c.conn = theirs
	select {
	case p.dial <- c:
	case <-time.After(5 * time.Second):
		p.t.Fatal("nobody can connect any more")
	}
	return mine
}

// ask sends one request as the window does and returns the answer.
func (p *fakePipe) ask(who engine.Caller, line string) Response {
	p.t.Helper()
	conn := p.connect(fakeClient{who: who})
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(20 * time.Second))
	if _, err := conn.Write([]byte(line)); err != nil {
		p.t.Fatalf("send: %v", err)
	}
	return p.answer(conn)
}

func (p *fakePipe) answer(conn net.Conn) Response {
	p.t.Helper()
	raw, err := bufio.NewReader(conn).ReadBytes('\n')
	if err != nil {
		p.t.Fatalf("no answer: %v", err)
	}
	var r Response
	if err := json.Unmarshal(raw, &r); err != nil {
		p.t.Fatal(err)
	}
	return r
}

const pingLine = `{"v":1,"action":"ping","params":{}}` + "\n"

// serving runs the pipe server on a fake pipe until the test ends.
func serving(t *testing.T, h *Handler, change func(*pipeServer)) *fakePipe {
	t.Helper()
	p := &fakePipe{t: t, dial: make(chan fakeClient)}
	s := newPipeServer(p.open, h)
	s.wait = time.Millisecond
	if change != nil {
		change(s)
	}
	first, _ := p.open()
	ctx, cancel := context.WithCancel(context.Background())
	ended := make(chan struct{})
	go func() { defer close(ended); s.serve(ctx, first) }()
	t.Cleanup(func() {
		cancel()
		select {
		case <-ended:
		case <-time.After(5 * time.Second):
			t.Error("the server does not stop")
		}
		for end := time.Now().Add(5 * time.Second); p.count() != 0; time.Sleep(time.Millisecond) {
			if time.Now().After(end) {
				t.Errorf("%d instances left open", p.count())
				break
			}
		}
	})
	return p
}

func TestNoClientEndsThePipe(t *testing.T) {
	p := serving(t, sharedPC(t), nil)
	for i := 0; i < 200; i++ {
		var err error = errClientLeft
		if i%40 == 0 {
			err = errors.New("something Windows says")
		}
		p.connect(fakeClient{acceptErr: err}).Close()
		p.connect(fakeClient{who: anna}).Close() // connected, then gone without a word
	}
	if r := p.ask(anna, pingLine); !r.OK {
		t.Fatalf("%+v", r)
	}
}

// A client that leaves at once costs no new instance: the waiting one is used again.
func TestAClientThatLeavesAtOnceKeepsTheInstance(t *testing.T) {
	p := serving(t, sharedPC(t), nil)
	for i := 0; i < 20; i++ {
		p.connect(fakeClient{acceptErr: errClientLeft}).Close()
	}
	if p.ask(anna, pingLine); p.opened > 2 {
		t.Fatalf("%d instances for one client", p.opened)
	}
}

func TestAnInstanceThatFailsToOpenIsTriedAgain(t *testing.T) {
	p := serving(t, sharedPC(t), nil)
	for i := 0; i < 5; i++ {
		p.mu.Lock()
		p.openErrs = []error{errors.New("no memory"), errors.New("no memory"), errors.New("no memory")}
		p.mu.Unlock()
		if r := p.ask(anna, pingLine); !r.OK {
			t.Fatalf("%+v", r)
		}
	}
}

// Somebody else has the name of the pipe for a while.
func TestATakenNameIsTriedAgain(t *testing.T) {
	p := &fakePipe{t: t, dial: make(chan fakeClient)}
	taken := errors.New("access denied")
	p.openErrs = []error{taken, taken, taken}
	s := newPipeServer(p.open, sharedPC(t))
	s.wait = time.Millisecond
	inst := s.first(context.Background(), p.open)
	if inst == nil || len(p.openErrs) != 0 {
		t.Fatalf("gave up: %v", p.openErrs)
	}
	inst.Close()

	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(20*time.Millisecond, cancel)
	if inst := s.first(ctx, func() (pipeInstance, error) { return nil, taken }); inst != nil {
		t.Fatal("an instance out of nothing")
	}
}

// With every place taken by clients that send nothing, a client that does send is answered, and
// long before the others run out of time.
func TestIdleClientsMakeRoom(t *testing.T) {
	p := serving(t, sharedPC(t), nil)
	for i := 0; i < 3*MaxPipeClients; i++ {
		c := p.connect(fakeClient{who: ben})
		defer c.Close()
		if i%2 == 0 {
			_, _ = c.Write([]byte(`{"v":1,`)) // half a request is none
		}
	}
	start := time.Now()
	for i := 0; i < 20; i++ {
		if r := p.ask(anna, pingLine); !r.OK {
			t.Fatalf("%+v", r)
		}
	}
	if took := time.Since(start); took > pipeRequestTime/2 {
		t.Fatalf("took %v", took)
	}
	if n := p.count(); n > MaxPipeClients+1 {
		t.Fatalf("%d instances", n)
	}
}

// However fast others come, a new client has a moment to send its request.
func TestANewClientIsNotPushedOutAtOnce(t *testing.T) {
	p := serving(t, sharedPC(t), func(s *pipeServer) { s.max, s.grace = 4, 400*time.Millisecond })
	first := p.connect(fakeClient{who: anna})
	defer first.Close()
	for i := 0; i < 3; i++ {
		defer p.connect(fakeClient{who: ben}).Close()
	}
	go func() { // stands for the many that wait for a place
		conn := p.connect(fakeClient{who: ben})
		_, _ = io.ReadAll(conn)
	}()
	time.Sleep(50 * time.Millisecond)
	if _, err := first.Write([]byte(pingLine)); err != nil {
		t.Fatal(err)
	}
	if r := p.answer(first); !r.OK {
		t.Fatalf("%+v", r)
	}
}

// The share of a user is about work. A request that is answered is over, whenever its client
// reads the answer.
func TestAnAnswerIsNoWork(t *testing.T) {
	p := serving(t, sharedPC(t), func(s *pipeServer) { s.perUser = 1 })
	for i := 0; i < 3; i++ {
		conn := p.connect(fakeClient{who: ben})
		defer conn.Close()
		if _, err := conn.Write([]byte(pingLine)); err != nil {
			t.Fatal(err)
		}
		time.Sleep(20 * time.Millisecond) // the engine is done; nobody takes the answer
	}
	if r := p.ask(ben, pingLine); !r.OK {
		t.Fatalf("%+v", r)
	}
}

func TestASilentClientIsClosed(t *testing.T) {
	p := serving(t, sharedPC(t), func(s *pipeServer) { s.request = 50 * time.Millisecond })
	for _, sent := range []string{"", `{"v":1,`, pingLine} {
		conn := p.connect(fakeClient{who: anna})
		_ = conn.SetDeadline(time.Now().Add(5 * time.Second))
		if sent != "" {
			if _, err := conn.Write([]byte(sent)); err != nil {
				t.Fatal(err)
			}
		}
		got, err := io.ReadAll(conn)
		if err != nil {
			t.Fatalf("after %q the connection stays: %v", sent, err)
		}
		if answered := len(got) > 0; answered != (sent == pingLine) {
			t.Fatalf("%q was answered with %q", sent, got)
		}
	}
}

func TestAClientThatTakesNoAnswerIsClosed(t *testing.T) {
	p := serving(t, sharedPC(t), func(s *pipeServer) { s.answer = 50 * time.Millisecond })
	conn := p.connect(fakeClient{who: anna})
	if _, err := conn.Write([]byte(pingLine)); err != nil {
		t.Fatal(err)
	}
	for end := time.Now().Add(5 * time.Second); p.count() > 1; time.Sleep(time.Millisecond) {
		if time.Now().After(end) {
			t.Fatal("the connection stays")
		}
	}
}

// A request may take the engine longer than a client may take to send one.
func TestWorkOnARequestHasNoTimeLimit(t *testing.T) {
	release, working := make(chan struct{}), make(chan struct{}, 1000)
	p := serving(t, sharedPC(t), func(s *pipeServer) {
		s.request, s.max = 50*time.Millisecond, 2
		holdBack(s, release, working)
	})
	slow := p.connect(fakeClient{who: anna})
	defer slow.Close()
	if _, err := slow.Write([]byte(pingLine)); err != nil {
		t.Fatal(err)
	}
	time.Sleep(200 * time.Millisecond)
	// Clients that need its place do not push it out either.
	for i := 0; i < 5; i++ {
		defer p.connect(fakeClient{who: ben}).Close()
	}
	close(release)
	if r := p.answer(slow); !r.OK {
		t.Fatalf("%+v", r)
	}
}

// holdBack makes work on every request last until release is closed, and sends to working when it
// begins.
func holdBack(s *pipeServer, release, working chan struct{}) {
	handle := s.handle
	s.handle = func(line []byte, c engine.Caller) Response {
		working <- struct{}{}
		<-release
		return handle(line, c)
	}
}

// One user with every connection they can get does not keep another one out.
func TestOneUserCannotTakeEveryPlace(t *testing.T) {
	release, working := make(chan struct{}), make(chan struct{}, 1000)
	p := serving(t, sharedPC(t), func(s *pipeServer) { holdBack(s, release, working) })
	var bens []net.Conn
	for i := 0; i < MaxPipeClientsPerUser; i++ {
		c := p.connect(fakeClient{who: ben})
		defer c.Close()
		if _, err := c.Write([]byte(pingLine)); err != nil {
			t.Fatal(err)
		}
		bens = append(bens, c)
		<-working
	}
	for i := 0; i < 2*MaxPipeClients; i++ {
		if r := p.ask(ben, pingLine); r.OK || r.Error.Code != "busy" {
			t.Fatalf("one more of Ben's: %+v", r)
		}
	}
	annas := p.connect(fakeClient{who: anna})
	defer annas.Close()
	if _, err := annas.Write([]byte(pingLine)); err != nil {
		t.Fatal(err)
	}
	close(release)
	for _, c := range append(bens, annas) {
		if r := p.answer(c); !r.OK {
			t.Fatalf("%+v", r)
		}
	}
	time.Sleep(50 * time.Millisecond)
	if r := p.ask(ben, pingLine); !r.OK {
		t.Fatalf("Ben's places are free again, but: %+v", r)
	}
}

// What the window and the tray do: many requests, a few at a time, some of them long.
func TestNormalUseIsNotLimited(t *testing.T) {
	p := serving(t, sharedPC(t), nil)
	pids := strings.Repeat("1001,", 4000) + "1001"
	long := `{"v":1,"action":"bind_register","params":{"iface":"Wi-Fi","app":"C:\\a.exe","pids":[` + pids + `]}}` + "\n"
	var wg sync.WaitGroup
	for _, who := range []engine.Caller{anna, anna, anna, anna, ben, ben, ben, ben} {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 50; i++ {
				conn := p.connect(fakeClient{who: who})
				if _, err := conn.Write([]byte(pingLine)); err != nil {
					t.Error(err)
					return
				}
				raw, err := bufio.NewReader(conn).ReadBytes('\n')
				if err != nil || !bytes.Contains(raw, []byte(`"ok":true`)) {
					t.Errorf("%s %v", raw, err)
				}
				_ = conn.Close()
			}
		}()
	}
	wg.Wait()
	if r := p.ask(anna, long); !r.OK {
		t.Fatalf("%+v", r.Error)
	}
	// Several requests over one connection, as before.
	conn := p.connect(fakeClient{who: anna})
	defer conn.Close()
	for i := 0; i < 5; i++ {
		if _, err := conn.Write([]byte(pingLine)); err != nil {
			t.Fatal(err)
		}
		if r := p.answer(conn); !r.OK {
			t.Fatalf("%+v", r)
		}
	}
}

// talkTo gives s one client that says everything at once, and returns the answers.
func talkTo(t *testing.T, h *Handler, inst *script) []Response {
	t.Helper()
	s := newPipeServer(nil, h)
	c := &pipeClient{inst: inst, waiting: time.Now()}
	s.clients[c] = true
	s.talk(c)
	var out []Response
	dec := json.NewDecoder(&inst.answers)
	for {
		var r Response
		if err := dec.Decode(&r); err == io.EOF {
			return out
		} else if err != nil {
			t.Fatal(err)
		}
		out = append(out, r)
	}
}

// script is a client that sends what is in the reader.
type script struct {
	io.Reader
	identify func() (engine.Caller, error)
	answers  bytes.Buffer
}

func (c *script) Write(b []byte) (int, error)    { return c.answers.Write(b) }
func (c *script) Accept() error                  { return nil }
func (c *script) Drop()                          {}
func (c *script) Abort()                         {}
func (c *script) Close()                         {}
func (c *script) Caller() (engine.Caller, error) { return c.identify() }

func TestThePipeAsksWhoSentEveryLine(t *testing.T) {
	h := sharedPC(t)
	line := string(request("remove_route", `{"id":"beef0001"}`)) + "\n"
	who := []engine.Caller{anna, ben}
	asked := 0
	got := talkTo(t, h, &script{Reader: strings.NewReader(line + line), identify: func() (engine.Caller, error) { asked++; return who[asked-1], nil }})
	if asked != 2 || len(got) != 2 || got[0].OK || !got[1].OK {
		t.Fatalf("asked %d times: %+v", asked, got)
	}
}

func TestThePipeDoesNothingForAnUnknownClient(t *testing.T) {
	h := sharedPC(t)
	line := string(request("reset", `{}`)) + "\n"
	// Even if a caller comes with the error, it does not count.
	got := talkTo(t, h, &script{Reader: strings.NewReader(line + line), identify: func() (engine.Caller, error) { return annaAdmin, errors.New("no token") }})
	if len(got) != 1 || got[0].OK || got[0].Error.Code != "permission_denied" || strings.Contains(got[0].Error.Message, "token") {
		t.Fatalf("%+v", got)
	}
	if st := send(t, h, ben, "status", `{}`); len(st["adoptions"].([]any)) != 1 {
		t.Fatal("the request was carried out")
	}
}

// endless is a client that never ends its line.
type endless struct{ sent, limit int }

func (e *endless) Read(b []byte) (int, error) {
	if e.sent > e.limit {
		return 0, io.EOF
	}
	for i := range b {
		b[i] = 'x'
	}
	e.sent += len(b)
	return len(b), nil
}

func TestThePipeStopsReadingAnEndlessLine(t *testing.T) {
	src := &endless{limit: 64 * MaxRequestBytes}
	r := bufio.NewReader(src)
	if line, err := readLine(r); !errors.Is(err, errLineTooLong) || line != nil {
		t.Fatalf("%d bytes, %v", len(line), err)
	}
	if src.sent > 2*MaxRequestBytes {
		t.Fatalf("read %d bytes of one line", src.sent)
	}
	src.sent = 0
	got := talkTo(t, sharedPC(t), &script{Reader: src, identify: func() (engine.Caller, error) { return anna, nil }})
	if len(got) != 1 || got[0].OK || got[0].Error.Code != "invalid_request" {
		t.Fatalf("%+v", got)
	}
}
